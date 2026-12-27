//! The head of a plan: the lines before its first `## ` heading. No worker gets them, and a
//! correction or a revision replaces sections by their heading, so it can never change them. The
//! head holds the Status line and the title of the plan, and this module takes any other text out.
//! User: `plan_fix`, for each text that becomes the plan.

use super::{Heading, sections};
use crate::report;
use crate::texts::Texts;

const SHOWN: usize = 80;

/// The lines that the head lost.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct LeftOut {
    lines: usize,
    first: String,
}

impl LeftOut {
    pub(crate) fn line(&self, texts: &Texts) -> String {
        texts.say("head-lines-before-the-first-heading", &[("LINES", &self.lines), ("FIRST", &self.first)])
    }
}

/// The plan with a clean head, and what is gone. A text without a section is no plan, such as the
/// report of a blocked planner, and stays as it is.
pub(crate) fn cleaned(plan: &str) -> (String, Option<LeftOut>) {
    let all = sections(plan);
    let [head, _, ..] = all.as_slice() else { return (plan.to_string(), None) };
    if head.heading != Heading::Start {
        return (plan.to_string(), None);
    }
    let status = report::status_line(head.text);
    let lines: Vec<&str> = head.text.lines().filter(|line| !line.trim().is_empty()).collect();
    // A cut ticket can hold comments that look like a title, so only the line above the sections is one.
    let title = lines.last().copied().filter(|line| line.starts_with("# "));
    let kept: Vec<&str> = status.into_iter().chain(title).collect();
    let mut gone = lines.iter().filter(|line| !kept.contains(line));
    let Some(first) = gone.next() else { return (plan.to_string(), None) };
    let left_out = LeftOut { lines: 1 + gone.count(), first: first.trim().chars().take(SHOWN).collect() };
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
            ("an introduction below the title", "Status: done\n\n# Plan\n\nIt has one task.\n", "Status: done\n\n", 2, "# Plan"),
            ("a part of a table", "| C1 | a |\n| C2 | b |\n", "", 2, "| C1 | a |"),
        ];
        for (name, head, kept, lines, first) in cases {
            let (plan, left_out) = cleaned(&format!("{head}{SECTIONS}"));
            assert_eq!(plan, format!("{kept}{SECTIONS}"), "{name}");
            assert_eq!(left_out, Some(LeftOut { lines, first: first.into() }), "{name}");
        }
    }

    #[test]
    fn a_plan_with_a_clean_head_and_a_text_without_sections_stay_byte_for_byte() {
        for head in ["", "\n", "Status: done\n", "Status: done\n\n\n# Plan: a\n", "# Plan\n\n"] {
            let plan = format!("{head}{SECTIONS}");
            assert_eq!(cleaned(&plan), (plan.clone(), None), "{head:?}");
        }
        for text in ["", "Status: blocked\n\nThe goal names no file.\n", "Text.\n\n```\n## Task 1: a\n```\n"] {
            assert_eq!(cleaned(text), (text.to_string(), None), "{text:?}");
        }
    }

    #[test]
    fn the_line_for_the_plan_check_names_the_first_line_in_short() {
        let (_, left_out) = cleaned(&format!("{}\n{SECTIONS}", "é".repeat(200)));
        let line = left_out.unwrap().line(&shipped());
        assert!(line.contains("(lines: 1)") && line.contains(&"é".repeat(SHOWN)) && !line.contains(&"é".repeat(SHOWN + 1)) && !line.contains('{'), "{line}");
    }
}
