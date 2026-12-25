//! The tool ask_planner: `scratchcrew ask`, which crewhand runs as a command tool. A worker asks the planner
//! of its plan one question. The planner runs through `scratchcrew delegate`, first in the session that
//! wrote the plan (`plan_marks`), else as a new planner with the plan. Its answer goes into the
//! answers file of the plan, which `scratchcrew delegate` puts in front of every later task of the plan.
//!
//! A command tool is one process for each call, so the count of questions of a worker lives in its
//! run folder. One question at a time is answered for each plan, under the lock of its answers
//! file, so that an answer can build on the ones before it.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use regex::Regex;
use serde::Deserialize;

use scratchcrew_base::run_dir::RunDir;
use scratchcrew_plan::plan_marks::{PlanMarks, PlanSession};

/// The settings of the room and the limits of the asking worker, beside the variables of its task
/// (`harness::WORKER_VARS`). The planner must not inherit them: SCRATCHCREW_TMP, for example, is removed
/// when the planner ends.
const ROOM_VARS: [&str; 5] = ["SCRATCHCREW_TIMEOUT", "SCRATCHCREW_TMP", "SCRATCHCREW_WRITABLE", "SCRATCHCREW_NO_GRAPH", "SCRATCHCREW_CODE"];
const SHORTEST: usize = 20;
/// The time after the limit of the planner (`seconds`) at which its worker is stopped, if it
/// hangs before or after the planner.
const MARGIN: Duration = Duration::from_secs(300);

/// The longest that a question waits behind the questions of other workers. The wait is not part
/// of the time of its own planner: a question that waited long still gets a planner with its
/// whole limit.
const QUEUE: Duration = Duration::from_secs(3600);
/// The planners that one question can run: the session that wrote the plan, then a new planner.
const PLANNERS: u32 = 2;

/// The time of one planner of `scratchcrew ask` with the limit `seconds`. Each planner of a question
/// gets it anew, so a first planner that used its time up leaves the second one its own.
fn call_limit(seconds: u64) -> Duration {
    Duration::from_secs(seconds) + MARGIN
}

/// The time limit of one call of the tool ask_planner, for a planner with the limit `seconds`:
/// after the wait and the planners of the whole `scratchcrew ask`, so that the answer of a stopped
/// planner still comes back.
pub fn tool_seconds(seconds: u64) -> u64 {
    (QUEUE + call_limit(seconds) * PLANNERS).as_secs() + 60
}

fn lock_until(path: &Path, deadline: Instant) -> Result<Option<scratchcrew_base::flock::Held>> {
    loop {
        if let Some(held) = scratchcrew_base::flock::Held::try_take(scratchcrew_base::flock::open(path)?)? {
            return Ok(Some(held));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[derive(Debug, Deserialize)]
pub struct Input {
    #[serde(default)]
    pub arguments: Arguments,
}

#[derive(Debug, Default, Deserialize)]
pub struct Arguments {
    #[serde(default)]
    pub question: String,
}

pub struct Setup {
    /// The program scratchcrew, which starts the planner.
    pub scratchcrew: PathBuf,
    pub worker_dir: PathBuf,
    pub repo: PathBuf,
    pub plan: PathBuf,
    pub task: PathBuf,
    pub answers: PathBuf,
    pub role: String,
    pub task_no: Option<String>,
    pub seconds: u64,
    pub most: u32,
    pub run: RunDir,
}

pub fn lock_of(answers: &Path) -> PathBuf {
    answers.with_extension("lock")
}

pub struct Texts(scratchcrew_base::prompts::Parts);

impl Texts {
    pub fn load(worker_dir: &Path) -> Result<Texts> {
        scratchcrew_base::prompts::Parts::load(worker_dir, "ask-planner.md").map(Texts)
    }

    pub fn get(&self, name: &str, values: &[(&str, &str)]) -> String {
        self.0.get(name, values)
    }
}

/// The task file of the planner for one question. `continued` is true in the session that
/// wrote the plan. `goal` is the goal of the plan. A continued session gets it too, because a
/// compaction of its history can have left only a summary of it.
pub fn question_task(texts: &Texts, setup: &Setup, task: &str, question: &str, continued: bool, goal: &str) -> String {
    let which = match &setup.task_no {
        Some(number) => texts.get("which-task", &[("NUMBER", number)]),
        None => texts.get("which-any", &[]),
    };
    let where_ = if continued { texts.get("where-continued", &[("ANSWERS", &setup.answers.display().to_string())]) } else { texts.get("where-new", &[]) };
    let body = texts.get("task", &[("WHERE", &where_), ("ROLE", &setup.role), ("WHICH", &which), ("QUESTION", question), ("TASK", task)]);
    let background = if !goal.is_empty() { format!("\n{}\n", texts.get("goal", &[("GOAL", goal)])) } else { String::new() };
    format!("{body}\n{background}")
}

/// The answer in the output of a planner: without the line of the work folder that
/// `scratchcrew delegate` prints first, and without the session line below its report.
pub fn answer_of(output: &str) -> String {
    scratchcrew_plan::plan_marks::without_line(scratchcrew_plan::report::without_worktree_line(output)).trim().to_string()
}

/// One entry of the answers file. `count` finds the entries by their heading.
pub fn entry(number: usize, role: &str, task_no: Option<&str>, question: &str, answer: &str) -> String {
    let who = match task_no {
        Some(number) => format!("task {number}, {role}"),
        None => role.to_string(),
    };
    let quoted: Vec<String> = question.trim().lines().map(|l| format!("> {l}")).collect();
    format!("\n## Answer {number} ({who})\n\nQuestion:\n\n{}\n\n{answer}\n", quoted.join("\n"))
}

/// The answers of the planner that a worker of task `task_no` reads, from the answers file `text`.
/// It reads in full the answers to its own task, to the tasks that it depends on and to workers
/// without a task. Each other answer is one line with its question, because most answers concern
/// only the task that asked, and all of them in full would make the input of each late worker much
/// longer. Without a task, all are in full.
pub fn for_task(worker_dir: &Path, text: &str, file: &Path, task_no: Option<u64>, depends: &[u64]) -> Result<String> {
    let Some(task_no) = task_no else { return Ok(text.trim().to_string()) };
    let mut full = Vec::new();
    let mut other = Vec::new();
    for (number, asker, body) in entries(text) {
        match asker {
            // An answer to another task that changes this one is read in full too.
            Some(task) if task != task_no && !depends.contains(&task) && !crate::plan_change::tasks_of(body).contains(&task_no) => {
                let question = body.lines().find_map(|l| l.strip_prefix("> ")).unwrap_or_default();
                let short: String = question.chars().take(140).collect();
                other.push(format!("- Answer {number} (task {task}): {short}"));
            }
            _ => full.push(body.trim()),
        }
    }
    let mut out = full.join("\n\n");
    if !other.is_empty() {
        let list = scratchcrew_base::prompts::note(worker_dir, "answers-other", &file.display().to_string())?;
        out = format!("{out}\n\n{list}\n\n{}", other.join("\n"));
    }
    Ok(out.trim().to_string())
}

pub fn read_for_task(worker_dir: &Path, file: &Path, plan: Option<&str>, task_no: Option<u64>) -> Result<Option<String>> {
    let Ok(text) = std::fs::read_to_string(file) else { return Ok(None) };
    let depends = match (plan, task_no) {
        (Some(plan), Some(n)) => scratchcrew_plan::plan::parse_plan(plan).into_iter().find(|t| t.number == n).map(|t| t.depends).unwrap_or_default(),
        _ => Vec::new(),
    };
    for_task(worker_dir, &text, file, task_no, &depends).map(Some)
}

/// The heading of an entry of the answers file: its number, and who asked, such as `task 3, coder`.
static ANSWER_HEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^## Answer (\d+) \(([^)]*)\)").expect("a valid pattern"));

fn entries(text: &str) -> Vec<(u64, Option<u64>, &str)> {
    let heads: Vec<_> = ANSWER_HEAD.captures_iter(text).collect();
    let mut out = Vec::new();
    for (i, head) in heads.iter().enumerate() {
        let start = head.get(0).map_or(0, |m| m.start());
        let end = heads.get(i + 1).and_then(|h| h.get(0)).map_or(text.len(), |m| m.start());
        let number = head[1].parse().unwrap_or(0);
        let asker = head[2].strip_prefix("task ").and_then(|rest| rest.split(',').next()).and_then(|n| n.trim().parse().ok());
        out.push((number, asker, text.get(start..end).unwrap_or_default()));
    }
    out
}

/// The entries of the answers file after the first `seen` ones, each with its heading.
pub fn bodies_after(text: &str, seen: usize) -> Vec<&str> {
    numbered_after(text, seen).into_iter().map(|(_, body)| body).collect()
}

/// The entries of the answers file after the first `seen` ones, each with its number.
pub fn numbered_after(text: &str, seen: usize) -> Vec<(u64, &str)> {
    entries(text).into_iter().filter(|(number, _, _)| usize::try_from(*number).is_ok_and(|n| n > seen)).map(|(number, _, body)| (number, body)).collect()
}

/// One line for each entry of the answers file: the line where it starts, its number, who asked and
/// the start of the question.
pub fn outline(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    for (at, line) in lines.iter().enumerate() {
        let Some(head) = ANSWER_HEAD.captures(line) else { continue };
        let rest = lines.iter().skip(at + 1).take_while(|l| !ANSWER_HEAD.is_match(l));
        let question: String = rest.filter_map(|l| l.strip_prefix("> ")).next().unwrap_or_default().chars().take(140).collect();
        out.push(format!("- line {}: Answer {} ({}): {question}", at + 1, &head[1], &head[2]));
    }
    out
}

pub fn count(text: &str) -> usize {
    static ANSWER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^## Answer \d+").expect("a valid pattern"));
    ANSWER.find_iter(text).count()
}

/// The plan changes of the answers after the first `seen` ones, each as one line that starts with
/// `Plan change:`. `plan_change` owns the reading of the part.
pub fn plan_changes(text: &str, seen: usize) -> Vec<String> {
    let line = |entry: &str| crate::plan_change::change_of(entry).map(|change| format!("Plan change: {}", change.split_whitespace().collect::<Vec<_>>().join(" ")));
    bodies_after(text, seen).into_iter().filter_map(line).collect()
}

struct Ran {
    status: Option<i32>,
    out: String,
    err: String,
}

/// Stops a process and every process below it, whatever groups they make.
fn stop_tree(pid: u32) {
    scratchcrew_base::procs::signal(&scratchcrew_base::procs::tree(pid, &scratchcrew_base::procs::children()), "TERM");
}

fn planner_command(setup: &Setup, file: &Path, session: Option<&PlanSession>) -> Command {
    let mut command = crate::delegate::command(&setup.scratchcrew, "planner", file);
    command.current_dir(&setup.repo).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for key in crate::harness::WORKER_VARS.iter().chain(&ROOM_VARS) {
        command.env_remove(key);
    }
    command.env("SCRATCHCREW_BUILD", "0").env("SCRATCHCREW_TIMEOUT", format!("{}s", setup.seconds));
    command.env(crate::stages::STAGE_VAR, crate::stages::Stage::Answers.name());
    // The next question comes minutes later, from another worker, when the prompt cache of the
    // server is gone, so a long session would read its whole history at the full price.
    command.env("RESUME_LATER", "1");
    match session {
        Some(s) => command.env("SESSION_ID", &s.id).env("WORKTREE", &s.folder),
        None => command.env("PLAN", &setup.plan),
    };
    command
}

/// Runs the planner on the task file `file`: in `session` if it is given, else with the plan.
/// At its time limit, or when crewhand stops the tool with SIGTERM, the planner is stopped with each
/// process below it.
fn run_planner(setup: &Setup, file: &Path, session: Option<&PlanSession>, deadline: Instant) -> Ran {
    let mut command = planner_command(setup, file, session);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => return Ran { status: None, out: String::new(), err: format!("cannot start the planner: {e}") },
    };
    let read = |mut pipe: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut text = String::new();
            #[expect(clippy::let_underscore_must_use, reason = "a broken pipe only ends the text early")]
            let _ = pipe.read_to_string(&mut text);
            text
        })
    };
    let out = child.stdout.take().map(|p| read(Box::new(p)));
    let err = child.stderr.take().map(|p| read(Box::new(p)));
    let pid = child.id();
    // A stop of this command would leave the planner running.
    let on_stop = tokio::runtime::Handle::try_current().ok().map(|runtime| {
        runtime.spawn(async move {
            if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                term.recv().await;
                stop_tree(pid);
                std::process::exit(143);
            }
        })
    });
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(200)),
            _ => {
                stop_tree(pid);
                #[expect(clippy::let_underscore_must_use, reason = "the planner is stopped, and the wait only collects its exit")]
                let _ = child.wait();
                break None;
            }
        }
    };
    if let Some(task) = on_stop {
        task.abort();
    }
    let join = |h: Option<std::thread::JoinHandle<String>>| h.and_then(|h| h.join().ok()).unwrap_or_default();
    Ran { status, out: join(out), err: join(err) }
}

/// Counts one more question of the worker, under the lock of its count, or gives false if it
/// asked the most already. A missing count is no question yet. A count that cannot be read is
/// the most, so a broken file never lifts the limit.
fn count_question(run: &RunDir, most: u32) -> Result<bool> {
    let _held = scratchcrew_base::flock::Held::wait(scratchcrew_base::flock::open(&run.ask_count_lock())?).context("cannot take the lock of the count of questions")?;
    let done = match std::fs::read_to_string(run.ask_count()) {
        Ok(text) => text.trim().parse().unwrap_or(most),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
        Err(_) => most,
    };
    if done >= most {
        return Ok(false);
    }
    std::fs::write(run.ask_count(), (done + 1).to_string()).with_context(|| format!("cannot write {}", run.ask_count().display()))?;
    Ok(true)
}

struct TempFolder(PathBuf);

impl TempFolder {
    fn new() -> Result<TempFolder> {
        let folder = std::env::temp_dir().join(format!("scratchcrew-ask-{}", scratchcrew_base::paths::random_hex(8)));
        std::fs::create_dir_all(&folder).with_context(|| format!("cannot make {}", folder.display()))?;
        Ok(TempFolder(folder))
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        #[expect(clippy::let_underscore_must_use, reason = "the folder holds only the small task files, and a failed removal is no error of the tool")]
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The answer of the planner to one question of the worker, as the result of the tool. A
/// question that the tool refuses, or that gets no answer, gives a text that says what to do.
pub fn ask(setup: &Setup, question: &str) -> Result<String> {
    let texts = Texts::load(&setup.worker_dir)?;
    let question = question.trim();
    if question.chars().count() < SHORTEST {
        return Ok(texts.get("too-short", &[]));
    }
    // What can fail before the planner runs comes before the question counts.
    let task = std::fs::read_to_string(&setup.task).unwrap_or_default().trim().to_string();
    let plan_text = std::fs::read_to_string(&setup.plan).with_context(|| format!("cannot read the plan {}", setup.plan.display()))?;
    // Without a session that counts, a new planner answers with the plan.
    let noted = PlanMarks::read(&plan_text).map_or_else(
        |error| {
            eprintln!("scratchcrew ask: {}: {error:#}", setup.plan.display());
            None
        },
        |marks| marks.session,
    );
    let goal = noted.as_ref().and_then(|n| std::fs::read_to_string(&n.goal).ok()).unwrap_or_default().trim().to_string();
    let folder = TempFolder::new()?;
    let Some(_held) = lock_until(&lock_of(&setup.answers), Instant::now() + QUEUE).context("cannot take the lock of the answers of the plan")? else {
        let why = "the planner answered the questions of other workers until the time limit";
        return Ok(texts.get("no-answer", &[("STATUS", "none"), ("WHY", why)]));
    };
    // A question that waited in vain does not count.
    if !count_question(&setup.run, setup.most)? {
        return Ok(texts.get("too-many", &[("MOST", &setup.most.to_string())]));
    }
    let ask_once = |session: Option<&PlanSession>| -> Result<(Ran, String)> {
        let file = folder.0.join(if session.is_some() { "continued.md" } else { "question.md" });
        std::fs::write(&file, question_task(&texts, setup, &task, question, session.is_some(), &goal)).with_context(|| format!("cannot write {}", file.display()))?;
        let ran = run_planner(setup, &file, session, Instant::now() + call_limit(setup.seconds));
        let answer = answer_of(&ran.out);
        Ok((ran, answer))
    };
    // The session of the planner that wrote the plan first, then a new planner.
    let mut result = noted.as_ref().map(|s| ask_once(Some(s))).transpose()?;
    if !result.as_ref().is_some_and(|(ran, answer)| ran.status == Some(0) && !answer.is_empty()) {
        result = Some(ask_once(None)?);
    }
    let (ran, answer) = result.context("the planner did not run")?;
    if ran.status != Some(0) || answer.is_empty() {
        let lines: Vec<&str> = ran.err.trim().lines().collect();
        let why = lines.get(lines.len().saturating_sub(3)..).unwrap_or_default().join(" ");
        let status = ran.status.map_or("none".to_string(), |s| s.to_string());
        return Ok(texts.get("no-answer", &[("STATUS", &status), ("WHY", &why)]));
    }
    let before = std::fs::read_to_string(&setup.answers).unwrap_or_default();
    let line = entry(count(&before) + 1, &setup.role, setup.task_no.as_deref(), question, &answer);
    use std::io::Write;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&setup.answers)
        .and_then(|mut f| f.write_all(line.as_bytes()))
        .with_context(|| format!("cannot write the answers {}", setup.answers.display()))?;
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_outline_of_the_answers_names_the_line_of_each_and_its_question() {
        let text = "\n## Answer 1 (task 3, coder)\n\n> Which port?\n\nStatus: done\n\nAnswer: 8080.\n\n## Answer 2 (orchestrator)\n\nNo question line.\n";
        assert_eq!(outline(text), ["- line 2: Answer 1 (task 3, coder): Which port?", "- line 10: Answer 2 (orchestrator): "]);
        let long = format!("## Answer 7 (task 1, senior)\n> {}\n", "x".repeat(300));
        assert_eq!(outline(&long)[0].chars().filter(|c| *c == 'x').count(), 140, "a long question is cut");
        assert!(outline("no answers here").is_empty());
    }

    fn worker_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker")
    }

    /// A worker with a plan, its task and a fake scratchcrew that answers from the folder of the
    /// test. `planner` is the body of the planner script.
    fn worker(planner: &str) -> (PathBuf, Setup) {
        let root = std::env::temp_dir().join(format!("scratchcrew-ask-test-{}", scratchcrew_base::paths::random_hex(8)));
        let fake = root.join("worker");
        std::fs::create_dir_all(fake.join("prompts")).unwrap();
        std::fs::create_dir_all(root.join("run")).unwrap();
        std::fs::copy(worker_dir().join("prompts/ask-planner.md"), fake.join("prompts/ask-planner.md")).unwrap();
        let script = fake.join("scratchcrew");
        scratchcrew_testing::script(&script, &format!("#!/bin/sh\n{planner}\n")).unwrap();
        std::fs::write(root.join("plan.md"), "## Task 1: list\n").unwrap();
        std::fs::write(root.join("task.md"), "Task 1: list users.\n").unwrap();
        let setup = Setup {
            scratchcrew: script,
            worker_dir: fake,
            repo: root.clone(),
            plan: root.join("plan.md"),
            task: root.join("task.md"),
            answers: root.join("plan.answers.md"),
            role: "coder".into(),
            task_no: Some("1".into()),
            seconds: 60,
            most: 2,
            run: RunDir(root.join("run")),
        };
        (root, setup)
    }

    #[test]
    fn the_planner_inherits_no_setting_of_the_task_or_the_room_of_the_asking_worker() {
        let (root, setup) = worker("true");
        let command = planner_command(&setup, &root.join("question.md"), None);
        let removed: Vec<&std::ffi::OsStr> = command.get_envs().filter(|(_, v)| v.is_none()).map(|(k, _)| k).collect();
        for name in ["CHECKLIST", "REVIEW", "START_COMMIT", "CHANGE_BASE", "ASK_PLAN", "ASK_TASK_NO", "TASK_NO", "SCRATCHCREW_TMP", "SCRATCHCREW_WRITABLE"] {
            assert!(removed.iter().any(|k| *k == name), "{name} goes on to the planner");
        }
        let set: Vec<(String, String)> = command.get_envs().filter_map(|(k, v)| Some((k.to_string_lossy().into_owned(), v?.to_string_lossy().into_owned()))).collect();
        assert!(set.contains(&("PLAN".into(), setup.plan.display().to_string())) && set.contains(&("SCRATCHCREW_TIMEOUT".into(), "60s".into())), "{set:?}");
        assert!(set.contains(&("SCRATCHCREW_STAGE".into(), "answers".into())), "the answer counts as its own stage, not as planning: {set:?}");
        let session = PlanSession { id: "s".into(), folder: "/w".into(), goal: "/t".into() };
        for command in [command, planner_command(&setup, &root.join("question.md"), Some(&session))] {
            let resume = command.get_envs().find(|(k, _)| *k == "RESUME_LATER").and_then(|(_, v)| v);
            assert_eq!(resume, Some(std::ffi::OsStr::new("1")), "the next question comes after a wait, so the answer compacts its long history");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_answer_goes_to_the_worker_and_into_the_answers_file() {
        let (root, setup) = worker(
            "[ \"$1 $2\" = \"delegate planner\" ] || exit 1\n[ -z \"$SESSION_ID\" ] || exit 1\nprintf 'worktree: /w\\nStatus: done\\n\\nAnswer: Use findActive.\\n<!-- scratchcrew-session s /w /t -->\\n'",
        );
        let question = "Task 1 says findAll, but the code has only findActive. Which one?";
        assert_eq!(ask(&setup, question).unwrap(), "Status: done\n\nAnswer: Use findActive.");
        let answers = std::fs::read_to_string(&setup.answers).unwrap();
        assert!(answers.starts_with("\n## Answer 1 (task 1, coder)\n\nQuestion:\n\n> Task 1 says findAll"), "{answers}");
        assert!(ask(&setup, "short").unwrap().starts_with("Write a whole question"));
        ask(&setup, question).unwrap();
        assert_eq!(count(&std::fs::read_to_string(&setup.answers).unwrap()), 2);
        assert!(ask(&setup, question).unwrap().starts_with("You asked 2 questions already"), "the most of one worker");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_task_reads_its_own_answers_and_lists_the_others() {
        let worker_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker");
        let text = [
            entry(1, "senior", Some("1"), "Which version?", "Use 3.40.2."),
            entry(2, "coder", Some("5"), "Is the table named plays?\nOr play_records?", "Name it plays_v2."),
            entry(3, "coder", Some("7"), "May I rename the client?", "No."),
            entry(4, "scout", None, "Where is the spec?", "In SPEC.md."),
            entry(5, "coder", Some("7"), "A second question", "Yes."),
        ]
        .concat();
        let file = Path::new("/run/plan.answers.md");
        let mine = for_task(&worker_dir, &text, file, Some(7), &[1]).unwrap();
        for full in ["Use 3.40.2.", "May I rename the client?", "No.", "In SPEC.md.", "A second question"] {
            assert!(mine.contains(full), "its own task, the task it depends on and no task are in full: {full}\n{mine}");
        }
        assert!(!mine.contains("plays_v2") && !mine.contains("play_records"), "another task stays out: {mine}");
        assert!(mine.contains("- Answer 2 (task 5): Is the table named plays?"), "it is listed by its question: {mine}");
        assert!(mine.contains("/run/plan.answers.md"), "the list names the file: {mine}");
        assert_eq!(for_task(&worker_dir, &text, file, None, &[]).unwrap(), text.trim(), "without a task, all are in full");
        let own = for_task(&worker_dir, &entry(1, "coder", Some("7"), "q", "a"), file, Some(7), &[]).unwrap();
        assert!(!own.contains(".answers.md"), "no list without other answers: {own}");
    }

    #[test]
    fn the_session_of_the_plan_first_then_a_new_planner() {
        let (root, setup) = worker("[ -n \"$SESSION_ID\" ] && exit 2\nprintf 'Answer: from a new planner\\n'");
        std::fs::write(&setup.plan, "## Task 1: list\n<!-- scratchcrew-session s-1 /w /no/goal -->\n").unwrap();
        assert_eq!(ask(&setup, "Which file holds the user list of the plan?").unwrap(), "Answer: from a new planner");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_broken_count_reaches_the_limit_and_a_missing_one_starts_at_zero() {
        let (root, setup) = worker("exit 0");
        assert!(count_question(&setup.run, 2).unwrap());
        std::fs::write(setup.run.ask_count(), "garbage").unwrap();
        assert!(!count_question(&setup.run, 2).unwrap(), "a broken count never lifts the limit");
        std::fs::write(setup.run.ask_count(), "1").unwrap();
        assert!(count_question(&setup.run, 2).unwrap());
        assert!(!count_question(&setup.run, 2).unwrap());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_plan_that_cannot_be_read_costs_no_question() {
        let (root, setup) = worker("exit 0");
        std::fs::remove_file(&setup.plan).unwrap();
        assert!(ask(&setup, "Which file holds the user list of the plan?").is_err());
        assert!(!setup.run.ask_count().exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn no_answer_says_why_and_what_to_do() {
        let (root, setup) = worker("echo 'the model is gone' >&2\nexit 7");
        let text = ask(&setup, "Which file holds the user list of the plan?").unwrap();
        assert!(text.starts_with("The planner gave no answer (status 7: the model is gone)."), "{text}");
        assert!(!setup.answers.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_task_of_the_planner_for_a_session_and_for_a_new_planner() {
        let (root, setup) = worker("exit 0");
        let texts = Texts::load(&setup.worker_dir).unwrap();
        let continued = question_task(&texts, &setup, "TASK", "QUESTION?", true, "GOAL");
        assert!(continued.starts_with("# A question of a worker\n\nYou wrote a plan earlier in this session."), "{continued}");
        assert!(continued.contains(" A coder worker works on task 1 of your plan,") && continued.contains("## Task of the worker\n\nTASK\n"), "{continued}");
        // A compaction can have left only a summary of the goal in the session.
        assert!(continued.contains("## The goal of the plan\n\nIf the question touches the specification") && continued.ends_with("\n\nGOAL\n"), "{continued}");
        assert!(question_task(&texts, &setup, "TASK", "QUESTION?", true, "").ends_with("TASK\n"), "no goal, no section");
        let new = question_task(&texts, &Setup { task_no: None, ..setup }, "TASK", "QUESTION?", false, "GOAL");
        assert!(new.contains("on a task of your plan,") && new.contains("TASK\n\n## The goal of the plan\n") && new.ends_with("\n\nGOAL\n"), "{new}");
        assert_eq!(entry(3, "coder", None, "why?\nreally?", "because"), "\n## Answer 3 (coder)\n\nQuestion:\n\n> why?\n> really?\n\nbecause\n");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_wait_for_the_answers_ends_at_the_deadline_of_the_whole_call() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-ask-lock-{}", scratchcrew_base::paths::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("answers.lock");
        let other = scratchcrew_base::flock::Held::wait(scratchcrew_base::flock::open(&path).unwrap()).unwrap();
        let started = Instant::now();
        assert!(lock_until(&path, started + Duration::from_millis(500)).unwrap().is_none(), "another worker holds the answers");
        assert!(started.elapsed() < Duration::from_secs(5));
        drop(other);
        assert!(lock_until(&path, Instant::now() + Duration::from_secs(5)).unwrap().is_some());
        for seconds in [60, 900, 3600] {
            // The tool outlives the wait and both planners, each with its whole limit.
            assert!(Duration::from_secs(tool_seconds(seconds)) > QUEUE + call_limit(seconds) * PLANNERS);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
