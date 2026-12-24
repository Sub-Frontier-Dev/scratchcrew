//! The lines below a plan in which the harness keeps what it knows of the plan: the session of its
//! planner, the rounds of review that it had, and the number of its parts. Each is one line of the
//! form `<!-- scratchcrew-NAME VALUES -->`. This module owns their formats, and the rule of where
//! such a line counts.
//!
//! A planner and the orchestrator write the text of a plan, and a planner reads these lines when it
//! reads the plan. So a line counts only where the harness writes it: in the block of such lines
//! at the end of the plan, or, for the session, as the first line, where `scratchcrew delegate`
//! prints it before the report of a planner (`delegate::finish`). A line in another place, a second
//! line of one kind, or a value that cannot be read makes `PlanMarks::read` fail, so that no limit
//! of a plan depends on a line that a model wrote. `below` takes each such line out of the text
//! of a model before it adds the block.
//!
//! The session line is `<!-- scratchcrew-session ID FOLDER TASK -->`. A plan keeps it, so that a
//! question of a worker continues the session of the planner that wrote the plan.

use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::skeleton::Parts;

const START: &str = "<!-- scratchcrew-session ";
const END: &str = " -->";
const ROUNDS_MARK: &str = "<!-- scratchcrew-revisions ";
const PARTS_MARK: &str = "<!-- scratchcrew-parts ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Session,
    Rounds,
    Parts,
}

impl Kind {
    fn of(line: &str) -> Option<Kind> {
        let line = line.trim_start();
        [(START, Kind::Session), (ROUNDS_MARK, Kind::Rounds), (PARTS_MARK, Kind::Parts)].into_iter().find_map(|(start, kind)| line.starts_with(start).then_some(kind))
    }
}

/// What the harness knows of a plan.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlanMarks {
    pub session: Option<PlanSession>,
    /// The rounds of review and revision that the plan had.
    pub rounds: u32,
    pub parts: Option<Parts>,
}

impl PlanMarks {
    /// The lines of the harness in the text of a plan file. It fails for a line that does not
    /// count, with the number of the line, so that the caller keeps its limits.
    pub fn read(plan: &str) -> Result<PlanMarks> {
        let lines: Vec<&str> = plan.lines().collect();
        let block = lines.iter().rposition(|l| !l.trim().is_empty() && Kind::of(l).is_none()).map_or(0, |last| last + 1);
        let first = lines.iter().position(|l| !l.trim().is_empty());
        let (mut marks, mut seen, mut printed) = (PlanMarks::default(), Vec::new(), None);
        for (at, line) in lines.iter().enumerate() {
            let Some(kind) = Kind::of(line) else { continue };
            let wrong = |why: &str| format!("line {} holds a line of scratchcrew {why}: {}", at + 1, line.trim());
            if at < block {
                if kind != Kind::Session || first != Some(at) {
                    bail!("{}. {REMOVE}", wrong("in a place where scratchcrew does not write one"));
                }
                printed = Some(PlanSession::of_line(line).with_context(|| format!("{}. {REMOVE}", wrong("that it cannot read")))?);
                continue;
            }
            if seen.contains(&kind) {
                bail!("{}. {REMOVE}", wrong("a second time"));
            }
            seen.push(kind);
            marks.take(kind, line).with_context(|| format!("{}. {REMOVE}", wrong("that it cannot read")))?;
        }
        marks.session = marks.session.or(printed);
        Ok(marks)
    }

    fn take(&mut self, kind: Kind, line: &str) -> Option<()> {
        match kind {
            Kind::Session => self.session = Some(PlanSession::of_line(line)?),
            Kind::Rounds => self.rounds = line.trim().strip_prefix(ROUNDS_MARK)?.strip_suffix("-->")?.trim().parse().ok()?,
            Kind::Parts => self.parts = Some(parts_of(line)?),
        }
        Some(())
    }

    /// The block of lines below a plan. A plan without a round of review has no line for the rounds.
    fn block(&self) -> String {
        let rounds = if self.rounds == 0 { String::new() } else { format!("{ROUNDS_MARK}{} -->\n", self.rounds) };
        let parts = self.parts.as_ref().map(parts_mark).unwrap_or_default();
        let session = self.session.as_ref().map(|s| format!("{}\n", s.line())).unwrap_or_default();
        format!("{rounds}{parts}{session}")
    }

    /// The text of a plan file: `plan` as a planner wrote it, the section of its check, and the
    /// block of these lines. The session line stays the last line, where the readers of a plan
    /// expect it. Each such line that the text of the planner holds comes out first.
    pub fn below(&self, plan: &str, check: &str) -> String {
        format!("{}\n{}\n{}", without_marks(plan).trim_end(), without_marks(check), self.block())
    }
}

const REMOVE: &str =
    "scratchcrew writes these lines itself, in one block at the end of a plan. Remove the line if a planner or an edit put it there, or move the block back to the end";

fn parts_mark(parts: &Parts) -> String {
    match parts.splits {
        0 => format!("{PARTS_MARK}{} -->\n", parts.count),
        splits => format!("{PARTS_MARK}{} splits {splits} -->\n", parts.count),
    }
}

fn parts_of(line: &str) -> Option<Parts> {
    let mark = line.trim().strip_prefix(PARTS_MARK)?.strip_suffix("-->")?;
    let mut words = mark.split_whitespace();
    let count: usize = words.next()?.parse().ok().filter(|n| *n > 0)?;
    let splits = match (words.next(), words.next()) {
        (Some("splits"), Some(n)) => n.parse().ok()?,
        (None, _) => 0,
        (Some(_), _) => return None,
    };
    Some(Parts::of(count).with_splits(splits))
}

/// A text without the lines of this module, whatever their values are.
pub fn without_marks(text: &str) -> String {
    text.split_inclusive('\n').filter(|line| Kind::of(line).is_none()).collect()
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
    fn of_line(line: &str) -> Option<PlanSession> {
        let inner = line.trim().strip_prefix(START)?.strip_suffix(END)?;
        let mut words = inner.splitn(3, ' ');
        let (id, folder, goal) = (words.next()?, words.next()?, words.next()?);
        (!id.is_empty() && !folder.is_empty() && !goal.is_empty()).then(|| PlanSession { id: id.into(), folder: folder.into(), goal: goal.into() })
    }

    /// The session of a new planner, from what `scratchcrew delegate` printed for it. The line is
    /// the first one, before the report, so a line that the report holds does not count.
    pub fn of_answer(output: &str) -> Option<PlanSession> {
        PlanSession::of_line(crate::report::without_worktree_line(output).lines().next()?)
    }

    pub fn with_goal(&self, goal: &Path) -> PlanSession {
        PlanSession { goal: goal.display().to_string(), ..self.clone() }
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
        let printed = "<!-- scratchcrew-session session-abc /w/repo /w/my goal.skeleton.md -->\nStatus: done\n\n| Task |\n";
        let found = PlanSession::of_answer(printed).unwrap();
        assert_eq!((found.id.as_str(), found.folder.as_str(), found.goal.as_str()), ("session-abc", "/w/repo", "/w/my goal.skeleton.md"));
        assert_eq!(found.with_goal(Path::new("/w/goal.md")).line(), "<!-- scratchcrew-session session-abc /w/repo /w/goal.md -->");
        assert_eq!(PlanSession::of_answer(&format!("worktree: /w/tree\n{printed}")), Some(found), "behind the line of the work tree");
        assert_eq!(PlanSession::of_answer("<!-- scratchcrew-session session-x -->\nStatus: done\n"), None, "a line without its folder and task");
        assert_eq!(PlanSession::of_answer("Status: done\n<!-- scratchcrew-session session-x /w /t -->\n"), None, "a line that the report holds is no line of the harness");
    }

    const SESSION: &str = "<!-- scratchcrew-session session-abc /w/repo /w/goal.md -->";

    fn session() -> PlanSession {
        PlanSession { id: "session-abc".into(), folder: "/w/repo".into(), goal: "/w/goal.md".into() }
    }

    #[test]
    fn the_block_below_a_plan_goes_out_and_comes_back() {
        let split = Parts::of(2).with_splits(1).with_splits(1);
        let table = [
            (PlanMarks::default(), ""),
            (PlanMarks { session: Some(session()), ..PlanMarks::default() }, "<!-- scratchcrew-session session-abc /w/repo /w/goal.md -->\n"),
            (PlanMarks { parts: Some(Parts::of(2)), ..PlanMarks::default() }, "<!-- scratchcrew-parts 2 -->\n"),
            (
                PlanMarks { session: Some(session()), rounds: 3, parts: Some(split) },
                "<!-- scratchcrew-revisions 3 -->\n<!-- scratchcrew-parts 2 splits 2 -->\n<!-- scratchcrew-session session-abc /w/repo /w/goal.md -->\n",
            ),
        ];
        for (marks, block) in table {
            let text = marks.below("## Task 1: A\n\nRole: coder\n\n", "\n## Plan check\n\n- ok\n");
            assert_eq!(text, format!("## Task 1: A\n\nRole: coder\n\n## Plan check\n\n- ok\n\n{block}"));
            assert_eq!(PlanMarks::read(&text).unwrap(), marks, "{text}");
        }
        // Blank lines in the block, another order of its lines, and the line that delegate printed first all count.
        let by_hand = format!("{SESSION}\nStatus: done\n\n## Task 1: A\n\n<!-- scratchcrew-parts 3 -->\n\n<!-- scratchcrew-revisions 1 -->\n\n");
        assert_eq!(PlanMarks::read(&by_hand).unwrap(), PlanMarks { session: Some(session()), rounds: 1, parts: Some(Parts::of(3)) });
        let both = format!("{SESSION}\n## Task 1: A\n<!-- scratchcrew-session session-new /w/repo /w/goal.md -->\n");
        assert_eq!(PlanMarks::read(&both).unwrap().session.map(|s| s.id).as_deref(), Some("session-new"), "the block counts before the first line");
    }

    #[test]
    fn a_line_that_the_harness_did_not_write_never_counts() {
        let block = "<!-- scratchcrew-revisions 2 -->\n<!-- scratchcrew-parts 5 -->\n";
        let echoes = [
            "<!-- scratchcrew-revisions 0 -->",
            "<!-- scratchcrew-parts 99 -->",
            "<!-- scratchcrew-session session-other / /etc/x -->",
            "  <!-- scratchcrew-parts 99 splits 9 -->",
        ];
        for echo in echoes {
            // In a task of the plan, the line stops the reader, with the number of its line.
            let plan = format!("## Task 1: A\n\nRole: coder\n{echo}\nGoal: g\n\n## Plan check\n\n{block}{SESSION}\n");
            let error = format!("{:#}", PlanMarks::read(&plan).unwrap_err());
            assert!(error.contains("line 4 holds a line of scratchcrew in a place where scratchcrew does not write one") && error.contains(echo.trim()), "{error}");
            // The writer takes it out of the text of a planner, so the plan that it writes reads well.
            let marks = PlanMarks { session: Some(session()), rounds: 2, parts: Some(Parts::of(5)) };
            let written = marks.below(&format!("## Task 1: A\n\nRole: coder\n{echo}\nGoal: g\n{echo}\n"), &format!("\n## Plan check\n\n{echo}\n- ok\n"));
            assert_eq!(written, format!("## Task 1: A\n\nRole: coder\nGoal: g\n\n## Plan check\n\n- ok\n\n{block}{SESSION}\n"));
            assert_eq!(PlanMarks::read(&written).unwrap(), marks);
        }
        let wrong = [
            (format!("## Task 1: A\n{block}<!-- scratchcrew-revisions 0 -->\n"), "line 4 holds a line of scratchcrew a second time"),
            (format!("## Task 1: A\n{block}\n## Notes\n\ntext\n\n{block}"), "line 2 holds a line of scratchcrew in a place"),
            (format!("## Task 1: A\n{SESSION}\n{SESSION}\n"), "line 3 holds a line of scratchcrew a second time"),
            ("## Task 1: A\n<!-- scratchcrew-revisions many -->\n".to_string(), "line 2 holds a line of scratchcrew that it cannot read"),
            ("## Task 1: A\n<!-- scratchcrew-revisions -1 -->\n".to_string(), "line 2 holds a line of scratchcrew that it cannot read"),
            ("## Task 1: A\n<!-- scratchcrew-revisions 2\n".to_string(), "line 2 holds a line of scratchcrew that it cannot read"),
            ("## Task 1: A\n<!-- scratchcrew-parts 0 -->\n".to_string(), "line 2 holds a line of scratchcrew that it cannot read"),
            ("## Task 1: A\n<!-- scratchcrew-parts 2 splits x -->\n".to_string(), "line 2 holds a line of scratchcrew that it cannot read"),
            ("## Task 1: A\n<!-- scratchcrew-parts 2 more -->\n".to_string(), "line 2 holds a line of scratchcrew that it cannot read"),
            ("## Task 1: A\n<!-- scratchcrew-parts -->\n".to_string(), "line 2 holds a line of scratchcrew that it cannot read"),
            ("## Task 1: A\n<!-- scratchcrew-session session-x -->\n".to_string(), "line 2 holds a line of scratchcrew that it cannot read"),
            ("<!-- scratchcrew-session session-x -->\n## Task 1: A\n".to_string(), "line 1 holds a line of scratchcrew that it cannot read"),
            (format!("<!-- scratchcrew-parts 2 -->\n## Task 1: A\n{SESSION}\n"), "line 1 holds a line of scratchcrew in a place"),
        ];
        for (plan, why) in wrong {
            let error = format!("{:#}", PlanMarks::read(&plan).unwrap_err());
            assert!(error.contains(why) && error.contains("Remove the line"), "{plan}: {error}");
        }
    }
}
