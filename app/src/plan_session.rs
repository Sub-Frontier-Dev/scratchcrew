//! The line `<!-- scratchcrew-session ID FOLDER TASK -->` that `scratchcrew delegate` puts below the report of a
//! planner. A plan keeps it, so that a question of a worker continues the session of the planner
//! that wrote the plan. This module owns its format. Writer: `delegate::finish`.

use std::path::Path;

const START: &str = "<!-- scratchcrew-session ";
const END: &str = " -->";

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
}
