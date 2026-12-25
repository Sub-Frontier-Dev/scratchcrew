//! The program of `[hooks] run`: it hears of each escalation, each merged task and the end of a run
//! of `scratchcrew run`, as one JSON object on its standard input. It runs beside the run, in a
//! process group of its own, and a watcher stops it after `NOTICE_SECS`. A failure is a line in the
//! log, so the program never holds up or stops the run.

use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde::Serialize;

/// The time that the program of a notice may take.
pub const NOTICE_SECS: u64 = 10;
const LOOK_EVERY: Duration = Duration::from_millis(100);

/// One notice. `docs/running-a-plan.md` shows each.
#[derive(Serialize, Debug)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Notice<'a> {
    /// A task needs a decision.
    Escalation { plan: &'a Path, task: u64, state: &'a str, reason: &'a str },
    /// An endpoint refused a worker for reasons of the account, and its jobs wait for a decision.
    Refused { plan: &'a Path, endpoint: &'a str, reason: &'a str },
    /// A task reached the state `merged`.
    Merged { plan: &'a Path, task: u64 },
    /// The run ended with this exit status.
    RunEnd { plan: &'a Path, status: i32, merged: usize, tasks: usize, escalated: Vec<u64>, text: &'a str },
}

pub struct Notifier {
    command: Vec<String>,
    log: PathBuf,
    limit: Duration,
    watchers: Vec<std::thread::JoinHandle<()>>,
}

impl Notifier {
    /// The notifier of the program `command`, which writes its warnings to `log`. An empty command
    /// sends nothing.
    pub fn new(command: &[String], log: &Path) -> Notifier {
        Notifier { command: command.to_vec(), log: log.to_path_buf(), limit: Duration::from_secs(NOTICE_SECS), watchers: Vec::new() }
    }

    pub fn send(&mut self, notice: &Notice) {
        let Some((program, args)) = self.command.split_first() else { return };
        let input = match serde_json::to_string(notice) {
            Ok(input) => input + "\n",
            Err(e) => return warn(&self.log, &format!("the run hook {program} got no notice: {e}")),
        };
        let mut command = Command::new(program);
        command.args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
        let child = match command.spawn() {
            Ok(child) => child,
            Err(e) => return warn(&self.log, &format!("the run hook {program} cannot start: {e}")),
        };
        let (log, name, limit) = (self.log.clone(), program.clone(), self.limit);
        self.watchers.retain(|w| !w.is_finished());
        self.watchers.push(std::thread::spawn(move || watch(child, &input, &name, &log, limit)));
    }

    /// Waits until each program has ended or was stopped at its time limit, so that none outlives
    /// the run without a watcher.
    pub fn wait(&mut self) {
        for watcher in self.watchers.drain(..) {
            #[expect(clippy::let_underscore_must_use, reason = "a watcher that panicked has nothing left to stop")]
            let _ = watcher.join();
        }
    }
}

fn watch(mut child: Child, input: &str, name: &str, log: &Path, limit: Duration) {
    // A notice is far smaller than the buffer of a pipe, so the write ends at once. A program that
    // does not read its input may close it first, which is no failure.
    if let Some(mut stdin) = child.stdin.take() {
        #[expect(clippy::let_underscore_must_use, reason = "a program that does not read its input may close it first")]
        let _ = stdin.write_all(input.as_bytes());
    }
    let start = Instant::now();
    let failure = loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break None,
            Ok(Some(status)) => break Some(format!("ended with {status}")),
            Ok(None) if start.elapsed() >= limit => {
                scratchcrew_base::procs::signal_group(child.id(), "KILL");
                #[expect(clippy::let_underscore_must_use, reason = "the group got SIGKILL, so the wait ends at once and its status says nothing new")]
                let _ = child.wait();
                break Some(format!("did not end within {} s, so it was stopped", limit.as_secs()));
            }
            Ok(None) => std::thread::sleep(LOOK_EVERY),
            Err(e) => break Some(format!("cannot be watched: {e}")),
        }
    };
    if let Some(why) = failure {
        warn(log, &format!("the run hook {name} {why}"));
    }
}

fn warn(log: &Path, line: &str) {
    eprintln!("warning: {line}");
    super::folder::log_line(log, &format!("warning: {line}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("scratchcrew-notify-{}", scratchcrew_base::paths::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn program(dir: &Path, name: &str, body: &str) -> Vec<String> {
        let file = dir.join(name);
        scratchcrew_testing::script(&file, &format!("#!/bin/sh\n{body}\n")).unwrap();
        vec![file.display().to_string()]
    }

    #[test]
    fn each_notice_goes_to_the_program_as_one_json_object() {
        let dir = folder();
        let seen = dir.join("seen.jsonl");
        let mut notifier = Notifier::new(&[program(&dir, "keep", "cat >> \"$1\"")[0].clone(), seen.display().to_string()], &dir.join("log.txt"));
        let plan = dir.join("plan.md");
        notifier.send(&Notice::Escalation { plan: &plan, task: 3, state: "failed", reason: "the check `make` fails after 2 workers" });
        notifier.wait();
        notifier.send(&Notice::Merged { plan: &plan, task: 2 });
        notifier.wait();
        notifier.send(&Notice::RunEnd { plan: &plan, status: 3, merged: 1, tasks: 2, escalated: vec![3], text: "1 of 2 tasks" });
        notifier.wait();
        let lines: Vec<serde_json::Value> = std::fs::read_to_string(&seen).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(
            lines,
            [
                serde_json::json!({"event": "escalation", "plan": plan, "task": 3, "state": "failed", "reason": "the check `make` fails after 2 workers"}),
                serde_json::json!({"event": "merged", "plan": plan, "task": 2}),
                serde_json::json!({"event": "run_end", "plan": plan, "status": 3, "merged": 1, "tasks": 2, "escalated": [3], "text": "1 of 2 tasks"}),
            ]
        );
        assert!(!dir.join("log.txt").exists(), "no warning");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_program_that_fails_hangs_or_is_missing_only_warns_and_never_waits_past_its_limit() {
        let dir = folder();
        let log = dir.join("log.txt");
        let plan = dir.join("plan.md");
        let hangs = program(&dir, "hangs", "sleep 60");
        let started = Instant::now();
        let mut notifier = Notifier { limit: Duration::from_secs(1), ..Notifier::new(&hangs, &log) };
        notifier.send(&Notice::Merged { plan: &plan, task: 1 });
        assert!(started.elapsed() < Duration::from_millis(500), "the send waits for the program");
        notifier.wait();
        let waited = started.elapsed();
        assert!(waited >= Duration::from_secs(1) && waited < Duration::from_secs(5), "{waited:?}");
        for command in [program(&dir, "fails", "exit 3"), program(&dir, "deaf", "exit 0"), vec![dir.join("missing").display().to_string()], Vec::new()] {
            let mut notifier = Notifier::new(&command, &log);
            notifier.send(&Notice::Merged { plan: &plan, task: 1 });
            notifier.wait();
        }
        let warnings = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = warnings.lines().collect();
        assert_eq!(lines.len(), 3, "{warnings}");
        assert!(lines[0].contains("hangs did not end within 1 s"), "{warnings}");
        assert!(lines[1].contains("fails ended with exit status: 3"), "{warnings}");
        assert!(lines[2].contains("missing cannot start"), "{warnings}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
