//! Properties of the steps of a task that hold for each order of ends of its workers, checks,
//! merges and reviews. The driver does what the run loop does with a task between two decisions
//! of the orchestrator, and takes each outcome from a list of numbers.

use std::path::Path;
use std::sync::LazyLock;

use proptest::prelude::*;

use super::*;

static NOTES: LazyLock<Notes> = LazyLock::new(|| Notes::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker")).expect("the notes of the worker folder"));

const TO_SENIOR: Handover = Handover { to: "senior", by_worker: "by worker {ROLE}: {TEXT}", by_reviews: "by reviews {ROLE}: {TEXT}", too_early: "too early for {ROLE}" };

/// The jobs that a task can take before it is merged or goes to the orchestrator. It is far above
/// what the limits of a task add up to, so a task that passes it takes jobs without an end.
const MOST_JOBS: usize = 120;

/// What does not depend on the task: the plan and the settings of the run.
#[derive(Debug, Clone, Copy)]
struct Setup {
    has_check: bool,
    reviews: bool,
    chain: bool,
    handover: bool,
}

fn setup() -> impl Strategy<Value = Setup> {
    (any::<bool>(), any::<bool>(), any::<bool>(), any::<bool>()).prop_map(|(has_check, reviews, chain, handover)| Setup { has_check, reviews, chain, handover })
}

/// One outcome: `what` chooses the end of the job, and the bits of `with` choose what comes with it.
type Outcome = (u8, u8);

fn bit(with: u8, at: u8) -> bool {
    with >> at & 1 == 1
}

struct Driver {
    task: Task,
    setup: Setup,
    jobs: usize,
    /// What went wrong, with the step. Empty for a task that kept each rule.
    broken: Vec<String>,
}

impl Driver {
    fn handover(&self) -> Option<&'static Handover<'static>> {
        self.setup.handover.then_some(&TO_SENIOR)
    }

    /// Holds the rules that each step keeps, and acts on its effect as the run loop does.
    fn after(&mut self, step: &str, effect: Effect, (what, with): Outcome) {
        let task = &self.task;
        let mut broken = Vec::new();
        if (effect == Effect::Escalate) != task.state.escalated() {
            broken.push(format!("the effect {effect:?} with the state {:?}", task.state));
        }
        if task.state.escalated() && (task.cause.is_none() || task.reason.is_none()) {
            broken.push("an escalation without its cause or its reason".to_string());
        }
        if effect == Effect::Final && task.state != State::Merged {
            broken.push(format!("a final effect with the state {:?}", task.state));
        }
        if task.state == State::Merged && (task.cause.is_some() || !task.ever_merged) {
            broken.push("a merged task with a cause, or without a merge".to_string());
        }
        let counts = [
            (task.tries, WORKERS),
            (task.check_fixes, CHECK_FIXES),
            (task.merge_fixes, MERGE_FIXES),
            (task.check_kills, CHECK_KILLS),
            (task.reviews, REVIEWS),
            (task.review_failures, REVIEW_FAILURES),
        ];
        if counts.iter().any(|(count, most)| count > most) || task.limit_resumes > 1 {
            broken.push(format!("a count above its limit: {counts:?}, {} resumes at the limit", task.limit_resumes));
        }
        self.broken.extend(broken.into_iter().map(|what| format!("{step}: {what}")));
        if effect == Effect::Merge {
            self.merge((what / 8, with));
        }
    }

    fn merge(&mut self, (what, with): Outcome) {
        let files = || vec!["src/a.rs".to_string()];
        let effect = match what % 5 {
            0 | 1 => self.task.merge_ended(Ok("commit".into()), self.setup.reviews),
            2 => self.task.markers_left(files(), &NOTES),
            // A conflict: the work of the others comes into the work tree, with or without markers.
            3 if self.task.can_resolve() => self.task.resolve("theirs".into(), if bit(with, 6) { files() } else { Vec::new() }, &NOTES),
            _ => self.task.merge_ended(Err("a conflict in src/a.rs".into()), self.setup.reviews),
        };
        self.after("merge", effect, (what / 5, with.rotate_left(3)));
    }

    fn worker(&mut self, kind: Kind, (what, with): Outcome) {
        let in_session = self.task.goes_on_in_session(kind);
        // The session of a worker that goes on gets the note alone, so there must be one.
        if in_session && self.task.note.as_deref().is_none_or(str::is_empty) {
            self.broken.push(format!("job {}: a worker goes on in its session without a note", self.jobs));
        }
        self.task.worker_started(in_session, format!("w-{}", self.jobs));
        let how = match what % 8 {
            0..=2 => How::Done,
            3 => How::Unfinished,
            4 => How::Handover("Status: handover".into()),
            5 => How::Blocked { waits_for: if bit(with, 3) { vec![7] } else { Vec::new() } },
            6 => How::NoService,
            _ => How::AtLimit,
        };
        // The result of a worker names its session and its work tree, if it came that far.
        if bit(with, 0) {
            self.task.session = Some("session".into());
        }
        if bit(with, 1) {
            self.task.worktree = Some("/work".into());
        }
        let end = Ended { how, why: "the reason".into(), check_wrong: bit(with, 2).then(|| "the check is wrong".into()), new_worker: !in_session };
        let effect = self.task.worker_ended(&end, self.setup.has_check, self.handover(), &NOTES);
        self.after("worker", effect, (what / 8, with));
    }

    fn check(&mut self, (what, with): Outcome) {
        // Before the check, the work that other tasks merged comes into the work tree.
        if self.task.base_moved.is_some() || bit(with, 4) {
            let files = if bit(with, 5) { vec!["src/a.rs".to_string()] } else { Vec::new() };
            let effect = self.task.base_merged("theirs".into(), files, "The other change wins.", &NOTES);
            if self.task.state != State::Checking {
                return self.after("base", effect, (what, with));
            }
        }
        let end = match what % 8 {
            0..=2 => CheckEnd::Passed,
            3 | 4 => CheckEnd::Failed { status: 1 },
            5 => CheckEnd::TimedOut { minutes: 30 },
            6 => CheckEnd::Killed { signal: 9 },
            _ => CheckEnd::CannotStart,
        };
        let effect = self.task.check_ended(end, "make test", "error: x", &NOTES);
        self.after("check", effect, (what / 8, with));
    }

    fn review(&mut self, (what, with): Outcome) {
        let (needs_fix, findings) = match what % 5 {
            0 => (None, ""),
            1 | 2 => (Some(false), ""),
            3 => (Some(true), "1. must fix: x"),
            _ => (Some(true), "1. should fix: y"),
        };
        let effect = self.task.review_ended(needs_fix, findings, self.setup.chain, self.handover(), &NOTES);
        self.after("review", effect, (what / 5, with));
    }

    /// Runs the task with the outcomes until it is merged or goes to the orchestrator. False if the
    /// outcomes ran out first.
    fn run(&mut self, outcomes: &[Outcome]) -> bool {
        for outcome in outcomes {
            self.jobs += 1;
            match self.task.state {
                State::Waiting => self.task.state = self.task.state_when_ready(),
                State::Running => self.worker(Kind::Work, *outcome),
                State::Fix => self.worker(Kind::Fix, *outcome),
                State::Checking => self.check(*outcome),
                State::Reviewing => self.review(*outcome),
                State::Merged | State::Failed | State::Blocked => return true,
            }
        }
        matches!(self.task.state, State::Merged | State::Failed | State::Blocked)
    }
}

proptest! {
    #[test]
    fn each_task_ends_and_keeps_its_limits_whatever_its_jobs_give(setup in setup(), outcomes in proptest::collection::vec(any::<Outcome>(), MOST_JOBS)) {
        let mut driver = Driver { task: Task::new("coder"), setup, jobs: 0, broken: Vec::new() };
        let ended = driver.run(&outcomes);
        prop_assert!(driver.broken.is_empty(), "{:?}", driver.broken);
        prop_assert!(ended, "the task took {} jobs and is {:?} with {} tries", driver.jobs, driver.task.state, driver.task.tries);
    }

    /// The decisions of the orchestrator start a task again. Each such start has the same limits.
    #[test]
    fn a_task_that_the_orchestrator_starts_again_ends_again(setup in setup(), outcomes in proptest::collection::vec(any::<Outcome>(), 3 * MOST_JOBS), other_role in any::<bool>()) {
        let mut driver = Driver { task: Task::new("coder"), setup, jobs: 0, broken: Vec::new() };
        for part in outcomes.chunks(MOST_JOBS) {
            let ended = driver.run(part);
            prop_assert!(driver.broken.is_empty(), "{:?}", driver.broken);
            prop_assert!(ended, "the task is {:?} after {} jobs", driver.task.state, driver.jobs);
            match driver.task.state {
                State::Merged => driver.task.reopen("The plan changed.".into()),
                State::Failed | State::Blocked => driver.task.retry(other_role.then_some("senior"), None),
                State::Waiting | State::Running | State::Checking | State::Reviewing | State::Fix => {}
            }
        }
    }
}
