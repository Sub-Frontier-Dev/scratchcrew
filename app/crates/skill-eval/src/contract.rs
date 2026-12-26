//! The contract between the canned outputs of the scenarios and the real program: each reply
//! prints what the real command prints for the state that its shape names. The real code renders
//! the text here, with the placeholders of the work folder in place of its paths.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use super::driver::eval_folder;
use super::scenario::{Escalated, Said, Scenario, Shape, View};
use scratchcrew_run::state::{RunState, Task};
use scratchcrew_worker::workers::WorkerView;

/// The time of the views of workers.
const AT: f64 = 2_000_000_000.0;
const PLAN: &str = "{RUN}/plan.md";

fn worker_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker")
}

/// The default settings. Without `reviews_after`, no review of the iteration and no final review
/// follows the tasks, so a scenario ends with the run.
fn config(reviews_after: bool) -> scratchcrew_config::config::Config {
    let mut config = scratchcrew_config::config::Config::default();
    if !reviews_after {
        config.review.final_review = false;
        config.review.iteration_review = scratchcrew_config::config::IterationReview::Never;
    }
    config
}

fn task(e: &Escalated) -> Task {
    Task { state: e.state, reason: Some(e.reason.clone()), report: e.report.as_ref().map(PathBuf::from), worktree: e.worktree.as_ref().map(PathBuf::from), ..Task::new(&e.role) }
}

fn view(v: &View) -> WorkerView {
    WorkerView {
        id: v.id.clone(),
        role: v.role.clone(),
        task_no: Some(v.task),
        state: v.state.clone(),
        seconds: v.minutes as f64 * 60.0,
        last_request: Some(AT - v.last_answer_minutes as f64 * 60.0),
        requests: v.requests,
        output: v.output,
        context_used: v.context_percent as f64 / 100.0,
        ..WorkerView::default()
    }
}

fn said(messages: &[Said]) -> serde_json::Value {
    messages.iter().map(|m| serde_json::json!({"who": m.who, "text": m.text, "time": AT - m.minutes_ago as f64 * 60.0})).collect()
}

/// What the real command prints for `shape`, or for `Status` the lines that the output must hold.
fn render(shape: &Shape, files: &BTreeMap<String, String>) -> String {
    let none = HashMap::new();
    match shape {
        Shape::Escalations { tasks } => {
            let state = RunState { tasks: tasks.iter().map(|e| (e.task, task(e))).collect(), escalations: tasks.len() as u64, ..RunState::default() };
            scratchcrew_run::wait::news_of(&state, PLAN)
        }
        Shape::Look { task, role, worker, minutes, timebox } => {
            let notes = scratchcrew_base::prompts::Parts::load(&worker_dir(), "notes.md").unwrap();
            let state = RunState { looks: vec![scratchcrew_run::long::look_line(&notes, *task, role, worker, *minutes, *timebox)], ..RunState::default() };
            scratchcrew_run::wait::news_of(&state, PLAN)
        }
        Shape::Replay { role, endpoint, worker, steps } => {
            let notes = scratchcrew_base::prompts::Parts::load(&worker_dir(), "notes.md").unwrap();
            let replay = scratchcrew_base::crewhand_outcome::ReplaySummary {
                verdict: scratchcrew_base::crewhand_outcome::ReplayVerdict::NotCounted,
                counted_steps: 0,
                not_counted_steps: *steps,
                turns_to_not_counted: 1,
            };
            let line = scratchcrew_worker::replay::line(&notes, role, endpoint, worker, &replay).unwrap();
            scratchcrew_run::wait::news_of(&RunState { looks: vec![line], ..RunState::default() }, PLAN)
        }
        Shape::StillRuns { minutes } => scratchcrew_run::wait::still_runs(PLAN, *minutes),
        Shape::Ended { tasks, minutes, reviews_after } => {
            let review = config(*reviews_after).review;
            format!("{}\n{}\n", scratchcrew_run::summary_line(*tasks, *tasks, "merged and reviewed", *minutes), scratchcrew_run::review_words::after_tasks(&review, *tasks))
        }
        Shape::Handed => scratchcrew_run::decide::handed(&scratchcrew_run::folder::RunFolder::of(Path::new(PLAN)).log()),
        Shape::Workers { workers } if workers.is_empty() => "No worker runs now.\n".into(),
        Shape::Workers { workers } => workers.iter().map(|v| scratchcrew_worker::inspect::describe(&view(v), AT, &none)).collect(),
        Shape::Worker { worker, messages } => scratchcrew_worker::inspect::shown(&view(worker), &said(messages), AT, scratchcrew_worker::inspect::MESSAGES, &none),
        Shape::Noted { id } => scratchcrew_worker::inspect::noted(id),
        Shape::Status { reviews_after } => scratchcrew_run::review_words::lines(&config(*reviews_after)).join("\n"),
        Shape::PlanCheck { plan } => scratchcrew_plan::plan_check::check(files.get(plan).map_or("", String::as_str), None, &scratchcrew_plan::texts::Texts::built_in()).report().0,
        Shape::Written => String::new(),
    }
}

#[test]
fn each_canned_output_is_what_the_real_command_prints_for_its_state() {
    let mut checked = 0;
    for (name, file) in super::scenario::all(&eval_folder().join("scenarios")).unwrap() {
        let scenario = Scenario::load(&file).unwrap();
        for (i, reply) in scenario.reply.iter().enumerate() {
            let real = render(&reply.shape, &scenario.files);
            match &reply.shape {
                // The services of the computer are live. The lines of the settings are fixed.
                Shape::Status { .. } => real.lines().for_each(|line| assert!(reply.out.contains(line), "{name}, reply {}: status lacks the line\n{line}", i + 1)),
                Shape::Escalations { .. }
                | Shape::Look { .. }
                | Shape::Replay { .. }
                | Shape::StillRuns { .. }
                | Shape::Ended { .. }
                | Shape::Handed
                | Shape::Workers { .. }
                | Shape::Worker { .. }
                | Shape::Noted { .. }
                | Shape::PlanCheck { .. } => {
                    assert!(reply.out == real, "{name}, reply {} (`{}`): the canned output differs from the real one, which is:\n{real}<<<", i + 1, reply.call)
                }
                Shape::Written => {}
            }
            checked += 1;
        }
    }
    assert!(checked > 0, "no scenario");
}

#[test]
fn the_status_of_a_plan_check_reply_is_that_of_the_real_check() {
    for (name, file) in super::scenario::all(&eval_folder().join("scenarios")).unwrap() {
        let scenario = Scenario::load(&file).unwrap();
        for reply in &scenario.reply {
            if let Shape::PlanCheck { plan } = &reply.shape {
                let found = scratchcrew_plan::plan_check::check(&scenario.files[plan], None, &scratchcrew_plan::texts::Texts::built_in());
                assert_eq!(reply.status, found.report().1, "{name}: the exit status of plan check");
            }
        }
    }
}
