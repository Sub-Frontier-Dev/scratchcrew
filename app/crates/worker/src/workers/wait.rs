//! The wait of a worker for a nested worker: a task-reviewer of its review loop, the planner that answers
//! its question, or another worker that it started. Such a worker sends no request while the nested
//! worker works, so it waits and does not run. This module owns that rule. `Workers::views` uses it, for
//! the dashboard and `scratchcrew workers`.

use serde::Serialize;

use super::{SLACK, WorkerView};

/// The nested worker that a waiting worker waits for, and the start of that worker.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Wait {
    pub id: String,
    pub role: String,
    pub since: f64,
}

/// What the worker of `view` waits for: the newest nested worker that lives, if the process of the worker
/// runs and its model gave no answer since that start. The nested worker names it as its parent in the
/// event log. A helper is part of the work of its parent, so a helper is no such wait.
pub(super) fn of(view: &WorkerView, alive: bool, views: &[WorkerView]) -> Option<Wait> {
    if view.helper || !alive {
        return None;
    }
    let nested = views.iter().filter(|w| !w.helper && w.state.lives() && w.parent.as_deref() == Some(view.id.as_str()));
    let newest = nested.max_by(|a, b| a.start.total_cmp(&b.start))?;
    let quiet = view.last_request.is_none_or(|done| done <= newest.start + SLACK);
    quiet.then(|| Wait { id: newest.id.clone(), role: newest.role.clone(), since: newest.start })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use super::super::state::QUIET;
    use super::super::{Doing, Request, Session, Worker, WorkerState, Workers};
    use super::*;
    use scratchcrew_base::procs::Life;

    fn worker(id: &str, role: &str, parent: Option<&str>, start: f64, end: Option<f64>) -> Worker {
        Worker { id: id.into(), role: role.into(), parent: parent.map(String::from), start, end, ..Worker::default() }
    }

    /// The session of a worker whose model gave its last answer at `done`.
    fn answered(done: f64) -> Arc<Session> {
        Arc::new(Session { last: done, requests: vec![Request { sent: done - 10.0, done, ..Request::default() }], ..Session::default() })
    }

    /// A worker, its state, and the worker that it waits for.
    type Expected = (&'static str, WorkerState, Option<&'static str>);
    /// A case: its name, the workers, the last answer of the model of the coder, the time, and what each worker does.
    type Case = (&'static str, Vec<Worker>, f64, f64, &'static [Expected]);

    #[test]
    fn a_worker_waits_while_a_nested_worker_works_for_it() {
        let coder = worker("c", "coder", None, 100.0, None);
        let reviewer = worker("r", "task-reviewer", Some("c"), 200.0, None);
        let long = 150.0 + QUIET.as_secs_f64() + 60.0;
        let cases: [Case; 9] = [
            ("its task-reviewer works", vec![coder.clone(), reviewer.clone()], 150.0, 300.0, &[("c", WorkerState::Waiting, Some("r")), ("r", WorkerState::Running, None)]),
            ("the planner answers its question", vec![coder.clone(), worker("p", "planner", Some("c"), 200.0, None)], 150.0, 300.0, &[("c", WorkerState::Waiting, Some("p"))]),
            ("its review ended", vec![coder.clone(), worker("r", "task-reviewer", Some("c"), 200.0, Some(250.0))], 150.0, 300.0, &[("c", WorkerState::Running, None)]),
            ("its model answered after the start of the nested worker", vec![coder.clone(), reviewer.clone()], 260.0, 300.0, &[("c", WorkerState::Running, None)]),
            ("a helper works for it", vec![coder.clone(), Worker { helper: true, ..reviewer.clone() }], 150.0, 300.0, &[("c", WorkerState::Running, None)]),
            ("its process is gone", vec![Worker { life: Life::Gone, ..coder.clone() }, reviewer.clone()], 150.0, 300.0, &[("c", WorkerState::Lost, None)]),
            ("a long review, so its session is quiet", vec![coder.clone(), reviewer.clone()], 150.0, long, &[("c", WorkerState::Waiting, Some("r"))]),
            (
                "a chain",
                vec![coder.clone(), reviewer.clone(), worker("p", "planner", Some("r"), 220.0, None)],
                150.0,
                300.0,
                &[("c", WorkerState::Waiting, Some("r")), ("r", WorkerState::Waiting, Some("p")), ("p", WorkerState::Running, None)],
            ),
            ("two nested workers", vec![coder.clone(), reviewer.clone(), worker("p", "planner", Some("c"), 210.0, None)], 150.0, 300.0, &[("c", WorkerState::Waiting, Some("p"))]),
        ];
        for (name, workers, done, at, expected) in cases {
            let sessions: HashMap<String, Arc<Session>> = [("c".to_string(), answered(done))].into();
            let views = Workers::views(&workers, &sessions, at, QUIET);
            for (id, state, waited) in expected {
                let view = views.iter().find(|v| v.id == *id).unwrap();
                assert_eq!((&view.state, view.waits_for.as_ref().map(|w| w.id.as_str())), (state, *waited), "{name}: {id}");
            }
        }
        let views = Workers::views(&[coder.clone(), reviewer.clone()], &[("c".to_string(), answered(150.0))].into(), long, QUIET);
        assert_eq!(views[0].waits_for, Some(Wait { id: "r".into(), role: "task-reviewer".into(), since: 200.0 }));
        assert_eq!(views[0].seconds, long - 100.0, "the time of a waiting worker goes on");
        // The task-reviewer runs a long test, so its own session is quiet. The coder still waits for it.
        let sessions = [("c".to_string(), answered(150.0)), ("r".to_string(), answered(201.0))].into();
        let views = Workers::views(&[coder, reviewer], &sessions, long, QUIET);
        assert_eq!(views[1].state, WorkerState::Quiet { doing: Doing::default() });
        assert_eq!((&views[0].state, views[0].waits_for.as_ref().map(|w| w.id.as_str())), (&WorkerState::Waiting, Some("r")));
    }
}
