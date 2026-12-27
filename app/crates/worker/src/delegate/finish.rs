//! The end of one worker: the report and the sections below it on standard output, the kept change,
//! the token use, the events and the result file.

use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};

use super::review::Reviewed;
use super::session::Usage;
use super::turns::{LIMIT_REACHED, Session, unserved};
use super::{Worker, input, planner, say, session};
use crate::events::{self, Event};
use crate::review_task;
use scratchcrew_base::git;
use scratchcrew_base::prompts::Parts;
use scratchcrew_plan::plan_marks::PlanSession;
use scratchcrew_plan::report::{self, Outcome};

/// The start of the line on standard error with the token use of a worker.
pub(super) const USAGE: &str = "scratchcrew-usage: ";
/// The first line that a worker that failed adds to its error output. What the harness wrote stands
/// above it, and `scratchcrew run` reads the cause of the failure from there.
pub const FAILED: &str = "scratchcrew-failed: ";

/// The most changed files that a failed worker lists.
const LISTED: usize = 40;

pub(super) struct End<'a> {
    pub sessions: &'a Path,
    pub records_before: usize,
    pub answers_before: usize,
    pub plan_findings: Option<String>,
    pub review: Option<Reviewed>,
    pub started: Instant,
    /// The hard limit, as a person reads it.
    pub limit: String,
    /// The table of the settings that names the model server of the role.
    pub server: String,
}

pub(super) fn start_event(worker: &Worker, sessions: &Path, mark: Option<&str>, setup: events::Setup) -> Event {
    let (settings, text) = (worker.settings, |path: &Path| Some(path.display().to_string()));
    let pid = std::process::id();
    Event::Start(Box::new(events::Start {
        id: worker.id.clone(),
        pid: Some(pid),
        ticks: scratchcrew_base::procs::start_ticks(pid),
        run: text(&worker.run.0),
        parent: settings.parent.clone(),
        role: worker.role().to_string(),
        model: crate::crewhand::main_model(&worker.run.crewhand_models()),
        task: text(&worker.task_file),
        task_no: settings.task_no,
        plan: worker.plan.as_deref().and_then(text),
        worktree: text(&worker.work),
        sessions: text(sessions),
        mark: mark.map(str::to_string),
        session: settings.session.clone(),
        retry: settings.retry.into(),
        review: settings.review.into(),
        stage: Some(crate::stages::Stage::of(worker.role(), settings.stage)),
        setup: Some(Box::new(setup)),
    }))
}

/// Prints and records the result, and gives the exit status of the worker.
pub(super) fn finish(worker: &Worker, session: &Session, end: &End) -> Result<i32> {
    if session.status != 0 {
        eprintln!("{FAILED}status={}", session.status);
    }
    let replay_note = replay_note(worker, session, end);
    print_report(worker, session, end, replay_note.as_deref())?;
    let kept = keep_change(worker);
    let used = session.id.as_ref().and_then(|id| session::usage(end.sessions, id, end.records_before).ok());
    if let Some(used) = &used {
        let counts = used.named().map(|(name, count)| format!("{name}={count}")).join(" ");
        eprintln!("{USAGE}role={} {counts}", worker.role());
    }
    record(worker, session, end, used, replay_note)?;
    explain(worker, session, end);
    if let Some(commit) = kept.filter(|_| session.status != 0) {
        eprintln!("changed files in {}:", worker.work.display());
        let files = git::changed_in(&worker.repo, &commit).unwrap_or_default();
        files.lines().take(LISTED).for_each(|line| eprintln!("{line}"));
    }
    Ok(session.status)
}

/// The line for the orchestrator when the model server did not take back the earlier reasoning of
/// the worker. The line is a hint, so a note file that cannot be read only costs the line.
fn replay_note(worker: &Worker, session: &Session, end: &End) -> Option<String> {
    let replay = session.replay.as_ref()?;
    match Parts::load(&worker.worker_dir, "notes.md") {
        Ok(notes) => crate::replay::line(&notes, worker.role(), &end.server, &worker.id, replay),
        Err(error) => {
            eprintln!("warning: the line on the reasoning that the model server dropped is missing: {error:#}");
            None
        }
    }
}

fn print_report(worker: &Worker, session: &Session, end: &End, replay_note: Option<&str>) -> Result<()> {
    let settings = worker.settings;
    if let Some(id) = session.id.as_ref().filter(|_| worker.role() == planner::ROLE && settings.session.is_none() && session.status == 0) {
        // `scratchcrew ask` reads this line from the plan and continues the session.
        let line = PlanSession { id: id.clone(), folder: worker.work.display().to_string(), goal: worker.task.display().to_string() }.line();
        say(&format!("{line}\n"))?;
    }
    say(&session.report)?;
    say(end.plan_findings.as_deref().unwrap_or_default())?;
    if let Some(review) = &end.review {
        say(&review_task::summary(&worker.worker_dir, review.rounds, review.last.as_deref())?)?;
    }
    say(&questions(worker, end.answers_before)?)?;
    if let Some(note) = replay_note {
        say(&format!("\n{note}\n"))?;
    }
    if session.status == 0 && worker.place.keeps_change() {
        say(&input::checks(worker))?;
    }
    Ok(())
}

/// The section on the questions that this worker asked the planner. The caller reads only the
/// report, so it learns here which answers change the plan.
fn questions(worker: &Worker, before: usize) -> Result<String> {
    let Some(file) = worker.answers().filter(|file| file.is_file()) else { return Ok(String::new()) };
    let text = std::fs::read_to_string(&file).with_context(|| format!("cannot read {}", file.display()))?;
    let asked = crate::ask::count(&text).saturating_sub(before);
    if asked == 0 {
        return Ok(String::new());
    }
    let values = [("COUNT", asked.to_string()), ("FILE", file.display().to_string())];
    let section = Parts::load(&worker.worker_dir, "notes.md")?.get("planner-questions", &values.each_ref().map(|(name, value)| (*name, value.as_str())));
    let changes: String = crate::ask::plan_changes(&text, before).iter().map(|line| format!("{line}\n")).collect();
    Ok(format!("\n{section}\n{changes}"))
}

/// Keeps the change of a worker that writes as a commit under refs/scratchcrew/work, whatever comes next: a
/// merge, a failure or the removal of the work tree. scratchcrew never deletes these refs.
fn keep_change(worker: &Worker) -> Option<String> {
    if !worker.place.keeps_change() || !worker.work.is_dir() {
        return None;
    }
    let keep = || -> Result<Option<String>> {
        let commit = worker.snapshot()?;
        if git::same_files(&worker.repo, &format!("{commit}~1"), &commit)? {
            return Ok(None);
        }
        let name = git::keep_work(&worker.repo, &worker.id, &commit)?;
        eprintln!("the change is kept as {name}");
        Ok(Some(commit))
    };
    keep().unwrap_or_else(|error| {
        eprintln!("warning: the change is only in its work tree: {error:#}");
        None
    })
}

fn record(worker: &Worker, session: &Session, end: &End, used: Option<Usage>, replay_note: Option<String>) -> Result<()> {
    let mut counts = events::counts_file(&worker.run.index_counts());
    counts.extend(used.iter().flat_map(Usage::named).map(|(name, count)| (name.to_string(), count.into())));
    let word = report::status_word(&session.report);
    worker.event(Event::End(events::End {
        id: worker.id.clone(),
        status: Some(session.status),
        seconds: Some(end.started.elapsed().as_secs()),
        session: session.id.clone(),
        report: Some(word).filter(|w| !w.is_empty()),
        reasoning_replay: replay_note.is_some().then(|| session.replay.clone()).flatten(),
        replay_note,
        counts,
    }));
    let Some(file) = &worker.settings.result else { return Ok(()) };
    let (role, work) = (worker.role(), worker.work.display().to_string());
    let outcome = Outcome::of(
        &session.report,
        &report::Worker {
            role,
            exit: session.status,
            session: session.id.as_deref(),
            worktree: &work,
            worker: &worker.id,
            server: session.server.as_ref(),
            replay: session.replay.as_ref(),
        },
    );
    std::fs::write(file, serde_json::to_string(&outcome)?).with_context(|| format!("cannot write the result file {}", file.display()))
}

/// Says why a worker failed, and what its caller can do.
fn explain(worker: &Worker, session: &Session, end: &End) {
    let (role, status) = (worker.role(), session.status);
    match status {
        0 => {}
        LIMIT_REACHED => {
            let next = session.id.as_ref().map_or("Its session was not found.".to_string(), |id| format!("Its session {id} stays: continue it with SESSION_ID={id}"));
            eprintln!("the {role} worker reached the hard limit of {} (hard_limit_minutes of the role, or SCRATCHCREW_TIMEOUT). {next}", end.limit);
        }
        _ if session.cut && unserved(status) => eprintln!(
            "the {role} worker failed with status {status}: the length limit of the model cut its report, and the model server did not serve the request to write it again. The error output above says why. This is no fault of the model."
        ),
        _ if session.cut => eprintln!(
            "the {role} worker failed with status {status}: the length limit of the model cut its report, and the worker wrote no whole one when it was asked again. A higher max_tokens of the role or a smaller task gives the report more room."
        ),
        _ => eprintln!(
            "the {role} worker failed with status {status}. The error output above says why. A connection error means that the scheduler or the model server did not answer, which is no fault of the model. Without an error and without an answer, the model may have reached max_tokens of the role."
        ),
    }
}
