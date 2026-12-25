//! The notes of `scratchcrew run` for the worker of a task that goes on: after a check that failed,
//! a conflict, a review with findings, or a worker that did not finish. The texts are the parts
//! `run-…` of `worker/prompts/notes.md`. This module names the parts and fills them. `Task` owns
//! the rule of when a note goes out.

use std::path::Path;

use anyhow::{Context, Result};

use scratchcrew_base::prompts::{fill, parts};

/// The texts of the notes, read once, so that a step of a task reads no file.
pub struct Notes {
    no_service: String,
    at_limit: String,
    unfinished: String,
    earlier: String,
    check_failed: String,
    check_ending_failed: String,
    check_ending_timed_out: String,
    check_merged_work: String,
    conflict: String,
    base_conflict: String,
    markers_left: String,
    review_fix: String,
}

/// How a check that gives a note ended.
#[derive(Debug, Clone, Copy)]
pub enum Ending {
    Failed,
    TimedOut { minutes: u64 },
}

impl Notes {
    pub fn load(worker_dir: &Path) -> Result<Notes> {
        let file = worker_dir.join("prompts/notes.md");
        let text = std::fs::read_to_string(&file).with_context(|| format!("cannot read {}", file.display()))?;
        let all = parts(&text);
        let part = |name: &str| {
            let body = all.iter().find(|(n, _)| *n == name).with_context(|| format!("no note {name} in {}", file.display()))?.1;
            Ok::<String, anyhow::Error>(body.trim().to_string())
        };
        Ok(Notes {
            no_service: part("run-no-service")?,
            at_limit: part("run-at-limit")?,
            unfinished: part("run-unfinished")?,
            earlier: part("run-earlier-note")?,
            check_failed: part("run-check-failed")?,
            check_ending_failed: part("run-check-ending-failed")?,
            check_ending_timed_out: part("run-check-ending-timed-out")?,
            check_merged_work: part("run-check-merged-work")?,
            conflict: part("run-conflict")?,
            base_conflict: part("run-base-conflict")?,
            markers_left: part("run-markers-left")?,
            review_fix: part("run-review-fix")?,
        })
    }

    pub fn no_service(&self) -> String {
        self.no_service.clone()
    }

    pub fn at_limit(&self) -> String {
        self.at_limit.clone()
    }

    /// For a new worker after one that did not finish for the reason `why`. `earlier` is the note
    /// that the worker before had and did not act on.
    pub fn unfinished(&self, why: &str, earlier: Option<&str>) -> String {
        let note = fill(&self.unfinished, &[("WHY", why)]);
        match earlier {
            Some(earlier) => format!("{note}\n\n{}", fill(&self.earlier, &[("TEXT", earlier)])),
            None => note,
        }
    }

    /// `command` is the check in code marks, and `merged_work` says that it ran on the change
    /// together with the work of other tasks.
    pub fn check_failed(&self, command: &str, ending: Ending, merged_work: bool, output: &str) -> String {
        let ending = match ending {
            Ending::Failed => self.check_ending_failed.clone(),
            Ending::TimedOut { minutes } => fill(&self.check_ending_timed_out, &[("MINUTES", &minutes.to_string())]),
        };
        let merged = if merged_work { format!(" {}", self.check_merged_work) } else { String::new() };
        fill(&self.check_failed, &[("COMMAND", command), ("ENDING", &ending), ("MERGED", &merged), ("OUTPUT", output)])
    }

    pub fn conflict(&self, files: &[String]) -> String {
        fill(&self.conflict, &[("FILES", &files.join(", "))])
    }

    /// `note` says whose change came into the work tree and that it wins.
    pub fn base_conflict(&self, note: &str, files: &[String]) -> String {
        format!("{note}\n\n{}", fill(&self.base_conflict, &[("FILES", &files.join(", "))]))
    }

    pub fn markers_left(&self, files: &[String]) -> String {
        fill(&self.markers_left, &[("FILES", &files.join(", "))])
    }

    pub fn review_fix(&self, findings: &str) -> String {
        fill(&self.review_fix, &[("TEXT", findings)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_note_takes_its_values_and_leaves_no_name_open() {
        let notes = Notes::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker")).unwrap();
        let files = ["src/a.rs".to_string(), "src/b.rs".to_string()];
        let table = [
            (notes.no_service(), vec!["The model server gave no answer"]),
            (notes.at_limit(), vec!["The time limit that the user set"]),
            (notes.unfinished("its report says partial", None), vec![": its report says partial. Its work is in your work tree"]),
            (notes.unfinished("why", Some("Fix the check.")), vec![": why. ", "\n\nThe earlier worker had to do this too:\n\nFix the check."]),
            (
                notes.check_failed("`make test`", Ending::Failed, false, "error: x"),
                vec!["ran `make test` in your work tree, and it did not end with exit status 0. Its last lines:\n\n```text\nerror: x\n```\n\n"],
            ),
            (
                notes.check_failed("`make test`", Ending::TimedOut { minutes: 30 }, true, "x"),
                vec!["it ran longer than 30 minutes, so", " never comes keeps a check from ending", ". The check ran on your change together with", " Its last lines:"],
            ),
            (notes.conflict(&files), vec!["(lines that start with <<<<<<<, ======= and >>>>>>>): src/a.rs, src/b.rs.\n\nResolve each conflict"]),
            (notes.base_conflict("Task 1 changed.", &files), vec!["Task 1 changed.\n\nThese files now hold conflict markers", ": src/a.rs, src/b.rs. Remove every marker."]),
            (notes.markers_left(&files), vec!["Conflict markers remain in src/a.rs, src/b.rs. Resolve"]),
            (notes.review_fix("1. must fix: x"), vec!["A task-reviewer checked the change of this task", "Status line.\n\n1. must fix: x"]),
        ];
        for (note, holds) in table {
            assert!(!note.contains('{') && note == note.trim(), "{note}");
            for text in holds {
                assert!(note.contains(text), "{text} is not in: {note}");
            }
        }
        // A value is never searched for a name, so the text of a worker stays as it is.
        assert!(
            notes.check_failed("`echo {OUTPUT}`", Ending::Failed, false, "{MERGED}").contains("ran `echo {OUTPUT}` in")
                && notes.review_fix("{TEXT} {WHY}").ends_with("{TEXT} {WHY}")
        );
    }

    #[test]
    fn a_notes_file_without_a_part_stops_the_run_before_it_starts() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-run-notes-{}", scratchcrew_base::paths::random_hex(6)));
        std::fs::create_dir_all(dir.join("prompts")).unwrap();
        std::fs::write(dir.join("prompts/notes.md"), "<!-- part run-no-service -->\ntext\n").unwrap();
        let error = Notes::load(&dir).err().map(|e| format!("{e:#}")).unwrap_or_default();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(error.contains("no note run-at-limit in"), "{error}");
    }
}
