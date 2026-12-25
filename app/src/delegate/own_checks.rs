//! The automatic checks on the change of a worker that writes, before the worker ends. The same
//! session gets the findings once and fixes them, so that no review spends a round on a finding
//! that a script can make. What remains goes to the caller with the report, and to the review.

use anyhow::Result;

use super::Worker;
use super::input;
use super::turns::Session;
use scratchcrew_base::prompts::note;
use scratchcrew_plan::report;

pub(super) fn run(worker: &Worker, session: &mut Session) -> Result<()> {
    let due = worker.place.keeps_change() && session.status == 0 && session.id.is_some() && report::report_done(&session.report);
    if !due {
        return Ok(());
    }
    let found = input::checks(worker);
    if found.trim().is_empty() {
        return Ok(());
    }
    let before = session.report.clone();
    let message = note(&worker.worker_dir, "checks-fix", found.trim_end())?;
    if !(session.go_on(&message)? && report::has_status(&session.report)) {
        eprintln!("the {} worker gave no new report after the automatic checks, so its earlier report stays", worker.role());
        session.keep(before);
    }
    Ok(())
}
