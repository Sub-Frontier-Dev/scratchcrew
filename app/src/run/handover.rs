//! The handover of a task to a stronger role, as the run loop sees it: which role takes over, and
//! the notes of the harness for it. `state::Task` owns the rule of when a task is handed over.

use super::Runner;
use super::state::{Handover, State};

/// The role that takes a task over, with the notes for it.
pub(super) struct Texts {
    to: String,
    by_worker: String,
    by_reviews: String,
    too_early: String,
}

impl Texts {
    pub(super) fn handover(&self) -> Handover<'_> {
        Handover { to: &self.to, by_worker: &self.by_worker, by_reviews: &self.by_reviews, too_early: &self.too_early }
    }
}

impl Runner<'_> {
    /// The handover of task `n`, if its role has another role to hand over to. A note that cannot
    /// be read means no handover, so the task goes to the orchestrator as before.
    pub(super) fn handover(&self, n: u64) -> Option<Texts> {
        let to = scratchcrew_config::roles::hand_over_to(self.config, &self.state.tasks.get(&n)?.role)?;
        let notes = scratchcrew_base::prompts::Parts::load(&self.config.worker_dir, "notes.md")
            .inspect_err(|e| self.log(&format!("task {n}: no handover, as its notes cannot be read: {e:#}")))
            .ok()?;
        let others = self.files_of_running_tasks(n);
        let files = if others.is_empty() { String::new() } else { format!("\n\n{}", notes.get("handover-files", &[("TEXT", &others)])) };
        let part = |name: &str| format!("{}{files}", notes.get(name, &[]));
        Some(Texts { to, by_worker: part("handover-worker"), by_reviews: part("handover-reviews"), too_early: notes.get("handover-too-early", &[]) })
    }

    /// One line for each other task that a worker works on now, with the files that it changes.
    fn files_of_running_tasks(&self, n: u64) -> String {
        let busy = |state: State| matches!(state, State::Running | State::Checking | State::Reviewing | State::Fix);
        let lines = self.tasks.iter().filter(|(number, _)| **number != n && self.state.tasks.get(number).is_some_and(|t| busy(t.state)));
        let lines = lines.map(|(number, task)| (number, task.changed_files())).filter(|(_, files)| !files.is_empty());
        lines.map(|(number, files)| format!("- Task {number}: {}", files.into_iter().collect::<Vec<_>>().join(", "))).collect::<Vec<_>>().join("\n")
    }
}
