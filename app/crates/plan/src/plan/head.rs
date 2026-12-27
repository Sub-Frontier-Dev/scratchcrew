//! The head of a plan: the lines before its first `## ` heading. No worker gets them, and a
//! correction or a revision replaces sections by their heading, so it can never change them. The
//! head holds the Status line and the title of the plan, and this module takes any other text out.
//! User: `plan_fix`, for each text that becomes the plan.

use std::collections::BTreeSet;

use super::{Heading, heading_of, sections};
use crate::plan_check::Findings;
use crate::report;
use crate::texts::Texts;

const SHOWN: usize = 80;

/// The lines that a head lost.
#[derive(Debug, PartialEq, Eq)]
struct LeftOut {
    lines: usize,
    first: String,
    /// The tickets that stood in these lines and are nowhere else in the plan. A code fence without
    /// its pair hides a heading from `sections`.
    tickets: BTreeSet<u64>,
}

/// What the heads of a plan lost over the rounds of its corrections.
#[derive(Debug, Default)]
pub(crate) struct Heads {
    left_out: Vec<LeftOut>,
    /// The lost tickets that no answer of the planner wrote again or removed.
    lost: BTreeSet<u64>,
}

impl Heads {
    /// The plan with a clean head.
    pub(crate) fn clean(&mut self, plan: &str) -> String {
        let (plan, left_out) = cleaned(plan);
        if let Some(left_out) = left_out {
            self.lost.extend(&left_out.tickets);
            self.left_out.push(left_out);
        }
        plan
    }

    /// The tickets that the planner wrote in `answer`, also as removed, are lost no more.
    pub(crate) fn heard(&mut self, answer: &str) {
        for number in tickets(answer) {
            self.lost.remove(&number);
        }
    }

    /// Each lost ticket is an error, so that the planner writes it again.
    pub(crate) fn name_lost(&self, found: &mut Findings, texts: &Texts) {
        found.errors.extend(self.lost.iter().map(|number| texts.say("head-ticket-in-a-code-block", &[("NUMBER", number)])));
        found.tickets.extend(&self.lost);
    }

    pub(crate) fn warnings(&self, texts: &Texts) -> Vec<String> {
        self.left_out.iter().map(|gone| texts.say("head-lines-before-the-first-heading", &[("LINES", &gone.lines), ("FIRST", &gone.first)])).collect()
    }
}

/// The numbers of the task sections of a text.
fn tickets(text: &str) -> BTreeSet<u64> {
    sections(text).iter().filter_map(|section| task_number(section.heading)).collect()
}

fn task_number(heading: Heading) -> Option<u64> {
    match heading {
        Heading::Task(number, _) => Some(number),
        Heading::Start | Heading::Other(_) => None,
    }
}

/// The plan with a clean head, and what is gone. A text without a ticket is no plan, such as the
/// report of a blocked planner, and stays as it is.
fn cleaned(plan: &str) -> (String, Option<LeftOut>) {
    let (all, kept_tickets) = (sections(plan), tickets(plan));
    let Some(head) = all.first().filter(|first| first.heading == Heading::Start && !kept_tickets.is_empty()) else { return (plan.to_string(), None) };
    let status = report::status_line(head.text);
    let lines: Vec<&str> = head.text.lines().filter(|line| !line.trim().is_empty()).collect();
    // A cut ticket can hold comments that look like a title, so only the first or the last line beside the Status line is one.
    let beside: Vec<&str> = lines.iter().copied().filter(|line| Some(*line) != status).collect();
    let title = [beside.first(), beside.last()].into_iter().flatten().copied().find(|line| line.starts_with("# "));
    let (kept, gone): (Vec<&str>, Vec<&str>) = lines.into_iter().partition(|line| Some(*line) == status || Some(*line) == title);
    let Some(first) = gone.first() else { return (plan.to_string(), None) };
    let hidden = gone.iter().filter_map(|line| heading_of(line)).filter_map(task_number).filter(|number| !kept_tickets.contains(number)).collect();
    let left_out = LeftOut { lines: gone.len(), first: first.trim().chars().take(SHOWN).collect(), tickets: hidden };
    let rest = plan.strip_prefix(head.text).unwrap_or_default();
    (kept.iter().map(|line| format!("{line}\n\n")).collect::<String>() + rest, Some(left_out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::texts::tests::shipped;

    const SECTIONS: &str = "## Specification\n\n`a.md`\n\n## Task 1: a\n\nRole: coder\n";

    #[test]
    fn only_the_status_line_and_the_title_stay_before_the_sections() {
        let cases = [
            ("the end of a cut ticket", "The rest:\n\n```sh\n# start\n./run\n```\n\nCheck: `make`\nDepends on: Task 1.\n\n", "", 7, "The rest:"),
            (
                "words around the Status line",
                "All errors are fixed.\n\n**Status:** done\n\nHere is the plan.\n\n# Plan: größer\n\n",
                "**Status:** done\n\n# Plan: größer\n\n",
                2,
                "All errors are fixed.",
            ),
            ("an introduction below the title", "Status: done\n\n# Plan\n\nIt has one task.\n", "Status: done\n\n# Plan\n\n", 1, "It has one task."),
            ("a comment of a cut ticket in the middle", "The rest:\n# start\n./run\n", "", 3, "The rest:"),
            ("a part of a table", "| C1 | a |\n| C2 | b |\n", "", 2, "| C1 | a |"),
        ];
        for (name, head, kept, lines, first) in cases {
            let (plan, left_out) = cleaned(&format!("{head}{SECTIONS}"));
            assert_eq!(plan, format!("{kept}{SECTIONS}"), "{name}");
            assert_eq!(left_out, Some(LeftOut { lines, first: first.into(), tickets: BTreeSet::new() }), "{name}");
        }
    }

    #[test]
    fn a_ticket_behind_a_fence_without_its_pair_is_lost_until_the_planner_writes_or_removes_it() {
        let ticket = |n: u32| format!("## Task {n}: t{n}\n\nRole: coder\n\n");
        // The fence that ends the block of the cut ticket reads as the start of a block.
        let block = "```sh\nmake\n```\n\n";
        let plan = format!("./run\n```\n\n{}{block}{}{}", ticket(2), ticket(3), ticket(1));
        for (answer, lost) in [(ticket(2), vec![]), ("## Task 2: removed\n".to_string(), vec![]), (ticket(3), vec![2])] {
            let mut heads = Heads::default();
            let clean = heads.clean(&plan);
            assert_eq!(heads.lost, BTreeSet::from([2]), "{clean}");
            let mut found = Findings::default();
            heads.name_lost(&mut found, &shipped());
            assert_eq!(found.tickets, BTreeSet::from([2]));
            assert!(matches!(found.errors.as_slice(), [error] if error.starts_with("Task 2: ")), "{:?}", found.errors);
            heads.heard(&answer);
            assert_eq!(heads.lost.iter().copied().collect::<Vec<_>>(), lost, "{answer}");
        }
        // The plan has the ticket too, so the copy in the head is no loss.
        let twice = format!("```\n{}```\n\n{}", ticket(1), ticket(1));
        let mut heads = Heads::default();
        assert_eq!(heads.clean(&twice), ticket(1));
        assert!(heads.lost.is_empty() && heads.warnings(&shipped()).len() == 1);
    }

    #[test]
    fn a_plan_with_a_clean_head_and_a_text_without_a_ticket_stay_byte_for_byte() {
        for head in ["", "\n", "Status: done\n", "Status: done\n\n\n# Plan: a\n", "# Plan\n\n", "# Plan: a\n\nStatus: done\n\n"] {
            let plan = format!("{head}{SECTIONS}");
            assert_eq!(cleaned(&plan), (plan.clone(), None), "{head:?}");
        }
        for text in [
            "",
            "Status: blocked\n\nThe goal names no file.\n",
            "Status: blocked\n\nThe goal names no file.\n\n## Open questions\n\n1. Which file?\n",
            "Text.\n\n```\n## Task 1: a\n```\n",
        ] {
            assert_eq!(cleaned(text), (text.to_string(), None), "{text:?}");
        }
    }

    #[test]
    fn the_line_for_the_plan_check_names_the_first_line_in_short() {
        let mut heads = Heads::default();
        heads.clean(&format!("{}\n{SECTIONS}", "é".repeat(200)));
        let line = heads.warnings(&shipped()).concat();
        assert!(line.contains("(lines: 1)") && line.contains(&"é".repeat(SHOWN)) && !line.contains(&"é".repeat(SHOWN + 1)) && !line.contains('{'), "{line}");
    }
}
