//! The steps that an orchestrator starts by hand: one `scratchcrew delegate`, one `scratchcrew plan make` or
//! one `scratchcrew plan revise`. This module owns the rule of how a step says that it runs, and
//! `scratchcrew wait` without a plan reads it, so that a caller needs no sleep of a guessed length.
//!
//! A step writes one file into the folder `steps` of the state folder and holds its lock until
//! its process ends, also when the process is killed. The name of a file has random letters, so no
//! later step opens it again. That is why a reader may delete a file whose lock is free, which
//! `flock` forbids for a lock that several processes open by one name.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::flock;

/// A worker of `scratchcrew run`, and a helper of a worker, has one of these. It is no step of the orchestrator.
const OF_A_WORKER: [&str; 2] = ["SCRATCHCREW_WORKER_ID", "SCRATCHCREW_WORKER"];
/// How long a wait gives a step that was started a moment ago to say that it runs.
const START: Duration = Duration::from_secs(10);
const LOOK: Duration = Duration::from_secs(1);

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct Step {
    command: String,
    started: u64,
}

/// The lock of a step that runs. The end of the process frees it.
#[derive(Debug)]
pub struct Running {
    _held: flock::Held,
}

fn folder() -> Result<PathBuf> {
    Ok(crate::config::state_dir()?.join("steps"))
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Say that this process is a step, unless a worker started it. `command` is what the caller reads when the step ended.
pub fn begin(command: &str) -> Result<Option<Running>> {
    if OF_A_WORKER.iter().any(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty())) {
        return Ok(None);
    }
    begin_in(&folder()?, command).map(Some)
}

fn begin_in(folder: &Path, command: &str) -> Result<Running> {
    let step = Step { command: command.to_string(), started: now() };
    let path = folder.join(format!("{}-{}.json", std::process::id(), crate::config::random_hex(6)));
    let file = flock::open(&path)?;
    let held =
        flock::Held::try_take(file).with_context(|| format!("cannot lock {}", path.display()))?.with_context(|| format!("{} is locked by another process", path.display()))?;
    std::fs::write(&path, serde_json::to_string(&step)?).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(Running { _held: held })
}

/// The steps that run now, by file. A file of a step that ended is removed.
fn running(folder: &Path) -> Result<Vec<(PathBuf, Step)>> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", folder.display())),
    };
    let mut steps = Vec::new();
    for entry in entries {
        let path = entry.with_context(|| format!("cannot read {}", folder.display()))?.path();
        let Ok(file) = File::open(&path) else { continue };
        if !flock::held_elsewhere(&file).with_context(|| format!("cannot test the lock of {}", path.display()))? {
            #[expect(clippy::let_underscore_must_use, reason = "another reader can have removed it in the same moment")]
            let _ = std::fs::remove_file(&path);
            continue;
        }
        // A step holds the lock a moment before it writes its line.
        let step = std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or(Step { command: "a step that starts".into(), started: now() });
        steps.push((path, step));
    }
    steps.sort_by_key(|(_, step)| step.started);
    Ok(steps)
}

fn minutes(step: &Step) -> u64 {
    now().saturating_sub(step.started) / 60
}

/// Wait until each step that runs at the call has ended, at most for `limit`, and say what ended and what still runs.
pub fn wait(limit: Duration) -> Result<String> {
    wait_in(&folder()?, START, limit)
}

fn wait_in(folder: &Path, start: Duration, limit: Duration) -> Result<String> {
    let begin = Instant::now();
    let mut first = running(folder)?;
    while first.is_empty() && begin.elapsed() < start {
        std::thread::sleep(LOOK.min(start));
        first = running(folder)?;
    }
    if first.is_empty() {
        return Ok(
            "No step runs: no `scratchcrew delegate`, `scratchcrew plan make` or `scratchcrew plan revise` that you started. Read the output of the step that you waited for.\n"
                .into(),
        );
    }
    let mut left = first.clone();
    while !left.is_empty() && begin.elapsed() < limit {
        std::thread::sleep(LOOK);
        let now = running(folder)?;
        left.retain(|(path, _)| now.iter().any(|(other, _)| other == path));
    }
    let mut text = String::new();
    for (path, step) in &first {
        if left.iter().any(|(other, _)| other == path) {
            text += &format!("still runs after {} minutes: {}\n", minutes(step), step.command);
        } else {
            text += &format!("ended after {} minutes: {}\n", minutes(step), step.command);
        }
    }
    text += if left.is_empty() { "Each step has ended. Read its output now.\n" } else { "Look at the workers with `scratchcrew workers`, then wait again.\n" };
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> PathBuf {
        std::env::temp_dir().join(format!("scratchcrew-steps-{}", crate::config::random_hex(6)))
    }

    #[test]
    fn a_wait_ends_when_each_step_of_its_start_has_ended() {
        let dir = temp();
        let short = begin_in(&dir, "scratchcrew delegate reviewer task.md").unwrap();
        let long = begin_in(&dir, "scratchcrew plan make goal.md").unwrap();
        assert_eq!(running(&dir).unwrap().len(), 2);
        let folder = dir.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(wait_in(&folder, Duration::from_secs(1), Duration::from_secs(30)).unwrap()).unwrap());
        std::thread::sleep(Duration::from_millis(500));
        drop(short);
        std::thread::sleep(Duration::from_millis(2500));
        assert!(rx.try_recv().is_err(), "it waits while one step of its start still runs");
        let later = begin_in(&dir, "scratchcrew delegate planner fixes.md").unwrap();
        drop(long);
        let text = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let mut lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.pop(), Some("Each step has ended. Read its output now."));
        lines.sort();
        assert_eq!(
            lines,
            ["ended after 0 minutes: scratchcrew delegate reviewer task.md", "ended after 0 minutes: scratchcrew plan make goal.md"],
            "a step that started after the call is not waited for"
        );
        assert_eq!(running(&dir).unwrap().len(), 1, "the files of the ended steps are removed");
        drop(later);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_wait_says_what_still_runs_at_its_limit_and_that_nothing_runs() {
        let dir = temp();
        let begin = Instant::now();
        assert!(wait_in(&dir, Duration::from_secs(1), Duration::from_secs(30)).unwrap().starts_with("No step runs"), "a folder that is missing");
        assert!(begin.elapsed() < Duration::from_secs(5), "without a step it waits only for a start");
        let step = begin_in(&dir, "scratchcrew plan revise plan.md findings.md").unwrap();
        let text = wait_in(&dir, Duration::from_secs(1), Duration::from_secs(2)).unwrap();
        assert_eq!(text, "still runs after 0 minutes: scratchcrew plan revise plan.md findings.md\nLook at the workers with `scratchcrew workers`, then wait again.\n");
        drop(step);
        std::fs::write(dir.join("stale.json"), "no json").unwrap();
        assert!(running(&dir).unwrap().is_empty(), "a file without a lock is no step");
        assert!(!dir.join("stale.json").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_step_that_starts_late_is_seen_within_the_start_time() {
        let dir = temp();
        let folder = dir.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(wait_in(&folder, Duration::from_secs(8), Duration::from_secs(30)).unwrap()).unwrap());
        std::thread::sleep(Duration::from_millis(1500));
        let step = begin_in(&dir, "scratchcrew delegate researcher question.md").unwrap();
        std::thread::sleep(Duration::from_millis(2500));
        assert!(rx.try_recv().is_err(), "it found the step and waits for it");
        drop(step);
        assert!(rx.recv_timeout(Duration::from_secs(10)).unwrap().starts_with("ended after 0 minutes: scratchcrew delegate researcher question.md\n"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
