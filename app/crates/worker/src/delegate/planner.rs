//! The check of the plan of a planner with a checklist. A plan that misses a field of a ticket, names
//! a task that does not exist or skips a line of the checklist goes back to its planner once.

use anyhow::{Context, Result};

use super::Worker;
use super::turns::Session;
use scratchcrew_plan::plan::{self, splice};
use scratchcrew_plan::texts::Texts;
use scratchcrew_plan::{plan_check, plan_fix};

pub(super) const ROLE: &str = "planner";

/// Corrects the plan in the report of the session, and gives the section on what its check still
/// finds. None: there is no plan to check.
pub(super) fn correct(worker: &Worker, session: &mut Session) -> Result<Option<String>> {
    let settings = worker.settings;
    let Some(file) = settings.checklist.as_ref().filter(|_| worker.role() == ROLE && settings.session.is_none() && session.status == 0) else { return Ok(None) };
    let checklist = std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?;
    let texts = Texts::built_in();
    if let Some(message) = plan_fix::for_report(&worker.worker_dir, &session.report, &checklist, &texts)? {
        eprintln!("the plan has errors of form, so the planner gets them once");
        let before = session.report.clone();
        let answered = session.go_on(message.trim_end_matches('\n'))?;
        let plan = if answered { spliced(&before, &session.report, &texts) } else { before };
        session.keep(plan);
    }
    // A report that holds no plan, such as the report of a blocked planner, gets no section.
    let has_plan = plan::names_tasks(&session.report);
    Ok(has_plan.then(|| plan_check::check(&session.report, Some(&checklist), &texts).section(&texts)))
}

/// The plan with the sections of the answer in place of its own.
fn spliced(plan: &str, answer: &str, texts: &Texts) -> String {
    match splice::splice(plan, answer) {
        Ok(spliced) => spliced.unwrap_or_else(|| plan.to_string()),
        // The plan stays as it was, and its check then shows its errors.
        Err(refusal) => {
            eprintln!("the answer of the planner would lose or double a ticket, so the plan stays as it was:\n{}", refusal.lines(texts).trim_end());
            plan.to_string()
        }
    }
}
