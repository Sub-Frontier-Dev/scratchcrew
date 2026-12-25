//! REVIEW=1: the review of the change of a worker that writes, so that the caller gets a reviewed
//! change. A task-reviewer reads the change in a copy, and the same session of the worker fixes each
//! finding. After the last review, the findings that remain go to the caller.

use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

use super::Worker;
use super::check_end::CheckEnd;
use super::turns::Session;
use crate::events::Event;
use crate::review_task::{self, OfWorker};
use scratchcrew_base::prompts::note;
use scratchcrew_plan::report::{self, Verdict};

const ROUNDS: u32 = 2;

/// How the reviews ended: how many ran, and the last one. None: it gave no report.
pub(super) struct Reviewed {
    pub rounds: u32,
    pub last: Option<String>,
}

pub(super) fn run(worker: &Worker, session: &mut Session) -> Result<Option<Reviewed>> {
    let due = worker.settings.review && worker.place.keeps_change() && session.status == 0 && session.id.is_some() && report::report_done(&session.report);
    if !due {
        return Ok(None);
    }
    let mut last: Option<String> = None;
    // The check runs once, on the change that the first review reads.
    let mut check = check(worker);
    for round in 1..=ROUNDS {
        let review = match review(worker, &session.report, (last.as_deref(), check.take()), round) {
            Ok(review) => review,
            Err(error) => {
                eprintln!("review {round} of the {} worker failed: {error:#}", worker.role());
                return Ok(Some(Reviewed { rounds: round, last: None }));
            }
        };
        let verdict = if report::needs_fix(&review) { Verdict::FixFirst } else { Verdict::Ship };
        worker.event(Event::Review { id: Some(worker.id.clone()), task_no: None, round, verdict: Some(verdict.name().into()), reviewer: None });
        let done = verdict == Verdict::Ship || round == ROUNDS || !fixed(worker, session, &review)?;
        last = Some(review);
        if done {
            return Ok(Some(Reviewed { rounds: round, last }));
        }
    }
    Ok(Some(Reviewed { rounds: ROUNDS, last }))
}

/// Sends the findings to the worker. False: it gave no new report, so its earlier one stays.
fn fixed(worker: &Worker, session: &mut Session, review: &str) -> Result<bool> {
    let before = session.report.clone();
    let message = note(&worker.worker_dir, "review-fix", report::without_worktree_line(review))?;
    if session.go_on(&message)? && report::has_status(&session.report) {
        return Ok(true);
    }
    eprintln!("the {} worker gave no new report after the review, so its earlier report stays", worker.role());
    session.keep(before);
    Ok(false)
}

/// The `Check` of the task, run in the work tree of the worker as `scratchcrew run` runs it, so that
/// the reviewer reads its result and does not run tests. None if the task names no check. A check
/// that cannot run says so in its result, and the review goes on.
fn check(worker: &Worker) -> Option<review_task::Check> {
    let text = match std::fs::read_to_string(&worker.task) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("warning: no check before the review, as {} cannot be read: {error}", worker.task.display());
            return None;
        }
    };
    let command = scratchcrew_plan::plan::check_of_task(&text).given()?.to_string();
    eprintln!("the harness runs the check of the task before the review: {command}");
    let seconds = super::shell::CHECK_MINUTES * 60;
    let (status, output) = match super::shell::limited(worker.role(), (&worker.repo, &worker.work), &command, seconds) {
        Ok(done) => done,
        Err(error) => {
            eprintln!("warning: the check of the task did not run: {error:#}");
            return Some(review_task::Check::new(command, &format!("{error:#}"), review_task::Ended::NoVerdict));
        }
    };
    let stopped = (status.code() == Some(super::shell::TIME_OVER)).then_some(super::shell::CHECK_MINUTES);
    let end = match super::check_end::CheckEnd::of(status, stopped, &output) {
        CheckEnd::Passed => review_task::Ended::Passed,
        CheckEnd::Failed { status } => review_task::Ended::Failed { status },
        CheckEnd::TimedOut { minutes } => review_task::Ended::TimedOut { minutes },
        CheckEnd::Killed { .. } | CheckEnd::CannotStart => review_task::Ended::NoVerdict,
    };
    Some(review_task::Check::new(command, &output, end))
}

/// One review: a worker of its own, which starts from the change as one commit. `earlier` holds the
/// findings of the review before, and `check` the check of the task, which only the first review gets.
fn review(worker: &Worker, report: &str, (earlier, check): (Option<&str>, Option<review_task::Check>), round: u32) -> Result<String> {
    let commit = worker.snapshot().context("cannot put the change into a commit")?;
    let task = std::fs::read_to_string(&worker.task).with_context(|| format!("cannot read {}", worker.task.display()))?;
    let of = OfWorker {
        task: &task,
        report,
        earlier,
        answers: worker.answers(),
        plan: worker.plan.as_deref(),
        task_no: worker.settings.task_no,
        checklist: worker.settings.checklist.as_deref(),
        check,
    };
    let file = worker.run.review_task();
    std::fs::write(&file, review_task::of_worker(&worker.worker_dir, &of)?).with_context(|| format!("cannot write {}", file.display()))?;
    eprintln!("the harness reviews the change of the {} worker (review {round} of {ROUNDS})", worker.role());
    worker.left.hold();
    let mut command: Command = super::command(&scratchcrew_base::procs::own_program()?, scratchcrew_config::roles::TASK_REVIEWER, &file);
    worker.vars.give(&mut command);
    command.env("START_COMMIT", &commit).env("CHANGE_BASE", format!("{commit}~1"));
    // The review task quotes the task of the worker, with the files beside it, such as a bug report.
    let home = scratchcrew_base::paths::home()?;
    let shown = scratchcrew_sandbox::named::read_for_reader(
        worker.vars.get(scratchcrew_sandbox::sandbox::READ).as_deref(),
        &super::sandbox::task_files(&worker.task_file, worker.settings),
        &home,
    );
    command.env(scratchcrew_sandbox::sandbox::READ, shown);
    let done = command.current_dir(&worker.repo).stdin(Stdio::null()).output().context("cannot start the reviewer")?;
    worker.left.hold();
    let errors = String::from_utf8_lossy(&done.stderr);
    for usage in errors.lines().filter_map(|line| line.strip_prefix(super::finish::USAGE)) {
        eprintln!("scratchcrew-usage-review: {usage}");
    }
    let review = String::from_utf8_lossy(&done.stdout).into_owned();
    if !done.status.success() || review.trim().is_empty() {
        let lines: Vec<&str> = errors.trim().lines().collect();
        bail!(
            "the reviewer ended with {} and {}:\n{}",
            done.status,
            if review.trim().is_empty() { "no report" } else { "a report" },
            lines.get(lines.len().saturating_sub(5)..).unwrap_or_default().join("\n")
        );
    }
    Ok(review)
}
