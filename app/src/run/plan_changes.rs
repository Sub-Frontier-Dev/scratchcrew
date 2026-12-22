//! The answers of the planner that change a task which is merged already. A worker that runs hears
//! of a change through its hook (`plan_change`), and a later worker reads it in front of its
//! ticket. A merged task has no worker, so the run looks here: it asks the orchestrator, or with
//! the setting `fix_merged_after_plan_change` it gives the task one more worker.

use super::Runner;
use super::state::State;

impl Runner<'_> {
    fn answers_file(&self) -> std::path::PathBuf {
        self.plan_file.with_extension("answers.md")
    }

    /// Looks at the answers that came since the last look. The first look of a run starts at the
    /// answers that are there, as an earlier run of the plan acted on those.
    pub(super) fn look_at_plan_changes(&mut self) {
        let Ok(text) = std::fs::read_to_string(self.answers_file()) else { return };
        let count = crate::ask::count(&text);
        let seen = self.state.plan_answers_seen.replace(count).unwrap_or(count);
        for body in crate::ask::bodies_after(&text, seen) {
            let merged = |n: &u64| self.state.tasks.get(n).is_some_and(|t| t.state == State::Merged);
            let tasks: Vec<u64> = crate::plan_change::tasks_of(body).into_iter().filter(merged).collect();
            for n in tasks {
                self.plan_change_of_merged(n, body.trim());
            }
        }
    }

    fn plan_change_of_merged(&mut self, n: u64, answer: &str) {
        let head = answer.lines().next().unwrap_or_default().trim_start_matches(['#', ' ']).to_string();
        let change = crate::plan_change::change_of(answer).unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
        let notes = match crate::prompts::Parts::load(&self.config.worker_dir, "notes.md") {
            Ok(notes) => notes,
            Err(e) => return self.log(&format!("task {n}: {head} changes it after its merge, and the note for it cannot be read: {e:#}")),
        };
        if self.config.run.fix_merged_after_plan_change {
            self.task(n).reopen(notes.get("plan-change", &[("TEXT", answer)]));
            self.event(crate::events::Event::State { id: None, task_no: n, state: State::Fix.name() });
            self.log(&format!("task {n}: {head} changes it after its merge, so one more worker makes the change"));
            return;
        }
        let plan = self.plan_file.display().to_string();
        let line = notes.get("plan-change-merged", &[("TASK", &n.to_string()), ("PLAN", &plan), ("TEXT", &format!("{head}: {change}"))]);
        self.state.looks.push(line.trim().to_string());
        self.log(&format!("task {n}: {head} changes it after its merge, so scratchcrew wait asks the orchestrator to decide"));
    }
}
