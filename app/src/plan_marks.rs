//! The lines below a plan in which the harness keeps what it knows of the plan: the session of its
//! planner, the rounds of review that it had, and the number of its parts. Each is one line of the
//! form `<!-- scratchcrew-NAME VALUES -->`. This module owns their formats.
//!
//! The session line is `<!-- scratchcrew-session ID FOLDER TASK -->`. `scratchcrew delegate` prints
//! it with the report of a planner (`delegate::finish`). A plan keeps it, so that a question of a
//! worker continues the session of the planner that wrote the plan.

use std::path::Path;

use crate::skeleton::Parts;

const START: &str = "<!-- scratchcrew-session ";
const END: &str = " -->";
const ROUNDS_MARK: &str = "<!-- scratchcrew-revisions ";
const PARTS_MARK: &str = "<!-- scratchcrew-parts ";

/// The rounds of review and revision that the plan had. 0 for a plan without the line.
pub fn rounds_of(plan: &str) -> u32 {
    plan.lines().find_map(|l| l.trim().strip_prefix(ROUNDS_MARK)?.strip_suffix("-->")?.trim().parse().ok()).unwrap_or(0)
}

pub fn rounds_mark(rounds: u32) -> String {
    format!("{ROUNDS_MARK}{rounds} -->\n")
}

/// The line below a plan that keeps the number of its parts, so that a revision of the plan is
/// held to the same bound as its skeleton.
pub fn parts_mark(parts: &Parts) -> String {
    match parts.splits {
        0 => format!("{PARTS_MARK}{} -->\n", parts.count),
        splits => format!("{PARTS_MARK}{} splits {splits} -->\n", parts.count),
    }
}

pub fn parts_of(plan: &str) -> Option<Parts> {
    let mark = plan.lines().find_map(|l| l.trim().strip_prefix(PARTS_MARK)?.strip_suffix("-->"))?;
    let mut words = mark.split_whitespace();
    let count: usize = words.next()?.parse().ok().filter(|n| *n > 0)?;
    let splits = match (words.next(), words.next()) {
        (Some("splits"), Some(n)) => n.parse().ok()?,
        _ => 0,
    };
    Some(Parts::of(count).with_splits(splits))
}

/// A text without the lines of this module.
pub fn without_marks(text: &str) -> String {
    PlanSession::strip(text).split_inclusive('\n').filter(|l| !l.trim_start().starts_with(ROUNDS_MARK) && !l.trim_start().starts_with(PARTS_MARK)).collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanSession {
    pub id: String,
    pub folder: String,
    /// The task file of the planner. After `scratchcrew plan make`, the goal.
    pub goal: String,
}

/// A text without its first session line, such as the answer of a planner, whose report ends
/// with one.
pub fn without_line(text: &str) -> String {
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        if line.starts_with(START) && line.trim_end_matches('\n').ends_with("-->") && line.ends_with('\n') {
            return format!("{}{}", text.get(..at).unwrap_or_default(), text.get(at + line.len()..).unwrap_or_default());
        }
        at += line.len();
    }
    text.to_string()
}

impl PlanSession {
    pub fn find(text: &str) -> Option<PlanSession> {
        text.lines().find_map(|line| {
            let inner = line.strip_prefix(START)?.strip_suffix(END)?;
            let mut words = inner.splitn(3, ' ');
            let (id, folder, goal) = (words.next()?, words.next()?, words.next()?);
            (!id.is_empty() && !folder.is_empty() && !goal.is_empty()).then(|| PlanSession { id: id.into(), folder: folder.into(), goal: goal.into() })
        })
    }

    pub fn with_goal(&self, goal: &Path) -> PlanSession {
        PlanSession { goal: goal.display().to_string(), ..self.clone() }
    }

    pub(crate) fn strip(text: &str) -> String {
        text.split_inclusive('\n').filter(|line| PlanSession::find(line).is_none()).collect()
    }

    pub fn line(&self) -> String {
        format!("{START}{} {} {}{END}", self.id, self.folder, self.goal)
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_first_session_line_comes_out_of_an_answer() {
        assert_eq!(without_line("Status: done\n<!-- scratchcrew-session s /w /t -->\nAnswer: x\n"), "Status: done\nAnswer: x\n");
        assert_eq!(without_line("a\n<!-- scratchcrew-session s /w /t -->"), "a\n<!-- scratchcrew-session s /w /t -->", "a line without its end of line stays");
        assert_eq!(without_line("<!-- scratchcrew-session a -->\n<!-- scratchcrew-session b -->\n"), "<!-- scratchcrew-session b -->\n", "only the first");
        assert_eq!(without_line("no line\n"), "no line\n");
    }

    use super::*;

    #[test]
    fn the_line_goes_out_and_comes_back_with_a_space_in_the_task() {
        let report = "Status: done\n\n| Task |\n<!-- scratchcrew-session session-abc /w/repo /w/my goal.skeleton.md -->\n";
        let found = PlanSession::find(report).unwrap();
        assert_eq!((found.id.as_str(), found.folder.as_str(), found.goal.as_str()), ("session-abc", "/w/repo", "/w/my goal.skeleton.md"));
        assert_eq!(found.with_goal(Path::new("/w/goal.md")).line(), "<!-- scratchcrew-session session-abc /w/repo /w/goal.md -->");
        assert_eq!(PlanSession::find("Status: done\n<!-- scratchcrew-session session-x -->\n"), None, "a line without its folder and task");
        assert_eq!(PlanSession::strip(report), "Status: done\n\n| Task |\n");
    }

    #[test]
    fn the_mark_of_the_parts_keeps_the_splits_that_reviews_asked_for() {
        assert_eq!(parts_mark(&Parts::of(2)), "<!-- scratchcrew-parts 2 -->\n");
        let split = Parts::of(2).with_splits(1).with_splits(1);
        assert_eq!(parts_mark(&split), "<!-- scratchcrew-parts 2 splits 2 -->\n");
        assert_eq!(parts_of(&format!("## Task 1: A\n{}", parts_mark(&split))), Some(split));
        assert_eq!(parts_of("<!-- scratchcrew-parts 3 -->"), Some(Parts::of(3)));
        for wrong in ["<!-- scratchcrew-parts 0 -->", "<!-- scratchcrew-parts 2 splits x -->", "<!-- scratchcrew-parts -->"] {
            assert_eq!(parts_of(wrong), None, "{wrong}");
        }
    }
}
