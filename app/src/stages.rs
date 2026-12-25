//! The stages of the work on a goal, such as planning, the plan review and coding. This module owns
//! the stage of each worker: by its role, or by the variable `STAGE_VAR` that a step of a plan sets
//! for its planner. `scratchcrew delegate` writes the stage into the start event of the worker. It also
//! owns the sum of the time and the output of each stage of one run folder, and the longest single
//! session of it, which `scratchcrew workers --stages` and the end of `scratchcrew run` print.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::events::{self, Event, Line};

use scratchcrew_config::roles::{FINAL_REVIEWER, SECOND_REVIEWER, TASK_REVIEWER};

/// The variable that names the stage of a worker, for a role that works in more than one stage.
pub const STAGE_VAR: &str = "SCRATCHCREW_STAGE";

/// In the order of the work on a goal. A stage can overlap the next one: a task waits for its own
/// review while the next task is coded.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum Stage {
    Research,
    Planning,
    PlanReview,
    Revision,
    Coding,
    /// The check of a task that `scratchcrew run` runs after its worker, before the merge. No worker runs it.
    Checks,
    CodeReview,
    /// A planner that answers the questions of a worker while the plan runs.
    Answers,
    IterationReview,
    FinalReview,
    /// A role that `scratchcrew.toml` adds.
    Other,
}

/// The stage of each built-in role that works in one stage only. The planner works in several, so
/// the step that starts it names its stage.
const OF_ROLE: [(&str, Stage); 11] = [
    ("scout", Stage::Research),
    ("researcher", Stage::Research),
    ("code-researcher", Stage::Research),
    ("planner", Stage::Planning),
    ("plan-reviewer", Stage::PlanReview),
    (SECOND_REVIEWER, Stage::PlanReview),
    ("coder", Stage::Coding),
    ("frontend", Stage::Coding),
    ("senior", Stage::Coding),
    (TASK_REVIEWER, Stage::CodeReview),
    (FINAL_REVIEWER, Stage::FinalReview),
];

/// The role that reviews the merged change of an iteration.
const ITERATION_REVIEWER: &str = "reviewer";

impl Stage {
    /// The stage of a worker of `role`, or `named` if the step that started it names one.
    pub fn of(role: &str, named: Option<Stage>) -> Stage {
        named.unwrap_or_else(|| Stage::of_role(role))
    }

    pub fn of_role(role: &str) -> Stage {
        if role == ITERATION_REVIEWER {
            return Stage::IterationReview;
        }
        OF_ROLE.iter().find(|(name, _)| *name == role).map_or(Stage::Other, |(_, stage)| *stage)
    }

    /// The serde name, as `STAGE_VAR` and the event log hold it.
    pub fn name(self) -> String {
        match serde_json::to_value(self) {
            Ok(serde_json::Value::String(name)) => name,
            _ => format!("{self:?}").to_lowercase(),
        }
    }

    /// The stage that `STAGE_VAR` names. None for a word that names no stage.
    pub fn parse(word: &str) -> Option<Stage> {
        serde_json::from_value(serde_json::Value::String(word.trim().to_string())).ok()
    }
}

/// The time and the output tokens of one stage.
#[derive(Debug, Clone, PartialEq)]
pub struct Spent {
    pub stage: Stage,
    /// The wall time in which at least one worker of the stage ran.
    pub seconds: f64,
    pub output: u64,
    pub workers: usize,
}

/// The stages of the workers of one run folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    /// From the start of the first worker to the end of the last one, or to now while one runs.
    pub seconds: f64,
    /// The time in which no worker ran, such as the turns of the orchestrator.
    pub idle: f64,
    pub stages: Vec<Spent>,
    pub longest: Option<Longest>,
}

/// The worker with the largest own time: its time without the time of the workers that it started.
/// A worker that waits for its task review does not count the time of the review.
#[derive(Debug, Clone, PartialEq)]
pub struct Longest {
    pub id: String,
    pub role: String,
    pub seconds: f64,
    pub output: u64,
}

struct Span {
    stage: Stage,
    start: f64,
    end: Option<f64>,
    output: u64,
    /// The worker of the span. None for a check, which no worker runs.
    worker: Option<Named>,
}

struct Named {
    id: String,
    role: String,
    parent: Option<String>,
}

/// The workers of the run in `folder`: each one whose task file or plan lies in it, and each one that
/// such a worker started. The checks of their tasks count as a stage too. None if no worker belongs to it.
pub fn summary(lines: &[Line], folder: &Path, now: f64) -> Option<Summary> {
    let inside = |path: &Option<String>| path.as_deref().is_some_and(|p| Path::new(p).starts_with(folder));
    let mut ids: HashSet<String> = HashSet::new();
    let mut spans: BTreeMap<String, Span> = BTreeMap::new();
    let mut checking: BTreeMap<String, f64> = BTreeMap::new();
    for Line { time, event } in lines {
        match event {
            Event::Start(start) => {
                let ours = inside(&start.task) || inside(&start.plan) || start.parent.as_ref().is_some_and(|p| ids.contains(p));
                if ours {
                    ids.insert(start.id.clone());
                    let stage = start.stage.unwrap_or_else(|| Stage::of_role(&start.role));
                    let worker = Named { id: start.id.clone(), role: start.role.clone(), parent: start.parent.clone() };
                    spans.insert(start.id.clone(), Span { stage, start: *time, end: None, output: 0, worker: Some(worker) });
                }
            }
            Event::End(end) => {
                if let Some(span) = spans.get_mut(&end.id) {
                    span.end = Some(*time);
                    span.output = end.count("output").unwrap_or(0);
                }
            }
            Event::State { id: Some(id), state, .. } if ids.contains(id) => {
                // A check lasts from the state `checking` of its worker to the next state of that worker.
                let key = format!("check {id}");
                if let Some(open) = checking.remove(&key) {
                    spans.insert(format!("{key} {open}"), Span { stage: Stage::Checks, start: open, end: Some(*time), output: 0, worker: None });
                }
                if state == crate::events::CHECKING {
                    checking.insert(key, *time);
                }
            }
            Event::Session { .. } | Event::Task { .. } | Event::State { .. } | Event::Index { .. } | Event::Review { .. } | Event::Merge { .. } => {}
        }
    }
    for (key, open) in checking {
        spans.insert(format!("{key} {open}"), Span { stage: Stage::Checks, start: open, end: None, output: 0, worker: None });
    }
    let first = spans.values().map(|s| s.start).reduce(f64::min)?;
    let last = spans.values().map(|s| interval(s, now).1).fold(first, f64::max);
    let mut stages: BTreeMap<Stage, (Vec<(f64, f64)>, u64)> = BTreeMap::new();
    for span in spans.values() {
        let entry = stages.entry(span.stage).or_default();
        entry.0.push(interval(span, now));
        entry.1 += span.output;
    }
    let all: Vec<(f64, f64)> = spans.values().map(|s| interval(s, now)).collect();
    let stages = stages.into_iter().map(|(stage, (intervals, output))| Spent { stage, workers: intervals.len(), seconds: covered(intervals), output }).collect();
    Some(Summary { seconds: last - first, idle: (last - first) - covered(all), stages, longest: longest(&spans, now) })
}

fn interval(span: &Span, now: f64) -> (f64, f64) {
    (span.start, span.end.unwrap_or(now).max(span.start))
}

fn longest(spans: &BTreeMap<String, Span>, now: f64) -> Option<Longest> {
    let of = |id: &str| spans.values().filter(|s| s.worker.as_ref().is_some_and(|w| w.parent.as_deref() == Some(id))).map(|s| interval(s, now)).collect::<Vec<_>>();
    spans
        .values()
        .filter_map(|span| {
            let worker = span.worker.as_ref()?;
            let (start, end) = interval(span, now);
            Some(Longest { id: worker.id.clone(), role: worker.role.clone(), seconds: own_seconds(start, end, &of(&worker.id)), output: span.output })
        })
        .max_by(|a, b| a.seconds.total_cmp(&b.seconds))
}

/// The time that a set of intervals covers, each moment once.
fn covered(mut intervals: Vec<(f64, f64)>) -> f64 {
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut total = 0.0;
    let mut open: Option<(f64, f64)> = None;
    for (start, end) in intervals {
        match open {
            Some((from, to)) if start <= to => open = Some((from, to.max(end))),
            Some((from, to)) => {
                total += to - from;
                open = Some((start, end));
            }
            None => open = Some((start, end)),
        }
    }
    total + open.map_or(0.0, |(from, to)| to - from)
}

/// The own time of a worker from `start` to `end`: the seconds in which none of the workers that it
/// started ran. A worker waits while its task review or a planner that it asked works.
fn own_seconds(start: f64, end: f64, children: &[(f64, f64)]) -> f64 {
    let inside = children.iter().map(|&(from, to)| (from.max(start), to.min(end))).filter(|(from, to)| from < to).collect();
    ((end - start) - covered(inside)).max(0.0)
}

fn minutes(seconds: f64) -> String {
    if seconds < 60.0 { "under 1 min".into() } else { format!("{:.0} min", seconds / 60.0) }
}

fn share(seconds: f64, of: f64) -> String {
    format!("{:.0}%", 100.0 * seconds / of.max(1.0))
}

/// The summary as one line for a person or an orchestrator. The stages can overlap, so their shares
/// can add up to more than all.
pub fn line(summary: &Summary) -> String {
    let parts: Vec<String> = summary
        .stages
        .iter()
        .map(|s| {
            let (name, time, part) = (s.stage.name().replace('-', " "), minutes(s.seconds), share(s.seconds, summary.seconds));
            match s.stage {
                Stage::Checks => format!("{name} {time} ({part})"),
                Stage::Research
                | Stage::Planning
                | Stage::PlanReview
                | Stage::Revision
                | Stage::Coding
                | Stage::CodeReview
                | Stage::Answers
                | Stage::IterationReview
                | Stage::FinalReview
                | Stage::Other => format!("{name} {time} ({part}, {} output tokens)", s.output),
            }
        })
        .chain([format!("no worker {} ({})", minutes(summary.idle), share(summary.idle, summary.seconds))])
        .collect();
    let longest = summary
        .longest
        .as_ref()
        .map_or(String::new(), |l| format!(" Longest session: {} {} {} ({}, {} output tokens).", l.role, l.id, minutes(l.seconds), share(l.seconds, summary.seconds), l.output));
    format!("Stages: {} in all. {}.{longest}", minutes(summary.seconds), parts.join(", "))
}

/// The line of the run in `folder`, from the event log `log`. None if the log names no worker of it.
pub fn of_folder(log: &Path, folder: &Path) -> Result<Option<String>> {
    let folder = folder.canonicalize().with_context(|| format!("cannot find the folder {}", folder.display()))?;
    Ok(summary(&events::read(log, 0.0), &folder, scratchcrew_base::clock::now()).as_ref().map(line))
}

/// The line of the run in `folder`, from the event log of this user.
pub fn of_run_folder(folder: &Path) -> Result<String> {
    let log = events::path().context("the event log is off (SCRATCHCREW_EVENTS=none), so no stage has a time")?;
    Ok(of_folder(&log, folder)?.unwrap_or_else(|| format!("No worker of the event log {} belongs to {}.", log.display(), folder.display())) + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_built_in_role_has_its_stage_and_a_named_stage_wins() {
        let cases = [
            ("code-researcher", Stage::Research),
            ("planner", Stage::Planning),
            ("plan-reviewer", Stage::PlanReview),
            ("reviewer-alternative", Stage::PlanReview),
            ("senior", Stage::Coding),
            ("task-reviewer", Stage::CodeReview),
            ("reviewer", Stage::IterationReview),
            ("final-reviewer", Stage::FinalReview),
            ("docs-writer", Stage::Other),
        ];
        for (role, stage) in cases {
            assert_eq!(Stage::of(role, None), stage, "{role}");
        }
        assert_eq!(Stage::of("planner", Some(Stage::Revision)), Stage::Revision);
        for role in scratchcrew_config::roles::BUILT_IN {
            assert_ne!(Stage::of_role(role), Stage::Other, "{role} has a stage");
        }
    }

    fn start(time: f64, id: &str, role: &str, task: &str, stage: Option<Stage>, parent: Option<&str>) -> Line {
        let start = events::Start { id: id.into(), role: role.into(), task: Some(task.into()), stage, parent: parent.map(String::from), ..events::Start::default() };
        Line { time, event: Event::Start(Box::new(start)) }
    }

    fn state(time: f64, id: &str, state: &str) -> Line {
        Line { time, event: Event::State { id: Some(id.into()), task_no: 1, state: state.into() } }
    }

    fn end(time: f64, id: &str, output: u64) -> Line {
        let counts = serde_json::Map::from_iter([("output".to_string(), serde_json::Value::from(output))]);
        Line { time, event: Event::End(events::End { id: id.into(), counts, ..events::End::default() }) }
    }

    /// A run in the folder /r: research, a plan in two steps, two plan reviewers at once, a revision,
    /// a coder whose task review it started, and a final review that still runs. A worker of another
    /// folder runs in between.
    fn run() -> Vec<Line> {
        vec![
            start(0.0, "r", "code-researcher", "/r/research-task.md", Some(Stage::Research), None),
            end(100.0, "r", 1_000),
            start(160.0, "p1", "planner", "/r/goal.skeleton.md", Some(Stage::Planning), None),
            end(400.0, "p1", 2_000),
            // A line of an older version has no stage, and the role gives it.
            start(400.0, "p2", "planner", "/r/goal.tickets.md", None, None),
            end(700.0, "p2", 3_000),
            start(700.0, "other", "coder", "/elsewhere/plan.md", Some(Stage::Coding), None),
            start(720.0, "a", "plan-reviewer", "/r/plan-review-task.md", Some(Stage::PlanReview), None),
            start(720.0, "b", "reviewer-alternative", "/r/plan-review-task.md", Some(Stage::PlanReview), None),
            end(900.0, "a", 400),
            end(1_320.0, "b", 900),
            end(1_400.0, "other", 50_000),
            start(1_320.0, "v", "planner", "/r/plan.revise.md", Some(Stage::Revision), None),
            end(1_440.0, "v", 500),
            start(1_500.0, "c", "coder", "/r/plan-v2.md", Some(Stage::Coding), None),
            start(1_560.0, "t", "task-reviewer", "/tmp/review-task.md", Some(Stage::CodeReview), Some("c")),
            end(1_620.0, "t", 300),
            end(1_680.0, "c", 200),
            state(1_680.0, "c", "checking"),
            state(1_710.0, "c", "reviewing"),
            // A check of a worker of another folder is not one of this run.
            state(1_720.0, "other", "checking"),
            start(1_740.0, "f", "final-reviewer", "/r/final-review-task.md", Some(Stage::FinalReview), None),
        ]
    }

    #[test]
    fn a_summary_sums_each_stage_once_and_counts_the_gaps_between_workers() {
        let summary = summary(&run(), Path::new("/r"), 1_800.0).unwrap();
        let got: Vec<(Stage, f64, u64, usize)> = summary.stages.iter().map(|s| (s.stage, s.seconds, s.output, s.workers)).collect();
        assert_eq!(
            got,
            vec![
                (Stage::Research, 100.0, 1_000, 1),
                (Stage::Planning, 540.0, 5_000, 2),
                (Stage::PlanReview, 600.0, 1_300, 2),
                (Stage::Revision, 120.0, 500, 1),
                (Stage::Coding, 180.0, 200, 1),
                (Stage::Checks, 30.0, 0, 1),
                (Stage::CodeReview, 60.0, 300, 1),
                (Stage::FinalReview, 60.0, 0, 1),
            ]
        );
        // From 0 to now at 1800, with no worker and no check from 100 to 160, 700 to 720, 1440 to 1500 and 1710 to 1740.
        assert_eq!((summary.seconds, summary.idle), (1_800.0, 170.0));
        assert_eq!(
            line(&summary),
            "Stages: 30 min in all. research 2 min (6%, 1000 output tokens), planning 9 min (30%, 5000 output tokens), plan review 10 min (33%, 1300 output tokens), \
             revision 2 min (7%, 500 output tokens), coding 3 min (10%, 200 output tokens), checks under 1 min (2%), code review 1 min (3%, 300 output tokens), \
             final review 1 min (3%, 0 output tokens), no worker 3 min (9%). Longest session: reviewer-alternative b 10 min (33%, 900 output tokens)."
        );
    }

    #[test]
    fn a_folder_without_workers_has_no_summary_and_a_folder_is_matched_by_whole_names() {
        assert_eq!(summary(&run(), Path::new("/elsewhere-not"), 10.0), None);
        assert_eq!(summary(&[], Path::new("/r"), 10.0), None);
        let near = vec![start(0.0, "x", "coder", "/run2/plan.md", None, None), end(30.0, "x", 7)];
        assert_eq!(summary(&near, Path::new("/run"), 60.0), None, "/run2 is not inside /run");
        let short = summary(&near, Path::new("/run2"), 60.0).unwrap();
        assert_eq!(
            line(&short),
            "Stages: under 1 min in all. coding under 1 min (100%, 7 output tokens), no worker under 1 min (0%). Longest session: coder x under 1 min (100%, 7 output tokens)."
        );
    }

    #[test]
    fn the_longest_session_is_the_worker_with_the_most_own_time_and_never_a_check() {
        let longest = |lines: &[Line]| summary(lines, Path::new("/g"), 4_000.0).unwrap().longest.map(|l| (l.id, l.role, l.seconds, l.output));
        // The coder runs 1000 seconds, but 800 of them its task review works and it waits.
        let reviewed = [
            start(0.0, "c", "coder", "/g/task.md", None, None),
            start(100.0, "t", "task-reviewer", "/tmp/review-task.md", None, Some("c")),
            end(900.0, "t", 90_000),
            end(1_000.0, "c", 4_000),
        ];
        assert_eq!(longest(&reviewed), Some(("t".into(), "task-reviewer".into(), 800.0, 90_000)));
        let with_fix = [&reviewed[..], &[start(1_000.0, "f", "coder", "/g/fix.md", None, None), end(1_850.0, "f", 2_000)]].concat();
        assert_eq!(longest(&with_fix), Some(("f".into(), "coder".into(), 850.0, 2_000)));
        // A check that runs long is no session. A worker that still runs counts up to now.
        let checked = [start(0.0, "c", "coder", "/g/task.md", None, None), end(100.0, "c", 10), state(100.0, "c", "checking"), state(3_000.0, "c", "merged")];
        assert_eq!(longest(&checked), Some(("c".into(), "coder".into(), 100.0, 10)));
        let running = [start(0.0, "c", "coder", "/g/task.md", None, None), start(3_000.0, "s", "senior", "/g/b.md", None, None)];
        assert_eq!(longest(&running), Some(("c".into(), "coder".into(), 4_000.0, 0)));
    }

    #[test]
    fn the_own_time_of_a_worker_leaves_out_the_time_of_the_workers_that_it_started() {
        let cases: [(&[(f64, f64)], f64); 6] = [
            (&[], 100.0),
            (&[(10.0, 30.0)], 80.0),
            (&[(10.0, 30.0), (20.0, 40.0)], 70.0),
            (&[(-20.0, 10.0), (90.0, 150.0)], 80.0),
            (&[(200.0, 300.0)], 100.0),
            (&[(-5.0, 500.0)], 0.0),
        ];
        for (children, own) in cases {
            assert_eq!(own_seconds(0.0, 100.0, children), own, "{children:?}");
        }
    }

    #[test]
    fn the_variable_holds_the_serde_name_and_a_wrong_word_names_no_stage() {
        assert_eq!(Stage::PlanReview.name(), "plan-review");
        assert_eq!(Stage::parse("revision"), Some(Stage::Revision));
        assert_eq!(Stage::parse(" answers\n"), Some(Stage::Answers));
        for word in ["", "Revision", "plan review", "coding2"] {
            assert_eq!(Stage::parse(word), None, "{word:?}");
        }
    }
}
