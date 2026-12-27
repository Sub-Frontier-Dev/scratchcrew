//! The correction of a plan with errors of form: the message that sends the plan back to its
//! planner. It asks only for the tickets that the plan check or the drift from the skeleton names,
//! and for any other section that an error of the whole plan needs. `plan::splice` then puts the
//! answer in place. The whole plan comes back only when a corrected ticket has no one place: two
//! tasks share a number, or no task has a section of its own, or the splice refused the last
//! answer because it would lose or double a ticket. The texts are prompt files in worker/prompts.

use crate::texts::Texts;
use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Context, Result};

use crate::plan::splice::Refusal;
use crate::plan::{head, names_tasks, parse_plan, splice};
use crate::plan_check::{self, Findings};
use crate::skeleton::Drift;
use scratchcrew_base::prompts;

/// The tickets that a correction asks for: each ticket with an error or with a drift from the
/// skeleton. None asks for the whole plan: when two tasks share a number, or when no task has a
/// section of its own, as in a plan inside a code block.
fn tickets_to_fix(plan: &str, found: &Findings, drift: &[Drift]) -> Option<BTreeSet<u64>> {
    let tickets: BTreeSet<u64> = found.tickets.iter().copied().chain(drift.iter().filter_map(|d| d.task)).collect();
    (splice::numbers_are_unique(plan) && !parse_plan(plan).is_empty()).then_some(tickets)
}

/// What a plan left, which names the note that sends its drift back to the planner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Left {
    /// The tickets left the skeleton of the plan.
    Skeleton,
    /// A revision left the targets that the plan met before its review.
    Targets,
}

impl Left {
    fn note(self) -> &'static str {
        match self {
            Left::Skeleton => "plan-drift",
            Left::Targets => "plan-revision-drift",
        }
    }
}

pub fn message(worker_dir: &Path, plan: &str, found: &Findings, drift: &[Drift]) -> Result<String> {
    message_for(worker_dir, plan, found, drift, Left::Skeleton, false)
}

fn message_for(worker_dir: &Path, plan: &str, found: &Findings, drift: &[Drift], left: Left, whole: bool) -> Result<String> {
    let findings = found.report().0;
    let head = match tickets_to_fix(plan, found, drift).filter(|_| !whole) {
        Some(tickets) => {
            let file = worker_dir.join("prompts/plan-tickets-fix.md");
            let template = std::fs::read_to_string(&file).with_context(|| format!("cannot read {}", file.display()))?;
            let numbers: Vec<String> = tickets.iter().map(u64::to_string).collect();
            let numbers = if numbers.is_empty() { "none".to_string() } else { numbers.join(", ") };
            prompts::fill(&template, &[("TASKS", &numbers), ("SECTIONS", &prompts::note(worker_dir, "plan-sections", "")?), ("FINDINGS", &findings)])
        }
        None => prompts::note(worker_dir, "plan-whole", &findings)?,
    };
    if drift.is_empty() {
        return Ok(format!("{}\n", head.trim_end()));
    }
    let list: String = drift.iter().map(|d| format!("- {}\n", d.text)).collect();
    Ok(format!("{}\n\n{}\n", head.trim_end(), prompts::note(worker_dir, left.note(), &list)?))
}

/// Rounds of corrections. A second round runs only while the plan check finds errors.
const CORRECTIONS: usize = 2;

/// The rounds of corrections of a plan in the session of its planner. `refused` is the refusal of
/// the answer that gave the plan, if the splice refused it. A drift alone gets one round, unless it
/// misses a target of the skeleton, which counts as an error. A refused
/// answer leaves the plan as it was, counts as an error, and the next round asks for the whole plan.
/// The plan that comes out has a clean head. A warning names each text that `head` took out, and a
/// ticket in such a text is an error.
pub fn rounds(
    worker_dir: &Path,
    plan: String,
    mut refused: Option<Refusal>,
    left: Left,
    check: &dyn Fn(&str) -> (Findings, Vec<Drift>),
    ask: &mut dyn FnMut(usize, &str) -> Result<String>,
    texts: &Texts,
) -> Result<(String, Findings, Vec<Drift>)> {
    let mut heads = head::Heads::default();
    let mut plan = heads.clean(&plan);
    let (mut found, mut drift) = checked(worker_dir, &plan, (refused.as_ref(), &heads), check, texts)?;
    for round in 1..=CORRECTIONS {
        if found.errors.is_empty() && !drift.iter().any(Drift::misses_target) && (drift.is_empty() || round > 1) {
            break;
        }
        let whole = tickets_to_fix(&plan, &found, &drift).is_none();
        let answer = match ask(round, &message_for(worker_dir, &plan, &found, &drift, left, whole)?) {
            Ok(answer) => answer,
            // The plan is long work, and its check names what is still wrong.
            Err(error) => {
                eprintln!("the correction of the plan failed, so the plan stays as it was, with its errors: {error:#}");
                break;
            }
        };
        // An answer to the request for the whole plan is the plan: a section that it leaves out is gone.
        let applied = if whole { splice::Applied { plan: splice::whole(&answer), left_out: None } } else { splice::apply(&plan, &answer) };
        if applied.plan.is_none() && applied.left_out.is_none() {
            break;
        }
        heads.heard(&answer);
        if let Some(next) = applied.plan {
            plan = heads.clean(&next);
        }
        refused = applied.left_out;
        (found, drift) = checked(worker_dir, &plan, (refused.as_ref(), &heads), check, texts)?;
    }
    // The report of the check shows only the first warnings, so what the plan lost stands in front.
    found.warnings.splice(0..0, heads.warnings(texts));
    Ok((plan, found, drift))
}

fn checked(
    worker_dir: &Path,
    plan: &str,
    (refused, heads): (Option<&Refusal>, &head::Heads),
    check: &dyn Fn(&str) -> (Findings, Vec<Drift>),
    texts: &Texts,
) -> Result<(Findings, Vec<Drift>)> {
    let (mut found, drift) = check(plan);
    if let Some(refusal) = refused {
        found.errors.insert(0, prompts::note(worker_dir, "plan-refused", &refusal.lines(texts))?);
        found.tickets.extend(refusal.numbers());
    }
    heads.name_lost(&mut found, texts);
    Ok((found, drift))
}

pub fn for_report(worker_dir: &Path, text: &str, checklist: &str, texts: &Texts) -> Result<Option<String>> {
    let found = plan_check::check(text, Some(checklist), texts);
    if !names_tasks(text) || found.errors.is_empty() {
        return Ok(None);
    }
    message(worker_dir, text, &found, &[]).map(Some)
}

#[cfg(test)]
mod tests {
    use crate::texts::tests::shipped;
    use std::path::PathBuf;

    use super::*;
    use crate::plan::splice::tests::{CHECKLIST, PLAN, broken};

    fn worker_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker")
    }

    #[test]
    fn only_a_report_with_a_plan_with_errors_goes_back() {
        let message = |text: &str| for_report(&worker_dir(), text, CHECKLIST, &shipped()).unwrap();
        assert!(message(&broken()).is_some_and(|m| m.contains("- error: Task 5: no `Use:` field")));
        assert_eq!(message(PLAN), None, "a plan without errors");
        assert_eq!(message("Status: blocked\n\nThe goal names no checklist line C9.\n"), None, "no plan");
        assert_eq!(message("Status: done\n\n## Task list\n\nnone\n"), None, "a heading that is no task");
        let fenced = format!("Status: done\n\n```markdown\n{PLAN}```\n");
        assert!(message(&fenced).is_some_and(|m| m.contains("inside a code block") && m.contains("write the whole corrected plan")), "a plan in a code block");
    }

    #[test]
    fn the_correction_of_a_real_plan_names_only_its_two_tickets_with_errors() {
        let text = for_report(&worker_dir(), &broken(), CHECKLIST, &shipped()).unwrap().unwrap();
        assert!(text.contains("The errors name the tickets of these tasks: 5, 6."), "{text}");
        assert!(text.contains("- error: Task 5: no `Use:` field") && text.contains("- error: Task 6: no `Steps:` field"), "{text}");
        assert!(!text.contains('{') && !text.contains("whole corrected plan"), "{text}");
    }

    #[test]
    fn a_correction_asks_for_the_whole_plan_only_when_a_ticket_has_no_one_place() {
        let drift = |task: Option<u64>| Drift { task, text: "x".into(), speed: false };
        let found = |tickets: &[u64]| Findings { errors: vec!["e".into()], tickets: tickets.iter().copied().collect(), ..Findings::default() };
        let twice = format!("{PLAN}\n## Task 5: again\n\nRole: coder\n");
        for (plan, found, drift, expected) in [
            (PLAN, found(&[2]), vec![], Some(BTreeSet::from([2]))),
            (PLAN, found(&[]), vec![drift(Some(1)), drift(None)], Some(BTreeSet::from([1]))),
            (PLAN, found(&[2]), vec![drift(Some(3))], Some(BTreeSet::from([2, 3]))),
            (PLAN, found(&[]), vec![drift(None)], Some(BTreeSet::new())),
            (twice.as_str(), found(&[2]), vec![], None),
            ("```\n## Task 1: a\n```\n", found(&[]), vec![], None),
        ] {
            assert_eq!(tickets_to_fix(plan, &found, &drift), expected, "{:?} {drift:?}", found.tickets);
        }
        let plan_wide = Findings { errors: vec!["The plan has no section `## Chosen values`.".into()], ..Findings::default() };
        let text = message(&worker_dir(), PLAN, &plan_wide, &[]).unwrap();
        assert!(text.contains("tickets of these tasks: none.") && text.contains("such as `## Chosen values`"), "{text}");
    }

    #[test]
    fn a_correction_that_fails_keeps_the_last_plan_with_its_errors() {
        let check = |plan: &str| (Findings { errors: vec![format!("{} lines", plan.lines().count())], ..Findings::default() }, Vec::new());
        let fixed = "Status: done\n\n## Task 1: a\n\nRole: senior\nGoal: b.\n";
        for (fails_at, expected) in [(1, "Status: done\n\n## Task 1: a\n\nRole: coder\n"), (2, fixed)] {
            let mut ask = |round: usize, _: &str| {
                if round == fails_at { anyhow::bail!("the planner ended with exit status: 3. Its last report:\nStatus: partial") } else { Ok(fixed.to_string()) }
            };
            let plan = "Status: done\n\n## Task 1: a\n\nRole: coder\n".to_string();
            let (out, found, _) = rounds(&worker_dir(), plan, None, Left::Skeleton, &check, &mut ask, &shipped()).unwrap();
            assert_eq!(out, expected, "round {fails_at} fails");
            assert_eq!(found.errors, [format!("{} lines", expected.lines().count())]);
        }
    }

    #[test]
    fn a_ticket_that_would_lose_another_stays_out_and_the_next_round_asks_only_for_it() {
        let plan = "Status: done\n\n## Task 1: a\n\nRole: coder\n\n## Task 2: b\n\nRole: coder\n\n## Task 3: c\n\nRole: coder\nDepends on: Task 2\n";
        let check = |plan: &str| {
            let errors = if plan.contains("## Task 2: b\n\nRole: coder") || !plan.contains("b two") { vec!["Task 2: wrong role".to_string()] } else { vec![] };
            (Findings { errors, tickets: BTreeSet::from([2]), ..Findings::default() }, Vec::new())
        };
        // The split of task 2 writes its second half at the number of task 3, under a new title.
        let split = "Status: done\n\n## Task 2: b\n\nRole: senior\n\n## Task 3: b two\n\nRole: senior\n";
        let at_a_free_number = "Status: done\n\n## Task 5: b two\n\nRole: senior\n";
        let after_split = plan.replacen("## Task 2: b\n\nRole: coder", "## Task 2: b\n\nRole: senior", 1);
        for (second, expected, refused_last) in [(at_a_free_number, format!("{after_split}## Task 5: b two\n\nRole: senior\n\n"), false), (split, after_split.clone(), true)] {
            let answers = [split, second];
            let mut messages = Vec::new();
            let mut ask = |round: usize, text: &str| {
                messages.push(text.to_string());
                Ok(answers[round - 1].to_string())
            };
            let (out, found, _) = rounds(&worker_dir(), plan.to_string(), None, Left::Skeleton, &check, &mut ask, &shipped()).unwrap();
            assert_eq!(out, expected, "the rest of the answer is in the plan, and the ticket of task 3 is as it was");
            assert!(messages[0].contains("tickets of these tasks: 2.") && messages[0].contains("`## Task N: removed`"), "{}", messages[0]);
            assert!(messages[1].contains("so the script left them out") && messages[1].contains("- Task 3: `c` in the plan, `b two` in the answer"), "{}", messages[1]);
            assert!(messages[1].contains("tickets of these tasks: 2, 3.") && !messages[1].contains("write the whole corrected plan"), "{}", messages[1]);
            assert_eq!(found.errors.iter().any(|e| e.contains("- Task 3: `c` in the plan, `b two` in the answer")), refused_last, "{:?}", found.errors);
        }
    }
}
