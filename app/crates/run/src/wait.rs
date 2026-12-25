//! `scratchcrew wait`, which blocks until a run of a plan ends, a new escalation waits for the
//! orchestrator, or the run answers a decision that a call handed over. `scratchcrew run` holds the lock
//! of its folder while it runs (`run` in mod.rs, the layout in folder.rs), and keeps the count of
//! its escalations and its answers in its state. A caller that waits needs no polling loop of its
//! own.

use std::fs::File;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::decide::next_step;
use super::folder::RunFolder;
use super::state::RunState;

const START: Duration = Duration::from_secs(30);

#[derive(Debug, PartialEq)]
pub enum Waited {
    Ended,
    Runs,
    /// The run still runs, and it said news that no wait showed yet: a task that waits for a
    /// decision, or its answer to a decision that a call handed over.
    News,
}

/// The escalations and answers that a wait showed, so that the next wait shows only newer ones,
/// also those that came while the orchestrator decided.
#[derive(Serialize, Deserialize, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields)]
struct Shown {
    escalations: u64,
    #[serde(default)]
    answers: usize,
    #[serde(default)]
    looks: usize,
}

impl Shown {
    fn read(folder: &RunFolder) -> Result<Shown> {
        let file = folder.shown();
        match std::fs::read_to_string(&file) {
            Ok(text) => serde_json::from_str(&text).with_context(|| format!("{} is no count of shown escalations", file.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Shown::default()),
            Err(e) => Err(e).with_context(|| format!("cannot read {}", file.display())),
        }
    }

    fn write(&self, folder: &RunFolder) -> Result<()> {
        let file = folder.shown();
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string(self)?).with_context(|| format!("cannot write {}", tmp.display()))?;
        std::fs::rename(&tmp, &file).with_context(|| format!("cannot move {} into place", tmp.display()))
    }
}

fn state(folder: &RunFolder) -> Result<Option<RunState>> {
    let file = folder.state();
    if !file.exists() {
        return Ok(None);
    }
    RunState::load(&file).map(Some)
}

/// True if the run answered a decision since the last wait showed its answers, it asks the
/// orchestrator to look into a long session that no wait showed, or it said an escalation that no
/// wait showed, and a task or an endpoint still waits for a decision.
fn fresh(state: &RunState, shown: &Shown) -> bool {
    let open = state.tasks.values().any(|t| t.state.escalated()) || !state.refused.is_empty();
    state.answers.len() > shown.answers || state.looks.len() > shown.looks || (state.escalations > shown.escalations && open)
}

pub fn wait(plan: &Path, limit: Duration) -> Result<(Waited, String)> {
    let plan = std::fs::canonicalize(plan).with_context(|| format!("no plan {}", plan.display()))?;
    let folder = RunFolder::of(&plan);
    let shown = Shown::read(&folder)?;
    let waited = wait_for_lock(&folder, START, limit, || Ok(state(&folder)?.is_some_and(|s| fresh(&s, &shown))))?;
    let state = state(&folder)?;
    let text = match waited {
        Waited::Runs => still_runs(&plan.display().to_string(), limit.as_secs() / 60),
        Waited::Ended => last_stop(&std::fs::read_to_string(folder.summary()).unwrap_or_default()),
        Waited::News => news(state.as_ref(), &shown, &plan.display().to_string()),
    };
    if waited != Waited::Runs
        && let Some(state) = &state
    {
        Shown { escalations: state.escalations, answers: state.answers.len(), looks: state.looks.len() }.write(&folder)?;
    }
    Ok((waited, text))
}

pub fn still_runs(plan: &str, minutes: u64) -> String {
    format!("scratchcrew run of {plan} still runs after {minutes} minutes. Look at the workers, then wait again.\n")
}

/// What a wait shows of `state` when no wait showed any of it before. The scenario tests of the
/// orchestrate skill hold their stand-in against it, so it is no test item of this crate alone.
pub fn news_of(state: &RunState, plan: &str) -> String {
    news(Some(state), &Shown::default(), plan)
}

fn news(state: Option<&RunState>, shown: &Shown, plan: &str) -> String {
    let mut lines = Vec::new();
    let answers = state.and_then(|s| s.answers.get(shown.answers..)).unwrap_or_default();
    if !answers.is_empty() {
        lines.push(format!("scratchcrew run of {plan} still runs, and it answered your decisions:"));
        lines.extend(answers.iter().map(|a| format!("- {a}")));
    }
    let looks = state.and_then(|s| s.looks.get(shown.looks..)).unwrap_or_default();
    if !looks.is_empty() {
        lines.push(format!("scratchcrew run of {plan} still runs, and it asks you to look into this:"));
        lines.extend(looks.iter().map(|l| format!("- {l}")));
    }
    let mut escalated: Vec<String> = state.into_iter().flat_map(|s| &s.tasks).filter(|(_, t)| t.state.escalated()).map(|(n, t)| t.escalation_line(*n)).collect();
    escalated.extend(state.map(RunState::refusal_lines).unwrap_or_default());
    if escalated.is_empty() {
        lines.push(format!("No task waits for your decision. Wait again with: scratchcrew wait {plan}"));
        return lines.join("\n") + "\n";
    }
    lines.push(format!("scratchcrew run of {plan} still runs, and these escalations wait for your decision:"));
    lines.extend(escalated);
    lines.push(next_step(plan));
    lines.push(format!("The running run applies your decisions at once. Then wait again with: scratchcrew wait {plan}"));
    lines.join("\n") + "\n"
}

/// True if a run holds the lock of `folder`. The look takes the lock for a moment, so it holds
/// the gate, which a start of `scratchcrew run` holds too: a start never sees this look as a run.
fn held(folder: &RunFolder) -> Result<bool> {
    let lock = folder.lock();
    if !lock.exists() {
        return Ok(false);
    }
    let _gate = folder.take_gate()?;
    let file = File::open(&lock).with_context(|| format!("cannot open {}", lock.display()))?;
    scratchcrew_base::flock::held_elsewhere(&file).with_context(|| format!("cannot lock {}", lock.display()))
}

/// Wait until no process holds the lock of the run in `folder`, or `news` says that something new
/// waits. A lock that nobody holds yet gets `start` to be taken.
fn wait_for_lock(folder: &RunFolder, start: Duration, limit: Duration, news: impl FnMut() -> Result<bool>) -> Result<Waited> {
    let begin = Instant::now();
    loop {
        if held(folder)? {
            return held_until(folder, begin, limit, news);
        }
        if begin.elapsed() >= start {
            return Ok(Waited::Ended);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn held_until(folder: &RunFolder, begin: Instant, limit: Duration, mut news: impl FnMut() -> Result<bool>) -> Result<Waited> {
    loop {
        if !held(folder)? {
            return Ok(Waited::Ended);
        }
        if news()? {
            return Ok(Waited::News);
        }
        if begin.elapsed() >= limit {
            return Ok(Waited::Runs);
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

fn last_stop(summary: &str) -> String {
    let lines: Vec<&str> = summary.lines().collect();
    let from = lines.iter().rposition(|l| l.starts_with("scratchcrew run: ")).unwrap_or(0);
    let mut text = lines.get(from..).unwrap_or_default().join("\n");
    if text.is_empty() {
        text = "scratchcrew run left no summary.".into();
    }
    text + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_ends_with_the_run_and_shows_its_last_stop() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-wait-{}", scratchcrew_base::paths::random_hex(6)));
        let folder = RunFolder::of(&dir.join("plan.md"));
        std::fs::create_dir_all(folder.path()).unwrap();
        let lock = folder.lock();
        let held = File::create(&lock).unwrap();
        held.lock().unwrap();
        let begin = Instant::now();
        let (tx, rx) = std::sync::mpsc::channel();
        let plan = dir.join("plan.md");
        std::thread::spawn(move || tx.send(wait_for_lock(&RunFolder::of(&plan), Duration::from_secs(5), Duration::from_secs(20), || Ok(false)).unwrap()).unwrap());
        std::thread::sleep(Duration::from_millis(1500));
        assert!(rx.try_recv().is_err(), "it waits while the run holds the lock");
        held.unlock().unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), Waited::Ended);
        assert!(begin.elapsed() < Duration::from_secs(10));
        held.lock().unwrap();
        assert_eq!(wait_for_lock(&folder, Duration::from_secs(1), Duration::from_secs(1), || Ok(false)).unwrap(), Waited::Runs, "a run past the limit");
        held.unlock().unwrap();
        let free = Instant::now();
        assert_eq!(wait_for_lock(&RunFolder::of(&dir.join("none.md")), Duration::from_secs(1), Duration::from_secs(9), || Ok(true)).unwrap(), Waited::Ended);
        assert!(free.elapsed() < Duration::from_secs(3), "no run: it gives a start only its short time");
        let summary = "start: 3 tasks\nscratchcrew run: 1 of 3 tasks are merged\n- Task 2 is failed\nmilestone: x\nscratchcrew run: 3 of 3 tasks are merged\nNext: the review\n";
        assert_eq!(last_stop(summary), "scratchcrew run: 3 of 3 tasks are merged\nNext: the review\n");
        assert_eq!(last_stop(""), "scratchcrew run left no summary.\n");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_an_escalation_that_no_wait_showed_and_that_still_waits_is_news() {
        use super::super::state::{State, Task};
        let run = |escalations, states: &[State]| RunState {
            escalations,
            tasks: states.iter().enumerate().map(|(i, s)| (i as u64 + 1, Task { state: *s, ..Task::new("coder") })).collect(),
            ..RunState::default()
        };
        let shown = Shown { escalations: 1, answers: 0, looks: 0 };
        assert!(fresh(&run(2, &[State::Running, State::Blocked]), &shown));
        assert!(fresh(&run(2, &[State::Failed]), &shown));
        assert!(!fresh(&run(1, &[State::Blocked]), &shown), "a wait showed it already");
        assert!(!fresh(&run(2, &[State::Running, State::Merged]), &shown), "it was decided before the wait looked");
        assert!(fresh(&run(1, &[State::Blocked]), &Shown::default()), "the first wait shows an open escalation");
        let answered = |answers: &[&str], states: &[State]| RunState { answers: answers.iter().map(|a| a.to_string()).collect(), ..run(1, states) };
        assert!(fresh(&answered(&["decision refused: --done 1: its work conflicts in a.txt"], &[State::Blocked]), &shown), "a refusal changes no escalation");
        assert!(fresh(&answered(&["decision taken: task 1 is running now"], &[State::Running]), &shown), "a taken decision leaves no escalation");
        assert!(!fresh(&answered(&["decision taken: task 1 is running now"], &[State::Running]), &Shown { escalations: 1, answers: 1, looks: 0 }), "a wait showed it already");
        assert!(!fresh(&answered(&[], &[State::Running]), &Shown { escalations: 1, answers: 4, looks: 0 }), "fewer answers than shown is no news");
        let refused = |escalations| RunState { refused: [("paid".to_string(), Default::default())].into(), ..run(escalations, &[State::Running]) };
        assert!(fresh(&refused(2), &shown), "a refused endpoint waits for a decision too");
        assert!(!fresh(&refused(1), &shown), "a wait showed the refusal already");
        assert!(!fresh(&run(2, &[State::Running]), &shown), "the endpoint was allowed again before the wait looked");
    }

    #[test]
    fn a_long_session_that_no_wait_showed_is_news_with_the_way_to_look_into_it() {
        use super::super::state::{State, Task};
        let line = "Task 25 (coder) has worked for 31 minutes in one session. Look into its worker: `scratchcrew worker w-9-r1`.";
        let state = RunState { looks: vec![line.into()], tasks: [(25, Task { state: State::Running, ..Task::new("coder") })].into(), ..RunState::default() };
        assert!(fresh(&state, &Shown::default()), "a new look wakes the wait while no task waits for a decision");
        assert!(!fresh(&state, &Shown { looks: 1, ..Shown::default() }), "a wait showed it already");
        let text = news(Some(&state), &Shown::default(), "plan.md");
        assert!(text.contains("it asks you to look into this:\n- Task 25 (coder)") && text.contains("scratchcrew worker w-9-r1"), "{text}");
        assert!(text.contains("No task waits for your decision. Wait again with: scratchcrew wait plan.md"), "{text}");
    }

    #[test]
    fn the_wait_returns_at_each_new_escalation_while_the_run_goes_on() {
        use super::super::state::{Cause, State, Task};
        let dir = std::env::temp_dir().join(format!("scratchcrew-wait-news-{}", scratchcrew_base::paths::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        let plan = dir.join("plan.md");
        std::fs::write(&plan, "## Task 1: one\n").unwrap();
        let folder = RunFolder::of(&plan);
        std::fs::create_dir_all(folder.path()).unwrap();
        let held = File::create(folder.lock()).unwrap();
        held.lock().unwrap();
        let blocked = Task { state: State::Blocked, cause: Some(Cause::CheckWrong), reason: Some("the check is wrong".into()), ..Task::new("coder") };
        let mut state = RunState { escalations: 1, ..RunState::default() };
        state.tasks.insert(1, Task { state: State::Running, ..Task::new("coder") });
        state.tasks.insert(2, blocked.clone());
        state.save(&folder.state()).unwrap();
        let (waited, text) = wait(&plan, Duration::from_secs(20)).unwrap();
        assert_eq!(waited, Waited::News);
        assert!(text.contains("still runs") && text.contains("- Task 2 (coder) is blocked: the check is wrong.") && !text.contains("Task 1"), "{text}");
        assert!(text.contains("--resume") && text.contains("scratchcrew wait"), "{text}");
        let begin = Instant::now();
        assert_eq!(wait(&plan, Duration::from_secs(3)).unwrap().0, Waited::Runs, "the same escalation does not return twice");
        assert!(begin.elapsed() >= Duration::from_secs(3));
        state.tasks.insert(1, Task { state: State::Failed, reason: Some("a must fix remains".into()), ..Task::new("senior") });
        state.escalations = 2;
        state.save(&folder.state()).unwrap();
        let (waited, text) = wait(&plan, Duration::from_secs(20)).unwrap();
        assert_eq!(waited, Waited::News, "a later escalation returns, also one that came between two waits");
        assert!(text.contains("- Task 1 (senior) is failed: a must fix remains.") && text.contains("- Task 2"), "{text}");
        assert_eq!(Shown::read(&folder).unwrap(), Shown { escalations: 2, answers: 0, looks: 0 });
        held.unlock().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_probe_of_scratchcrew_wait_never_makes_a_start_see_a_run_that_does_not_run() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-wait-probe-{}", scratchcrew_base::paths::random_hex(6)));
        let folder = RunFolder::of(&dir.join("plan.md"));
        std::fs::create_dir_all(folder.path()).unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let probes = {
            let (stop, plan) = (stop.clone(), dir.join("plan.md"));
            std::thread::spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    wait_for_lock(&RunFolder::of(&plan), Duration::ZERO, Duration::ZERO, || Ok(false)).unwrap();
                }
            })
        };
        for n in 0..2000 {
            let started = super::super::decide::lock_or_hand_over(&folder, &Default::default(), false, || Ok(RunState::default()));
            assert!(started.as_ref().is_ok_and(Option::is_some), "start {n} saw a run: {started:?}");
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        probes.join().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
