//! The states of the tasks of a run, and the steps between them. Nothing here starts a
//! process or touches git, so each step can be tested alone.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::plan::PlanTask;

/// Workers for one task. The second one gets `RETRY=1`.
pub const WORKERS: u32 = 2;
/// Reviews of one task. A must fix after the last one is an escalation.
pub const REVIEWS: u32 = 2;
/// Fixes of a failed check in the session of one worker.
pub const CHECK_FIXES: u32 = 2;
/// Rounds in which the session of a worker resolves a conflict with the work of other tasks.
pub const MERGE_FIXES: u32 = 2;
/// Reviews without a report before it is an escalation.
pub const REVIEW_FAILURES: u32 = 2;
/// Workers and reviews of one task that may end without a model server before such an end counts as
/// a failure of the task. `service` sets the pause between them.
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
        matches!(self, Cause::CheckFailed | Cause::CheckWrong)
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
    /// Workers and reviews of the task that ended without a model server.
    #[serde(default)]
    pub service_waits: u32,
    pub job: Option<Job>,
    pub seconds: f64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    Wait,
    Merge,
    Escalate,
    /// The task is merged and reviewed. Its work tree can go.
    Final,
}

#[derive(Debug, Default)]
pub struct Ended {
    pub ok: bool,
    pub done: bool,
    pub blocked: bool,
    pub why: String,
    pub check_wrong: Option<String>,
    pub at_limit: bool,
    /// The harness of the worker got no answer of the model server in all its tries.
    pub no_service: bool,
    /// The job was a new worker, which counted as a try of the task when it started.
    pub new_worker: bool,
    /// The tasks whose merge the blocked worker waits for, from its report. Only tasks that exist
    /// and do not wait for this one.
    pub waits_for: Vec<u64>,
}

/// The exit status of a worker that the hard limit of the user stopped, as `timeout` gives it.
pub const AT_LIMIT: i32 = 124;

impl Task {
    pub fn new(role: &str) -> Task {
        Task { role: role.into(), ..Task::default() }
    }

    fn fail(&mut self, cause: Cause, reason: String) -> Effect {
        self.state = State::Failed;
        (self.cause, self.reason) = (Some(cause), Some(reason));
        Effect::Escalate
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
        if self.session.is_none() {
            return self.new_worker(note, cause, reason);
        }
        self.state = State::Fix;
        self.in_session = true;
        self.note = Some(note);
        Effect::Wait
    }

    pub fn worker_ended(&mut self, end: &Ended, has_check: bool) -> Effect {
        self.job = None;
        self.check_wrong = end.check_wrong.clone();
        // A complete change that builds only with the code of other tasks waits for their merge,
        // once. Then their code comes into its work tree, and its check runs. See `ready`.
        if end.blocked && end.check_wrong.is_none() && !end.waits_for.is_empty() && self.waits_for.is_empty() && has_check && self.worktree.is_some() {
            self.state = State::Waiting;
            self.waits_for = end.waits_for.clone();
            self.base_moved = end.waits_for.first().copied();
            return Effect::Wait;
        }
        if end.blocked {
            self.state = State::Blocked;
            (self.cause, self.reason) = match &end.check_wrong {
                Some(why) => (Some(Cause::CheckWrong), Some(format!("the report says blocked, because the worker says that the check is wrong: {why}"))),
                None => (Some(Cause::Blocked), Some(format!("the report says blocked: {}", end.why))),
            };
            return Effect::Escalate;
        }
        // No model server is no fault of the task, so the step repeats and does not count. With a
        // session, the same worker goes on.
        if end.no_service && self.no_service() {
            if end.new_worker {
                self.tries = self.tries.saturating_sub(1);
            }
            let goes_on = self.session.is_some() && self.worktree.is_some();
            self.state = if goes_on || self.ever_merged { State::Fix } else { State::Running };
            self.in_session = goes_on;
            if goes_on {
                self.note = Some("The model server gave no answer for a while, and that stopped your work. Your session and your work tree hold all of it. Go on with your task from where you are, with the same report at the end.".into());
            }
            return Effect::Wait;
        }
        // A hard limit that the user set stopped the worker in the middle of its work. Its session
        // holds the work, so it goes on there once, not in a new worker.
        if end.at_limit && self.session.is_some() && self.worktree.is_some() && self.limit_resumes == 0 {
            self.limit_resumes += 1;
            self.state = State::Fix;
            self.in_session = true;
            self.note = Some("The time limit that the user set for one call stopped your work. Your session and your work tree hold all of it. Go on with your task from where you are, with the same care as before.".into());
            return Effect::Wait;
        }
        if !(end.ok && end.done) {
            let mut note = format!(
                "An earlier worker of this task ended before it finished: {}. Its work is in your work tree. Check the state of the work first, then finish the task.",
                end.why
            );
            if let Some(earlier) = &self.note {
                note.push_str("\n\nThe earlier worker had to do this too:\n\n");
                note.push_str(earlier);
            }
            return self.new_worker(note, Cause::Unfinished, format!("{WORKERS} workers did not finish it. The last one: {}", end.why));
        }
        self.note = None;
        if has_check {
            self.state = State::Checking;
            Effect::Wait
        } else {
            Effect::Merge
        }
    }

    /// The check of the task ended. `stopped` holds the minutes after which the harness stopped it.
    pub fn check_ended(&mut self, passed: bool, stopped: Option<u64>, command: &str, output: &str) -> Effect {
        self.job = None;
        if passed {
            self.check_wrong = None;
            return Effect::Merge;
        }
        // A worker that explains why the check is wrong gets no more rounds against it. The
        // orchestrator decides, for example with a new check (--set-check) or with --done.
        if let Some(why) = self.check_wrong.take() {
            self.state = State::Blocked;
            (self.cause, self.reason) = (Some(Cause::CheckWrong), Some(format!("the check `{command}` fails, and the worker says that the check is wrong: {why}")));
            return Effect::Escalate;
        }
        let merged = if self.merged_work {
            " The check ran on your change together with the work that other tasks merged while you worked, as the merge of your change will give it. If it fails in their code, your change does not fit their work: change yours, not theirs."
        } else {
            ""
        };
        let ending = match stopped {
            Some(minutes) => format!(
                "it ran longer than {minutes} minutes, so the harness stopped it. A command that waits for a thing that never comes keeps a check from ending: a server, a container, input, or a tool that repeats a call that is refused"
            ),
            None => "it did not end with exit status 0".to_string(),
        };
        let note = format!(
            "The check of your task failed. The harness ran `{command}` in your work tree, and {ending}.{merged} Its last lines:\n\n```text\n{output}\n```\n\nFix the cause. Run the check again. Then write your full report again, in the form of your role, and start it with the Status line."
        );
        let reason = match stopped {
            Some(minutes) => format!("the check `{command}` ran longer than {minutes} minutes after {WORKERS} workers"),
            None => format!("the check `{command}` fails after {WORKERS} workers"),
        };
        if self.session.is_some() && self.check_fixes < CHECK_FIXES {
            self.check_fixes += 1;
            return self.fix(note, Cause::CheckFailed, reason);
        }
        self.new_worker(note, Cause::CheckFailed, reason)
    }

    pub fn can_resolve(&self) -> bool {
        self.session.is_some() && self.worktree.is_some() && self.merge_fixes < MERGE_FIXES
    }

    /// The harness merged the current state `theirs` into the work tree. Its worker resolves
    /// the conflict markers in `files`, in its session. The next merge starts from `theirs`.
    pub fn resolve(&mut self, theirs: String, files: Vec<String>) -> Effect {
        self.merge_fixes += 1;
        self.start = Some(theirs);
        self.merged = None;
        if files.is_empty() {
            return Effect::Merge;
        }
        let note = format!(
            "Other tasks changed the same files as your task, and they were merged first. The harness merged their work into \
             your work tree. These files now hold conflict markers (lines that start with <<<<<<<, ======= and >>>>>>>): {}.\n\n\
             Resolve each conflict so that your change and theirs both hold, as the plan says. Keep the names and signatures of \
             the other tasks. Remove every marker. Do not run git commands that change the repository. Run the checks of your \
             task again. Then write your full report again, in the form of your role, and start it with the Status line.",
            files.join(", ")
        );
        let reason = format!("the conflict in {} remains after {MERGE_FIXES} rounds", files.join(", "));
        self.conflicts = files;
        self.fix(note, Cause::Merge, reason)
    }

    /// The change of a task that this one builds on was merged into its work tree before its
    /// check. Without a conflict the check goes on. With one, the worker resolves it in its
    /// session, with `note`, which says that the other change wins.
    pub fn base_merged(&mut self, theirs: String, files: Vec<String>, note: String) -> Effect {
        self.start = Some(theirs);
        self.merged = None;
        self.base_moved = None;
        if files.is_empty() {
            return Effect::Wait;
        }
        let note = format!(
            "{note}\n\nThese files now hold conflict markers (lines that start with <<<<<<<, ======= and >>>>>>>): {}. Remove every marker. Do not run git commands that change the repository. Run the checks of your task again. Then write your full report again, in the form of your role, and start it with the Status line.",
            files.join(", ")
        );
        let reason = format!("the conflict with the fixed task it builds on remains in {}", files.join(", "));
        self.conflicts = files;
        self.fix(note, Cause::Merge, reason)
    }

    pub fn markers_left(&mut self, files: Vec<String>) -> Effect {
        if !self.can_resolve() {
            self.new_tree = true;
            return self.fail(Cause::Merge, format!("conflict markers remain in {}", files.join(", ")));
        }
        self.merge_fixes += 1;
        let note = format!(
            "Conflict markers remain in {}. Resolve each conflict so that both changes hold, and remove every marker. Run the \
             checks of your task again. Then write your full report again, in the form of your role, and start it with the \
             Status line.",
            files.join(", ")
        );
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
    /// fix. After the last review, only a must fix is an escalation: the worker fixes the other
    /// findings, and its check decides.
    pub fn review_ended(&mut self, needs_fix: Option<bool>, findings: &str, chain: bool) -> Effect {
        self.job = None;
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
                let must = crate::report::has_must_fix(findings);
                let last = self.reviews >= REVIEWS;
                if last && must {
                    return self.fail(Cause::Reviews, format!("a must fix remains after {REVIEWS} reviews"));
                }
                self.settled = (chain || last) && !must;
                let note = format!(
                    "A task-reviewer checked the change of this task and found the problems below. The change is merged already, and other tasks may build on it. So keep the names and signatures that the plan fixes. Fix each `must fix` and `should fix` finding. If you think that a finding is wrong, say why in your report. Run the checks of your task again. Then write your full report again, in the form of your role, and start it with the Status line.\n\n{findings}"
                );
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
        let ended_with_result = job.result.as_ref().is_some_and(|r| r.exists());
        if job.kind == Kind::Check || (!alive && !ended_with_result) {
            if job.new_worker {
                self.tries = self.tries.saturating_sub(1);
            }
            self.job = None;
        }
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
        self.check_fixes = 0;
        self.accepted = false;
        self.reviews = 0;
        self.review_failures = 0;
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
/// dependency that blocks, such as the base, does not have to be reviewed first: its review runs
/// next to its dependents, and a fix of it reaches them at their merge.
pub fn ready(task: &PlanTask, tasks: &BTreeMap<u64, Task>) -> bool {
    let waits = tasks.get(&task.number).map(|t| t.waits_for.as_slice()).unwrap_or_default();
    task.depends.iter().chain(waits).all(|d| tasks.get(d).is_some_and(|t| t.ever_merged))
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
    /// The work sessions that ran past twice the timebox of their task, oldest first, each as the line
    /// that asks the orchestrator to look into it. `scratchcrew wait` returns when a new one comes.
    pub looks: Vec<String>,
    /// The workers that have their line in `looks`, so that each gets one.
    pub looked: BTreeSet<String>,
    /// The check of the whole project that runs after the check of each task, from --project-check.
    pub project_check: Option<String>,
}

impl RunState {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worker_at_the_hard_limit_goes_on_in_its_session_once() {
        let mut task = Task { session: Some("s".into()), worktree: Some("/w".into()), ..Task::new("coder") };
        let stopped = Ended { at_limit: true, why: "the hard limit".into(), ..Ended::default() };
        assert_eq!(task.worker_ended(&stopped, true), Effect::Wait);
        assert_eq!((task.state, task.in_session, task.tries), (State::Fix, true, 0), "the same session, no new worker");
        assert!(task.note.as_deref().is_some_and(|n| n.contains("Go on with your task") && !n.contains("hurry")));
        assert_eq!(task.worker_ended(&stopped, true), Effect::Wait);
        assert_eq!((task.state, task.in_session), (State::Running, false));
        let mut without = Task::new("coder");
        without.worker_ended(&stopped, true);
        assert!(!without.in_session, "without a session, a new worker");
    }

    #[test]
    fn a_worker_without_a_model_server_repeats_its_step_and_does_not_count() {
        let gone = |new_worker| Ended { no_service: true, new_worker, why: "the worker ended with status 4".into(), ..Ended::default() };
        // A new worker that never got an answer: a new worker again, and the try is given back.
        let mut fresh = Task { tries: 1, ..Task::new("coder") };
        assert_eq!(fresh.worker_ended(&gone(true), true), Effect::Wait);
        assert_eq!((fresh.state, fresh.in_session, fresh.tries, fresh.note.clone()), (State::Running, false, 0, None));
        // A worker with a session goes on in it.
        let mut worked = Task { session: Some("s".into()), worktree: Some("/w".into()), tries: 1, ..Task::new("coder") };
        assert_eq!(worked.worker_ended(&gone(true), true), Effect::Wait);
        assert_eq!((worked.state, worked.in_session, worked.tries), (State::Fix, true, 0));
        assert!(worked.note.as_deref().is_some_and(|n| n.contains("The model server gave no answer")));
        // A fix in the session of the worker was no new worker, so no try is given back.
        worked.tries = 1;
        assert_eq!(worked.worker_ended(&gone(false), true), Effect::Wait);
        assert_eq!((worked.state, worked.tries, worked.service_waits), (State::Fix, 1, 2));
        // After the most such ends, the next one counts like any other failure.
        let mut long = Task { tries: WORKERS, service_waits: SERVICE_WAITS, ..Task::new("coder") };
        assert_eq!(long.worker_ended(&gone(true), true), Effect::Escalate);
        assert_eq!(long.state, State::Failed);
    }

    #[test]
    fn a_blocked_change_that_needs_another_task_waits_for_its_merge_once() {
        let waits = || Ended { ok: true, blocked: true, why: "its report says blocked".into(), waits_for: vec![4], ..Ended::default() };
        let worked = || Task { session: Some("s".into()), worktree: Some("/w".into()), tries: 1, ..Task::new("coder") };
        let mut task = worked();
        assert_eq!(task.worker_ended(&waits(), true), Effect::Wait);
        assert_eq!((task.state, task.waits_for.clone(), task.base_moved), (State::Waiting, vec![4], Some(4)));
        let plan = crate::plan::parse_plan("## Task 1: Base\n\nDepends on: none\n\n## Task 4: Four\n\nDepends on: 1\n\n## Task 7: Seven\n\nDepends on: 1\n");
        let mut tasks = BTreeMap::from([(1, Task { ever_merged: true, ..Task::default() }), (4, Task::default()), (7, task.clone())]);
        assert!(!ready(&plan[2], &tasks));
        tasks.get_mut(&4).unwrap().ever_merged = true;
        assert!(ready(&plan[2], &tasks));
        task.state = State::Checking;
        assert_eq!(task.worker_ended(&waits(), true), Effect::Escalate);
        assert_eq!(task.cause, Some(Cause::Blocked));
        for (mut task, has_check, wrong) in [(Task::new("coder"), true, None), (worked(), false, None), (worked(), true, Some("the check reads a file of no task".to_string()))] {
            assert_eq!(task.worker_ended(&Ended { check_wrong: wrong, ..waits() }, has_check), Effect::Escalate);
        }
    }

    #[test]
    fn each_escalation_names_its_cause() {
        let mut blocked = Task::new("coder");
        blocked.worker_ended(&Ended { ok: true, blocked: true, why: "no schema".into(), ..Ended::default() }, true);
        assert_eq!(blocked.cause, Some(Cause::Blocked));
        let mut wrong = Task::new("coder");
        wrong.worker_ended(&Ended { ok: true, blocked: true, check_wrong: Some("the spec asks for it".into()), ..Ended::default() }, true);
        assert_eq!(wrong.cause, Some(Cause::CheckWrong));
        let mut unfinished = Task { tries: WORKERS, ..Task::new("coder") };
        unfinished.worker_ended(&Ended { ok: true, done: false, why: "no report".into(), ..Ended::default() }, true);
        assert_eq!(unfinished.cause, Some(Cause::Unfinished));
        let mut failing = Task { tries: WORKERS, check_fixes: CHECK_FIXES, session: Some("s".into()), ..Task::new("coder") };
        failing.check_ended(false, None, "make test", "1 failed");
        assert_eq!(failing.cause, Some(Cause::CheckFailed));
        let mut reviewed = Task { reviews: REVIEWS - 1, ..Task::new("coder") };
        reviewed.review_ended(Some(true), "must fix: x", false);
        assert_eq!(reviewed.cause, Some(Cause::Reviews));
        let mut conflict = Task::new("coder");
        conflict.merge_ended(Err("a.kt".into()), true);
        assert_eq!(conflict.cause, Some(Cause::Merge));
        assert!(Cause::CheckFailed.at_check() && Cause::CheckWrong.at_check());
        assert!(!Cause::Blocked.at_check() && !Cause::Unfinished.at_check() && !Cause::Reviews.at_check());
        reviewed.review_ended(Some(false), "", false);
        assert_eq!((reviewed.cause, reviewed.reason.clone()), (None, None), "a task that ships has no cause");
    }

    #[test]
    fn a_failed_check_on_the_merged_work_tells_the_worker_to_fit_its_change_to_it() {
        let mut alone = Task { session: Some("s".into()), ..Task::new("coder") };
        alone.worker_ended(&done(), true);
        alone.check_ended(false, None, "make test", "1 failed");
        assert!(!alone.note.as_deref().unwrap_or_default().contains("merged while you worked"), "{:?}", alone.note);
        let mut together = Task { session: Some("s".into()), merged_work: true, ..Task::new("coder") };
        together.worker_ended(&done(), true);
        assert_eq!(together.check_ended(false, None, "make test", "PollingService.kt: unresolved reference"), Effect::Wait);
        let note = together.note.clone().unwrap_or_default();
        assert!(note.contains("merged while you worked") && note.contains("change yours, not theirs") && note.contains("unresolved reference"), "{note}");
    }

    #[test]
    fn a_check_that_the_harness_stopped_tells_the_worker_that_it_ran_too_long() {
        // A check that waits on a container, a server or input shows only its last output, which
        // says nothing of the wait. The worker of the fix, a new worker and the escalation each
        // learn that the time ran out.
        let mut fix = Task { session: Some("s".into()), ..Task::new("coder") };
        fix.worker_ended(&done(), true);
        assert_eq!(fix.check_ended(false, Some(30), "./gradlew prepareDev", "> Task :prepareDev"), Effect::Wait);
        let note = fix.note.clone().unwrap_or_default();
        assert!(note.contains("ran longer than 30 minutes") && note.contains("waits") && note.contains("> Task :prepareDev"), "{note}");
        assert!(!note.contains("did not end with exit status 0"), "{note}");
        let mut retry = Task { check_fixes: CHECK_FIXES, session: Some("s".into()), ..Task::new("coder") };
        retry.worker_ended(&done(), true);
        retry.check_ended(false, Some(30), "make e2e", "waiting for port 8080");
        assert!(retry.note.as_deref().is_some_and(|n| n.contains("ran longer than 30 minutes")), "{:?}", retry.note);
        let mut last = Task { tries: WORKERS, check_fixes: CHECK_FIXES, session: Some("s".into()), ..Task::new("coder") };
        assert_eq!(last.check_ended(false, Some(30), "make e2e", ""), Effect::Escalate);
        assert!(last.reason.as_deref().is_some_and(|r| r.contains("ran longer than 30 minutes")), "{:?}", last.reason);
    }

    #[test]
    fn a_check_that_the_worker_calls_wrong_goes_to_the_orchestrator_at_once() {
        let mut task = Task { session: Some("s".into()), ..Task::new("coder") };
        let says = Ended { ok: true, done: true, check_wrong: Some("it forbids a default that the spec asks for".into()), ..Ended::default() };
        assert_eq!(task.worker_ended(&says, true), Effect::Wait);
        assert_eq!(task.check_ended(false, None, "! grep -r X src", "src/a.kt: X"), Effect::Escalate);
        assert_eq!(task.state, State::Blocked);
        assert!(task.reason.as_deref().is_some_and(|r| r.contains("says that the check is wrong") && r.contains("! grep -r X src")));
        let mut plain = Task { session: Some("s".into()), ..Task::new("coder") };
        plain.worker_ended(&done(), true);
        assert_eq!(plain.check_ended(false, None, "make test", "1 failed"), Effect::Wait);
        assert_eq!(plain.state, State::Fix);
        assert!(plain.note.as_deref().is_some_and(|n| n.contains("did not end with exit status 0")), "{:?}", plain.note);
        let mut blocked = Task::new("coder");
        let stops = Ended { ok: true, blocked: true, why: "its report says blocked".into(), check_wrong: Some("the spec asks for the word".into()), ..Ended::default() };
        assert_eq!(blocked.worker_ended(&stops, true), Effect::Escalate);
        assert!(blocked.reason.as_deref().is_some_and(|r| r.contains("the check is wrong: the spec asks for the word")), "{:?}", blocked.reason);
    }

    #[test]
    fn a_conflict_goes_to_the_session_of_its_worker_twice_then_fails() {
        let mut task = Task::new("coder");
        (task.session, task.worktree) = (Some("s".into()), Some("/w".into()));
        assert!(task.can_resolve());
        assert_eq!(task.resolve("c1".into(), vec!["a.kt".into()]), Effect::Wait);
        assert_eq!((task.state, task.in_session, task.start.as_deref(), task.merged.clone()), (State::Fix, true, Some("c1"), None));
        assert!(task.note.as_deref().is_some_and(|n| n.contains("a.kt") && n.contains("conflict markers")));
        assert_eq!(task.markers_left(vec!["a.kt".into()]), Effect::Wait, "a second round for markers that remain");
        assert!(!task.can_resolve());
        assert_eq!(task.markers_left(vec!["a.kt".into()]), Effect::Escalate);
        assert_eq!(task.state, State::Failed);

        let mut clean = Task::new("coder");
        (clean.session, clean.worktree) = (Some("s".into()), Some("/w".into()));
        assert_eq!(clean.resolve("c2".into(), vec![]), Effect::Merge, "a merge without markers needs no worker");
        assert!(!Task::new("coder").can_resolve(), "without a session a new worker starts in a new work tree");
    }

    fn done() -> Ended {
        Ended { ok: true, done: true, ..Ended::default() }
    }

    fn failed(why: &str) -> Ended {
        Ended { ok: false, why: why.into(), ..Ended::default() }
    }

    #[test]
    fn a_task_goes_from_its_worker_to_the_merge_and_the_review() {
        let mut task = Task::new("coder");
        task.state = State::Running;
        task.tries = 1;
        assert_eq!(task.worker_ended(&done(), true), Effect::Wait);
        assert_eq!(task.state, State::Checking);
        assert_eq!(task.check_ended(true, None, "make test", ""), Effect::Merge);
        assert_eq!(task.merge_ended(Ok("c1".into()), true), Effect::Wait);
        assert_eq!((task.state, task.ever_merged, task.merged.as_deref()), (State::Reviewing, true, Some("c1")));
        assert_eq!(task.review_ended(Some(false), "", false), Effect::Final);
        assert_eq!(task.state, State::Merged);
        let mut plain = Task::new("coder");
        assert_eq!(plain.worker_ended(&done(), false), Effect::Merge, "a task without a check merges at once");
    }

    #[test]
    fn a_review_with_findings_goes_back_to_the_session_then_escalates() {
        let mut task = Task { state: State::Reviewing, ever_merged: true, session: Some("s".into()), tries: 1, ..Task::new("coder") };
        assert_eq!(task.review_ended(Some(true), "1. must fix: the count is wrong.", false), Effect::Wait);
        assert_eq!((task.state, task.in_session), (State::Fix, true));
        assert!(task.note.as_deref().unwrap().contains("the count is wrong"));
        assert_eq!(task.worker_ended(&done(), false), Effect::Merge);
        assert_eq!(task.merge_ended(Ok("c2".into()), true), Effect::Wait);
        assert_eq!(task.review_ended(Some(true), "1. must fix: still wrong.", false), Effect::Escalate);
        assert_eq!(task.state, State::Failed);
        assert!(task.reason.as_deref().unwrap().contains("a must fix remains after 2 reviews"));
    }

    #[test]
    fn after_the_last_review_only_a_must_fix_escalates() {
        let mut task = Task { state: State::Reviewing, ever_merged: true, session: Some("s".into()), tries: 1, ..Task::new("coder") };
        task.review_ended(Some(true), "1. `should fix` - the copy is not explained.", false);
        task.merge_ended(Ok("c1".into()), true);
        assert_eq!(task.state, State::Reviewing, "the first fix gets its second review");
        assert_eq!(task.review_ended(Some(true), "1. `should fix` - an assertion passes when the key is absent.", false), Effect::Wait);
        assert_eq!((task.state, task.settled), (State::Fix, true), "the worker fixes it in its session");
        assert_eq!(task.worker_ended(&done(), false), Effect::Merge);
        assert_eq!(task.merge_ended(Ok("c2".into()), true), Effect::Final, "its fix merges without a third review");
        assert_eq!(task.state, State::Merged);
    }

    #[test]
    fn a_review_of_work_that_the_orchestrator_accepted_goes_back_to_it_and_a_retry_starts_anew() {
        let accepted = || Task { state: State::Reviewing, ever_merged: true, accepted: true, session: Some("s".into()), tries: 2, ..Task::new("coder") };
        for findings in ["1. `must fix` - the compose file breaks the tests.", "1. `should fix` - a name."] {
            let mut task = accepted();
            assert_eq!(task.review_ended(Some(true), findings, false), Effect::Escalate, "{findings}");
            assert_eq!((task.state, task.cause), (State::Failed, Some(Cause::Reviews)));
            assert!(task.reason.as_deref().is_some_and(|r| r.contains("the work that the orchestrator accepted") && r.contains(findings)), "{:?}", task.reason);
        }
        let mut shipped = accepted();
        assert_eq!(shipped.review_ended(Some(false), "Verdict: ship", false), Effect::Final);
        assert_eq!(shipped.state, State::Merged);
        let mut retried = accepted();
        retried.review_ended(Some(true), "must fix: x", false);
        retried.retry(None, None);
        assert!(!retried.accepted, "a new worker's change goes through the reviews and their fixes again");
    }

    #[test]
    fn without_a_session_a_new_worker_fixes_with_retry() {
        let mut task = Task { state: State::Reviewing, ever_merged: true, tries: 1, ..Task::new("coder") };
        task.review_ended(Some(true), "must fix: x", false);
        assert_eq!((task.state, task.in_session, task.raise), (State::Fix, false, true));
        let mut last = Task { state: State::Reviewing, ever_merged: true, tries: 2, ..Task::new("coder") };
        assert_eq!(last.review_ended(Some(true), "must fix: x", false), Effect::Escalate);
    }

    #[test]
    fn a_failed_worker_gets_one_retry_and_then_escalates() {
        let mut task = Task { state: State::Running, tries: 1, ..Task::new("coder") };
        assert_eq!(task.worker_ended(&failed("status 124"), true), Effect::Wait);
        assert_eq!((task.state, task.raise), (State::Running, true));
        assert!(task.note.as_deref().unwrap().contains("status 124"));
        task.tries = 2;
        assert_eq!(task.worker_ended(&failed("status 1"), true), Effect::Escalate);
        assert!(task.reason.as_deref().unwrap().contains("2 workers did not finish it"));
        let mut blocked = Task::new("coder");
        let end = Ended { ok: true, blocked: true, why: "no schema".into(), ..Ended::default() };
        assert_eq!(blocked.worker_ended(&end, true), Effect::Escalate);
        assert_eq!(blocked.state, State::Blocked);
    }

    #[test]
    fn a_failed_check_goes_back_twice_then_to_a_new_worker() {
        let mut task = Task { state: State::Checking, session: Some("s".into()), tries: 1, ..Task::new("coder") };
        task.check_ended(false, None, "make test", "1 failed");
        assert_eq!((task.state, task.in_session, task.check_fixes), (State::Fix, true, 1));
        task.check_ended(false, None, "make test", "1 failed");
        assert_eq!(task.check_fixes, 2);
        task.check_ended(false, None, "make test", "1 failed");
        assert_eq!((task.state, task.in_session, task.raise), (State::Running, false, true));
        task.tries = 2;
        task.check_fixes = 2;
        assert_eq!(task.check_ended(false, None, "make test", "1 failed"), Effect::Escalate);
    }

    #[test]
    fn a_conflict_escalates_and_a_retry_starts_from_the_merged_work() {
        let mut task = Task { worktree: Some("/w".into()), start: Some("a".into()), tries: 1, ..Task::new("coder") };
        assert_eq!(task.merge_ended(Err("a conflict in a.txt".into()), true), Effect::Escalate);
        task.retry(Some("senior"), Some("Keep the old name."));
        assert_eq!((task.state, task.role.as_str(), task.raise, task.tries), (State::Running, "senior", false, 0));
        assert_eq!((task.worktree.clone(), task.start.clone()), (None, None));
        let note = task.note.clone().unwrap();
        assert!(note.contains("a conflict in a.txt") && note.contains("/w") && note.contains("Keep the old name."), "{note}");
    }

    #[test]
    fn a_review_without_a_report_runs_once_more() {
        let mut task = Task { state: State::Reviewing, ever_merged: true, ..Task::new("coder") };
        assert_eq!(task.review_ended(None, "", false), Effect::Wait);
        assert_eq!(task.state, State::Reviewing);
        assert_eq!(task.review_ended(None, "", false), Effect::Escalate);
    }

    #[test]
    fn without_task_reviews_a_task_is_done_when_its_merge_works() {
        let mut task = Task::new("coder");
        task.state = State::Running;
        task.tries = 1;
        assert_eq!(task.worker_ended(&done(), true), Effect::Wait);
        assert_eq!(task.check_ended(true, None, "make test", ""), Effect::Merge);
        assert_eq!(task.merge_ended(Ok("c1".into()), false), Effect::Final, "no review follows");
        assert_eq!((task.state, task.merged.as_deref()), (State::Merged, Some("c1")));
        let mut conflict = Task::new("coder");
        conflict.tries = 1;
        assert_ne!(conflict.merge_ended(Err("a conflict in a.kt".into()), false), Effect::Final);
        assert_ne!(conflict.state, State::Merged);
    }

    #[test]
    fn dependents_start_when_their_dependencies_are_merged_also_before_a_review() {
        let plan = |number, depends: Vec<u64>| PlanTask { number, depends, ..PlanTask::default() };
        let (base, part, join) = (plan(1, vec![]), plan(2, vec![1]), plan(4, vec![2, 3]));
        let mut tasks = BTreeMap::new();
        tasks.insert(1, Task { state: State::Running, ..Task::default() });
        tasks.insert(2, Task { state: State::Waiting, ..Task::default() });
        tasks.insert(3, Task { state: State::Running, ..Task::default() });
        assert!(ready(&base, &tasks));
        assert!(!ready(&part, &tasks), "the base is not merged yet");
        tasks.insert(1, Task { state: State::Reviewing, ever_merged: true, ..Task::default() });
        assert!(ready(&part, &tasks), "the review of the base runs next to the parts");
        tasks.insert(2, Task { state: State::Reviewing, ever_merged: true, ..Task::default() });
        assert!(!ready(&join, &tasks), "task 3 is not merged yet");
        tasks.insert(3, Task { state: State::Fix, ever_merged: true, ..Task::default() });
        assert!(ready(&join, &tasks));
    }

    #[test]
    fn a_fixed_base_goes_into_the_work_of_a_task_and_wins_a_conflict() {
        let checking = || Task { state: State::Checking, session: Some("s".into()), worktree: Some("/w".into()), tries: 1, base_moved: Some(1), ..Task::new("coder") };
        let mut clean = checking();
        assert_eq!(clean.base_merged("c".into(), Vec::new(), "the base wins".into()), Effect::Wait);
        assert_eq!((clean.state, clean.base_moved, clean.start.as_deref()), (State::Checking, None, Some("c")), "the check runs on the merged work");
        let mut conflict = checking();
        conflict.base_merged("c".into(), vec!["a.kt".into()], "Task 1 changed after its review. Its change takes priority.".into());
        assert_eq!((conflict.state, conflict.in_session), (State::Fix, true), "the worker resolves it in its session");
        let note = conflict.note.as_deref().unwrap_or_default();
        assert!(note.starts_with("Task 1 changed after its review. Its change takes priority.") && note.contains("a.kt"), "{note}");
    }

    #[test]
    fn a_chain_task_gets_a_second_review_only_for_a_must_fix() {
        let reviewed = || Task { state: State::Reviewing, ever_merged: true, session: Some("s".into()), worktree: Some("/w".into()), tries: 1, ..Task::new("senior") };
        let mut settled = reviewed();
        assert_eq!(settled.review_ended(Some(true), "1. `should fix` - a name is unclear.", true), Effect::Wait);
        assert!(settled.settled && settled.in_session, "the worker fixes it in its session");
        assert_eq!(settled.merge_ended(Ok("c".into()), true), Effect::Final, "its fix merges without another review");
        assert_eq!(settled.state, State::Merged);
        let mut must = reviewed();
        must.review_ended(Some(true), "1. **must fix** - the build breaks.", true);
        assert_eq!(must.merge_ended(Ok("c".into()), true), Effect::Wait);
        assert_eq!(must.state, State::Reviewing, "a must fix gets its second review");
        let mut part = reviewed();
        part.review_ended(Some(true), "1. `should fix` - a name is unclear.", false);
        part.merge_ended(Ok("c".into()), true);
        assert_eq!(part.state, State::Reviewing, "a task outside the chain keeps its second review");
    }

    #[test]
    fn a_saved_state_resumes_and_lost_jobs_start_again() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-run-state-{}", crate::config::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let job = |kind, result: Option<PathBuf>, new_worker| Job {
            kind,
            pid: 1,
            ticks: None,
            started: 0.0,
            worker: Some("w-1".into()),
            out: dir.join("out"),
            err: dir.join("err"),
            result,
            new_worker,
            stopped: false,
        };
        std::fs::write(dir.join("ended.json"), "{}").unwrap();
        let mut state = RunState { plan: "/p/plan.md".into(), next: 7, ..RunState::default() };
        state.tasks.insert(1, Task { state: State::Merged, ever_merged: true, ..Task::new("senior") });
        state.tasks.insert(2, Task { state: State::Running, tries: 1, job: Some(job(Kind::Work, Some(dir.join("lost.json")), true)), ..Task::new("coder") });
        state.tasks.insert(3, Task { state: State::Running, tries: 1, job: Some(job(Kind::Work, Some(dir.join("ended.json")), true)), ..Task::new("coder") });
        state.tasks.insert(4, Task { state: State::Checking, job: Some(job(Kind::Check, None, false)), ..Task::new("coder") });
        state.tasks.insert(5, Task { state: State::Reviewing, job: Some(job(Kind::Review, None, false)), ..Task::new("coder") });
        let file = dir.join("state.json");
        state.save(&file).unwrap();
        let mut loaded = RunState::load(&file).unwrap();
        assert_eq!(loaded, state);
        for (n, task) in loaded.tasks.iter_mut() {
            task.recover(*n == 5);
        }
        let t = &loaded.tasks;
        assert_eq!((t[&2].job.is_none(), t[&2].tries), (true, 0), "a lost worker starts again and does not count");
        assert!(t[&3].job.is_some(), "a worker that ended while the run was down gives its result");
        assert!(t[&4].job.is_none(), "a check runs again");
        assert!(t[&5].job.is_some(), "a review that still runs is watched again");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
