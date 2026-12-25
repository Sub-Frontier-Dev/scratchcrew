//! The answers of the planner that change a task which has no worker to read them. A worker that
//! runs hears of a change through its hook (`plan_change`), and a worker that starts later reads
//! it in front of its ticket. A task that is merged has no worker, so the run acts here: it asks
//! the orchestrator, or with the setting `fix_merged_after_plan_change` it gives the task one
//! more worker. Only a change in the fixed form counts, as each costs a round of work.

use super::Runner;
use super::state::State;

impl Runner<'_> {
    fn answers_file(&self) -> std::path::PathBuf {
        self.plan_file.with_extension("answers.md")
    }

    /// Looks at the answers that came since the last look, and at the changes that waited for
    /// the end of a check or a review. The first look of a run starts at the answers that are
    /// there, as an earlier run of the plan acted on those.
    pub(super) fn look_at_plan_changes(&mut self) {
        let Ok(text) = std::fs::read_to_string(self.answers_file()) else { return };
        let count = scratchcrew_worker::ask::count(&text);
        let seen = self.state.plan_answers_seen.replace(count).unwrap_or(count);
        let entries = scratchcrew_worker::ask::numbered_after(&text, 0);
        for (number, entry) in entries.iter().filter(|(number, _)| usize::try_from(*number).is_ok_and(|n| n > seen)) {
            let named = scratchcrew_worker::plan_change::fixed_tasks_of(entry).into_iter().filter(|n| self.state.tasks.contains_key(n));
            self.state.plan_changes_pending.extend(named.map(|task| (task, *number)));
        }
        for (task, number) in std::mem::take(&mut self.state.plan_changes_pending) {
            match self.state.of(task).state {
                State::Merged => {
                    if let Some((_, entry)) = entries.iter().find(|(n, _)| *n == number) {
                        self.plan_change_of_merged(task, entry.trim());
                    }
                }
                // No worker runs, and the task can still end as it is.
                State::Checking | State::Reviewing => self.state.plan_changes_pending.push((task, number)),
                // A worker of the task runs or starts later, and the orchestrator decides a task that waits for it.
                State::Waiting | State::Running | State::Fix | State::Failed | State::Blocked => {}
            }
        }
    }

    fn plan_change_of_merged(&mut self, n: u64, answer: &str) {
        let head = answer.lines().next().unwrap_or_default().trim_start_matches(['#', ' ']).to_string();
        let change = scratchcrew_worker::plan_change::change_of(answer).unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
        let notes = match scratchcrew_base::prompts::Parts::load(&self.config.worker_dir, "notes.md") {
            Ok(notes) => notes,
            Err(e) => return self.log(&format!("task {n}: {head} changes it after its merge, and the note for it cannot be read: {e:#}")),
        };
        if self.config.run.fix_merged_after_plan_change {
            self.task(n).reopen(notes.get("task-reopened", &[("TEXT", answer)]));
            self.event(scratchcrew_worker::events::Event::State { id: None, task_no: n, state: State::Fix.name() });
            self.log(&format!("task {n}: {head} changes it after its merge, so one more worker makes the change"));
            return;
        }
        let plan = self.plan_file.display().to_string();
        let line = notes.get("plan-change-merged", &[("TASK", &n.to_string()), ("PLAN", &plan), ("TEXT", &format!("{head}: {change}"))]);
        // The run prints the line too: it can end before a wait shows it.
        self.say(&format!("plan change: {}", line.trim()));
        self.state.looks.push(line.trim().to_string());
    }
}
