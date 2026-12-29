//! `scratchcrew doctor`: checks the computer and the settings after an installation, and says for each
//! problem how to fix it. This module owns the list of checks and what each one decides. The
//! decisions are plain functions of what the checks found, so tests need no network and no program.
//! The checks change nothing, except for a short test run of the sandbox.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::time::Duration;

use serde::Deserialize;

use scratchcrew_base::engine::Engine;
use scratchcrew_config::config::Config;
use scratchcrew_config::roles::{self, Role};
use scratchcrew_index::index::program::{self, Found};
use scratchcrew_sandbox::sandbox::View;

use super::container_program::{self, ContainerProgram};

const FAILED: i32 = 1;

/// The longest wait for a program or a model server.
const WAIT: Duration = Duration::from_secs(10);

/// The Python that the scripts of the workers need.
const PYTHON: (u32, u32) = (3, 11);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    Ok,
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Check {
    level: Level,
    name: String,
    note: String,
}

impl Check {
    fn new(level: Level, name: &str, note: impl Into<String>) -> Check {
        Check { level, name: name.to_string(), note: note.into() }
    }

    fn ok(name: &str, note: impl Into<String>) -> Check {
        Check::new(Level::Ok, name, note)
    }

    fn warn(name: &str, note: impl Into<String>) -> Check {
        Check::new(Level::Warn, name, note)
    }

    fn fail(name: &str, note: impl Into<String>) -> Check {
        Check::new(Level::Fail, name, note)
    }
}

impl fmt::Display for Check {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let level = match self.level {
            Level::Ok => "ok",
            Level::Warn => "warn",
            Level::Fail => "FAIL",
        };
        write!(f, "{level:<5}{:<20}{}", self.name, self.note)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Run {
    Output(String),
    Missing,
    /// It did not start, ended with an error or took too long. The text says why.
    Failed(String),
}

impl Run {
    fn first_line(&self) -> &str {
        match self {
            Run::Output(text) => text.lines().next().unwrap_or_default(),
            Run::Missing | Run::Failed(_) => "",
        }
    }
}

#[derive(Default)]
struct Report {
    failed: usize,
    warned: usize,
}

impl Report {
    /// Prints the check at once, so that a slow check does not hold back the ones before it.
    fn add(&mut self, check: Check) {
        println!("{check}");
        match check.level {
            Level::Ok => {}
            Level::Warn => self.warned += 1,
            Level::Fail => self.failed += 1,
        }
    }

    fn add_all(&mut self, checks: Vec<Check>) {
        checks.into_iter().for_each(|check| self.add(check));
    }

    fn summary(&self) -> String {
        match (self.failed, self.warned) {
            (0, 0) => "everything is ready".to_string(),
            (0, warned) => format!("no check failed. Read the {warned} warning(s) above"),
            (failed, warned) => format!("{failed} check(s) failed and {warned} gave a warning. Fix the lines that start with FAIL"),
        }
    }

    fn exit_status(&self) -> i32 {
        if self.failed > 0 { FAILED } else { 0 }
    }
}

/// The settings file: where it is, and whether it loads. A missing file is no fault: the defaults
/// apply, but they name a model server that most computers do not have.
fn settings_check(path: &Path, exists: bool, loaded: &Result<(), String>) -> Check {
    const NAME: &str = "settings file";
    match (exists, loaded) {
        // The error of `Config::load` names the file.
        (_, Err(why)) => Check::fail(NAME, why.clone()),
        (true, Ok(())) => Check::ok(NAME, path.display().to_string()),
        (false, Ok(())) => Check::warn(NAME, format!("no file at {}, so the defaults apply. Write one to name your model servers and roles", path.display())),
    }
}

/// The folders that scratchcrew ships with. Without the files of the workers no worker starts.
/// Without the files of the containers `scratchcrew up` starts nothing.
fn shipped_folders(config: &Config) -> Vec<Check> {
    use scratchcrew_config::config::{DEPLOY_FILE, WORKER_FILE};
    let check = |level: Level, name: &str, setting: &str, folder: &Path, file: &str| match folder.join(file).is_file() {
        true => Check::ok(name, folder.display().to_string()),
        false => {
            let fix = format!("Keep the program in the folder that it came in, or set {setting} in the settings file.");
            Check::new(level, name, format!("{} has no file {file}. {fix}", folder.display()))
        }
    };
    vec![check(Level::Fail, "worker files", "worker_dir", &config.worker_dir, WORKER_FILE), check(Level::Warn, "container files", "deploy_dir", &config.deploy_dir, DEPLOY_FILE)]
}

/// A program that must exist, with the line of its `--version`. `level` is what a missing program
/// counts as.
fn program_check(level: Level, name: &str, run: &Run, fix: &str) -> Check {
    match run {
        Run::Output(_) => Check::ok(name, run.first_line()),
        Run::Missing => Check::new(level, name, format!("not found. {fix}")),
        Run::Failed(why) => Check::new(level, name, format!("does not run ({why}). {fix}")),
    }
}

fn python_version(text: &str) -> Option<(u32, u32)> {
    let version = text.split_whitespace().nth(1)?;
    let mut parts = version.split('.').map(|part| part.parse::<u32>().ok());
    Some((parts.next()??, parts.next()??))
}

fn python(run: &Run) -> Check {
    const NAME: &str = "python3";
    let fix = format!("Install Python {}.{} or newer as python3.", PYTHON.0, PYTHON.1);
    match (run, python_version(run.first_line())) {
        (Run::Output(_), Some(found)) if found >= PYTHON => Check::ok(NAME, run.first_line()),
        (Run::Output(_), Some(_)) => Check::fail(NAME, format!("{} is too old. {fix}", run.first_line())),
        (Run::Output(_), None) => Check::fail(NAME, format!("its version is not readable. {fix}")),
        (Run::Missing | Run::Failed(_), _) => program_check(Level::Fail, NAME, run, &fix),
    }
}

/// The memory limit of the commands needs a scope of the systemd of the user, so only a setting
/// that asks for the limit makes the check.
fn needs_systemd_run(config: Option<&Config>) -> bool {
    config.is_some_and(|config| config.sandbox.memory_max_mb > 0)
}

fn systemd_run(run: &Run) -> Check {
    program_check(Level::Fail, "systemd-run", run, "The setting memory_max_mb of [sandbox] needs systemd with a user session. Install systemd, or set it to 0.")
}

fn bubblewrap(run: &Run) -> Check {
    const NAME: &str = "bubblewrap";
    match run {
        Run::Output(_) => Check::ok(NAME, "a command runs in the sandbox"),
        Run::Missing => Check::fail(NAME, "bwrap is not installed. Install the package bubblewrap."),
        Run::Failed(why) => Check::fail(NAME, format!("bwrap cannot start the sandbox ({why}). Check that your system lets ordinary users make user namespaces.")),
    }
}

fn own_network(made: &Result<(), String>) -> Check {
    const NAME: &str = "own network";
    match made {
        Ok(()) => Check::ok(NAME, "a command can get a network namespace of its own"),
        Err(why) => Check::fail(
            NAME,
            format!("{why}. If SELinux blocks pasta, as on Fedora, run scratchcrew in the container of docs/container.md, or name the roles in host_network of [sandbox]."),
        ),
    }
}

/// `scratchcrew up` needs a container program with `compose`. If none has it, the check names what the first
/// installed one lacks.
fn containers(programs: &[ContainerProgram]) -> Vec<Check> {
    let Some(program) = container_program::pick(programs) else {
        return vec![Check::warn("podman or docker", "neither runs. Install one of them: only the web search and the browsers need it.")];
    };
    let fix = match program.engine {
        Engine::Podman => "Install podman-compose or docker-compose: `scratchcrew up` needs one for `podman compose`.",
        Engine::Docker => "Install the compose plugin of Docker: `scratchcrew up` needs `docker compose`.",
    };
    vec![program_check(Level::Warn, program.engine.program(), &program.version, ""), program_check(Level::Warn, "compose", &program.compose, fix)]
}

fn crewhand(program: &str, run: &Run) -> Check {
    let fix = format!("Put crewhand on PATH, or set CREWHAND_BIN to it (now: {program}).");
    program_check(Level::Fail, "crewhand", run, &fix)
}

/// The graph program of the code index, judged as `scratchcrew status` judges it. A computer that turns
/// the index off with SCRATCHCREW_INDEX=0 needs none.
fn graph_program(enabled: bool, tool: &Path, found: &Found) -> Check {
    const NAME: &str = "code index program";
    let install = "Run `scratchcrew graph install`.";
    match (found, enabled) {
        (Found::Ready(version), _) => Check::ok(NAME, format!("{} {version}", tool.display())),
        (_, false) => Check::ok(NAME, "not needed, SCRATCHCREW_INDEX=0 turns the code index off"),
        (Found::Missing, true) => Check::fail(NAME, format!("{} does not exist. {install}", tool.display())),
        (Found::Broken(why), true) => Check::fail(NAME, format!("{} does not work: {why}. {install}", tool.display())),
        (Found::Old(version), true) => Check::fail(NAME, format!("{} is version {version}, and scratchcrew needs {} or newer. {install}", tool.display(), program::LOWEST)),
    }
}

fn service(name: &str, up: bool, url: &str, fix: &str) -> Check {
    if up { Check::ok(name, url) } else { Check::warn(name, format!("no answer from {url}. {fix}")) }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Endpoint {
    /// "llm" for the table `[llm]`, else the name in `[endpoints.NAME]`.
    name: String,
    base_url: String,
    key_env: String,
    headers: BTreeMap<String, String>,
    roles: Vec<(String, String)>,
}

/// The servers of the roles that can start, and one failed check for each role that names a server
/// which the settings lack. A role that the settings turn off is not used.
fn endpoints(config: &Config) -> (Vec<Endpoint>, Vec<Check>) {
    let mut names: Vec<&str> = roles::BUILT_IN.to_vec();
    names.extend(config.roles.keys().map(String::as_str).filter(|name| !roles::BUILT_IN.contains(name)));
    let mut problems = Vec::new();
    for (role, set) in &config.roles {
        if let Some(server) = set.endpoint.as_ref().filter(|server| !config.endpoints.contains_key(*server)) {
            let note = format!("the role {role} names the endpoint \"{server}\", which the settings lack. Add [endpoints.{server}] or remove the setting.");
            problems.push(Check::fail("role endpoints", note));
        }
    }
    let mut found: Vec<Endpoint> = Vec::new();
    for name in names {
        let Ok(role) = Role::resolve(config, name) else { continue };
        let (server, base_url, key_env, headers) = match role.endpoint.as_ref().and_then(|server| config.endpoints.get(server).map(|s| (server, s))) {
            Some((server, s)) => (server.clone(), s.base_url.clone(), s.api_key_env.clone(), s.headers.clone()),
            None => ("llm".to_string(), config.llm.base_url.clone(), config.llm.api_key_env.clone(), config.llm.headers.clone()),
        };
        match found.iter_mut().find(|e| e.name == server) {
            Some(known) => known.roles.push((role.name, role.model)),
            None => found.push(Endpoint { name: server, base_url, key_env, headers, roles: vec![(role.name, role.model)] }),
        }
    }
    (found, problems)
}

/// What the documentation index may ask context7, as this sends names of libraries to others.
fn context7_check(docs: &scratchcrew_config::config::DocsSettings, has_key: bool) -> Check {
    use scratchcrew_config::config::Context7;
    let key = if has_key { "with a key" } else { "without a key, so it allows only few requests" };
    let note = match docs.context7 {
        Context7::Off => "off. A library that no other source describes stays without documentation. See context7 in docs/code-index.md".into(),
        Context7::Sites => format!("finds the documentation of libraries, {key}"),
        Context7::Full => format!("finds the documentation of libraries and answers questions, {key}"),
    };
    Check::ok("context7", note)
}

/// Whether the variable that holds the key of a server is set. Never its value.
fn key_check(endpoint: &Endpoint, is_set: bool) -> Check {
    let name = format!("key of {}", endpoint.name);
    match (endpoint.key_env.as_str(), is_set) {
        ("", _) => Check::ok(&name, "the settings name no key variable, so requests go without a key"),
        (variable, true) => Check::ok(&name, format!("{variable} is set")),
        (variable, false) => Check::warn(&name, format!("{variable} is not set, so requests go without a key. Export it if the server wants a key.")),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Models {
    Listed(Vec<String>),
    /// Status 200 with a body that is no list of models.
    Unreadable,
    Refused(u16),
    Status(u16),
    Unreachable(String),
}

/// The answer of a server to its list of models, and the roles whose model is not in the list.
fn endpoint_check(endpoint: &Endpoint, models: &Models) -> Vec<Check> {
    let name = format!("endpoint {}", endpoint.name);
    let url = &endpoint.base_url;
    match models {
        Models::Unreachable(why) => vec![Check::fail(&name, format!("no answer from {url} ({why}). Start the server, or fix base_url."))],
        Models::Refused(status) => vec![Check::fail(&name, format!("{url} answers {status}: it refuses the key. Check the key in {}.", key_variable(endpoint)))],
        Models::Status(status) => vec![Check::warn(&name, format!("{url}/models answers {status}. Some servers have no such path, so the models are not checked."))],
        Models::Unreadable => vec![Check::warn(&name, format!("{url}/models answers, but not with a list of models, so the models are not checked."))],
        Models::Listed(listed) => {
            let mut checks = vec![Check::ok(&name, format!("{url} lists {} model(s)", listed.len()))];
            let missing: Vec<String> = endpoint.roles.iter().filter(|(_, model)| !listed.contains(model)).map(|(role, model)| format!("{role} ({model})")).collect();
            if !missing.is_empty() {
                let note = format!("{url} does not list the model of the roles {}. Check the model names in [roles.NAME] of the settings.", missing.join(", "));
                checks.push(Check::warn(&name, note));
            }
            checks
        }
    }
}

fn key_variable(endpoint: &Endpoint) -> String {
    if endpoint.key_env.is_empty() { "the headers of the server".to_string() } else { endpoint.key_env.clone() }
}

#[derive(Deserialize)]
struct ModelList {
    data: Vec<ModelEntry>,
}

#[derive(Deserialize)]
struct ModelEntry {
    id: String,
}

fn sort_models(status: u16, body: &str) -> Models {
    match status {
        200 => match serde_json::from_str::<ModelList>(body) {
            Ok(list) => Models::Listed(list.data.into_iter().map(|entry| entry.id).collect()),
            Err(_) => Models::Unreadable,
        },
        401 | 403 => Models::Refused(status),
        other => Models::Status(other),
    }
}

/// The first and the last line of a long error, such as the parse error of TOML, which draws the
/// bad line between them.
fn ends_of(text: &str) -> String {
    let lines: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
    match (lines.first(), lines.last()) {
        (Some(first), Some(last)) if first != last => format!("{first} {last}"),
        (Some(only), _) => only.to_string(),
        _ => String::new(),
    }
}

pub(crate) async fn run(program: &str, args: &[&str]) -> Run {
    let mut command = tokio::process::Command::new(program);
    command.args(args).stdin(std::process::Stdio::null()).kill_on_drop(true);
    match tokio::time::timeout(WAIT, command.output()).await {
        Err(_) => Run::Failed(format!("no end after {} seconds", WAIT.as_secs())),
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => Run::Missing,
        Ok(Err(error)) => Run::Failed(error.to_string()),
        Ok(Ok(output)) => {
            let text = |bytes: &[u8]| scratchcrew_base::child_text::plain(bytes).trim().to_string();
            // Older programs print their version on the error stream.
            let both = [text(&output.stdout), text(&output.stderr)].join("\n").trim().to_string();
            match output.status.success() {
                true => Run::Output(both),
                false => Run::Failed(both.lines().next().map_or_else(|| output.status.to_string(), str::to_string)),
            }
        }
    }
}

fn try_own_network() -> Result<(), String> {
    let mut holder = std::process::Command::new("sleep").arg("30").stdin(std::process::Stdio::null()).spawn().map_err(|error| format!("cannot start sleep: {error}"))?;
    let made = scratchcrew_sandbox::sandbox_net::open(&View::default(), holder.id());
    #[expect(clippy::let_underscore_must_use, reason = "the namespace ends with the process that it waits for, and a holder that ended is no problem")]
    let _ = holder.kill();
    #[expect(clippy::let_underscore_must_use, reason = "the namespace ends with the process that it waits for, and a holder that ended is no problem")]
    let _ = holder.wait();
    made.map(|_| ()).map_err(|error| format!("{error:#}"))
}

/// The innermost cause of a failed request, such as "Connection refused", without the address.
fn root_cause(error: reqwest::Error) -> String {
    let error = error.without_url();
    let mut cause: &dyn std::error::Error = &error;
    while let Some(next) = cause.source() {
        cause = next;
    }
    cause.to_string()
}

async fn fetch_models(client: &reqwest::Client, endpoint: &Endpoint) -> Models {
    let mut request = client.get(format!("{}/models", endpoint.base_url.trim_end_matches('/')));
    for (name, value) in &endpoint.headers {
        request = request.header(name, value);
    }
    let own_authorization = endpoint.headers.keys().any(|name| name.eq_ignore_ascii_case("authorization"));
    if let Some(token) = std::env::var(&endpoint.key_env).ok().filter(|token| !token.is_empty() && !own_authorization) {
        request = request.bearer_auth(token);
    }
    match request.send().await {
        Err(error) => Models::Unreachable(root_cause(error)),
        Ok(answer) => {
            let status = answer.status().as_u16();
            sort_models(status, &answer.text().await.unwrap_or_default())
        }
    }
}

async fn programs(report: &mut Report, config: Option<&Config>) {
    report.add(program_check(Level::Fail, "git", &run("git", &["--version"]).await, "Install git."));
    report.add(program_check(Level::Fail, "zstd", &run("zstd", &["--version"]).await, "Install zstd."));
    report.add(python(&run("python3", &["--version"]).await));
    if needs_systemd_run(config) {
        report.add(systemd_run(&run("systemd-run", &["--user", "--scope", "--quiet", "--collect", "-p", "MemoryMax=64M", "--", "true"]).await));
    }
    let mut probe = scratchcrew_sandbox::sandbox_run::PROFILE.to_vec();
    probe.push("true");
    report.add(bubblewrap(&run("bwrap", &probe).await));
    report.add(own_network(&tokio::task::spawn_blocking(try_own_network).await.unwrap_or_else(|error| Err(error.to_string()))));
    report.add_all(containers(&container_program::look().await));
    let crewhand_bin = scratchcrew_worker::harness::Switches::from_env().map_or_else(|_| "crewhand".to_string(), |switches| switches.crewhand_bin);
    report.add(crewhand(&crewhand_bin, &run(&crewhand_bin, &["--version"]).await));
}

async fn with_settings(report: &mut Report, config: &Config) {
    report.add_all(shipped_folders(config));
    match scratchcrew_setup::index(config) {
        Ok(indexer) => {
            let found = tokio::task::block_in_place(|| program::check(&indexer.tool));
            report.add(graph_program(scratchcrew_index::index::enabled(), &indexer.tool, &found));
        }
        Err(error) => report.add(Check::fail("code index program", format!("{error:#}"))),
    }
    let (servers, problems) = endpoints(config);
    report.add_all(problems);
    let client = reqwest::Client::builder().timeout(WAIT).build();
    for server in &servers {
        report.add(key_check(server, std::env::var(&server.key_env).is_ok_and(|value| !value.is_empty())));
        match &client {
            Ok(client) => report.add_all(endpoint_check(server, &fetch_models(client, server).await)),
            Err(error) => report.add(Check::fail(&format!("endpoint {}", server.name), format!("cannot make an HTTP client: {error}"))),
        }
    }
    report.add(context7_check(&config.docs, std::env::var(&config.docs.context7_key_env).is_ok_and(|value| !value.is_empty())));
    let health = format!("http://{}/health", config.listen);
    report.add(service("scratchcrew serve", crate::ctl::answers(&health).await, &config.listen, "Start it with `scratchcrew serve`."));
    report.add(service(
        "SearXNG",
        crate::ctl::answers(&config.searxng_url).await,
        &config.searxng_url,
        "Start it with `scratchcrew up`. SearXNG needs some seconds after `scratchcrew up`, so try again if you just ran it.",
    ));
}

pub async fn run_checks() -> i32 {
    let mut report = Report::default();
    let dir = match scratchcrew_base::paths::config_dir() {
        Ok(dir) => dir,
        Err(error) => {
            report.add(Check::fail("settings file", format!("{error:#}. Set HOME or SCRATCHCREW_CONFIG_DIR.")));
            return finish(&report);
        }
    };
    let loaded = Config::load(&dir);
    let path = dir.join("scratchcrew.toml");
    report.add(settings_check(&path, path.is_file(), &loaded.as_ref().map(|_| ()).map_err(|error| ends_of(&format!("{error:#}")))));
    programs(&mut report, loaded.as_ref().ok()).await;
    match &loaded {
        Ok(config) => with_settings(&mut report, config).await,
        Err(_) => report.add(Check::warn("model servers", "not checked: fix the settings file first.")),
    }
    finish(&report)
}

fn finish(report: &Report) -> i32 {
    println!("\n{}", report.summary());
    report.exit_status()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(text: &str) -> Run {
        Run::Output(text.to_string())
    }

    fn line(check: &Check) -> String {
        check.to_string()
    }

    #[test]
    fn a_line_starts_with_its_level_and_the_name() {
        assert_eq!(line(&Check::ok("git", "git version 2.43.0")), "ok   git                 git version 2.43.0");
        assert!(line(&Check::warn("podman", "x")).starts_with("warn podman"));
        assert!(line(&Check::fail("crewhand", "x")).starts_with("FAIL crewhand"));
    }

    #[test]
    fn a_folder_without_its_files_is_named_with_its_setting() {
        let root = scratchcrew_testing::Folder::new("scratchcrew-doctor");
        root.file("worker/prompts/roles.toml", "");
        let config = Config { worker_dir: root.0.join("worker"), deploy_dir: root.0.join("no-deploy"), ..Config::default() };
        let checks = shipped_folders(&config);
        assert_eq!(line(&checks[0]), format!("ok   worker files        {}", root.0.join("worker").display()));
        let fix = "Keep the program in the folder that it came in, or set deploy_dir in the settings file.";
        assert_eq!(line(&checks[1]), format!("warn container files     {} has no file compose.yml. {fix}", root.0.join("no-deploy").display()));
        let none = Config { worker_dir: root.0.join("no-worker"), ..config };
        assert!(line(&shipped_folders(&none)[0]).starts_with("FAIL worker files "), "{}", line(&shipped_folders(&none)[0]));
    }

    #[test]
    fn only_a_failed_check_changes_the_exit_status() {
        let mut report = Report::default();
        assert_eq!(report.exit_status(), 0);
        report.warned += 2;
        assert_eq!(report.exit_status(), 0, "warnings do not fail");
        report.failed += 1;
        assert_eq!(report.exit_status(), 1);
        assert!(report.summary().starts_with("1 check(s) failed"));
    }

    #[test]
    fn python_needs_version_3_11() {
        assert_eq!(python_version("Python 3.11.4"), Some((3, 11)));
        assert_eq!(python_version("Python 3.13.0rc1").map(|v| v.0), Some(3));
        assert_eq!(python_version("Python"), None);
        assert_eq!(python(&output("Python 3.12.1")).level, Level::Ok);
        assert_eq!(python(&output("Python 3.11.0")).level, Level::Ok);
        assert_eq!(python(&output("Python 3.10.12")).level, Level::Fail);
        assert_eq!(python(&output("Python 2.7.18")).level, Level::Fail);
        assert_eq!(python(&output("something else")).level, Level::Fail);
        assert!(python(&Run::Missing).note.contains("Install Python 3.11"));
    }

    #[test]
    fn a_missing_program_is_a_failure_or_a_warning_as_the_caller_says() {
        assert_eq!(program_check(Level::Fail, "git", &Run::Missing, "Install git.").to_string(), "FAIL git                 not found. Install git.");
        assert_eq!(program_check(Level::Warn, "podman", &Run::Missing, "x").level, Level::Warn);
        assert_eq!(program_check(Level::Fail, "git", &Run::Failed("boom".into()), "Install git.").note, "does not run (boom). Install git.");
        assert_eq!(program_check(Level::Fail, "git", &output("git version 2\nmore"), "x").note, "git version 2");
    }

    #[test]
    fn a_long_error_shrinks_to_its_first_and_last_line() {
        assert_eq!(
            ends_of("bad file: TOML parse error at line 1\n  |\n1 | alow = 1\n  | ^^^^\nunknown field `alow`\n"),
            "bad file: TOML parse error at line 1 unknown field `alow`"
        );
        assert_eq!(ends_of("one line"), "one line");
        assert_eq!(ends_of(""), "");
    }

    #[test]
    fn the_settings_file_is_missing_with_defaults_or_broken() {
        let path = Path::new("/c/scratchcrew.toml");
        assert_eq!(settings_check(path, true, &Ok(())).level, Level::Ok);
        assert_eq!(settings_check(path, false, &Ok(())).level, Level::Warn);
        let broken = settings_check(path, true, &Err("bad /c/scratchcrew.toml: unknown field `alow_hosts`".into()));
        assert_eq!(broken.level, Level::Fail);
        assert!(broken.note.contains("/c/scratchcrew.toml") && broken.note.contains("alow_hosts"));
    }

    #[test]
    fn the_memory_limit_check_exists_only_when_a_setting_asks_for_it() {
        assert!(!needs_systemd_run(None), "no settings, no check");
        assert!(!needs_systemd_run(Some(&config(""))));
        assert!(!needs_systemd_run(Some(&config("[sandbox]\nmemory_max_mb = 0"))));
        assert!(needs_systemd_run(Some(&config("[sandbox]\nmemory_max_mb = 4096"))));
        assert_eq!(systemd_run(&Run::Missing).level, Level::Fail);
        assert_eq!(systemd_run(&output("")).level, Level::Ok);
    }

    #[test]
    fn the_sandbox_checks_name_the_package_to_install() {
        assert_eq!(bubblewrap(&output("")).level, Level::Ok);
        assert!(bubblewrap(&Run::Missing).note.contains("bubblewrap"));
        assert!(bubblewrap(&Run::Failed("No permissions".into())).note.contains("No permissions"));
        assert_eq!(own_network(&Ok(())).level, Level::Ok);
        let failed = own_network(&Err("pasta is not installed. Install the package passt".into()));
        assert_eq!(failed.level, Level::Fail);
        assert!(failed.note.contains("passt") && failed.note.contains("SELinux"));
    }

    #[test]
    fn the_first_container_program_with_compose_counts_and_the_rest_only_warns() {
        let fails = || Run::Failed("no compose".into());
        let checks = |podman: [Run; 2], docker: [Run; 2]| {
            let programs = [(Engine::Podman, podman), (Engine::Docker, docker)].map(|(engine, [version, compose])| ContainerProgram { engine, version, compose });
            containers(&programs).into_iter().map(|check| (check.name, check.level)).collect::<Vec<_>>()
        };
        let line = |name: &str, level| (name.to_string(), level);
        let none = || [Run::Missing, Run::Missing];
        let whole = || [output("version 5"), output("v2")];
        let bare = || [output("version 5"), fails()];
        assert_eq!(checks(none(), none()), [line("podman or docker", Level::Warn)]);
        assert_eq!(checks(whole(), whole()), [line("podman", Level::Ok), line("compose", Level::Ok)]);
        assert_eq!(checks(none(), whole()), [line("docker", Level::Ok), line("compose", Level::Ok)]);
        assert_eq!(checks(bare(), whole()), [line("docker", Level::Ok), line("compose", Level::Ok)], "podman without compose starts nothing");
        assert_eq!(checks(bare(), none()), [line("podman", Level::Ok), line("compose", Level::Warn)]);
        assert_eq!(checks(none(), bare()), [line("docker", Level::Ok), line("compose", Level::Warn)]);
        assert_eq!(checks([fails(), Run::Missing], none()), [line("podman or docker", Level::Warn)]);
    }

    #[test]
    fn the_code_index_program_may_be_off() {
        let tool = Path::new("/bin/codebase-memory-mcp");
        assert_eq!(graph_program(true, tool, &Found::Ready(program::LOWEST)).level, Level::Ok);
        for found in [Found::Missing, Found::Broken("no".into()), Found::Old(program::Version(0, 1, 0))] {
            assert_eq!(graph_program(true, tool, &found).level, Level::Fail, "{found:?}");
            assert_eq!(graph_program(false, tool, &found).level, Level::Ok, "off: {found:?}");
            assert!(graph_program(true, tool, &found).note.contains("scratchcrew graph install"));
        }
    }

    fn config(text: &str) -> Config {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn roles_without_settings_use_the_llm_table() {
        let (servers, problems) = endpoints(&config(""));
        assert!(problems.is_empty());
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].name, "llm");
        assert_eq!(servers[0].key_env, "LLM_API_KEY");
        let roles: Vec<&str> = servers[0].roles.iter().map(|(role, _)| role.as_str()).collect();
        assert!(roles.contains(&"coder") && roles.contains(&"planner"));
        assert!(!roles.contains(&"reviewer-alternative"), "a role that the settings turn off is not used");
        assert!(servers[0].roles.contains(&("coder".to_string(), "coder".to_string())), "without a model, the role name is the model");
    }

    #[test]
    fn a_role_with_an_endpoint_goes_to_that_server() {
        let text =
            "[llm]\nmodel = \"main\"\n[endpoints.cloud]\nbase_url = \"https://c.example/v1\"\napi_key_env = \"CLOUD_KEY\"\n[roles.coder]\nendpoint = \"cloud\"\nmodel = \"big\"\n";
        let (servers, problems) = endpoints(&config(text));
        assert!(problems.is_empty());
        let cloud = servers.iter().find(|s| s.name == "cloud").unwrap();
        assert_eq!((cloud.base_url.as_str(), cloud.key_env.as_str()), ("https://c.example/v1", "CLOUD_KEY"));
        assert_eq!(cloud.roles, [("coder".to_string(), "big".to_string())]);
        let llm = servers.iter().find(|s| s.name == "llm").unwrap();
        assert!(llm.roles.iter().all(|(role, model)| role != "coder" && model == "main"));
    }

    #[test]
    fn the_check_of_context7_says_what_it_learns() {
        let told = |text: &str, has_key| line(&context7_check(&config(text).docs, has_key));
        assert!(told("", true).contains("off. A library"));
        assert!(told("[docs]\ncontext7 = \"sites\"", false).contains("without a key"));
        let full = told("[docs]\ncontext7 = \"full\"", true);
        assert!(full.contains("answers questions, with a key"), "{full}");
    }

    #[test]
    fn a_role_that_names_an_unknown_endpoint_is_a_failure() {
        let (_, problems) = endpoints(&config("[roles.coder]\nendpoint = \"nowhere\"\n"));
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].level, Level::Fail);
        assert!(problems[0].note.contains("[endpoints.nowhere]"));
    }

    fn server(models: &[(&str, &str)]) -> Endpoint {
        Endpoint {
            name: "llm".into(),
            base_url: "http://m.example/v1".into(),
            key_env: "LLM_API_KEY".into(),
            headers: BTreeMap::new(),
            roles: models.iter().map(|(role, model)| (role.to_string(), model.to_string())).collect(),
        }
    }

    #[test]
    fn the_key_variable_is_named_and_never_its_value() {
        assert_eq!(key_check(&server(&[]), true).note, "LLM_API_KEY is set");
        assert_eq!(key_check(&server(&[]), false).level, Level::Warn);
        let mut open = server(&[]);
        open.key_env.clear();
        assert_eq!(key_check(&open, false).level, Level::Ok, "a server without a key variable needs none");
    }

    #[test]
    fn the_answer_of_a_model_server_decides_the_level() {
        let one = server(&[("coder", "m1")]);
        let level = |models: Models| endpoint_check(&one, &models).iter().map(|c| c.level).collect::<Vec<_>>();
        assert_eq!(level(Models::Listed(vec!["m1".into()])), [Level::Ok]);
        assert_eq!(level(Models::Unreachable("refused".into())), [Level::Fail]);
        assert_eq!(level(Models::Refused(401)), [Level::Fail]);
        assert_eq!(level(Models::Refused(403)), [Level::Fail]);
        assert_eq!(level(Models::Status(404)), [Level::Warn]);
        assert_eq!(level(Models::Status(500)), [Level::Warn]);
        assert_eq!(level(Models::Unreadable), [Level::Warn]);
        assert!(endpoint_check(&one, &Models::Refused(401))[0].note.contains("refuses the key"));
    }

    #[test]
    fn a_role_whose_model_the_list_lacks_gets_a_warning() {
        let two = server(&[("coder", "m1"), ("planner", "m2"), ("reviewer", "m3")]);
        let checks = endpoint_check(&two, &Models::Listed(vec!["m1".into()]));
        assert_eq!(checks.iter().map(|c| c.level).collect::<Vec<_>>(), [Level::Ok, Level::Warn]);
        assert!(checks[1].note.contains("planner (m2), reviewer (m3)") && !checks[1].note.contains("coder"));
    }

    #[test]
    fn the_body_of_the_list_gives_the_models_or_the_kind_of_failure() {
        let body = r#"{"object":"list","data":[{"id":"a","object":"model"},{"id":"b/c"}]}"#;
        assert_eq!(sort_models(200, body), Models::Listed(vec!["a".into(), "b/c".into()]));
        assert_eq!(sort_models(200, "{}"), Models::Unreadable);
        assert_eq!(sort_models(200, "<html>"), Models::Unreadable);
        assert_eq!(sort_models(401, ""), Models::Refused(401));
        assert_eq!(sort_models(403, ""), Models::Refused(403));
        assert_eq!(sort_models(404, body), Models::Status(404));
    }

    #[test]
    fn a_service_that_does_not_answer_names_the_command_that_starts_it() {
        assert_eq!(service("SearXNG", true, "http://s", "Start it with `scratchcrew up`.").level, Level::Ok);
        let down = service("SearXNG", false, "http://s", "Start it with `scratchcrew up`.");
        assert_eq!(down.level, Level::Warn);
        assert!(down.note.contains("`scratchcrew up`"));
    }
}
