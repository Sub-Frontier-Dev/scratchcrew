//! Looking into running workers, and stepping in. It shows the workers that run, the last
//! messages of one worker and the commands that it runs now. It can end a hung command, so that
//! the worker goes on, or stop the turn of a worker in a loop and continue its session with a note.

use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::delegate::is_worker;
use crate::workers::{Doing, WorkerState, WorkerView, Workers, now, quiet_after, sessions_folder};
use scratchcrew_base::procs;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Running {
    pub pid: u32,
    pub seconds: f64,
    pub text: String,
}

fn reader() -> Result<Workers> {
    let sessions = sessions_folder().context("no sessions folder: set HOME or SCRATCHCREW_WORKER_HOME")?;
    Ok(Workers::new(crate::events::path(), sessions, None, quiet_after()?))
}

/// True if the arguments start a command of a tool: a sandbox, a memory scope or a shell with -c.
fn starts_command(args: &[String]) -> bool {
    let name = args.first().and_then(|a| Path::new(a).file_name()).and_then(|n| n.to_str()).unwrap_or("");
    matches!(name, "bwrap" | "systemd-run") || args.iter().any(|a| a.ends_with("bwrap-keep-tmp")) || (matches!(name, "bash" | "sh") && args.get(1).is_some_and(|a| a == "-c"))
}

fn command_text(root: u32, children: &std::collections::HashMap<u32, Vec<u32>>) -> String {
    let inner = procs::tree(root, children).into_iter().rev().map(procs::cmdline).find_map(|args| {
        let at = args.iter().position(|a| a == "-c")?;
        args.get(at + 1).cloned()
    });
    let text = inner.unwrap_or_else(|| procs::cmdline(root).join(" "));
    text.chars().take(300).collect()
}

/// The processes of one worker: below its `scratchcrew delegate`, but not below a nested one, which is
/// another worker, such as a helper or the reviewer of its review loop.
fn own_tree(top: u32, children: &std::collections::HashMap<u32, Vec<u32>>, is_worker: &dyn Fn(u32) -> bool) -> Vec<u32> {
    let mut all = vec![top];
    let mut at = 0;
    while let Some(parent) = all.get(at) {
        let next: Vec<u32> = children.get(parent).into_iter().flatten().copied().filter(|c| !is_worker(*c)).collect();
        all.extend(next);
        at += 1;
    }
    all
}

/// The process of the harness of a worker, in its own processes. A wrapper such as `timeout` has
/// the same arguments, so the innermost process counts.
fn harness(delegate: u32, children: &std::collections::HashMap<u32, Vec<u32>>) -> Option<u32> {
    harness_in(delegate, children, &procs::cmdline)
}

fn harness_in(delegate: u32, children: &std::collections::HashMap<u32, Vec<u32>>, cmdline: &dyn Fn(u32) -> Vec<String>) -> Option<u32> {
    own_tree(delegate, children, &|p| is_worker(&cmdline(p))).into_iter().rfind(|p| crate::harness::is_harness(&cmdline(*p)))
}

pub(crate) fn commands(delegate: u32) -> Vec<Running> {
    commands_in(delegate, &procs::children())
}

fn commands_in(delegate: u32, children: &std::collections::HashMap<u32, Vec<u32>>) -> Vec<Running> {
    let Some(top) = harness(delegate, children) else { return Vec::new() };
    let mut found = Vec::new();
    let mut open: Vec<u32> = children.get(&top).cloned().unwrap_or_default();
    while let Some(pid) = open.pop() {
        let args = procs::cmdline(pid);
        if is_worker(&args) {
            // A nested worker runs its own commands.
            continue;
        }
        if starts_command(&args) {
            found.push(Running { pid, seconds: procs::age_seconds(pid).unwrap_or(0.0), text: command_text(pid, children) });
        } else {
            open.extend(children.get(&pid).into_iter().flatten().copied());
        }
    }
    found
}

pub(crate) fn end_commands(delegate: u32) -> Vec<Running> {
    let running = commands(delegate);
    let children = procs::children();
    let all: Vec<u32> = running.iter().flat_map(|r| procs::tree(r.pid, &children)).collect();
    procs::signal(&all, "TERM");
    std::thread::sleep(std::time::Duration::from_secs(3));
    procs::signal(&all, "KILL");
    running
}

fn minutes(seconds: f64) -> String {
    format!("{} min", scratchcrew_base::whole((seconds / 60.0).round()))
}

pub fn describe(worker: &WorkerView, at: f64, children: &std::collections::HashMap<u32, Vec<u32>>) -> String {
    let task = match (worker.task_no, worker.task.as_str()) {
        (Some(n), _) => format!("task {n}"),
        (None, t) if !t.is_empty() => t.to_string(),
        _ => "-".into(),
    };
    let last = worker.last_request.map_or("no answer yet".to_string(), |t| format!("last answer {} ago", minutes(at - t)));
    let time = state_text(worker, at);
    // The configured model shows only with the names of its server, which a person cannot guess.
    let served = worker.served.as_ref().map_or(String::new(), |s| format!(", model {} {}", worker.model, s.text));
    let mut out = format!(
        "{}  {}  {}  {}  {}  {} requests, {} output tokens{}, context {:.0}%{served}\n",
        worker.id,
        worker.role,
        task,
        time,
        last,
        worker.requests,
        worker.output,
        worker.split.phrase(),
        worker.context_used * 100.0
    );
    if let Some(note) = &worker.replay_note {
        out += &format!("    {note}\n");
    }
    if let Some(pid) = worker.pid.filter(|_| worker.state.lives()) {
        for command in commands_in(pid, children) {
            out += &format!("    a command runs for {}: {}\n", minutes(command.seconds), command.text);
        }
    }
    out
}

/// The state of the worker and its time, with what it waits for or what keeps it quiet.
fn state_text(worker: &WorkerView, at: f64) -> String {
    let word = worker.state.word();
    let all = minutes(worker.seconds);
    match (&worker.state, &worker.waits_for) {
        (WorkerState::Waiting, Some(wait)) => format!("{word} {} for {} {}, {all} in all", minutes(at - wait.since), wait.role, wait.id),
        (WorkerState::Quiet { doing }, _) => format!("{word} {}, {all} in all", doing_text(doing, at)),
        (WorkerState::Lost, _) => match &worker.successor {
            Some(id) => format!("{word} after {all}, {id} went on in its session"),
            None => format!("{word} after {all}"),
        },
        (WorkerState::Running | WorkerState::Waiting | WorkerState::Done | WorkerState::Failed, _) => format!("{word} {all}"),
    }
}

fn doing_text(doing: &Doing, at: f64) -> String {
    match doing {
        Doing::Tools { since, calls } => {
            let first = calls.first().map_or(String::new(), |c| format!(" of {} ({})", c.tool, c.call));
            let more = if calls.len() > 1 { format!(" and {} more", calls.len() - 1) } else { String::new() };
            format!("{} in a call{first}{more}", minutes(at - since))
        }
        Doing::Model { since } => format!("{}, waits for the model", minutes(at - since)),
        Doing::Nothing { since } => format!("{}, nothing open in its session", minutes(at - since)),
    }
}

/// How long the list shows a lost worker after its last sign of life. Later it is history, and
/// `--all` shows it. So is a lost worker whose session another worker took over.
const LOST_SHOWN: f64 = 3600.0;

/// A worker of the short list: one that runs or waits, or one that was lost a short time ago.
fn listed(view: &WorkerView, at: f64) -> bool {
    match &view.state {
        WorkerState::Running | WorkerState::Waiting | WorkerState::Quiet { .. } => true,
        WorkerState::Lost => view.successor.is_none() && at - view.last_request.unwrap_or(view.start) < LOST_SHOWN,
        WorkerState::Done | WorkerState::Failed => false,
    }
}

pub fn list(all: bool) -> Result<String> {
    let reader = reader()?;
    let (workers, sessions) = reader.workers();
    let at = now();
    let children = procs::children();
    let mut out = String::new();
    for view in Workers::views(&workers, &sessions, at, reader.quiet()) {
        // A helper is part of the work of its parent. The dashboard shows it.
        if !view.helper && (all || listed(&view, at)) {
            out += &describe(&view, at, &children);
        }
    }
    if out.is_empty() {
        out = "No worker runs now.\n".into();
    }
    Ok(out)
}

/// How many of the last messages of a worker `scratchcrew worker ID` shows by default.
pub const MESSAGES: usize = 12;

pub fn show(id: &str, messages: usize) -> Result<String> {
    let at = now();
    let Some((worker, said)) = reader()?.find(id, true) else { bail!("no worker {id} in the event log. scratchcrew workers lists them.") };
    Ok(shown(&worker, &said, at, messages, &procs::children()))
}

/// The line of `worker` and its last `messages` messages of `said`, at the time `at`.
pub fn shown(worker: &WorkerView, said: &serde_json::Value, at: f64, messages: usize, children: &std::collections::HashMap<u32, Vec<u32>>) -> String {
    let mut out = describe(worker, at, children);
    let list = said.as_array().cloned().unwrap_or_default();
    out += &format!("The last {} of {} messages:\n", messages.min(list.len()), list.len());
    for message in list.iter().skip(list.len().saturating_sub(messages)) {
        let text: String = message["text"].as_str().unwrap_or("").chars().take(800).collect();
        let ago = minutes(at - message["time"].as_f64().unwrap_or(at));
        out += &format!("--- {} ({ago} ago)\n{}\n", message["who"].as_str().unwrap_or(""), text.trim_end());
    }
    out
}

fn running_worker(id: &str) -> Result<(u32, String)> {
    let Some((worker, _)) = reader()?.find(id, false) else { bail!("no worker {id} in the event log. scratchcrew workers lists them.") };
    if !worker.state.lives() {
        bail!("worker {id} does not run");
    }
    let pid = worker.pid.context("the start event of this worker names no process")?;
    let run = worker.run.context("the start event of this worker names no folder of its run")?;
    Ok((pid, run))
}

pub fn end_command(id: &str) -> Result<String> {
    let (pid, _) = running_worker(id)?;
    let ended = end_commands(pid);
    if ended.is_empty() {
        return Ok(format!("Worker {id} runs no command now.\n"));
    }
    Ok(ended.iter().map(|c| format!("Ended the command of {}: {}\n", minutes(c.seconds), c.text)).collect())
}

pub fn note(worker_dir: &std::path::Path, id: &str, text: &str) -> Result<String> {
    let (pid, run) = running_worker(id)?;
    let children = procs::children();
    let Some(top) = harness(pid, &children) else { bail!("worker {id} has no running harness") };
    let message = scratchcrew_base::prompts::note(worker_dir, "stop-note", text)?;
    std::fs::write(scratchcrew_base::run_dir::RunDir(run.into()).stop_note(), message)?;
    end_commands(pid);
    procs::signal(&[top], "TERM");
    Ok(noted(id))
}

/// What `scratchcrew worker ID --note` prints after it stopped the turn of the worker `id`.
pub fn noted(id: &str) -> String {
    format!("Stopped the turn of worker {id}. Its session goes on with the note.\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workers::{Call, Wait};
    use scratchcrew_base::thinking::Split;

    #[test]
    fn a_worker_whose_server_dropped_its_reasoning_shows_the_line_under_its_own() {
        let view = |note: Option<&str>| WorkerView { id: "w-7".into(), role: "coder".into(), replay_note: note.map(str::to_string), ..WorkerView::default() };
        let told = describe(&view(Some("The model server of the role coder ([llm]) did not take back the earlier reasoning.")), 0.0, &Default::default());
        let lines: Vec<&str> = told.lines().collect();
        assert_eq!(lines.len(), 2, "{told}");
        assert_eq!(lines.get(1).copied(), Some("    The model server of the role coder ([llm]) did not take back the earlier reasoning."));
        assert_eq!(describe(&view(None), 0.0, &Default::default()).lines().count(), 1);
    }

    #[test]
    fn the_short_list_drops_a_lost_worker_an_hour_after_its_last_sign() {
        let view = |state, start: f64, last_request| WorkerView { state, start, last_request, ..WorkerView::default() };
        let at = 10_000.0;
        assert!(listed(&view(WorkerState::Running, 0.0, None), at), "a worker that runs is listed, however long");
        assert!(listed(&view(WorkerState::Waiting, 0.0, Some(0.0)), at), "a worker that waits is listed, however long ago its last answer came");
        assert!(listed(&view(WorkerState::Quiet { doing: Doing::Model { since: 0.0 } }, 0.0, Some(0.0)), at), "a quiet worker lives");
        assert!(listed(&view(WorkerState::Lost, 0.0, Some(at - 3599.0)), at), "lost a short time ago");
        assert!(!listed(&view(WorkerState::Lost, 0.0, Some(at - 3600.0)), at), "lost long ago");
        let taken_over = WorkerView { successor: Some("w-2".into()), ..view(WorkerState::Lost, 0.0, Some(at - 60.0)) };
        assert!(!listed(&taken_over, at), "the worker that went on in its session is listed in its place");
        assert!(listed(&view(WorkerState::Lost, at - 60.0, None), at), "lost before its first answer: the start counts");
        assert!(!listed(&view(WorkerState::Lost, at - 7200.0, None), at));
        assert!(!listed(&view(WorkerState::Done, at, Some(at)), at) && !listed(&view(WorkerState::Failed, at, Some(at)), at));
    }

    #[test]
    fn a_command_of_a_tool_is_known_by_its_sandbox_or_its_shell() {
        let args = |line: &str| line.split(' ').map(String::from).collect::<Vec<_>>();
        for line in ["/usr/bin/bwrap --ro-bind / / -- bash -c x", "systemd-run --user --scope -- bwrap", "bash /opt/worker/sandbox/bwrap-keep-tmp --x", "bash -c ./gradlew test"] {
            assert!(starts_command(&args(line)), "{line}");
        }
        for line in ["node /opt/mcp/server.js", "codebase-memory-mcp", "bash script.sh"] {
            assert!(!starts_command(&args(line)), "{line}");
        }
    }

    #[test]
    fn the_processes_of_a_worker_end_at_a_nested_worker() {
        // 1 the worker, 2 a wrapper, 3 its harness, 4 a command, 5 a nested worker, 6 its harness.
        let children = std::collections::HashMap::from([(1, vec![2]), (2, vec![3]), (3, vec![4, 5]), (5, vec![6])]);
        let own = own_tree(1, &children, &|p| p == 5);
        assert_eq!(own, vec![1, 2, 3, 4]);
    }

    #[test]
    fn the_harness_is_the_innermost_of_its_wrappers_and_never_that_of_a_nested_worker() {
        // 1 the worker, 2 a wrapper with the arguments of the harness, 3 the harness, 4 a command,
        // 5 a nested worker, 6 its harness.
        let children = std::collections::HashMap::from([(1, vec![2]), (2, vec![3]), (3, vec![4, 5]), (5, vec![6])]);
        let harness_args = |first: &str| vec![first.to_string(), "run".into(), "-c".into(), "/r/crewhand-models.json".into(), "-c".into(), "/r/crewhand.json".into()];
        let cmdline = |p: u32| match p {
            1 | 5 => vec!["/d/scratchcrew".to_string(), "delegate".into(), "coder".into()],
            2 => [vec!["timeout".to_string(), "2700".into()], harness_args("crewhand")].concat(),
            3 | 6 => harness_args("crewhand"),
            _ => vec!["bash".into(), "-c".into(), "make test".into()],
        };
        assert_eq!(harness_in(1, &children, &cmdline), Some(3));
        let without = std::collections::HashMap::from([(1, vec![4])]);
        assert_eq!(harness_in(1, &without, &cmdline), None, "a worker between two runs of its harness");
    }

    #[test]
    fn a_line_names_the_worker_its_task_its_time_and_its_last_answer() {
        let worker = WorkerView {
            id: "w-1".into(),
            role: "coder".into(),
            task_no: Some(4),
            state: WorkerState::Running,
            seconds: 3600.0,
            last_request: Some(1000.0),
            requests: 40,
            output: 9000,
            context_used: 0.42,
            ..WorkerView::default()
        };
        let line = describe(&worker, 1000.0 + 600.0, &std::collections::HashMap::new());
        assert_eq!(line, "w-1  coder  task 4  running 60 min  last answer 10 min ago  40 requests, 9000 output tokens, context 42%\n");
        let waits_for = Some(Wait { id: "w-2".into(), role: "task-reviewer".into(), since: 1000.0 + 300.0 });
        let line = describe(&WorkerView { state: WorkerState::Waiting, waits_for, ..worker.clone() }, 1000.0 + 600.0, &std::collections::HashMap::new());
        assert_eq!(line, "w-1  coder  task 4  waiting 5 min for task-reviewer w-2, 60 min in all  last answer 10 min ago  40 requests, 9000 output tokens, context 42%\n");
        let at = 1000.0 + 600.0;
        let call = |id: &str, call: &str| Call { id: id.into(), tool: "bash".into(), call: call.into() };
        let cases = [
            (Doing::Tools { since: at - 2400.0, calls: vec![call("c1", "./gradlew test")] }, "quiet 40 min in a call of bash (./gradlew test), 60 min in all"),
            (Doing::Tools { since: at - 2400.0, calls: vec![call("c1", "make"), call("c2", "ls")] }, "quiet 40 min in a call of bash (make) and 1 more, 60 min in all"),
            (Doing::Model { since: at - 2400.0 }, "quiet 40 min, waits for the model, 60 min in all"),
            (Doing::Nothing { since: at - 2400.0 }, "quiet 40 min, nothing open in its session, 60 min in all"),
        ];
        for (doing, text) in cases {
            let line = describe(&WorkerView { state: WorkerState::Quiet { doing }, ..worker.clone() }, at, &std::collections::HashMap::new());
            assert_eq!(line, format!("w-1  coder  task 4  {text}  last answer 10 min ago  40 requests, 9000 output tokens, context 42%\n"));
        }
        let line = describe(&WorkerView { state: WorkerState::Lost, ..worker.clone() }, at, &std::collections::HashMap::new());
        assert!(line.starts_with("w-1  coder  task 4  lost after 60 min  "), "{line}");
        let line = describe(&WorkerView { state: WorkerState::Lost, successor: Some("w-9".into()), ..worker.clone() }, at, &std::collections::HashMap::new());
        assert!(line.starts_with("w-1  coder  task 4  lost after 60 min, w-9 went on in its session  "), "{line}");
        let split = Split { thinking: 6000, thinking_estimated: 6000, output_split: 9000 };
        let line = describe(&WorkerView { split, ..worker }, 1000.0 + 600.0, &std::collections::HashMap::new());
        assert!(line.contains("40 requests, 9000 output tokens, of it thinking ~6000 (67%, estimated), context 42%"), "{line}");
    }

    #[test]
    fn a_line_names_the_model_only_with_the_names_that_its_server_gave() {
        let worker = WorkerView { id: "w-1".into(), role: "coder".into(), model: "deepseek/deepseek-chat".into(), state: WorkerState::Running, ..WorkerView::default() };
        let line = |served| describe(&WorkerView { served, ..worker.clone() }, 0.0, &std::collections::HashMap::new());
        assert!(line(None).ends_with("context 0%\n"), "{}", line(None));
        let routed = crate::workers::Served::shown(&worker.model, Some("deepseek/deepseek-chat-v3"), Some("DeepInfra"));
        assert!(line(routed).ends_with("context 0%, model deepseek/deepseek-chat served as deepseek/deepseek-chat-v3 by DeepInfra\n"));
    }
}
