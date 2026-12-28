//! The task of a task-reviewer: the change of one worker against its task. This module builds its
//! text from `worker/prompts/task-review.md`, and reads from the plan what the task is in it: the
//! group of a join task, the lines of its checklist, and if its review gets the bounds of a fix.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use scratchcrew_base::prompts;
use scratchcrew_plan::plan;

#[derive(Debug, Default)]
pub struct Parts {
    pub merged: bool,
    /// The task is one task of a plan, and other tasks build the other parts at the same time.
    pub of_plan: bool,
    /// Others or the end of the run wait for this task, so the review keeps to what matters.
    pub chain: bool,
    pub join: Option<(Vec<u64>, String)>,
    /// The review holds a fix of this task to the bounds (`plan::fixes_the_whole`).
    pub fixes: bool,
    pub checklist: Vec<String>,
    pub earlier: Option<String>,
    pub answers: Option<String>,
    pub task: String,
    pub report: String,
    pub check: Option<Check>,
}

/// The check of a task that the harness ran on the change, and how it ended.
#[derive(Debug, Default, Clone)]
pub struct Check {
    pub command: String,
    /// The end of what the command printed.
    pub output: String,
    pub end: Ended,
}

/// How a check that the harness ran before the review ended. Each end has its part of the template.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    #[default]
    Passed,
    Failed {
        status: i32,
    },
    TimedOut {
        minutes: u64,
    },
    /// It could not start, or a signal from outside stopped it. It says nothing about the code.
    NoVerdict,
}

impl Check {
    /// The most bytes of the output that a review reads. The end holds the result of a test run.
    const MOST_OUTPUT: usize = 4000;

    pub fn new(command: String, output: &str, end: Ended) -> Check {
        let start = output.ceil_char_boundary(output.len().saturating_sub(Self::MOST_OUTPUT));
        Check { command, output: output.get(start..).unwrap_or_default().to_string(), end }
    }
}

/// The sentence of the part `check` on how the check ended, from its own part of the template.
fn ended(template: &str, end: Ended) -> String {
    let (part, fills) = match end {
        Ended::Passed => ("check-passed", vec![]),
        Ended::Failed { status } => ("check-failed", vec![("STATUS", status.to_string())]),
        Ended::TimedOut { minutes } => ("check-timed-out", vec![("MINUTES", minutes.to_string())]),
        Ended::NoVerdict => ("check-no-verdict", vec![]),
    };
    let fills: Vec<(&str, &str)> = fills.iter().map(|(name, value)| (*name, value.as_str())).collect();
    prompts::parts(template).into_iter().find(|(name, _)| *name == part).map(|(_, body)| prompts::fill(body, &fills).trim().to_string()).unwrap_or_default()
}

pub fn text(template: &str, parts: &Parts) -> String {
    let mut out = String::new();
    for (name, body) in prompts::parts(template) {
        let filled = match name {
            "intro" | "scope" | "method" => prompts::fill(body, &[]),
            "merged" if parts.merged => prompts::fill(body, &[]),
            "others" if parts.of_plan => prompts::fill(body, &[]),
            "chain" if parts.chain => prompts::fill(body, &[]),
            "join" => match &parts.join {
                Some((tasks, base)) => prompts::fill(body, &[("TASKS", &list(tasks)), ("BASE", base)]),
                None => continue,
            },
            "fixes" if parts.fixes => prompts::fill(body, &[]),
            "checklist" if !parts.checklist.is_empty() => prompts::fill(body, &[("LINES", &parts.checklist.join("\n"))]),
            "earlier" => match &parts.earlier {
                Some(earlier) => prompts::fill(body, &[("EARLIER", earlier.trim_end())]),
                None => continue,
            },
            "answers" => match parts.answers.as_deref().filter(|a| !a.trim().is_empty()) {
                Some(answers) => prompts::fill(body, &[("ANSWERS", answers.trim_end())]),
                None => continue,
            },
            "task" => prompts::fill(body, &[("TASK", parts.task.trim_end()), ("REPORT", parts.report.trim_end())]),
            "check" => match &parts.check {
                Some(check) => prompts::fill(
                    body,
                    &[("COMMAND", &scratchcrew_base::code_marks::wrap(&check.command)), ("END", &ended(template, check.end)), ("OUTPUT", check.output.trim_end())],
                ),
                None => continue,
            },
            _ => continue,
        };
        // These parts belong to the paragraph before them, such as the sentence on a merge.
        if matches!(name, "merged" | "others") {
            let end = out.trim_end().len();
            out.truncate(end);
            out.push(' ');
            out.push_str(filled.trim());
            out.push_str("\n\n");
        } else {
            out.push_str(filled.trim());
            out.push_str("\n\n");
        }
    }
    out.trim_end().to_string() + "\n"
}

fn list(numbers: &[u64]) -> String {
    numbers.iter().map(u64::to_string).collect::<Vec<_>>().join(", ")
}

/// The change of one worker that the harness reviews before the worker ends.
pub struct OfWorker<'a> {
    pub task: &'a str,
    pub report: &'a str,
    /// The findings of the review before this one.
    pub earlier: Option<&'a str>,
    pub answers: Option<PathBuf>,
    pub plan: Option<&'a Path>,
    pub task_no: Option<u64>,
    pub checklist: Option<&'a Path>,
    /// The check of the task that the harness ran before this review.
    pub check: Option<Check>,
}

pub fn of_worker(worker_dir: &Path, of: &OfWorker) -> Result<String> {
    let read = |file: &Path| std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()));
    let checklist = of.checklist.map(read).transpose()?;
    let plan = of.plan.map(read).transpose()?;
    let answers = match &of.answers {
        Some(file) => crate::ask::read_for_task(worker_dir, file, plan.as_deref(), of.task_no)?,
        None => None,
    };
    let in_plan = match (of.plan, of.task_no) {
        (Some(plan), Some(number)) => from_plan(plan, number, checklist.as_deref()),
        _ => InPlan::default(),
    };
    let own = |text: &str| scratchcrew_plan::report::without_worktree_line(text).to_string();
    let parts = Parts {
        check: of.check.clone(),
        merged: false,
        of_plan: of.plan.is_some(),
        chain: false,
        join: in_plan.join,
        fixes: in_plan.fixes,
        checklist: in_plan.checklist,
        earlier: of.earlier.map(own),
        answers,
        task: of.task.to_string(),
        report: own(of.report),
    };
    Ok(text(&template(worker_dir)?, &parts))
}

/// The section "Review of the harness" below the report of a worker, after `rounds` reviews:
/// the review gave no report, findings remain, or it ships. `review` is the last review.
pub fn summary(worker_dir: &Path, rounds: u32, review: Option<&str>) -> Result<String> {
    let rounds = rounds.to_string();
    let body = match review.map(scratchcrew_plan::report::without_worktree_line).filter(|r| !r.trim().is_empty()) {
        None => prompts::note(worker_dir, "review-failed", &rounds)?,
        Some(text) if scratchcrew_plan::report::needs_fix(text) => format!("{}\n\n{}", prompts::note(worker_dir, "review-remains", &rounds)?, text.trim_end()),
        Some(text) => {
            // A review without findings can have no verdict line. That is no error.
            let verdict = text.lines().rfind(|l| l.to_lowercase().contains("verdict"));
            [Some(prompts::note(worker_dir, "review-ship", &rounds)?), verdict.map(str::to_string)].into_iter().flatten().collect::<Vec<_>>().join("\n")
        }
    };
    Ok(format!("\n## Review of the harness\n\n{body}\n"))
}

pub fn starts_file(plan_file: &Path) -> PathBuf {
    plan_file.with_extension("starts")
}

pub fn group_start(plan_file: &Path, group: &[u64]) -> Option<String> {
    let starts = std::fs::read_to_string(starts_file(plan_file)).ok()?;
    starts.lines().find_map(|l| {
        let (n, commit) = l.split_once(' ')?;
        group.contains(&n.parse().ok()?).then(|| commit.trim().to_string())
    })
}

pub fn checklist_lines(checklist: &str, names: &[String]) -> Vec<String> {
    scratchcrew_plan::plan_check::checklist::entries(checklist).into_iter().filter(|e| names.contains(&e.name)).map(|e| e.line).collect()
}

pub fn template(worker_dir: &Path) -> Result<String> {
    let file = worker_dir.join("prompts/task-review.md");
    std::fs::read_to_string(&file).with_context(|| format!("cannot read {}", file.display()))
}

/// What the plan says of one task for its review.
#[derive(Debug, Default, PartialEq)]
pub struct InPlan {
    /// The group that the task joins, and the commit that the group started from.
    pub join: Option<(Vec<u64>, String)>,
    pub fixes: bool,
    pub checklist: Vec<String>,
}

pub fn from_plan(plan_file: &Path, number: u64, checklist: Option<&str>) -> InPlan {
    let Ok(text) = std::fs::read_to_string(plan_file) else { return InPlan::default() };
    let tasks = plan::parse_plan(&text);
    let Some(task) = tasks.iter().find(|t| t.number == number) else { return InPlan::default() };
    InPlan {
        join: (!task.joins.is_empty()).then(|| group_start(plan_file, &task.joins).map(|base| (task.joins.clone(), base))).flatten(),
        fixes: plan::fixes_the_whole(&tasks).contains(&number),
        checklist: checklist.map(|c| checklist_lines(c, &task.lines)).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEMPLATE: &str = include_str!("../../../../worker/prompts/task-review.md");

    #[test]
    fn a_review_gets_the_checklist_lines_of_its_task_as_the_plan_check_reads_them() {
        let checklist = "# Checklist\n- C3 (§2) the poller. Check: `make poll`\nNote: C3 and C4 share a fake.\n- [ ] C4 the store\n| C9 | a table line |\n";
        let names = vec!["C3".to_string(), "C9".to_string()];
        assert_eq!(checklist_lines(checklist, &names), ["- C3 (§2) the poller. Check: `make poll`", "| C9 | a table line |"], "a note that names C3 is no line of it");
    }

    #[test]
    fn the_summary_of_the_reviews_says_what_the_caller_does() {
        let worker_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker");
        assert!(summary(&worker_dir, 1, None).unwrap().contains("Review 1 of the task-reviewer gave no report."));
        let remains = summary(&worker_dir, 2, Some("worktree: /w\nmust fix: x\nVerdict: fix first")).unwrap();
        assert!(remains.contains("After 2 reviews, these findings remain. Send the task back with them.\n\nmust fix: x"), "{remains}");
        assert!(!remains.contains("worktree:"));
        let ship = summary(&worker_dir, 2, Some("All fine.\nVerdict: ship")).unwrap();
        assert!(ship.ends_with("Review 2 of the task-reviewer: ship.\nVerdict: ship\n"), "{ship}");
        assert!(summary(&worker_dir, 1, Some("All fine.")).unwrap().ends_with("ship.\n"), "no verdict line is a ship");
    }

    #[test]
    fn the_check_of_a_review_keeps_the_end_of_a_long_output() {
        assert_eq!(Check::new("c".into(), "3 tests\n", Ended::Passed).output, "3 tests\n");
        assert_eq!(Check::new("c".into(), "", Ended::Passed).output, "");
        let long = "é".repeat(3000) + "BUILD SUCCESSFUL";
        let kept = Check::new("c".into(), &long, Ended::Passed).output;
        assert!(kept.len() <= Check::MOST_OUTPUT && kept.ends_with("BUILD SUCCESSFUL") && kept.starts_with('é'), "{}", kept.len());
    }

    #[test]
    fn the_check_of_a_review_says_how_it_ended() {
        let of = |end| text(TEMPLATE, &Parts { check: Some(Check::new("make test".into(), "1 failed\n", end)), ..Parts::default() });
        let cases = [
            (Ended::Failed { status: 2 }, "It failed with exit status 2. A failed test"),
            (Ended::TimedOut { minutes: 30 }, "It ran longer than 30 minutes, so the harness stopped it."),
            (Ended::NoVerdict, "It could not run to its end because of the computer, so it says nothing about the code."),
            (Ended::Passed, "It passed."),
        ];
        for (end, said) in cases {
            let review = of(end);
            assert!(review.contains(&format!("ran this command on the change: `make test`. {said}")), "{end:?}: {review}");
            assert!(review.ends_with("```\n1 failed\n```\n") && !review.contains("{END}") && !review.contains("<!--"), "{end:?}: {review}");
        }
    }

    #[test]
    fn the_plan_says_what_a_task_is_for_its_review() {
        let folder = scratchcrew_testing::Folder::new("review-task");
        let ticket = |number: u64, lines: &str| format!("## Task {number}: A task\nRole: coder, size S\n{lines}Check: `make test`\n\n");
        let parts = ticket(1, "Base: yes\n") + &ticket(2, "Depends on: 1\n") + &ticket(3, "Depends on: 1\nAcceptance tests: yes\n");
        let with_join = format!("# Plan\n\n{parts}{}{}", ticket(4, "Depends on: 2, 3\nJoins: 2\n"), ticket(5, "Depends on: 4\n"));
        let joined = folder.file("joined.md", &with_join);
        folder.file("joined.starts", "2 abc123\n");
        let unstarted = folder.file("unstarted.md", &with_join);
        let plain = folder.file("plain.md", &format!("# Plan\n\n{parts}{}{}", ticket(4, "Depends on: 2, 3\n"), ticket(5, "Depends on: 4\n")));
        let missing = folder.0.join("none.md");
        let of = |file: &Path, number| {
            let found = from_plan(file, number, None);
            (found.join, found.fixes)
        };
        let cases = [
            ("a join", &joined, 4, (Some((vec![2], "abc123".to_string())), true)),
            ("a join whose group has no known start", &unstarted, 4, (None, true)),
            ("the end task after a join", &joined, 5, (None, false)),
            ("a part", &joined, 2, (None, false)),
            ("the end task of a plan without a join", &plain, 4, (None, true)),
            ("the task after that end task", &plain, 5, (None, false)),
            ("a task that the plan does not have", &plain, 9, (None, false)),
            ("a plan that is not there", &missing, 4, (None, false)),
        ];
        for (name, file, number, expected) in cases {
            assert_eq!(of(file, number), expected, "{name}");
        }
    }

    #[test]
    fn a_review_task_holds_only_the_parts_that_apply() {
        let plain = text(TEMPLATE, &Parts { task: "## Task 3\n\nDo it.".into(), report: "Status: done".into(), ..Parts::default() });
        assert!(plain.starts_with("# Review of one task\n\nA worker did the task below."), "{plain}");
        assert!(plain.contains("## The task of the worker\n\n## Task 3\n\nDo it.\n\n## The report of the worker\n\nStatus: done\n"), "{plain}");
        for absent in ["merged already", "joins", "unless the ticket asks for it", "checklist", "earlier review", "Answers", "The check of the harness", "<!--"] {
            assert!(!plain.contains(absent), "{absent}: {plain}");
        }
        let full = text(
            TEMPLATE,
            &Parts {
                merged: true,
                of_plan: true,
                chain: true,
                join: Some((vec![2, 3], "abc123".into())),
                fixes: true,
                checklist: vec!["- C4 a line".into()],
                earlier: Some("must fix: x".into()),
                answers: Some("## Answer 1".into()),
                task: "Use `{REPORT}` as a name.".into(),
                report: "Status: done".into(),
                check: Some(Check::new("make test".into(), "12 tests, 0 failed\n", Ended::Passed)),
            },
        );
        assert!(
            full.ends_with("ran this command on the change: `make test`. It passed. This output is the proof that the command ran and passed, so do not ask the worker to show it again. The end of its output:\n\n```\n12 tests, 0 failed\n```\n"),
            "{full}"
        );
        assert!(full.contains("A claim in the report is not proof. The change is merged already"), "{full}");
        for text in [&full, &plain] {
            assert!(text.contains("Review only this change.") && text.contains("ask if it would fail if the behavior were wrong."), "the method is in every review task: {text}");
        }
        assert!(full.contains("This task joins the tasks 2, 3 of the plan. `git diff abc123 HEAD` shows their changes and this one together."));
        let bounds =
            "Look at the change of this task itself, which `git diff HEAD~1` shows. Each of these is a `must fix`, unless the ticket asks for it:\n- a new feature, such as";
        assert!(full.contains(&format!("- two parts that disagree about behavior.\n\n{bounds}")), "{full}");
        let end = text(TEMPLATE, &Parts { fixes: true, task: "## Task 9\n\nRun the whole.".into(), report: "Status: done".into(), ..Parts::default() });
        assert!(
            end.contains(&format!("A difference is a `must fix`.\n\n{bounds}")) && !end.contains("The group that this task joins"),
            "a task that fixes the whole without a group: {end}"
        );
        assert!(full.contains("If another task of the plan meets that part, name that task.\n\n- C4 a line\n") && full.contains("Check each one first.\n\nmust fix: x\n"));
        assert!(full.contains("Use `{REPORT}` as a name."), "a value is not filled again");
        assert!(full.contains("\n\nOther tasks or the end of the run wait for this review") && !plain.contains("wait for this review"), "{full}");
        assert!(full.contains("\n\nReview only this change. Other tasks build other parts of the application at the same time, and those parts may not exist yet. Do not judge or test them.\n\nYou read and reason."), "{full}");
        assert!(
            plain.contains("\n\nReview only this change.\n\nYou read and reason.") && !plain.contains("Other tasks build"),
            "a task without a plan has no other tasks: {plain}"
        );
    }
}
