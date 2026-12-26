//! The look of the orchestrator at a long work session. A worker that runs past twice the usual
//! time of a task of its size (`PlanTask::timebox`) often goes in circles, waits on a command that hangs, or misses a fact. Ending its
//! session would throw its work away and fix none of these, so `scratchcrew run` asks the orchestrator once
//! for each such worker to look into it, and `scratchcrew wait` shows that line (wait.rs). The text is the
//! part `long-session` of worker/prompts/notes.md.

use super::Runner;
use super::state::{Job, Kind};
use scratchcrew_base::clock::now;

const LONG: f64 = 2.0;

/// The minutes that a job of a worker has run at `at`, if it is a long work session for a timebox
/// of `timebox` minutes. A check or a review is no work session.
fn long_minutes(job: &Job, at: f64, timebox: u32) -> Option<u64> {
    let minutes = (at - job.started) / 60.0;
    (matches!(job.kind, Kind::Work | Kind::Fix) && minutes > LONG * f64::from(timebox)).then_some(scratchcrew_base::whole(minutes))
}

/// The line that asks the orchestrator to look into the worker `worker` of task `n`.
pub fn look_line(notes: &scratchcrew_base::prompts::Parts, n: u64, role: &str, worker: &str, minutes: u64, timebox: u32) -> String {
    let values = [("TASK", n.to_string()), ("ROLE", role.to_string()), ("WORKER", worker.to_string()), ("MINUTES", minutes.to_string()), ("BOX", timebox.to_string())];
    let values: Vec<(&str, &str)> = values.iter().map(|(k, v)| (*k, v.as_str())).collect();
    notes.get("long-session", &values).trim().to_string()
}

impl Runner<'_> {
    /// The line is a hint, so a note file that cannot be read only costs the line.
    pub(super) fn look_at_long_sessions(&mut self) {
        let at = now();
        let mut long = Vec::new();
        for (n, task) in &self.state.tasks {
            let (Some(job), Some(plan)) = (&task.job, self.tasks.get(n)) else { continue };
            let Some(worker) = job.worker.clone().filter(|w| !self.state.looked.contains(w)) else { continue };
            if let Some(minutes) = long_minutes(job, at, plan.timebox()) {
                long.push((*n, task.role.clone(), worker, minutes, plan.timebox()));
            }
        }
        if long.is_empty() {
            return;
        }
        let notes = match scratchcrew_base::prompts::Parts::load(&self.config.worker_dir, "notes.md") {
            Ok(notes) => notes,
            Err(e) => return self.log(&format!("cannot ask the orchestrator to look into a long session: {e:#}")),
        };
        for (n, role, worker, minutes, timebox) in long {
            self.state.looks.push(look_line(&notes, n, &role, &worker, minutes, timebox));
            self.state.looked.insert(worker.clone());
            self.log(&format!(
                "task {n}: its worker {worker} has worked {minutes} minutes, more than twice its timebox of {timebox}, so scratchcrew wait asks the orchestrator to look into it"
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_session_gets_one_line_for_the_orchestrator_with_the_commands_for_its_worker() {
        use super::super::state::{RunState, State, Task};
        let dir = std::env::temp_dir().join(format!("scratchcrew-long-{}", scratchcrew_base::paths::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        let plan = dir.join("plan.md");
        std::fs::write(&plan, "# Plan\n\n## Task 3: Simplify\n\nRole: coder, size S.\nGoal: x\nDepends on: none\n").unwrap();
        std::fs::create_dir_all(super::super::folder::RunFolder::of(&plan).path()).unwrap();
        let job = Job {
            kind: Kind::Work,
            pid: 1,
            ticks: None,
            started: now() - 40.0 * 60.0,
            worker: Some("w-7-r3".into()),
            out: "o".into(),
            err: "e".into(),
            result: None,
            new_worker: true,
            stopped: false,
        };
        let state = RunState { tasks: [(3, Task { state: State::Running, job: Some(job), ..Task::new("coder") })].into(), ..RunState::default() };
        let config = scratchcrew_config::config::Config {
            worker_dir: std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker"),
            ..scratchcrew_config::config::Config::default()
        };
        let mut runner = super::super::decide::tests::runner(&config, &plan, state);
        runner.look_at_long_sessions();
        runner.look_at_long_sessions();
        let looks = runner.state.looks.clone();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(looks.len(), 1, "one line for each worker: {looks:?}");
        for part in [
            "Task 3 (coder)",
            "40 minutes",
            "twice the usual 15 minutes of a task of its size",
            "`scratchcrew worker w-7-r3`",
            "`scratchcrew worker w-7-r3 --note 'TEXT'`",
            "--end-command",
        ] {
            assert!(looks[0].contains(part), "{part}: {}", looks[0]);
        }
        assert!(!looks[0].contains('{'), "each value is filled: {}", looks[0]);
    }

    #[test]
    fn a_work_session_is_long_past_twice_its_timebox_and_a_check_or_review_never_is() {
        let job = |kind, minutes: f64| Job {
            kind,
            pid: 1,
            ticks: None,
            started: 1000.0 - minutes * 60.0,
            worker: Some("w-1".into()),
            out: "o".into(),
            err: "e".into(),
            result: None,
            new_worker: true,
            stopped: false,
        };
        assert_eq!(long_minutes(&job(Kind::Work, 29.0), 1000.0, 15), None);
        assert_eq!(long_minutes(&job(Kind::Work, 31.0), 1000.0, 15), Some(31));
        assert_eq!(long_minutes(&job(Kind::Fix, 81.5), 1000.0, 40), Some(81));
        for kind in [Kind::Check, Kind::Review] {
            assert_eq!(long_minutes(&job(kind, 90.0), 1000.0, 15), None, "{kind:?}");
        }
    }
}
