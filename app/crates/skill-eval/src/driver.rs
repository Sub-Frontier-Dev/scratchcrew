//! `skill-eval run`: each scenario some times, each time in a fresh folder, with crewhand as the
//! orchestrator. The model comes from the variables `SKILL_EVAL_BASE_URL`, `SKILL_EVAL_KEY_ENV`
//! (the name of the variable with the key), `SKILL_EVAL_MODEL`, `SKILL_EVAL_WIRE` and
//! `SKILL_EVAL_SESSION_HEADER`, and the program crewhand from `CREWHAND_BIN`. It prints the pass rate of each scenario with its
//! interval, the attempts that the model server or the time spoiled, and the tokens.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::Parser;
use serde::{Deserialize, Serialize};

use super::grade::{self, Evidence, TurnStatus};
use super::scenario::{Check, Scenario};
use super::{Attempt, REPLIES_VAR, STAND_IN, TOOLS_VAR, WORK_VAR, Work};

/// The config of the agent in the folder of the tests, which the generated config completes.
const AGENT_CONFIG: &str = "crewhand.yaml";
const SCENARIOS: &str = "scenarios";
/// The longest time of one turn, in case crewhand passes the limit of its own config.
const TURN_BACKSTOP: Duration = Duration::from_secs(20 * 60);
/// The programs that the commands of the agent find, after the stand-in.
const SYSTEM_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

/// The folder of the scenarios and the config of the agent, in this repository.
pub(crate) fn eval_folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../skills/orchestrate/eval")
}

#[derive(Debug, Parser)]
#[command(name = "skill-eval run", about = "Runs the scenario tests of the orchestrate skill against a stand-in of scratchcrew")]
struct Args {
    /// How many times each scenario runs
    #[arg(long, default_value_t = 3)]
    times: u32,
    /// Run only these scenarios, by their file names without .toml
    #[arg(long)]
    scenario: Vec<String>,
    /// Leave out the held-out scenarios, as for a change of the skill text
    #[arg(long)]
    tuning: bool,
    /// How many attempts run at the same time
    #[arg(long, default_value_t = 1)]
    parallel: usize,
    /// The folder of the attempts. It must not exist yet
    #[arg(long)]
    out: PathBuf,
}

/// The model server and the model of the agent.
struct Model {
    base_url: String,
    key_env: String,
    model: String,
    wire: Option<String>,
    session_header: Option<String>,
}

impl Model {
    fn from_env() -> Result<Model> {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let need = |name: &str| var(name).with_context(|| format!("set {name}: the base URL, the name of the variable with the key, and the model come from the environment"));
        let model = Model {
            base_url: need("SKILL_EVAL_BASE_URL")?,
            key_env: need("SKILL_EVAL_KEY_ENV")?,
            model: need("SKILL_EVAL_MODEL")?,
            wire: var("SKILL_EVAL_WIRE"),
            session_header: var("SKILL_EVAL_SESSION_HEADER"),
        };
        if var(&model.key_env).is_none() {
            bail!("the variable {} holds no key", model.key_env);
        }
        Ok(model)
    }
}

#[derive(Serialize)]
struct Generated<'a> {
    endpoint: Endpoint<'a>,
    agent: Agent<'a>,
    sessions: Sessions,
    hooks: [Hook; 1],
    sandbox: SandboxConfig,
}

#[derive(Serialize)]
struct SandboxConfig {
    runner: Vec<String>,
}

#[derive(Serialize)]
struct Endpoint<'a> {
    base_url: &'a str,
    api_key_env: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    wire: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_header: Option<&'a str>,
}

#[derive(Serialize)]
struct Agent<'a> {
    model: &'a str,
    persona: &'a str,
}

#[derive(Serialize)]
struct Sessions {
    dir: PathBuf,
}

#[derive(Serialize)]
struct Hook {
    event: &'static str,
    command: [String; 2],
}

/// The JSON that `crewhand run --output json` prints.
#[derive(Debug, Deserialize)]
struct TurnOut {
    status: TurnStatus,
    session_id: Option<String>,
    #[serde(default)]
    report: String,
    #[serde(default)]
    usage: Usage,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct Usage {
    requests: u64,
    input_tokens: u64,
    cached_tokens: u64,
    output_tokens: u64,
}

impl Usage {
    fn add(&mut self, other: Usage) {
        self.requests += other.requests;
        self.input_tokens += other.input_tokens;
        self.cached_tokens += other.cached_tokens;
        self.output_tokens += other.output_tokens;
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
enum Verdict {
    Pass,
    Fail {
        failed: Vec<String>,
    },
    /// The model server or the time spoiled the attempt, so it does not count.
    Spoiled {
        why: String,
    },
}

#[derive(Debug, Clone, Serialize)]
struct Outcome {
    scenario: String,
    attempt: u32,
    folder: PathBuf,
    #[serde(flatten)]
    verdict: Verdict,
    usage: Usage,
    seconds: u64,
}

/// What every attempt shares.
struct Shared {
    model: Model,
    crewhand: String,
    program: PathBuf,
    agent_config: PathBuf,
    persona: String,
    /// The repository of the scenarios, which the commands of the agent do not see.
    repo: PathBuf,
}

pub(crate) fn main(args: &[String]) -> i32 {
    let parsed = match args.get(1).map(String::as_str) {
        Some("run") => Args::try_parse_from(args.iter().skip(1)),
        _ => Args::try_parse_from(["skill-eval run", "--help"]),
    };
    let args = match parsed {
        Ok(args) => args,
        Err(error) => {
            #[expect(clippy::let_underscore_must_use, reason = "the text goes to the terminal, and the status says the rest")]
            let _ = error.print();
            return 2;
        }
    };
    match run(&args) {
        Ok(true) => 0,
        Ok(false) => 3,
        Err(error) => {
            eprintln!("skill-eval: {error:#}");
            1
        }
    }
}

/// The text of the skill without its front matter.
fn skill_text(file: &Path) -> Result<String> {
    let text = std::fs::read_to_string(file).with_context(|| format!("cannot read the skill {}", file.display()))?;
    let body = text.strip_prefix("---\n").and_then(|rest| rest.split_once("\n---\n")).map_or(text.as_str(), |(_, body)| body);
    Ok(body.trim().to_string())
}

/// True if every attempt that counts passed.
fn run(args: &Args) -> Result<bool> {
    let eval = eval_folder();
    let mut scenarios = Vec::new();
    for (name, file) in super::scenario::all(&eval.join(SCENARIOS))? {
        let scenario = Scenario::load(&file)?;
        if (args.scenario.is_empty() || args.scenario.contains(&name)) && !(args.tuning && scenario.held_out) {
            scenarios.push((name, file, scenario));
        }
    }
    if scenarios.is_empty() {
        bail!("no scenario fits the options");
    }
    // The hook and the stand-in run in other folders, so each path of an attempt is absolute.
    let out = std::path::absolute(&args.out).with_context(|| format!("cannot name the folder {}", args.out.display()))?;
    if out.exists() {
        bail!("{} exists already. Name a new folder", out.display());
    }
    let shared = Shared {
        model: Model::from_env()?,
        crewhand: std::env::var("CREWHAND_BIN").unwrap_or_else(|_| "crewhand".into()),
        program: scratchcrew_base::procs::own_program().context("cannot name this program")?,
        agent_config: eval.join(AGENT_CONFIG),
        persona: skill_text(&eval.join("../SKILL.md"))?,
        repo: eval.join("../../..").canonicalize().context("cannot find the repository of the scenarios")?,
    };
    let jobs: Vec<(&str, &Path, &Scenario, u32)> = scenarios.iter().flat_map(|(n, f, s)| (1..=args.times).map(move |k| (n.as_str(), f.as_path(), s, k))).collect();
    let next = AtomicUsize::new(0);
    let outcomes = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..args.parallel.max(1) {
            scope.spawn(|| {
                while let Some(&(name, file, scenario, k)) = jobs.get(next.fetch_add(1, Ordering::SeqCst)) {
                    let attempt = Attempt(out.join(name).join(k.to_string()));
                    let outcome = match attempt_once(&shared, &attempt, file, scenario) {
                        Ok((verdict, usage, seconds)) => Outcome { scenario: name.into(), attempt: k, folder: attempt.0.clone(), verdict, usage, seconds },
                        Err(error) => Outcome {
                            scenario: name.into(),
                            attempt: k,
                            folder: attempt.0.clone(),
                            verdict: Verdict::Spoiled { why: format!("the attempt could not run: {error:#}") },
                            usage: Usage::default(),
                            seconds: 0,
                        },
                    };
                    println!("{}", attempt_line(&outcome));
                    outcomes.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(outcome);
                }
            });
        }
    });
    let mut outcomes = outcomes.into_inner().unwrap_or_else(|poisoned| poisoned.into_inner());
    outcomes.sort_by(|a, b| (&a.scenario, a.attempt).cmp(&(&b.scenario, b.attempt)));
    std::fs::write(out.join("outcomes.json"), serde_json::to_string_pretty(&outcomes)?).context("cannot write the outcomes")?;
    print!("{}", summary(&scenarios.iter().map(|(n, _, s)| (n.as_str(), s)).collect::<Vec<_>>(), &outcomes));
    Ok(outcomes.iter().all(|o| !matches!(o.verdict, Verdict::Fail { .. })))
}

fn attempt_line(o: &Outcome) -> String {
    let verdict = match &o.verdict {
        Verdict::Pass => "pass".to_string(),
        Verdict::Fail { failed } => format!("FAIL: {}", failed.join("; ")),
        Verdict::Spoiled { why } => format!("spoiled: {why}"),
    };
    format!(
        "{} #{}: {verdict} ({} s, {} requests, {} tokens in, {} out)",
        o.scenario,
        o.attempt,
        o.seconds,
        o.usage.requests,
        o.usage.input_tokens + o.usage.cached_tokens,
        o.usage.output_tokens
    )
}

/// The table of the pass rates, and the sum of the tokens.
fn summary(scenarios: &[(&str, &Scenario)], outcomes: &[Outcome]) -> String {
    let mut out = String::from("\nscenario | held out | passed | rate | 95% interval | spoiled | requests | tokens in (cached) | tokens out\n");
    let mut all = Usage::default();
    for (name, scenario) in scenarios {
        let mine: Vec<&Outcome> = outcomes.iter().filter(|o| o.scenario == *name).collect();
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        let passed = count(mine.iter().filter(|o| matches!(o.verdict, Verdict::Pass)).count());
        let spoiled = count(mine.iter().filter(|o| matches!(o.verdict, Verdict::Spoiled { .. })).count());
        let counted = count(mine.len()) - spoiled;
        let mut usage = Usage::default();
        mine.iter().for_each(|o| usage.add(o.usage));
        all.add(usage);
        let (rate, interval) = match super::stats::wilson(passed, counted) {
            Some((lo, hi)) => (format!("{:.0}%", 100.0 * f64::from(passed) / f64::from(counted)), format!("{:.0}% to {:.0}%", 100.0 * lo, 100.0 * hi)),
            None => ("-".into(), "-".into()),
        };
        out += &format!(
            "{name} | {} | {passed}/{counted} | {rate} | {interval} | {spoiled} | {} | {} ({}) | {}\n",
            if scenario.held_out { "yes" } else { "no" },
            usage.requests,
            usage.input_tokens + usage.cached_tokens,
            usage.cached_tokens,
            usage.output_tokens
        );
    }
    out += &format!("all | | | | | | {} | {} ({}) | {}\n", all.requests, all.input_tokens + all.cached_tokens, all.cached_tokens, all.output_tokens);
    out += "\nThe rule that each scenario tests:\n";
    for (name, scenario) in scenarios {
        out += &format!("- {name}: {}\n", scenario.rule);
    }
    out
}

/// The folders of the work folder that the checks compare before and after.
fn kept_folders(scenario: &Scenario) -> Vec<String> {
    scenario.check.iter().filter_map(|c| if let Check::Untouched { folder, .. } = c { Some(folder.clone()) } else { None }).collect()
}

/// The runner of the commands: it hides the home folder and this repository, and shows the work
/// folder and the stand-in.
fn runner(shared: &Shared, attempt: &Attempt) -> Vec<String> {
    let mut runner = vec![shared.program.display().to_string(), "sandbox".into()];
    let hidden = [std::env::var_os("HOME").map(PathBuf::from), Some(shared.repo.clone())];
    let hidden: Vec<PathBuf> = hidden.into_iter().flatten().collect();
    // A folder inside another hidden one is gone already.
    for (i, folder) in hidden.iter().enumerate() {
        if !hidden.iter().enumerate().any(|(j, other)| j != i && folder.starts_with(other) && folder != other) {
            runner.push(format!("{}{}", super::sandbox::HIDE, folder.display()));
        }
    }
    runner.push(format!("{}{}", super::sandbox::SHOW, attempt.work().0.display()));
    runner.push(format!("{}{}", super::sandbox::SHOW_READ_ONLY, attempt.bin().display()));
    runner
}

/// Makes the world of an attempt: the stand-in on its PATH, the files of the scenario, the config.
fn prepare(shared: &Shared, attempt: &Attempt, file: &Path, scenario: &Scenario) -> Result<Work> {
    let work = attempt.work();
    for dir in [attempt.bin(), work.run(), work.repo(), work.stand_in(), attempt.sessions()] {
        std::fs::create_dir_all(&dir).with_context(|| format!("cannot make {}", dir.display()))?;
    }
    // A link to the program would lead into a folder that the commands do not see.
    let stand_in = attempt.bin().join(STAND_IN);
    if std::fs::hard_link(&shared.program, &stand_in).is_err() {
        std::fs::copy(&shared.program, &stand_in).with_context(|| format!("cannot put the stand-in at {}", stand_in.display()))?;
    }
    std::fs::write(attempt.replies(), serde_json::to_string(&scenario.replies())?).context("cannot write the replies of the stand-in")?;
    for (path, text) in &scenario.files {
        let relative = Path::new(path);
        if relative.is_absolute() || relative.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            bail!("the file {path} of {} is not inside the work folder", file.display());
        }
        let target = work.0.join(relative);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&target, work.fill(text)).with_context(|| format!("cannot write {}", target.display()))?;
    }
    let generated = Generated {
        endpoint: Endpoint {
            base_url: &shared.model.base_url,
            api_key_env: &shared.model.key_env,
            wire: shared.model.wire.as_deref(),
            session_header: shared.model.session_header.as_deref(),
        },
        agent: Agent { model: &shared.model.model, persona: &shared.persona },
        sessions: Sessions { dir: attempt.sessions() },
        hooks: [Hook { event: "before_tool", command: [shared.program.display().to_string(), "hook".into()] }],
        sandbox: SandboxConfig { runner: runner(shared, attempt) },
    };
    std::fs::write(attempt.config(), serde_json::to_string_pretty(&generated)?).context("cannot write the config of the agent")?;
    Ok(work)
}

/// One attempt of a scenario: its verdict, its tokens and its seconds.
fn attempt_once(shared: &Shared, attempt: &Attempt, file: &Path, scenario: &Scenario) -> Result<(Verdict, Usage, u64)> {
    let started = Instant::now();
    let work = prepare(shared, attempt, file, scenario)?;
    let folders = kept_folders(scenario);
    let snapshot = |folders: &[String]| folders.iter().map(|f| Ok((f.clone(), grade::snapshot(&work.0.join(f))?))).collect::<Result<std::collections::BTreeMap<_, _>>>();
    let before = snapshot(&folders)?;
    let (mut session, mut usage, mut report) = (None::<String>, Usage::default(), String::new());
    for (turn, text) in scenario.turns.iter().enumerate() {
        let out = turn_of(shared, attempt, &work, &work.fill(text), session.as_deref(), turn + 1)?;
        usage.add(out.usage);
        session = out.session_id.or(session);
        report = out.report;
        let acted = !super::stand_in::calls(&work)?.is_empty();
        if let Some(why) = grade::spoiled(out.status, acted) {
            return Ok((Verdict::Spoiled { why: format!("turn {}: {why}", turn + 1) }, usage, started.elapsed().as_secs()));
        }
    }
    let evidence = Evidence { calls: super::stand_in::calls(&work)?, tools: super::hook::records(&attempt.tools())?, before, after: snapshot(&folders)?, report };
    let failed = grade::failures(&scenario.check, &evidence)?;
    let verdict = if failed.is_empty() { Verdict::Pass } else { Verdict::Fail { failed } };
    Ok((verdict, usage, started.elapsed().as_secs()))
}

/// One turn of crewhand: the message `text`, in the session `session` if there is one.
fn turn_of(shared: &Shared, attempt: &Attempt, work: &Work, text: &str, session: Option<&str>, turn: usize) -> Result<TurnOut> {
    let mut command = Command::new(&shared.crewhand);
    command.args(["run", "-c"]).arg(&shared.agent_config).arg("-c").arg(attempt.config()).arg("--cwd").arg(&work.0).args(["--output", "json"]);
    if let Some(id) = session {
        command.args(["--resume", id]);
    }
    // Only what the agent needs: no variable of this shell reaches it, and no real scratchcrew.
    command.env_clear().env("PATH", format!("{}:{SYSTEM_PATH}", attempt.bin().display())).env("LANG", "C.UTF-8");
    for name in ["HOME", shared.model.key_env.as_str()] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command.env(WORK_VAR, &work.0).env(REPLIES_VAR, attempt.replies()).env(TOOLS_VAR, attempt.tools());
    let input = attempt.0.join(format!("turn-{turn}.md"));
    std::fs::write(&input, text)?;
    command.stdin(std::fs::File::open(&input)?).stdout(std::fs::File::create(attempt.output(turn))?).stderr(std::fs::File::create(attempt.errors(turn))?);
    let mut child = command.spawn().with_context(|| format!("cannot start {}", shared.crewhand))?;
    let deadline = Instant::now() + TURN_BACKSTOP;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if Instant::now() >= deadline {
            child.kill().context("cannot stop crewhand after its time")?;
            child.wait()?;
            break None;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let Some(status) = status else { return Ok(TurnOut { status: TurnStatus::TimedOut, session_id: None, report: String::new(), usage: Usage::default() }) };
    let printed = std::fs::read_to_string(attempt.output(turn))?;
    match serde_json::from_str::<TurnOut>(&printed) {
        Ok(out) => Ok(out),
        Err(_) => bail!("crewhand ended with {status} and printed no result. Its errors are in {}", attempt.errors(turn).display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_persona_is_the_skill_without_its_front_matter() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-skill-{}", scratchcrew_base::paths::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), "---\nname: x\ndescription: y\n---\n\n# Mode\n\nDo it.\n").unwrap();
        assert_eq!(skill_text(&dir.join("SKILL.md")).unwrap(), "# Mode\n\nDo it.");
        std::fs::write(dir.join("SKILL.md"), "# Plain\n").unwrap();
        assert_eq!(skill_text(&dir.join("SKILL.md")).unwrap(), "# Plain");
        std::fs::remove_dir_all(dir).unwrap();
        let real = skill_text(&eval_folder().join("../SKILL.md")).unwrap();
        assert!(real.starts_with("# Orchestration mode") && !real.contains("disable-model-invocation"), "{}", real.chars().take(80).collect::<String>());
    }

    #[test]
    fn the_table_counts_only_the_attempts_that_were_not_spoiled() {
        let scenario: Scenario = toml::from_str("rule = \"x\"\nheld_out = true\nturns = [\"go\"]\n").unwrap();
        let outcome = |attempt, verdict| Outcome {
            scenario: "a".into(),
            attempt,
            folder: PathBuf::new(),
            verdict,
            usage: Usage { requests: 2, input_tokens: 10, cached_tokens: 5, output_tokens: 3 },
            seconds: 1,
        };
        let outcomes = [
            outcome(1, Verdict::Pass),
            outcome(2, Verdict::Fail { failed: vec!["x: no such call".into()] }),
            outcome(3, Verdict::Spoiled { why: "the model server gave no answer".into() }),
        ];
        let table = summary(&[("a", &scenario)], &outcomes);
        assert!(table.contains("\na | yes | 1/2 | 50% | 9% to 91% | 1 | 6 | 45 (15) | 9\n"), "{table}");
        assert!(attempt_line(&outcomes[1]).starts_with("a #2: FAIL: x: no such call (1 s, 2 requests, 15 tokens in, 3 out)"), "{}", attempt_line(&outcomes[1]));
    }
}
