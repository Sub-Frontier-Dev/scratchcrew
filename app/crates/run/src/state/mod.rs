//! The states of the tasks of a run, and the steps between them. Nothing here starts a
//! process or touches git, so each step can be tested alone.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use notes::{Ending, Notes};
use scratchcrew_plan::plan::PlanTask;
use scratchcrew_worker::delegate::check_end::{self, CheckEnd};

/// Workers for one task. The second one gets `RETRY=1`.
pub const WORKERS: u32 = 2;
/// Reviews of one task. A must fix after the last one is an escalation.
pub const REVIEWS: u32 = 2;
/// Fixes of a failed check in the session of one worker.
pub const CHECK_FIXES: u32 = 2;
/// Rounds in which the session of a worker resolves a conflict with the work of other tasks.
pub const MERGE_FIXES: u32 = 2;
/// Ends of the check of one task in a row by a signal from outside. The last one is an escalation.
pub const CHECK_KILLS: u32 = 2;
/// Reviews without a report before it is an escalation.
pub const REVIEW_FAILURES: u32 = 2;
/// Workers and reviews of one task that may end without a model server in a row before such an end
/// counts as a failure of the task. `service` sets the pause between them.
pub const SERVICE_WAITS: u32 = 6;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum State {
    #[default]
    Waiting,
    Running,
    Checking,
    Reviewing,
    Fix,
    Merged,
    Failed,
    Blocked,
}

impl State {
    /// The serde name of the state, so that the log, the events and the state file agree.
    pub fn name(self) -> String {
        match serde_json::to_value(self) {
            Ok(serde_json::Value::String(name)) => name,
            _ => format!("{self:?}").to_lowercase(),
        }
    }

    pub fn escalated(self) -> bool {
        matches!(self, State::Failed | State::Blocked)
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Work,
    Fix,
    Check,
    Review,
}

/// Why a task went to the orchestrator. Its decisions act on this, not on the text `Task::reason`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Cause {
    /// The check failed after the rounds and the workers of the task.
    CheckFailed,
    CheckWrong,
    /// A signal from outside stopped the check `CHECK_KILLS` times in a row, for example when the memory was full.
    CheckKilled,
    /// The sandbox of the check could not be set up, so no command of the check ran.
    CheckCannotStart,
    Blocked,
    Unfinished,
    /// Findings remain after the reviews.
    Reviews,
    NoReview,
    /// The change does not merge, or conflict markers remain.
    Merge,
    Start,
}

impl Cause {
    pub fn at_check(self) -> bool {
        matches!(self, Cause::CheckFailed | Cause::CheckWrong | Cause::CheckKilled | Cause::CheckCannotStart)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Job {
    pub kind: Kind,
    pub pid: u32,
    /// The start of the process in clock ticks after boot, so that a reused pid does not count.
    pub ticks: Option<u64>,
    pub started: f64,
    pub worker: Option<String>,
    pub out: PathBuf,
    pub err: PathBuf,
    pub result: Option<PathBuf>,
    /// A new worker, which counts as a try. A fix in the session of a worker does not.
    pub new_worker: bool,
    /// The harness stopped the job because it ran too long.
    #[serde(default)]
    pub stopped: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Task {
    pub state: State,
    pub role: String,
    pub tries: u32,
    pub check_fixes: u32,
    /// The checks in a row that a signal from outside stopped. See `CHECK_KILLS`.
    #[serde(default)]
    pub check_kills: u32,
    /// Sessions that went on after the hard limit of the user stopped them.
    #[serde(default)]
    pub limit_resumes: u32,
    pub merge_fixes: u32,
    pub check_wrong: Option<String>,
    /// The check command that the orchestrator set with --set-check, in place of the one of the plan.
    pub check_command: Option<String>,
    /// The files with conflict markers that the worker must resolve before the next merge.
    pub conflicts: Vec<String>,
    pub reviews: u32,
    pub review_failures: u32,
    /// The review of a chain task, or the last review of a task, left only should-fix findings:
    /// the fix of the worker merges after its check, without another review.
    #[serde(default)]
    pub settled: bool,
    /// A task that this one builds on, such as the base, merged a fix after its review while
    /// this task worked. Before its check, that change is merged into its work tree.
    #[serde(default)]
    pub base_moved: Option<u64>,
    /// Before its last check, the work that other tasks merged while this one worked came into its
    /// work tree, so a failure of that check can lie where the two meet.
    #[serde(default)]
    pub merged_work: bool,
    /// The orchestrator accepted the task as it is with --done. A review of that work that finds
    /// problems goes back to the orchestrator, as no worker of the task is left to fix them.
    #[serde(default)]
    pub accepted: bool,
    /// The task went to the role of `Handover::to` once. A task is handed over at most once.
    #[serde(default)]
    pub handed_over: bool,
    /// A worker asked for a handover before the harness saw its work fail, and was sent back.
    #[serde(default)]
    pub handover_asked: bool,
    /// Tasks whose code the change of this task needs, by the report of its worker. The plan
    /// named no edge to them. The task waits for their merge once, then its check runs.
    #[serde(default)]
    pub waits_for: Vec<u64>,
    /// The next new worker gets `RETRY=1`.
    pub raise: bool,
    /// The next fix goes to the session of the last worker.
    pub in_session: bool,
    /// The next worker starts in a new work tree, after a merge conflict.
    pub new_tree: bool,
    /// The orchestrator gave the task one more try. Before its new worker starts, the work that
    /// other tasks merged since comes into its work tree, as the try often waits for that work.
    pub refresh_tree: bool,
    pub worktree: Option<PathBuf>,
    pub session: Option<String>,
    pub worker: Option<String>,
    pub start: Option<String>,
    /// The commit of the last merge of the work tree. The next merge compares with it.
    pub merged: Option<String>,
    pub ever_merged: bool,
    /// The text for the next worker: findings or the reason of a failure.
    pub note: Option<String>,
    pub reason: Option<String>,
    #[serde(default)]
    pub cause: Option<Cause>,
    pub report: Option<PathBuf>,
    pub review: Option<PathBuf>,
    /// The output of the last check of the task, if it passed. Its review reads it as proof.
    #[serde(default)]
    pub passed_check: Option<PathBuf>,
    /// Workers and reviews of the task that ended without a model server, in a row: one that a
    /// server answered, a handover and a decision of the orchestrator set the count back.
    #[serde(default)]
    pub service_waits: u32,
    pub job: Option<Job>,
    pub seconds: f64,
}

/// True for a job that a restart cannot take back: its process is gone and it left no result.
/// A check always starts again: its exit status went to the run that started it.
pub fn lost(job: &Job, alive: bool) -> bool {
    job.kind == Kind::Check || (!alive && !job.result.as_ref().is_some_and(|r| r.exists()))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    Wait,
    Merge,
    Escalate,
    /// The task is merged and reviewed. Its work tree can go.
    Final,
}

/// The role that takes a task over from a worker that cannot finish it, and the notes of the
/// harness. In the notes for the new worker, `{ROLE}` is the role that gives the task away and
/// `{TEXT}` its report or the findings of the reviews. In `too_early`, `{ROLE}` is the role
/// that would take the task.
#[derive(Debug, Clone, Copy)]
pub struct Handover<'a> {
    pub to: &'a str,
    /// The note for the new worker after a worker asked for the handover.
    pub by_worker: &'a str,
    /// The note for the new worker after the reviews left a must fix.
    pub by_reviews: &'a str,
    /// The note for a worker that asks before the harness saw its work fail.
    pub too_early: &'a str,
}

/// What the end of a worker says. `run/ends.rs` reads it from the result and the report.
#[derive(Debug, Default)]
pub struct Ended {
    pub how: How,
    /// Why the worker did not finish, in words for a note and for the orchestrator.
    pub why: String,
    pub check_wrong: Option<String>,
    /// The job was a new worker, which counted as a try of the task when it started.
    pub new_worker: bool,
}

/// How a worker ended. One end is one variant, so no two of them hold at once.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum How {
    /// The worker ended well and its report says done.
    Done,
    /// The worker ended well and its report asks to give the task to a stronger role: its text.
    Handover(String),
    /// No worker of the task can do more: the report says blocked, or it names nothing that is
    /// not done although the task is not finished.
    Blocked {
        /// The tasks whose merge the worker waits for. Only tasks that exist and do not wait
        /// for this one.
        waits_for: Vec<u64>,
    },
    /// The model server did not serve the worker: no answer in all tries of its harness, or a
    /// refusal for reasons of the account.
    NoService,
    /// The hard limit of the user stopped the worker.
    AtLimit,
    /// The worker failed, or its report leaves work that a new worker of the task can do.
    #[default]
    Unfinished,
}

impl Task {
    pub fn new(role: &str) -> Task {
        Task { role: role.into(), ..Task::default() }
    }

    fn fail(&mut self, cause: Cause, reason: String) -> Effect {
        self.state = State::Failed;
        (self.cause, self.reason) = (Some(cause), Some(reason));
        Effect::Escalate
    }

    /// True if the last worker can go on: it left a session, and a work tree for it to work in.
    /// Each step that sends a note into a session asks this one rule, as the start of a worker does.
    fn has_session(&self) -> bool {
        self.session.is_some() && self.worktree.is_some()
    }

    fn new_worker(&mut self, note: String, cause: Cause, reason: String) -> Effect {
        if self.tries >= WORKERS {
            return self.fail(cause, reason);
        }
        self.state = if self.ever_merged { State::Fix } else { State::Running };
        self.in_session = false;
        self.raise = true;
        self.note = Some(note);
        Effect::Wait
    }

    /// The session of the last worker fixes the findings, or else a new worker does.
    fn fix(&mut self, note: String, cause: Cause, reason: String) -> Effect {
        if !self.has_session() {
            return self.new_worker(note, cause, reason);
        }
        self.state = State::Fix;
        self.in_session = true;
        self.note = Some(note);
        Effect::Wait
    }

    /// Gives the task to the role of `handover` with `note`, once. False if no such role is set,
    /// the task has it already, or the task was handed over before. The new worker starts a
    /// session of its own in the work tree, and its change gets one review.
    fn hand_over(&mut self, handover: Option<&Handover>, note: &str, text: &str) -> bool {
        let Some(handover) = handover.filter(|h| !self.handed_over && !h.to.is_empty() && h.to != self.role) else { return false };
        self.note = Some(note.replace("{ROLE}", &self.role).replace("{TEXT}", text.trim()));
        self.role = handover.to.into();
        self.handed_over = true;
        (self.tries, self.check_fixes, self.merge_fixes, self.limit_resumes, self.review_failures, self.service_waits) = (0, 0, 0, 0, 0, 0);
        self.reviews = REVIEWS.saturating_sub(1);
        (self.in_session, self.raise, self.settled, self.accepted) = (false, false, false, false);
        (self.reason, self.cause) = (None, None);
        self.state = if self.ever_merged { State::Fix } else { State::Running };
        true
    }

    /// A worker asks to give its task away. The harness must have seen the work fail first: a
    /// failed check, a review with findings or an earlier worker that did not finish. Without
    /// that, the worker goes on once in its session, and a second request counts.
    fn asked_handover(&mut self, text: &str, handover: Option<&Handover>) -> Option<Effect> {
        let handover = handover.filter(|h| !self.handed_over && !h.to.is_empty() && h.to != self.role)?;
        let seen_failing = self.check_fixes > 0 || self.reviews > 0 || self.tries > 1 || self.handover_asked;
        if !seen_failing && self.has_session() {
            self.handover_asked = true;
            self.state = State::Fix;
            self.in_session = true;
            self.note = Some(handover.too_early.replace("{ROLE}", handover.to));
            return Some(Effect::Wait);
        }
        self.hand_over(Some(handover), handover.by_worker, text).then_some(Effect::Wait)
    }

    /// The end of a worker whose report asks for a handover with `text`.
    fn handover_ended(&mut self, text: &str, handover: Option<&Handover>) -> Effect {
        if let Some(effect) = self.asked_handover(text, handover) {
            return effect;
        }
        // A request that cannot be met needs a decision, as a blocked task does.
        self.state = State::Blocked;
        (self.cause, self.reason) = (Some(Cause::Blocked), Some("the worker asks to hand the task over, and no other role is left for it".to_string()));
        Effect::Escalate
    }

    /// The end of a worker after which no worker of the task can do more.
    fn blocked_ended(&mut self, end: &Ended, waits_for: &[u64], has_check: bool) -> Effect {
        // A complete change that builds only with the code of other tasks waits for their merge,
        // once. Then their code comes into its work tree, and its check runs. See `ready`.
        if end.check_wrong.is_none() && !waits_for.is_empty() && self.waits_for.is_empty() && has_check && self.worktree.is_some() {
            self.state = State::Waiting;
            self.waits_for = waits_for.to_vec();
            self.base_moved = waits_for.first().copied();
            return Effect::Wait;
        }
        self.state = State::Blocked;
        (self.cause, self.reason) = match &end.check_wrong {
            Some(why) => (Some(Cause::CheckWrong), Some(format!("{}, and the worker says that the check is wrong: {why}", end.why))),
            None => (Some(Cause::Blocked), Some(end.why.clone())),
        };
        Effect::Escalate
    }

    /// No model server is no fault of the task, so the step repeats and does not count. With a
    /// session, the same worker goes on. None if the task had too many such ends.
    fn service_missed(&mut self, end: &Ended, notes: &Notes) -> Option<Effect> {
        if !self.no_service() {
            return None;
        }
        if end.new_worker {
            self.tries = self.tries.saturating_sub(1);
        }
        let goes_on = self.has_session();
        self.state = if goes_on || self.ever_merged { State::Fix } else { State::Running };
        self.in_session = goes_on;
        if goes_on {
            self.note = Some(notes.no_service());
        }
        Some(Effect::Wait)
    }

    /// A hard limit that the user set stopped the worker in the middle of its work. Its session
    /// holds the work, so it goes on there once, not in a new worker. None if it cannot.
    fn limit_reached(&mut self, notes: &Notes) -> Option<Effect> {
        if !(self.has_session() && self.limit_resumes == 0) {
            return None;
        }
        self.limit_resumes += 1;
        self.state = State::Fix;
        self.in_session = true;
        self.note = Some(notes.at_limit());
        Some(Effect::Wait)
    }

    fn unfinished(&mut self, end: &Ended, notes: &Notes) -> Effect {
        let note = notes.unfinished(&end.why, self.note.as_deref());
        self.new_worker(note, Cause::Unfinished, format!("{WORKERS} workers did not finish it. The last one: {}", end.why))
    }

    /// True while no worker of the task started yet: it waits for other tasks, or for a place among
    /// the jobs. A task that waits again after the report of its worker has its change already.
    pub fn before_first_worker(&self) -> bool {
        matches!(self.state, State::Waiting | State::Running) && self.worker.is_none() && self.job.is_none() && self.worktree.is_none() && !self.ever_merged
    }

    /// The state of a task whose dependencies are merged now. A task that waited for other tasks
    /// has its change already: their code comes in at its check.
    pub fn state_when_ready(&self) -> State {
        let waited = !self.waits_for.is_empty() && self.worktree.is_some() && self.base_moved.is_some();
        if waited { State::Checking } else { State::Running }
    }

    /// True if the next worker of kind `kind` goes on in the session of the last worker, with the
    /// note of the task alone. Else a new worker starts with the task.
    pub fn goes_on_in_session(&self, kind: Kind) -> bool {
        kind == Kind::Fix && self.in_session && self.has_session()
    }

    /// The worker `id` started. A new worker counts as a try and has a session of its own.
    pub fn worker_started(&mut self, in_session: bool, id: String) {
        if !in_session {
            self.tries += 1;
            self.check_fixes = 0;
            self.session = None;
        }
        self.worker = Some(id);
    }

    pub fn worker_ended(&mut self, end: &Ended, has_check: bool, handover: Option<&Handover>, notes: &Notes) -> Effect {
        self.job = None;
        if end.how != How::NoService {
            self.service_waits = 0;
        }
        self.check_wrong = end.check_wrong.clone();
        let effect = match &end.how {
            How::Handover(text) => Some(self.handover_ended(text, handover)),
            How::Blocked { waits_for } => Some(self.blocked_ended(end, waits_for, has_check)),
            How::NoService => self.service_missed(end, notes),
            How::AtLimit => self.limit_reached(notes),
            How::Unfinished => None,
            How::Done => {
                self.note = None;
                if has_check {
                    self.state = State::Checking;
                    return Effect::Wait;
                }
                return Effect::Merge;
            }
        };
        // A worker that cannot go on after a missing server or a limit did not finish.
        effect.unwrap_or_else(|| self.unfinished(end, notes))
    }

    /// The check of the task ended so.
    pub fn check_ended(&mut self, end: CheckEnd, command: &str, output: &str, notes: &Notes) -> Effect {
        self.job = None;
        let marked = scratchcrew_base::code_marks::wrap(command);
        let (ending, reason) = match end {
            CheckEnd::Passed => {
                (self.check_kills, self.check_wrong) = (0, None);
                return Effect::Merge;
            }
            CheckEnd::Killed { signal } => return self.check_killed(signal, &marked),
            CheckEnd::CannotStart => return self.check_cannot_start(&marked, output),
            CheckEnd::Failed { .. } => (Ending::Failed, format!("the check {marked} fails after {WORKERS} workers")),
            CheckEnd::TimedOut { minutes } => (Ending::TimedOut { minutes }, format!("the check {marked} ran longer than {minutes} minutes after {WORKERS} workers")),
        };
        self.check_kills = 0;
        // A worker that explains why the check is wrong gets no more rounds against it. The
        // orchestrator decides, for example with a new check (--set-check) or with --done.
        if let Some(why) = self.check_wrong.take() {
            self.state = State::Blocked;
            (self.cause, self.reason) = (Some(Cause::CheckWrong), Some(format!("the check {marked} fails, and the worker says that the check is wrong: {why}")));
            return Effect::Escalate;
        }
        let note = notes.check_failed(&marked, ending, self.merged_work, output);
        if self.has_session() && self.check_fixes < CHECK_FIXES {
            self.check_fixes += 1;
            return self.fix(note, Cause::CheckFailed, reason);
        }
        self.new_worker(note, Cause::CheckFailed, reason)
    }

    /// A signal from outside stopped the check, so it says nothing about the code, and no worker gets
    /// it. The same check runs again on the same work when the run has room for it, and that counts
    /// no try. After `CHECK_KILLS` such ends in a row, the orchestrator decides.
    fn check_killed(&mut self, signal: i32, marked: &str) -> Effect {
        self.check_kills += 1;
        if self.check_kills < CHECK_KILLS {
            self.state = State::Checking;
            return Effect::Wait;
        }
        let reason = format!(
            "the machine stopped the check {marked} {CHECK_KILLS} times in a row with the signal {}, for example when its memory was full, so the check says nothing about the code. Run it again on the same work with --set-check and the same command, or accept the task with --done",
            check_end::signal_name(signal)
        );
        self.fail(Cause::CheckKilled, reason)
    }

    /// The sandbox of the check could not be set up, so no command ran, and the check says nothing
    /// about the code. No worker gets it and no try counts. A second start on the same computer
    /// fails the same way, so the orchestrator decides at once, with the reason that the check printed.
    fn check_cannot_start(&mut self, marked: &str, output: &str) -> Effect {
        self.check_kills = 0;
        let reason = format!(
            "the check {marked} could not start, so it says nothing about the code. It printed: {}. Fix this on the computer, then run the check again with --set-check and the same command, or accept the task with --done",
            check_end::reason_of(output)
        );
        self.fail(Cause::CheckCannotStart, reason)
    }

    pub fn can_resolve(&self) -> bool {
        self.has_session() && self.merge_fixes < MERGE_FIXES
    }

    /// The harness merged the current state `theirs` into the work tree. Its worker resolves
    /// the conflict markers in `files`, in its session. The next merge starts from `theirs`.
    pub fn resolve(&mut self, theirs: String, files: Vec<String>, notes: &Notes) -> Effect {
        self.merge_fixes += 1;
        self.start = Some(theirs);
        self.merged = None;
        if files.is_empty() {
            return Effect::Merge;
        }
        let note = notes.conflict(&files);
        let reason = format!("the conflict in {} remains after {MERGE_FIXES} rounds", files.join(", "));
        self.conflicts = files;
        self.fix(note, Cause::Merge, reason)
    }

    /// The change of a task that this one builds on was merged into its work tree before its
    /// check. Without a conflict the check goes on. With one, the worker resolves it in its
    /// session, with `note`, which says that the other change wins.
    pub fn base_merged(&mut self, theirs: String, files: Vec<String>, note: &str, notes: &Notes) -> Effect {
        self.start = Some(theirs);
        self.merged = None;
        self.base_moved = None;
        if files.is_empty() {
            return Effect::Wait;
        }
        let note = notes.base_conflict(note, &files);
        let reason = format!("the conflict with the fixed task it builds on remains in {}", files.join(", "));
        self.conflicts = files;
        self.fix(note, Cause::Merge, reason)
    }

    /// The work of other tasks came into the work tree before the new worker of a retry, which
    /// starts with `note` and resolves the conflict markers in `files`.
    pub fn tree_refreshed(&mut self, theirs: String, files: Vec<String>, note: &str, notes: &Notes) {
        self.start = Some(theirs);
        (self.merged, self.base_moved, self.refresh_tree) = (None, None, false);
        let note = if files.is_empty() { note.to_string() } else { notes.base_conflict(note, &files) };
        self.note = Some(match self.note.take() {
            Some(earlier) => format!("{earlier}\n\n{note}"),
            None => note,
        });
        self.conflicts.extend(files);
    }

    pub fn markers_left(&mut self, files: Vec<String>, notes: &Notes) -> Effect {
        if !self.can_resolve() {
            self.new_tree = true;
            return self.fail(Cause::Merge, format!("conflict markers remain in {}", files.join(", ")));
        }
        self.merge_fixes += 1;
        let note = notes.markers_left(&files);
        self.conflicts = files;
        self.fix(note, Cause::Merge, "conflict markers remain".into())
    }

    /// After a merge: the commit of the change, or the conflict. Without task reviews (`reviews`
    /// false), a merged task is done, as its check passed.
    pub fn merge_ended(&mut self, merged: std::result::Result<String, String>, reviews: bool) -> Effect {
        match merged {
            Ok(commit) => {
                self.ever_merged = true;
                self.conflicts.clear();
                self.merged = Some(commit);
                self.review_failures = 0;
                if self.settled || !reviews {
                    self.state = State::Merged;
                    (self.reason, self.cause) = (None, None);
                    return Effect::Final;
                }
                self.state = State::Reviewing;
                Effect::Wait
            }
            Err(conflict) => {
                self.new_tree = true;
                self.fail(Cause::Merge, format!("the change does not merge: {conflict}"))
            }
        }
    }

    /// The end of a review. `needs_fix` is `None` if it gave no report, else whether it needs a fix.
    /// A chain task, which others or the end of the run wait for, gets a second review only for a must
    /// fix. After the last review, a must fix hands the task over to the role of `handover`, or is an
    /// escalation without one. The worker fixes the other findings, and its check decides. A task
    /// that was handed over has one review, whose findings its new worker fixes.
    pub fn review_ended(&mut self, needs_fix: Option<bool>, findings: &str, chain: bool, handover: Option<&Handover>, notes: &Notes) -> Effect {
        self.job = None;
        self.service_waits = 0;
        match needs_fix {
            None => {
                self.review_failures += 1;
                if self.review_failures >= REVIEW_FAILURES {
                    return self.fail(Cause::NoReview, format!("the review gave no report {REVIEW_FAILURES} times"));
                }
                Effect::Wait
            }
            Some(false) => {
                self.reviews += 1;
                self.state = State::Merged;
                (self.reason, self.cause) = (None, None);
                Effect::Final
            }
            Some(true) if self.accepted => {
                self.reviews += 1;
                self.fail(Cause::Reviews, format!("the review of the work that the orchestrator accepted found problems: {}", first_line(findings)))
            }
            Some(true) => {
                self.reviews += 1;
                let must = scratchcrew_plan::report::has_must_fix(findings);
                let last = self.reviews >= REVIEWS;
                if last && must && !self.handed_over {
                    // The role could not fix the findings in its rounds, so a stronger one gets them.
                    if handover.is_some_and(|h| self.hand_over(Some(h), h.by_reviews, findings)) {
                        return Effect::Wait;
                    }
                    return self.fail(Cause::Reviews, format!("a must fix remains after {REVIEWS} reviews"));
                }
                // The work of the role that took a task over gets one review. That role fixes what the
                // review found, also a must fix, and its check decides: it had no round to fix yet.
                self.settled = (chain || last) && (!must || self.handed_over);
                let note = notes.review_fix(findings);
                self.fix(note, Cause::Reviews, format!("findings remain, and no worker is left to fix them: {}", first_line(findings)))
            }
        }
    }

    /// Counts an end without a model server. False: the task had too many, so this one is a failure.
    pub fn no_service(&mut self) -> bool {
        self.service_waits += 1;
        self.service_waits <= SERVICE_WAITS
    }

    /// After a restart of `scratchcrew run`: a job whose process is gone and left no result was
    /// lost. It starts again, and it does not count as a try.
    pub fn recover(&mut self, alive: bool) {
        let Some(job) = &self.job else { return };
        if lost(job, alive) {
            if job.new_worker {
                self.tries = self.tries.saturating_sub(1);
            }
            self.job = None;
        }
    }

    /// A lost worker whose session and work tree are left goes on in that session, as the same
    /// try: its session holds what it did, and a new worker would start that work again.
    pub fn resume_lost(&mut self, session: String, worktree: PathBuf, note: String) {
        self.job = None;
        (self.session, self.worktree, self.note) = (Some(session), Some(worktree), Some(note));
        self.in_session = true;
        self.state = State::Fix;
    }

    pub fn escalation_line(&self, n: u64) -> String {
        let mut line = format!("- Task {n} ({}) is {}: {}.", self.role, self.state.name(), self.reason.clone().unwrap_or_default());
        if let Some(report) = &self.report {
            line.push_str(&format!(" Report: {}.", report.display()));
        }
        if let Some(review) = &self.review {
            line.push_str(&format!(" Last review: {}.", review.display()));
        }
        if let Some(tree) = &self.worktree {
            line.push_str(&format!(" Work tree: {}.", tree.display()));
        }
        line
    }

    /// A plan change reached this task after it was merged and reviewed: one more worker makes the
    /// change, in a new work tree from the merged work, and its change gets one review.
    pub fn reopen(&mut self, note: String) {
        (self.worktree, self.start, self.merged, self.session) = (None, None, None, None);
        (self.tries, self.check_fixes, self.check_kills, self.merge_fixes, self.review_failures, self.service_waits) = (0, 0, 0, 0, 0, 0);
        self.reviews = REVIEWS.saturating_sub(1);
        (self.in_session, self.raise, self.settled, self.accepted, self.new_tree) = (false, false, false, false, false);
        (self.reason, self.cause) = (None, None);
        self.note = Some(note);
        self.state = State::Fix;
    }

    pub fn retry(&mut self, role: Option<&str>, note: Option<&str>) {
        let mut text = String::from("The orchestrator gives this task one more try.");
        if let Some(reason) = &self.reason {
            text.push_str(&format!(" The run before ended so: {reason}."));
        }
        if self.new_tree {
            text.push_str(" The earlier change did not merge with the work of other tasks, so you start from the merged work.");
            if let Some(tree) = &self.worktree {
                text.push_str(&format!(" The earlier change is in the work tree {}.", tree.display()));
            }
            self.worktree = None;
            self.start = None;
            self.merged = None;
            self.session = None;
            self.new_tree = false;
        }
        self.refresh_tree = self.worktree.is_some();
        if let Some(earlier) = &self.note {
            text.push_str("\n\nThe last note to a worker of this task:\n\n");
            text.push_str(earlier);
        }
        if let Some(note) = note {
            text.push_str("\n\nThe orchestrator adds:\n\n");
            text.push_str(note);
        }
        match role {
            Some(role) => {
                self.role = role.into();
                self.raise = false;
            }
            None => self.raise = true,
        }
        self.tries = 0;
        (self.check_fixes, self.check_kills) = (0, 0);
        self.accepted = false;
        self.reviews = 0;
        (self.review_failures, self.service_waits) = (0, 0);
        self.in_session = false;
        (self.reason, self.cause) = (None, None);
        self.note = Some(text);
        self.state = if self.ever_merged { State::Fix } else { State::Running };
    }
}

fn first_line(text: &str) -> &str {
    text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default()
}

/// True if each dependency of a task is merged, and each task that its worker waits for. A
/// dependency does not have to be reviewed first: its review runs next to its dependents, and a
/// fix of it reaches them at their merge. A task that waits for `reviewed` dependencies starts
/// only when each one is merged and its review is done.
pub fn ready(task: &PlanTask, tasks: &BTreeMap<u64, Task>, reviewed: bool) -> bool {
    let waits = tasks.get(&task.number).map(|t| t.waits_for.as_slice()).unwrap_or_default();
    let merged = |d: &u64| tasks.get(d).is_some_and(|t| t.ever_merged);
    let done = |d: &u64| tasks.get(d).is_some_and(|t| if reviewed { t.state == State::Merged } else { t.ever_merged });
    task.depends.iter().all(done) && waits.iter().all(merged)
}

/// The dependencies of a task that are merged and whose review is not done yet.
pub(crate) fn in_review(task: &PlanTask, tasks: &BTreeMap<u64, Task>) -> Vec<u64> {
    task.depends.iter().copied().filter(|d| tasks.get(d).is_some_and(|t| t.ever_merged && t.state != State::Merged)).collect()
}

/// The state of a run, kept in `PLAN.run/state.json`.
#[derive(Serialize, Deserialize, Debug, Default, PartialEq)]
#[serde(default)]
pub struct RunState {
    pub plan: PathBuf,
    pub started: f64,
    pub tasks: BTreeMap<u64, Task>,
    pub said: BTreeSet<String>,
    pub next: u64,
    pub escalations: u64,
    /// The answers of the run to the decisions that `scratchcrew run --resume` handed over, oldest first.
    /// `scratchcrew wait` returns when a new one comes.
    pub answers: Vec<String>,
    /// The lines that ask the orchestrator to look into something, oldest first: a work session that
    /// ran past twice the usual time of its task, or an answer of the planner that changes a merged
    /// task. `scratchcrew wait` returns when a new one comes.
    pub looks: Vec<String>,
    /// The workers that have their line in `looks`, so that each gets one.
    pub looked: BTreeSet<String>,
    /// The check of the whole project that runs after the check of each task, from --project-check.
    pub project_check: Option<String>,
    /// How many answers of the planner the run has looked at for changes of tasks. None before
    /// its first look, which starts at the answers that are there.
    pub plan_answers_seen: Option<usize>,
    /// The plan changes that no worker has read yet: the task and the number of the answer. A
    /// change waits here while its task is checked or reviewed, as no worker of it runs then.
    pub plan_changes_pending: Vec<(u64, u64)>,
    /// The endpoints that refused a worker for reasons of the account, by name. No job of a role on
    /// such an endpoint starts until the orchestrator decides with `--endpoint-ok`.
    pub refused: BTreeMap<String, Refusal>,
}

/// A refusal of an endpoint for reasons of the account: what the server said, and the job that got it.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Refusal {
    pub task: u64,
    pub role: String,
    pub http_status: Option<u16>,
    pub message: String,
}

impl Refusal {
    /// The escalation of the refused `endpoint`, after "the" or "The".
    pub fn text(&self, endpoint: &str) -> String {
        let status = self.http_status.map(|s| format!(", with HTTP {s}")).unwrap_or_default();
        format!(
            "endpoint {endpoint} refused a worker of task {} ({}) for reasons of the account{status}: {}. The jobs of the roles on it wait, and the other roles go on. Fix the key, the credit or the plan of the endpoint, then decide with --endpoint-ok {endpoint}.",
            self.task,
            self.role,
            self.message.trim().trim_end_matches('.')
        )
    }
}

impl RunState {
    /// The state of task `n`. The run makes a state for each task of the plan before it starts a job.
    pub fn of(&self, n: u64) -> &Task {
        self.tasks.get(&n).expect("each task of the plan has a state, made in prepare")
    }

    /// A line for each refused endpoint, for the lists of escalations.
    pub fn refusal_lines(&self) -> Vec<String> {
        self.refused.iter().map(|(endpoint, refusal)| format!("- The {}", refusal.text(endpoint))).collect()
    }

    pub fn load(path: &Path) -> Result<RunState> {
        let text = std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
        serde_json::from_str(&text).with_context(|| format!("{} is not a state of scratchcrew run", path.display()))
    }

    /// Write the state to a new file and move it into place, so that a crash leaves the old one.
    pub fn save(&self, path: &Path) -> Result<()> {
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

pub mod notes;
#[cfg(test)]
mod properties;
#[cfg(test)]
mod tests;
