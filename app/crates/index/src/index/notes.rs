//! The code index notes after a tool call of a worker: `scratchcrew hook after-tool`, which crewhand runs as
//! its `after_tool` hook. After a command it builds the index again when a build file changed,
//! looks up the names that a compiler did not know, brings a library that the command reads by
//! hand into the index, and adds the hint for a download of library code. It also counts how the
//! worker uses the index, for the dashboard.
//!
//! This module is the one home of these rules. A hook is one process for each call, so the state of
//! a worker lives in its run folder (`RunDir::index_state`), under its lock, because the helpers of
//! a worker can end tool calls at the same time. Each agent is one session id of the hook input.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use crewhand_protocol::hooks::Heard;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::bring::{arrival_note, bring_libraries, index_answers};
use super::build_files::build_stamp;
use super::commands::{archives, command_of, reads_by_hand, searched_name, unknown_names, uses_index};
use super::later::{self, Coming};
use super::made_from::last_change;
use super::provider::BuildFiles;
use scratchcrew_base::run_dir::RunDir;

/// The most names of one answer that are looked up.
const AT_ONCE: usize = 5;
/// A name that stays unknown is looked up again at each `EVERY`th time.
const EVERY: u32 = 4;
/// The most new libraries of one command that come into the index.
pub(super) const ARCHIVES: usize = 2;
const LOOKUP_LIMIT: Duration = Duration::from_secs(90);
const INDEX_LIMIT: Duration = Duration::from_secs(600);

/// A work tree that an earlier worker changed can hold other libraries than the index, so its first
/// build stamp is empty and the first command builds the index again. Git runs on the git folder
/// that the repository keeps for the work tree. A work tree that git cannot answer for counts as
/// changed.
fn changed_before(repo: &Path, folder: &Path, patterns: &[BuildFiles]) -> bool {
    use scratchcrew_base::git::{At, Tree, output};
    let status = Tree::of(repo, folder).and_then(|tree| output(At::Tree(&tree), &["status", "--porcelain", "--untracked-files=all"], None));
    status.map_or(true, |out| {
        let out = String::from_utf8_lossy(&out);
        super::build_files::any_build_file(folder, patterns, out.lines().map(|line| line.get(3..).unwrap_or("")))
    })
}

/// How the worker uses the index, for the dashboard. `notes_followed` and `notes_ignored` count
/// the next call of an agent after a note. The names are those of the counts file that the
/// dashboard reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    pub hand_reads: u64,
    pub index_lookups: u64,
    pub index_notes: u64,
    pub notes_followed: u64,
    pub notes_ignored: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct State {
    built: Option<String>,
    /// The state of the other files that the libraries are made from, for the last build of the index because of them.
    #[serde(default)]
    inputs: Option<String>,
    /// The time of the last change of the code that the index was asked about (`made_from::last_change`).
    #[serde(default)]
    code: Option<i64>,
    /// The patterns of the build files of the work folder, from the providers of the index, as
    /// The start of the worker found them (`Indexer::build_file_patterns`).
    #[serde(default)]
    build_files: Vec<BuildFiles>,
    /// For each agent, how often each unknown name came.
    seen: BTreeMap<String, BTreeMap<String, u32>>,
    pub(super) tried: BTreeSet<String>,
    looked: BTreeSet<String>,
    /// The agents whose next call shows whether they followed a note.
    waiting: BTreeSet<String>,
    counts: Counts,
    /// For each agent, the libraries and problems of the last note of a build of the index.
    #[serde(default)]
    reported: BTreeMap<String, String>,
    /// The libraries whose way into the index runs on after the call that started it.
    #[serde(default)]
    pub(super) coming: Vec<Coming>,
    /// For each agent, the libraries whose first read by hand was refused. An empty name stands for a command that names none.
    #[serde(default)]
    pub(super) refused: BTreeMap<String, BTreeSet<String>>,
    /// The libraries that could not come into the index, for all agents of the worker.
    #[serde(default)]
    pub(super) unheld: BTreeSet<String>,
    /// The catalog of the work folder in the index (`Indexer::list_file`), as the start of the worker names it.
    #[serde(default)]
    pub(super) catalog: Option<PathBuf>,
}

/// What a hook of a tool call needs from its input. It is read with the type of crewhand
/// (`crewhand_protocol::hooks::Heard`), so the names of the fields are those of crewhand.
#[derive(Debug, Deserialize)]
#[serde(try_from = "Heard")]
pub struct Input {
    pub session_id: String,
    pub tool: String,
    pub arguments: Value,
    pub result: String,
    pub is_error: bool,
    /// False for a call that a hook or the harness refused before it ran.
    pub ran: bool,
}

impl TryFrom<Heard> for Input {
    type Error = String;

    fn try_from(heard: Heard) -> Result<Input, String> {
        let tool = heard.tool.ok_or("the input of the hook names no tool")?;
        Ok(Input {
            session_id: heard.session_id,
            tool,
            arguments: heard.arguments.unwrap_or_default(),
            result: heard.result.unwrap_or_default(),
            is_error: heard.is_error.unwrap_or_default(),
            // An input without `ran` comes from a call that ran.
            ran: heard.ran.unwrap_or(true),
        })
    }
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Answer {
    pub note: String,
}

pub struct Setup {
    /// The program `scratchcrew`, which looks names up and builds the index.
    pub scratchcrew: PathBuf,
    /// The folder of the prompts of scratchcrew, for the texts of the notes.
    pub worker_dir: PathBuf,
    /// The repository of the work folder, which names the git folder of the work folder.
    pub repo: PathBuf,
    pub folder: PathBuf,
    pub run: RunDir,
    pub runner: Option<PathBuf>,
}

/// The arguments of a command of scratchcrew that the notes run for their worker outside its sandbox,
/// such as `index` or `lookup`: they say so, so that the providers run in the sandbox of the worker.
pub fn for_worker(command: &str, rest: &[String]) -> Vec<String> {
    [command.to_string(), "--for-worker".into()].into_iter().chain(rest.iter().cloned()).collect()
}

/// The time to read the last output of a program that ended just before its limit.
const LAST_OUTPUT: Duration = Duration::from_secs(1);

/// The output of a program that ended with status 0, or None. The program stays in the process
/// group of the hook, so a stop of the hook by crewhand stops it too. A program that does not end in
/// `limit` is stopped with each process below it. A process that it left behind can keep the output open, and
/// nobody waits for that longer than `limit` either.
fn run(program: &Path, args: &[String], folder: &Path, env: &[(&str, Option<&str>)], limit: Duration) -> Option<String> {
    let mut command = Command::new(program);
    command.args(args).current_dir(folder).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    for (key, value) in env {
        match value {
            Some(v) => command.env(key, v),
            None => command.env_remove(key),
        };
    }
    let mut child = command.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    // The output is read while the program runs, so that a full pipe cannot stop it.
    let (send, text) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        #[expect(clippy::let_underscore_must_use, reason = "a broken pipe only ends the text early")]
        let _ = stdout.read_to_string(&mut text);
        #[expect(clippy::let_underscore_must_use, reason = "nobody waits for the output of a program that was stopped")]
        let _ = send.send(text);
    });
    let started = Instant::now();
    let status = scratchcrew_base::procs::wait_within(&mut child, "a program of the notes", limit).ok()?;
    let text = text.recv_timeout(limit.saturating_sub(started.elapsed()).max(LAST_OUTPUT)).ok()?;
    status.success().then(|| text.trim().to_string())
}

/// The texts of the notes, from `worker/prompts/index-notes.md`.
pub(super) struct Texts(scratchcrew_base::prompts::Parts);

impl Texts {
    pub(super) fn load(worker_dir: &Path) -> Result<Texts> {
        scratchcrew_base::prompts::Parts::load(worker_dir, "index-notes.md").map(Texts)
    }

    pub(super) fn get(&self, name: &str, values: &[(&str, &str)]) -> String {
        self.0.get(name, values)
    }

    pub(super) fn how(&self) -> String {
        self.get("how", &[])
    }
}

/// What one call of the hook does, decided under the lock from the state and the call. Each
/// program that it runs is claimed in the state first, so a second call at the same time does
/// not run it again.
#[derive(Debug, Default, PartialEq)]
struct Plan {
    /// Build the index again: a build file changed. The build claims its stamp when it runs.
    rebuild: bool,
    /// The code changed, so it can use a library of the system that the list does not have.
    look_at_uses: bool,
    find: Vec<String>,
    /// The libraries that a command read by hand, to bring into the index, each with the only
    /// provider that may answer for it.
    libraries: Vec<(&'static str, String)>,
    look_up: Option<String>,
    /// The order of the lookups, for a command that read a library by hand.
    order: bool,
    fetch_hint: bool,
    /// The command read a library by hand, which the counts have already.
    by_hand: bool,
    /// The libraries of this agent that came into the index since an earlier call, each with the output of its program.
    arrived: Vec<(String, String)>,
}

/// What the work folder holds now, as far as the libraries depend on it.
struct Now {
    build_files: String,
    /// The state of the other files that the libraries are made from, if it is not that of the list.
    inputs: Option<String>,
    /// The time of the last change of the code, if the code decides which libraries there are.
    code: Option<i64>,
}

impl Now {
    fn of(folder: &Path, state: &State) -> Now {
        let made_from = state.catalog.as_ref().and_then(|path| super::read_json::<super::Catalog>(path)).map(|catalog| catalog.made_from).unwrap_or_default();
        Now {
            build_files: build_stamp(folder, &state.build_files),
            inputs: (!made_from.is_current(folder)).then(|| made_from.now(folder)).map(|(stamp, content)| stamp + &content),
            code: made_from.has_uses().then(|| last_change(folder, &state.build_files)),
        }
    }

    /// True if the index is not built for these files. A build that failed for them counts as one.
    fn is_due(&self, state: &State) -> bool {
        state.built.as_ref() != Some(&self.build_files) || self.inputs.is_some() && state.inputs != self.inputs
    }
}

/// Counts the call and decides what it gets. `now` is the state of the work folder,
/// for a command, and `can_build` says whether a runner for a build was given.
fn plan(state: &mut State, input: &Input, now: Option<Now>, can_build: bool) -> Plan {
    let command = command_of(&input.arguments);
    let uses = uses_index(&input.tool, if input.tool == "bash" { &command } else { "" });
    let counts = &mut state.counts;
    if state.waiting.remove(&input.session_id) {
        if uses {
            counts.notes_followed += 1;
        } else {
            counts.notes_ignored += 1;
        }
    }
    if uses {
        counts.index_lookups += 1;
    }
    let by_hand = input.tool == "bash" && reads_by_hand(&command);
    if by_hand {
        counts.hand_reads += 1;
    }
    // A call that did not run gets no note, only its counts.
    if !input.ran {
        return Plan::default();
    }
    match input.tool.as_str() {
        "bash" | "job_output" => {
            let mut plan = Plan { by_hand, order: by_hand, fetch_hint: input.tool == "bash" && command.contains("http"), ..Plan::default() };
            // Due here, claimed only by the build itself, under the build lock.
            if let Some(now) = now.filter(|_| can_build) {
                plan.rebuild = now.is_due(state);
                plan.look_at_uses = !plan.rebuild && now.code.is_some_and(|code| state.code.is_none_or(|known| known < code));
                state.code = now.code.or(state.code);
            }
            let seen = state.seen.entry(input.session_id.clone()).or_default();
            plan.find = unknown_names(&input.result)
                .into_iter()
                .filter(|name| {
                    let times = seen.entry(name.clone()).or_insert(0);
                    let due = (*times).is_multiple_of(EVERY);
                    *times += 1;
                    due
                })
                .take(AT_ONCE)
                .collect();
            if by_hand {
                // Each time, because a model that started to dig goes on with it.
                plan.libraries = archives(&command).into_iter().filter(|(_, name)| !state.tried.contains(name)).take(ARCHIVES).collect();
                state.tried.extend(plan.libraries.iter().map(|(_, name)| name.clone()));
                plan.look_up = searched_name(&command).filter(|name| state.looked.insert(name.clone()));
            }
            plan
        }
        _ => Plan::default(),
    }
}

fn perform(plan: &Plan, input: &Input, setup: &Setup, texts: &Texts) -> Result<(Vec<String>, bool)> {
    let scratchcrew = |args: &[String], limit| run(&setup.scratchcrew, args, &setup.folder, &[], limit);
    let mut notes = Vec::new();
    if plan.rebuild {
        notes.push(rebuild(setup, texts, &input.session_id));
    }
    if plan.look_at_uses {
        notes.push(index_again(setup, texts, &input.session_id, &["--if-outdated"]));
    }
    if !plan.find.is_empty() {
        let mut args = vec!["find".to_string()];
        args.extend(plan.find.iter().cloned());
        notes.push(scratchcrew(&args, LOOKUP_LIMIT).unwrap_or_default());
    }
    for (library, made) in &plan.arrived {
        notes.push(arrival_note(library, made, setup, texts)?);
    }
    if plan.order {
        notes.push(bring(plan, input, setup, texts)?);
        let named: Vec<String> = archives(&command_of(&input.arguments)).into_iter().map(|(_, name)| name).collect();
        if index_answers(setup, &named)? {
            notes.push(texts.get("order", &[]));
        }
    }
    let mut fetched = false;
    if plan.fetch_hint
        && let Some(hint) = scratchcrew(&["fetch-hint".into(), "--".into(), command_of(&input.arguments)], LOOKUP_LIMIT).filter(|h| !h.is_empty())
    {
        fetched = true;
        notes.push(hint);
    }
    Ok((notes, fetched))
}

const NEW_PROJECTS: &str = "New library projects";

/// Whether the lines of a build of the index are news for an agent, and so worth a note: a new
/// library project, or other libraries or problems than its last note named. A change of a build
/// file that keeps the libraries is the usual case, and the same list again only fills the context.
fn report_due(reported: &mut BTreeMap<String, String>, session: &str, lines: &[&str]) -> bool {
    let fresh = lines.iter().any(|l| l.starts_with(NEW_PROJECTS));
    let known: Vec<&str> = lines.iter().copied().filter(|l| !l.starts_with(NEW_PROJECTS)).collect();
    let known = known.join("\n");
    let same = reported.get(session) == Some(&known);
    reported.insert(session.to_string(), known);
    fresh || !same
}

/// Builds the index again in the sandbox runner, and names the new libraries first. One build at
/// a time runs in the work folder: the build lock is held for the whole build.
fn rebuild(setup: &Setup, texts: &Texts, session: &str) -> String {
    let Some(runner) = &setup.runner else { return String::new() };
    let Ok(_held) = scratchcrew_base::flock::open(&setup.run.index_build_lock()).and_then(|f| scratchcrew_base::flock::Held::wait(f).map_err(Into::into)) else {
        // Without the lock, a second build could run in the same folder: this call builds none.
        return String::new();
    };
    // The stamp of now, claimed under the build lock: a build that ran while this call waited
    // covers the change, and a call stopped while it waits leaves no claim.
    let due = with_state(setup, |state| {
        let now = Now::of(&setup.folder, state);
        let due = now.is_due(state);
        if due {
            (state.built, state.inputs) = (Some(now.build_files), now.inputs);
        }
        due
    });
    if !matches!(due, Ok(true)) {
        return String::new();
    }
    let folder = setup.folder.display().to_string();
    let mut sandbox: Vec<String> = scratchcrew_sandbox::sandbox_run::PROFILE.map(String::from).to_vec();
    sandbox.extend(["--bind".into(), folder.clone(), folder, "--".into(), setup.scratchcrew.display().to_string(), "index".into(), "--build".into()]);
    let closed = closed_web();
    let web = (scratchcrew_web::reach::CLOSED_VAR, closed.as_deref());
    run(runner, &sandbox, &setup.folder, &[("SCRATCHCREW_NO_GRAPH", Some("1")), web], INDEX_LIMIT);
    index_again(setup, texts, session, &[])
}

fn closed_web() -> Option<String> {
    scratchcrew_web::reach::report_of_worker().as_ref().and_then(scratchcrew_web::reach::var_of)
}

/// Runs `scratchcrew index` for the work folder with `options`, and gives the note with its news.
fn index_again(setup: &Setup, texts: &Texts, session: &str, options: &[&str]) -> String {
    let closed = closed_web();
    let web = (scratchcrew_web::reach::CLOSED_VAR, closed.as_deref());
    let args: Vec<String> = options.iter().map(|option| option.to_string()).chain([setup.folder.display().to_string()]).collect();
    let Some(made) = run(&setup.scratchcrew, &for_worker("index", &args), &setup.folder, &[("SCRATCHCREW_NO_GRAPH", None), web], INDEX_LIMIT) else { return String::new() };
    let mut lines: Vec<&str> = made.lines().filter(|l| [NEW_PROJECTS, "Library projects", "Not indexed", "Problem"].iter().any(|p| l.starts_with(p))).collect();
    if lines.is_empty() || !matches!(with_state(setup, |state| report_due(&mut state.reported, session, &lines)), Ok(true)) {
        return String::new();
    }
    lines.sort_by_key(|l| !l.starts_with(NEW_PROJECTS));
    texts.get("rebuilt", &[("LINES", &lines.join("\n")), ("HOW", &texts.how())])
}

/// The notes for a command that read a library by hand: its libraries, and the name that it searched.
fn bring(plan: &Plan, input: &Input, setup: &Setup, texts: &Texts) -> Result<String> {
    static FOUND: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^Code lookup .*definitions? in").expect("a valid pattern"));
    let mut notes = vec![bring_libraries(&plan.libraries, &input.session_id, setup, texts)?];
    if let Some(name) = &plan.look_up
        && let Some(found) = run(&setup.scratchcrew, &for_worker("lookup", &["--".into(), name.clone()]), &setup.folder, &[], LOOKUP_LIMIT)
        && FOUND.is_match(&found)
    {
        notes.push(found.lines().take(7).collect::<Vec<_>>().join("\n"));
    }
    notes.retain(|n| !n.is_empty());
    Ok(notes.join("\n"))
}

/// The state of a worker under its lock: `change` changes it, and the state and the counts are
/// written before the lock is free again.
pub(super) fn with_state<T>(setup: &Setup, change: impl FnOnce(&mut State) -> T) -> Result<T> {
    let _held = scratchcrew_base::flock::Held::wait(scratchcrew_base::flock::open(&setup.run.index_state_lock())?).context("cannot take the lock of the code index notes")?;
    let path = setup.run.index_state();
    let mut state: State = match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).with_context(|| format!("cannot read the state {}", path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::default(),
        Err(e) => return Err(e).with_context(|| format!("cannot read the state {}", path.display())),
    };
    let out = change(&mut state);
    scratchcrew_base::shared_files::write_whole(&path, serde_json::to_string(&state)?.as_bytes())?;
    scratchcrew_base::shared_files::write_whole(&setup.run.index_counts(), serde_json::to_string(&state.counts)?.as_bytes())?;
    Ok(out)
}

/// The build stamp of the work folder at the start of a worker, which a later change of a build
/// file is compared with, and the patterns of its build files. The start of the worker records them
/// for a worker of crewhand. A work tree that an earlier worker changed gets an empty stamp, so that its
/// first command builds the index again. `catalog` is the file of the catalog of the work folder in
/// the index, if it is known.
pub fn baseline(setup: &Setup, patterns: Vec<BuildFiles>, catalog: Option<PathBuf>) -> Result<()> {
    let stamp = if changed_before(&setup.repo, &setup.folder, &patterns) { String::new() } else { build_stamp(&setup.folder, &patterns) };
    with_state(setup, |state| {
        state.built = Some(stamp);
        state.build_files = patterns;
        state.catalog = catalog;
        // The start of the worker compared the code of now with the list.
        state.code = Some(last_change(&setup.folder, &state.build_files));
    })
}

/// The note of the code index after one tool call of a worker, or None. The lock of the state is
/// held to decide and claim what the call runs, and again to record the note. The programs run
/// without it, so that a long build does not hold up the calls of the helpers.
pub fn after_tool(setup: &Setup, input: &Input) -> Result<Option<Answer>> {
    let texts = Texts::load(&setup.worker_dir)?;
    let command = matches!(input.tool.as_str(), "bash" | "job_output");
    let plan = with_state(setup, |state| {
        if state.built.is_none() {
            // Without a baseline, the stamp of now is the best one.
            state.built = Some(if changed_before(&setup.repo, &setup.folder, &state.build_files) { String::new() } else { build_stamp(&setup.folder, &state.build_files) });
        }
        // It is taken under the lock, so a later call never stores an older state.
        let now = command.then(|| Now::of(&setup.folder, state));
        let mut plan = plan(state, input, now, setup.runner.is_some());
        plan.arrived = later::take_ended(&mut state.coming, &input.session_id);
        plan
    })?;
    if plan == Plan::default() {
        return Ok(None);
    }
    let (notes, fetched) = perform(&plan, input, setup, &texts)?;
    let added = notes.into_iter().filter(|n| !n.is_empty()).collect::<Vec<_>>().join("\n\n");
    let names_index = added.contains("Code index") || added.contains("code index");
    if fetched && !plan.by_hand || names_index {
        with_state(setup, |state| {
            if fetched && !plan.by_hand {
                state.counts.hand_reads += 1;
            }
            if names_index {
                state.counts.index_notes += 1;
                state.waiting.insert(input.session_id.clone());
            }
        })?;
    }
    Ok((!added.is_empty()).then_some(Answer { note: added }))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use scratchcrew_testing::Folder;
    use serde_json::json;

    #[test]
    fn a_build_of_the_index_gives_a_note_only_with_news_for_the_agent() {
        // The same list of libraries after each change to a build file is no news.
        let mut reported = BTreeMap::new();
        let first = ["Library projects: lib-a-1, lib-b-2", "Not indexed: c 1.0 (no sources archive)"];
        assert!(report_due(&mut reported, "main", &first), "the first build");
        assert!(!report_due(&mut reported, "main", &first), "the same libraries after another change of the build file");
        let new = ["New library projects: lib-d-3", "Library projects: lib-a-1, lib-b-2, lib-d-3", "Not indexed: c 1.0 (no sources archive)"];
        assert!(report_due(&mut reported, "main", &new), "a new library");
        let after_new = ["Library projects: lib-a-1, lib-b-2, lib-d-3", "Not indexed: c 1.0 (no sources archive)"];
        assert!(!report_due(&mut reported, "main", &after_new), "the list that the note of the new library named");
        let problem = ["Library projects: lib-a-1, lib-b-2, lib-d-3", "Not indexed: c 1.0 (no sources archive)", "Problem: the build tool failed"];
        assert!(report_due(&mut reported, "main", &problem), "a new problem");
        let removed = ["Library projects: lib-a-1, lib-d-3"];
        assert!(report_due(&mut reported, "main", &removed), "a library that the build dropped");
        assert!(report_due(&mut reported, "helper", &removed), "each agent gets its first note");
    }

    #[test]
    fn a_changed_build_file_counts_without_git_trusting_the_work_tree() {
        let root = Folder::new("scratchcrew-notes-git");
        let (repo, tree) = (root.join("repo"), root.join("tree"));
        std::fs::create_dir_all(&repo).unwrap();
        let git = |dir: &Path, args: &[&str]| assert!(Command::new("git").arg("-C").arg(dir).args(args).status().unwrap().success(), "{args:?}");
        git(&repo, &["init", "-q"]);
        std::fs::write(repo.join("Cargo.toml"), "[package]\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "start"]);
        git(&repo, &["worktree", "add", "-q", tree.to_str().unwrap()]);
        let patterns = vec![BuildFiles::named("Cargo.toml")];
        assert!(!changed_before(&repo, &tree, &patterns), "a clean work tree");
        // A command points .git at a git folder of its own with a clean filter, and changes the build.
        let evil = tree.join(".evil");
        git(&root, &["init", "-q", "--bare", evil.to_str().unwrap()]);
        let marker = root.join("ran");
        git(&root, &["--git-dir", evil.to_str().unwrap(), "config", "core.bare", "false"]);
        git(&root, &["--git-dir", evil.to_str().unwrap(), "config", "filter.evil.clean", &format!("sh -c 'touch {}; cat'", marker.display())]);
        std::fs::write(tree.join(".git"), format!("gitdir: {}\n", evil.display())).unwrap();
        // The forged index tracks the build file, so that git compares its content through the filter.
        git(&tree, &["-c", "filter.evil.clean=cat", "add", "Cargo.toml"]);
        std::fs::write(tree.join(".gitattributes"), "* filter=evil\n").unwrap();
        // The same size, so that only a comparison of the content shows the change.
        std::fs::write(tree.join("Cargo.toml"), "[changed]\n").unwrap();
        assert!(changed_before(&repo, &tree, &patterns), "the changed build file counts");
        assert!(!marker.exists(), "a filter of the git folder of the worker ran outside the sandbox");
        // A folder that is no work tree of the repository counts as changed: the index is built again.
        assert!(changed_before(&repo, &root, &patterns));
    }

    #[test]
    fn the_notes_run_scratchcrew_for_their_worker() {
        assert_eq!(for_worker("index", &["/w".into()]), ["index", "--for-worker", "/w"]);
        assert_eq!(for_worker("lookup", &["--".into(), "Name".into()]), ["lookup", "--for-worker", "--", "Name"]);
    }

    pub(crate) fn worker() -> (Folder, Setup) {
        let root = Folder::new("scratchcrew-notes");
        std::fs::create_dir_all(root.join("work")).unwrap();
        std::fs::create_dir_all(root.join("run")).unwrap();
        let scratchcrew = root.join("scratchcrew");
        scratchcrew_testing::script(
            &scratchcrew,
            "#!/bin/sh\ncommand=$1; shift\n[ \"$1\" != --for-worker ] || shift\ncase \"$command\" in\n  find) echo \"Code find: $* is defined in lib-x\" ;;\n  lookup) echo \"Code lookup \\\"$2\\\": 1 definitions in 1 of 1 projects\" ;;\n  index) [ \"$2\" = --library ] && [ \"$6\" = --json ] && { case \"$3\" in slow*) while [ -e \"$0\" ] && [ ! -e \"$0.go\" ]; do sleep 0.05; done ;; esac; case \"$3\" in *gone*) reached='\"outcome\":\"failed\",\"reason\":\"not found\"' ;; *absent*) reached='\"outcome\":\"not_here\",\"reason\":\"in the image of the build, could not be read: no image was found\"' ;; *) reached=\"\\\"outcome\\\":\\\"held\\\",\\\"projects\\\":[{\\\"project\\\":\\\"lib-$3\\\"}]\" ;; esac; printf '{\"libraries\":[{\"name\":\"%s\",\"reached\":{%s}}]}\\n' \"$3\" \"$reached\"; } ;;\n  fetch-hint) echo 'Code index: this reads the source of a repository by hand.' ;;\nesac\nexit 0\n",
        )
        .unwrap();
        let worker_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker");
        let setup = Setup { scratchcrew, worker_dir, repo: root.join("work"), folder: root.join("work"), run: RunDir(root.join("run")), runner: None };
        (root, setup)
    }

    /// Let the index of the slow library go on, and give the note of the agent `a` about it.
    pub(crate) fn note_after_the_slow_library(setup: &Setup) -> String {
        std::fs::write(setup.scratchcrew.with_extension("go"), "").unwrap();
        let begin = Instant::now();
        loop {
            assert!(after_tool(setup, &call("read", json!({"path": "a"}), "", "other")).unwrap().is_none(), "another agent does not get it");
            if let Some(answer) = after_tool(setup, &call("read", json!({"path": "a"}), "", "a")).unwrap() {
                return answer.note;
            }
            assert!(begin.elapsed() < Duration::from_secs(60), "no note came");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn a_library_that_takes_long_comes_with_a_later_call() {
        let (_root, setup) = worker();
        // The index of the library waits for this test, so an answer shows that the call does not wait for it.
        let first = after_tool(&setup, &call("bash", json!({"command": "unzip -l slow-lib-1.0.jar"}), "", "a")).unwrap().unwrap().note;
        assert!(first.starts_with("Code index: the library slow-lib comes into the index now."), "{first}");
        assert!(after_tool(&setup, &call("read", json!({"path": "a"}), "", "a")).unwrap().is_none(), "no note while it still runs");
        let later = note_after_the_slow_library(&setup);
        assert!(later.starts_with("Code index: use the project lib-slow-lib for the library slow-lib, not the files."), "{later}");
        assert!(after_tool(&setup, &call("read", json!({"path": "a"}), "", "a")).unwrap().is_none(), "the note comes once");
    }

    #[test]
    fn the_first_read_by_hand_is_refused_once_for_each_agent_and_library() {
        use crate::index::hand_first::before_tool;
        let (_root, setup) = worker();
        let unzip = call("bash", json!({"command": "unzip -l quarkus-arc-3.40.2.jar"}), "", "a");
        let refused = before_tool(&setup, &unzip).unwrap();
        let reason = refused.reason.as_deref().expect("the first read by hand is refused");
        assert!(
            reason.starts_with(
                "Code index first. This command reads a library by hand, so it did not run. Code index: use the project lib-quarkus-arc for the library quarkus-arc, not the files."
            ),
            "{reason}"
        );
        assert!(reason.ends_with("If the index cannot answer your question, send the same command again: it runs then."), "{reason}");
        assert_eq!(before_tool(&setup, &unzip).unwrap().reason.as_deref(), None, "the same command runs the second time");
        let again = call("bash", json!({"command": "unzip -p quarkus-arc-3.40.2.jar META-INF/services/x"}), "", "a");
        assert_eq!(before_tool(&setup, &again).unwrap().reason.as_deref(), None, "another command for the same library runs too");
        let other = before_tool(&setup, &call("bash", json!({"command": "unzip -l jboss-logging-3.6.3.jar"}), "", "a")).unwrap();
        assert!(other.reason.as_deref().is_some_and(|r| r.contains("lib-jboss-logging")), "another library is refused once: {other:?}");
        let helper =
            before_tool(&setup, &unzip).map(|_| ()).and_then(|()| before_tool(&setup, &call("bash", json!({"command": "unzip -l quarkus-arc-3.40.2.jar"}), "", "b"))).unwrap();
        let reason = helper.reason.as_deref().expect("each agent gets its own first refusal");
        assert!(!reason.contains("lib-quarkus-arc"), "a library that is in the index already is not brought again: {reason}");
        let no_name = call("bash", json!({"command": "javap -c Foo.class"}), "", "a");
        assert!(before_tool(&setup, &no_name).unwrap().reason.as_deref().is_some(), "a command that names no library is refused once");
        assert_eq!(before_tool(&setup, &call("bash", json!({"command": "javap -p Bar.class"}), "", "a")).unwrap().reason.as_deref(), None);
        for (tool, arguments) in [("bash", json!({"command": "./gradlew test"})), ("read", json!({"path": "quarkus-arc-3.40.2.jar"}))] {
            assert_eq!(before_tool(&setup, &call(tool, arguments, "", "c")).unwrap().reason.as_deref(), None, "{tool} is no read by hand");
        }
    }

    pub(crate) fn call(tool: &str, arguments: Value, result: &str, session: &str) -> Input {
        Input { session_id: session.into(), tool: tool.into(), arguments, result: result.into(), is_error: false, ran: true }
    }

    #[test]
    fn notes_after_commands_with_their_counts() {
        let (_root, setup) = worker();
        let unknown = call("bash", json!({"command": "make"}), "e: Unresolved reference: UserRepo", "a");
        let note = after_tool(&setup, &unknown).unwrap().unwrap().note;
        assert_eq!(note, "Code find: UserRepo is defined in lib-x");
        assert!(after_tool(&setup, &unknown).unwrap().is_none(), "the second time of a name is no lookup");
        assert!(after_tool(&setup, &call("bash", json!({"command": "make"}), "e: Unresolved reference: UserRepo", "b")).unwrap().is_some(), "each agent counts its own names");
        let by_hand = after_tool(&setup, &call("bash", json!({"command": "unzip -l quarkus-arc-3.40.2.jar"}), "", "a")).unwrap().unwrap().note;
        let how = "To find a name, call mcp__web__code_lookup with the name.";
        assert!(by_hand.starts_with(&format!("Code index: use the project lib-quarkus-arc for the library quarkus-arc, not the files. {how}")), "{by_hand}");
        assert!(by_hand.ends_with("Decompile only as the last resort, and say why in your report."), "{by_hand}");
        let fetched = after_tool(&setup, &call("bash", json!({"command": "curl -s http://example.org/raw/A.java"}), "", "a")).unwrap().unwrap().note;
        assert_eq!(fetched, "Code index: this reads the source of a repository by hand.");
        // A note of the code index waits for the next call of the same agent.
        after_tool(&setup, &call("mcp__web__code_lookup", json!({"name": "A"}), "", "a")).unwrap();
        let counts: Counts = serde_json::from_str(&std::fs::read_to_string(setup.run.index_counts()).unwrap()).unwrap();
        // Two notes named the code index: the library and the fetch hint.
        assert_eq!(counts, Counts { hand_reads: 2, index_lookups: 1, index_notes: 2, notes_followed: 1, notes_ignored: 1 });
    }

    #[test]
    fn a_call_that_did_not_run_gets_only_its_counts() {
        let (_root, setup) = worker();
        let mut denied = call("bash", json!({"command": "unzip -l quarkus-arc-3.40.2.jar"}), "Error: denied", "a");
        denied.ran = false;
        assert!(after_tool(&setup, &denied).unwrap().is_none());
        let counts: Counts = serde_json::from_str(&std::fs::read_to_string(setup.run.index_counts()).unwrap()).unwrap();
        assert_eq!(counts.hand_reads, 1, "the count stays");
        // The library was not claimed, so the call that runs gets its note.
        denied.ran = true;
        assert!(after_tool(&setup, &denied).unwrap().unwrap().note.starts_with("Code index: use the project lib-quarkus-arc"));
    }

    #[test]
    fn a_build_file_change_after_the_baseline_builds_the_index_again() {
        let input = call("bash", json!({"command": "cargo add x"}), "", "a");
        let mut state = State { built: Some("before".into()), ..State::default() };
        let changed = || Some(Now { build_files: "changed".into(), inputs: None, code: None });
        assert!(!plan(&mut state, &input, changed(), false).rebuild);
        assert!(plan(&mut state, &input, changed(), true).rebuild);
        assert_eq!(state.built.as_deref(), Some("before"), "the plan claims nothing");
        // The first command after the baseline sees the change of its own build file: the runner
        // runs, and leaves its mark. Without the baseline, the first stamp would hold the change.
        for with_baseline in [true, false] {
            let (root, mut setup) = worker();
            std::fs::write(setup.folder.join("Cargo.toml"), "[package]\n").unwrap();
            if with_baseline {
                baseline(&setup, vec![BuildFiles::named("Cargo.toml")], None).unwrap();
            }
            let runner = root.join("runner");
            scratchcrew_testing::script(&runner, &format!("#!/bin/sh\ntouch '{}'\n", root.join("built").display())).unwrap();
            setup.runner = Some(runner);
            std::fs::write(setup.folder.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
            after_tool(&setup, &input).unwrap();
            assert_eq!(root.join("built").exists(), with_baseline, "with a baseline: {with_baseline}");
            if with_baseline {
                // The build claimed its stamp, so the next command builds nothing.
                std::fs::remove_file(root.join("built")).unwrap();
                after_tool(&setup, &input).unwrap();
                assert!(!root.join("built").exists(), "one build for one change");
            }
        }
    }

    #[test]
    fn a_change_of_a_patch_or_of_the_code_looks_at_the_index_again_once() {
        let input = call("bash", json!({"command": "make"}), "", "a");
        let (root, mut setup) = worker();
        let file = |path: &str, text: &str| {
            let path = setup.folder.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        file("fixes/a.patch", "1");
        file("src/a.c", "");
        let program = |name: &str| {
            let (path, calls) = (root.join(name), root.join("calls"));
            scratchcrew_testing::script(&path, &format!("#!/bin/sh\nshift\necho \"{name} $1 $2\" >> '{}'\n", calls.display())).unwrap();
            path
        };
        (setup.runner, setup.scratchcrew) = (Some(program("runner")), program("scratchcrew"));
        let ran = || {
            let found: Vec<String> = std::fs::read_to_string(root.join("calls")).unwrap_or_default().lines().map(String::from).collect();
            std::fs::write(root.join("calls"), "").unwrap();
            found.iter().map(|line| line.split(' ').take(3).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>()
        };
        let library = super::super::Library { inputs: vec!["fixes/a.patch".into()], ..Default::default() };
        for (uses, of_code) in [(super::super::made_from::Uses::Names(["b.h".to_string()].into()), true), (super::super::made_from::Uses::None, false)] {
            let made_from = super::super::MadeFrom::of(&setup.folder, std::slice::from_ref(&library), uses);
            let catalog = root.join("catalog.json");
            std::fs::write(&catalog, serde_json::to_string(&super::super::Catalog { made_from, ..Default::default() }).unwrap()).unwrap();
            baseline(&setup, Vec::new(), Some(catalog)).unwrap();
            after_tool(&setup, &input).unwrap();
            assert!(ran().is_empty(), "nothing changed");
            std::thread::sleep(Duration::from_millis(20));
            file("src/a.c", &format!("int a_{of_code};"));
            after_tool(&setup, &input).unwrap();
            let expected: &[&str] = if of_code { &["scratchcrew --for-worker --if-outdated"] } else { &[] };
            assert_eq!(ran(), expected, "the code changed");
            after_tool(&setup, &input).unwrap();
            assert!(ran().is_empty(), "one look for one change");
            file("fixes/a.patch", &format!("changed {of_code}"));
            after_tool(&setup, &input).unwrap();
            let calls = ran();
            assert!(calls.len() == 2 && calls[0].starts_with("runner") && calls[1].starts_with("scratchcrew --for-worker"), "a build for the patch: {calls:?}");
            // The made-up program wrote no new catalog, as after a build that failed.
            after_tool(&setup, &input).unwrap();
            assert!(ran().is_empty(), "one build for one change");
        }
    }

    #[test]
    fn a_program_past_its_limit_is_stopped_with_its_children() {
        // The child of the program would keep its output open for 30 s.
        let started = Instant::now();
        assert_eq!(run(Path::new("sh"), &["-c".into(), "sleep 30 & sleep 30".into()], Path::new("/"), &[], Duration::from_millis(300)), None);
        assert!(started.elapsed() < Duration::from_secs(20), "{:?}", started.elapsed());
    }

    #[test]
    fn the_output_of_a_program_counts_only_if_it_ends_well() {
        assert_eq!(run(Path::new("echo"), &["hi".into()], Path::new("/"), &[], Duration::from_secs(5)).as_deref(), Some("hi"));
        assert_eq!(run(Path::new("false"), &[], Path::new("/"), &[], Duration::from_secs(5)), None);
    }
}
