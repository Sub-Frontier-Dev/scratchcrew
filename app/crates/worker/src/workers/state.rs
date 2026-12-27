//! The state of one worker: whether it runs, waits, is quiet, ended or was lost. This module owns that
//! decision (`state_of`). A worker is lost only when its process is gone without an end. A long
//! silence makes a worker that lives quiet, with what its session shows open. `Workers::views` calls
//! it for the dashboard, `scratchcrew workers` and `scratchcrew worker`.

use std::time::Duration;

use anyhow::{Context, Result};
use serde::Serialize;

use super::{Doing, Session, Worker};

/// A worker that lives and has no new record in its session for this long is quiet.
pub const QUIET: Duration = Duration::from_secs(1800);
/// The variable that sets the quiet time in seconds, in place of [`QUIET`].
const QUIET_VAR: &str = "SCRATCHCREW_QUIET";

/// The quiet time, from SCRATCHCREW_QUIET or [`QUIET`].
pub fn quiet_after() -> Result<Duration> {
    quiet_of(std::env::var(QUIET_VAR).ok())
}

fn quiet_of(value: Option<String>) -> Result<Duration> {
    match value.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(QUIET),
        Some(text) => text.parse().map(Duration::from_secs).with_context(|| format!("{QUIET_VAR} is not a number of seconds: {text}")),
    }
}

/// In the JSON of a view, `state` is the word of the state, and a quiet worker has `doing` beside it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, serde::Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum WorkerState {
    #[default]
    Running,
    /// It runs, but a nested worker works for it now, and it sends no request. See [`super::Wait`].
    Waiting,
    /// Its process runs, but its session has no new record for longer than the quiet time, such as in
    /// a long build or while a slow model answers.
    Quiet {
        doing: Doing,
    },
    /// No end, and its process is gone.
    Lost,
    Done,
    Failed,
}

impl WorkerState {
    /// The word of the state, as the JSON of a view has it in `state`.
    pub fn word(&self) -> &'static str {
        match self {
            WorkerState::Running => "running",
            WorkerState::Waiting => "waiting",
            WorkerState::Quiet { .. } => "quiet",
            WorkerState::Lost => "lost",
            WorkerState::Done => "done",
            WorkerState::Failed => "failed",
        }
    }
}

impl WorkerState {
    /// The process of the worker runs: it works, it is quiet, or it waits.
    pub fn lives(&self) -> bool {
        match self {
            WorkerState::Running | WorkerState::Waiting | WorkerState::Quiet { .. } => true,
            WorkerState::Lost | WorkerState::Done | WorkerState::Failed => false,
        }
    }
}

/// The state of a worker and the time of its end, at the time `at`. A worker that `waits` for a nested
/// worker is silent for as long as that one works, so it waits and is not quiet. A process that the
/// record cannot judge counts as one that lives, because the orchestrator starts a lost worker again.
pub(super) fn state_of(worker: &Worker, session: Option<&Session>, own_last: Option<f64>, at: f64, waits: bool, quiet: Duration) -> (WorkerState, f64) {
    let last = session.map(|s| s.last);
    let state = match (worker.end, worker.status) {
        (Some(_), Some(0) | None) => WorkerState::Done,
        (Some(_), Some(_)) => WorkerState::Failed,
        // A run lets a worker go on in the session of another one only after it found that one lost.
        (None, _) if worker.life.gone() || worker.successor.is_some() => WorkerState::Lost,
        (None, _) if waits => WorkerState::Waiting,
        (None, _) => match session.filter(|s| at - s.last > quiet.as_secs_f64()) {
            Some(session) => WorkerState::Quiet { doing: session.doing.clone() },
            None => WorkerState::Running,
        },
    };
    let end = match &state {
        WorkerState::Lost => match &worker.successor {
            // The later records of the session are the work of the worker that went on in it.
            Some(_) => own_last.unwrap_or(worker.start),
            None => last.unwrap_or(at),
        },
        WorkerState::Done | WorkerState::Failed => worker.end.unwrap_or(at),
        WorkerState::Running | WorkerState::Waiting | WorkerState::Quiet { .. } => at,
    };
    (state, end)
}

#[cfg(test)]
mod tests {
    use super::super::Call;
    use super::*;

    #[test]
    fn the_word_of_a_state_is_the_word_in_the_json_of_a_view() {
        let quiet = WorkerState::Quiet { doing: Doing::Nothing { since: 1.0 } };
        for state in [WorkerState::Running, WorkerState::Waiting, quiet, WorkerState::Lost, WorkerState::Done, WorkerState::Failed] {
            assert_eq!(serde_json::to_value(&state).unwrap()["state"], state.word(), "{state:?}");
        }
    }
    use scratchcrew_base::procs::Life;

    #[test]
    fn silence_makes_a_live_worker_quiet_and_only_a_gone_process_makes_it_lost() {
        let quiet = Duration::from_secs(600);
        let at = 10_000.0;
        let build = Call { id: "c1".into(), tool: "bash".into(), call: "./gradlew test".into() };
        let tools = Doing::Tools { since: 8_000.0, calls: vec![build] };
        let model = Doing::Model { since: 8_500.0 };
        let session = |last: f64, doing: &Doing| Session { last, doing: doing.clone(), ..Session::default() };
        let worker = |life: Life, end: Option<f64>, status: Option<i64>| Worker { start: 1_000.0, life, end, status, ..Worker::default() };
        let quiet_in = |doing: &Doing| WorkerState::Quiet { doing: doing.clone() };
        let cases = [
            ("it lives, with a recent record", worker(Life::Lives, None, None), Some(session(at - 60.0, &tools)), false, WorkerState::Running, at),
            ("it lives, in a long call", worker(Life::Lives, None, None), Some(session(8_000.0, &tools)), false, quiet_in(&tools), at),
            ("it lives, and the model answers slowly", worker(Life::Lives, None, None), Some(session(8_500.0, &model)), false, quiet_in(&model), at),
            ("it lives and waits for a nested worker", worker(Life::Lives, None, None), Some(session(8_000.0, &tools)), true, WorkerState::Waiting, at),
            ("it lives, before its session has a file", worker(Life::Lives, None, None), None, false, WorkerState::Running, at),
            ("its process is gone without an end", worker(Life::Gone, None, None), Some(session(9_990.0, &tools)), false, WorkerState::Lost, 9_990.0),
            ("its process is gone before its session has a file", worker(Life::Gone, None, None), None, false, WorkerState::Lost, at),
            ("its process is gone after its end", worker(Life::Gone, Some(9_000.0), Some(0)), Some(session(8_000.0, &tools)), false, WorkerState::Done, 9_000.0),
            ("it ended with an error", worker(Life::Gone, Some(9_000.0), Some(1)), None, false, WorkerState::Failed, 9_000.0),
            ("the record cannot tell, and its session is silent", worker(Life::Unknown, None, None), Some(session(8_000.0, &tools)), false, quiet_in(&tools), at),
            ("the record cannot tell, and its session is busy", worker(Life::Unknown, None, None), Some(session(at, &model)), false, WorkerState::Running, at),
        ];
        for (name, worker, session, waits, state, end) in cases {
            assert_eq!(state_of(&worker, session.as_ref(), None, at, waits, quiet), (state, end), "{name}");
        }
        // Another worker went on in the session, so its last record is no sign of the lost worker.
        let left = Worker { successor: Some((9_500.0, "w-2".into())), ..worker(Life::Gone, None, None) };
        let busy = session(at - 5.0, &tools);
        assert_eq!(state_of(&left, Some(&busy), Some(3_000.0), at, false, quiet), (WorkerState::Lost, 3_000.0), "the last answer of the lost worker");
        assert_eq!(state_of(&left, Some(&busy), None, at, false, quiet), (WorkerState::Lost, 1_000.0), "lost before its first answer");
        let unsure = Worker { successor: Some((9_500.0, "w-2".into())), ..worker(Life::Unknown, None, None) };
        assert_eq!(state_of(&unsure, Some(&busy), Some(3_000.0), at, false, quiet).0, WorkerState::Lost, "the record cannot tell, but the run gave its session away");
    }

    #[test]
    fn the_quiet_time_comes_from_its_variable_or_the_default() {
        assert_eq!(quiet_of(None).unwrap(), QUIET);
        assert_eq!(quiet_of(Some(" ".into())).unwrap(), QUIET, "an empty value counts as unset");
        assert_eq!(quiet_of(Some("5".into())).unwrap(), Duration::from_secs(5));
        assert!(quiet_of(Some("5m".into())).unwrap_err().to_string().contains("SCRATCHCREW_QUIET is not a number of seconds: 5m"));
    }

    #[test]
    fn the_json_of_a_state_is_its_word_and_a_quiet_worker_tells_what_is_open() {
        let quiet = WorkerState::Quiet { doing: Doing::Tools { since: 5.0, calls: vec![Call { id: "c1".into(), tool: "bash".into(), call: "make".into() }] } };
        let json = serde_json::to_value(&quiet).unwrap();
        assert_eq!(json, serde_json::json!({"state": "quiet", "doing": {"kind": "tools", "since": 5.0, "calls": [{"id": "c1", "tool": "bash", "call": "make"}]}}));
        assert_eq!(serde_json::to_value(WorkerState::Lost).unwrap(), serde_json::json!({"state": "lost"}));
        assert!(quiet.lives() && WorkerState::Waiting.lives() && !WorkerState::Lost.lives() && !WorkerState::Done.lives());
    }
}
