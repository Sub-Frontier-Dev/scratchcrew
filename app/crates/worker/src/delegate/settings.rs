//! The variables that set up one worker of `scratchcrew delegate`, read once at its start. The help text of
//! the command names them, and `harness::WORKER_VARS` lists those that no other worker may inherit.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};

use super::Refused;
use crate::stages::{STAGE_VAR, Stage};
use scratchcrew_base::run_dir::RunDir;

/// A worker that ends within this time without a report starts again.
const QUICK_END: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Settings {
    pub worktree: Option<PathBuf>,
    pub plan: Option<PathBuf>,
    pub task_no: Option<u64>,
    pub checklist: Option<PathBuf>,
    pub review: bool,
    pub session: Option<String>,
    pub retry: bool,
    pub jobs: u32,
    pub can_wait: bool,
    /// As `timeout` takes it, such as `45m`.
    pub hard_limit: Option<String>,
    pub quick_end: Duration,
    pub result: Option<PathBuf>,
    pub note: Option<PathBuf>,
    pub id: Option<String>,
    pub parent: Option<String>,
    pub start_commit: Option<String>,
    pub change_base: Option<String>,
    pub resume_later: bool,
    pub after_wait: bool,
    pub ask_plan: Option<PathBuf>,
    pub ask_task_no: Option<u64>,
    pub stage: Option<Stage>,
}

impl Settings {
    pub(crate) fn from_env() -> Result<Settings> {
        Settings::read(|name| std::env::var(name).ok())
    }

    fn read(get: impl Fn(&str) -> Option<String>) -> Result<Settings> {
        let text = |name: &str| get(name).filter(|v| !v.is_empty());
        let on = |name: &str| text(name).is_some_and(|v| v != "0");
        let number = |name: &str| text(name).map(|v| v.trim().parse::<u64>().map_err(|_no_number| Refused(format!("{name} is not a number: {v}")))).transpose();
        let file = |name: &str| text(name).map(|v| Path::new(&v).canonicalize().map_err(|_no_file| Refused(format!("{name} is not a file: {v}")))).transpose();
        Ok(Settings {
            worktree: text("WORKTREE").map(PathBuf::from),
            plan: file("PLAN")?,
            task_no: number("TASK_NO")?,
            checklist: file("CHECKLIST")?,
            review: on("REVIEW"),
            session: text("SESSION_ID"),
            retry: on("RETRY"),
            jobs: number("JOBS")?.map_or(Ok(1), u32::try_from).map_err(|_too_large| Refused("JOBS is too large".into()))?,
            can_wait: on("CAN_WAIT"),
            hard_limit: text("SCRATCHCREW_TIMEOUT"),
            quick_end: number("SCRATCHCREW_QUICK_END")?.map_or(QUICK_END, Duration::from_secs),
            result: text("RESULT").map(PathBuf::from),
            note: text("TASK_NOTE").map(PathBuf::from),
            id: text("SCRATCHCREW_WORKER_ID"),
            parent: text("SCRATCHCREW_WORKER"),
            start_commit: text("START_COMMIT"),
            change_base: text("CHANGE_BASE"),
            resume_later: on("RESUME_LATER"),
            after_wait: on("AFTER_WAIT"),
            ask_plan: file("ASK_PLAN")?,
            ask_task_no: number("ASK_TASK_NO")?,
            stage: text(STAGE_VAR).map(|v| Stage::parse(&v).ok_or_else(|| Refused(format!("{STAGE_VAR} names no stage: {v}")))).transpose()?,
        })
    }

    /// The plan that the worker can ask about: PLAN, the task file that its task is cut out of, or
    /// the plan of a session that goes on.
    pub(crate) fn asked_plan(&self, task_file: &Path) -> Option<PathBuf> {
        self.plan.clone().or_else(|| self.task_no.map(|_| task_file.to_path_buf())).or_else(|| self.ask_plan.clone())
    }

    /// The task of the worker in that plan.
    pub(crate) fn plan_task(&self) -> Option<u64> {
        self.task_no.or(self.ask_task_no)
    }

    pub(crate) fn any_task_no(&self) -> Option<String> {
        self.plan_task().map(|n| n.to_string())
    }

    /// The file with the task of the worker: the task file, or the part of it that TASK_NO names.
    pub(crate) fn task_part(&self, task_file: &Path, run: &RunDir) -> Result<PathBuf> {
        let Some(number) = self.task_no else { return Ok(task_file.to_path_buf()) };
        let plan = std::fs::read_to_string(task_file).with_context(|| format!("cannot read {}", task_file.display()))?;
        let Some(part) = scratchcrew_plan::plan::task_section(&plan, number) else {
            return Err(Refused(format!("no section '## Task {number}' in {}", task_file.display())).into());
        };
        let file = run.task_part();
        std::fs::write(&file, part).with_context(|| format!("cannot write {}", file.display()))?;
        Ok(file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(set: &[(&str, &str)]) -> Result<Settings> {
        Settings::read(|name| set.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string()))
    }

    #[test]
    fn a_missing_an_empty_and_a_zero_switch_are_off() {
        let plain = Settings { jobs: 1, quick_end: QUICK_END, ..Settings::default() };
        assert_eq!(read(&[]).unwrap(), plain);
        assert_eq!(read(&[("REVIEW", ""), ("RETRY", "0"), ("CAN_WAIT", "0"), ("TASK_NO", ""), ("JOBS", "")]).unwrap(), plain);
        let set = read(&[("REVIEW", "1"), ("RETRY", "1"), ("JOBS", "4"), ("SCRATCHCREW_QUICK_END", "2"), ("TASK_NO", "3")]).unwrap();
        assert_eq!((set.review, set.retry, set.jobs, set.quick_end, set.task_no), (true, true, 4, Duration::from_secs(2), Some(3)));
    }

    #[test]
    fn a_wrong_value_is_refused_by_its_name() {
        for (name, value) in [
            ("TASK_NO", "two"),
            ("JOBS", "-1"),
            ("JOBS", "99999999999"),
            ("SCRATCHCREW_QUICK_END", "2m"),
            ("PLAN", "/no/such/plan.md"),
            ("ASK_PLAN", "/no/such/plan.md"),
            ("CHECKLIST", "/none"),
            ("SCRATCHCREW_STAGE", "plan review"),
        ] {
            let error = read(&[(name, value)]).unwrap_err();
            assert!(error.is::<Refused>() && error.to_string().contains(name), "{name}={value}: {error}");
        }
    }

    #[test]
    fn the_plan_to_ask_about_is_the_plan_then_the_task_file_then_that_of_the_session() {
        let (task, plan, asked) = (Path::new("/t.md"), PathBuf::from("/p.md"), PathBuf::from("/a.md"));
        let with = |plan: Option<&PathBuf>, task_no, ask_plan: Option<&PathBuf>| {
            Settings { plan: plan.cloned(), task_no, ask_plan: ask_plan.cloned(), ..Settings::default() }.asked_plan(task)
        };
        assert_eq!(with(Some(&plan), Some(1), Some(&asked)), Some(plan.clone()));
        assert_eq!(with(None, Some(1), Some(&asked)), Some(task.to_path_buf()));
        assert_eq!(with(None, None, Some(&asked)), Some(asked.clone()));
        assert_eq!(with(None, None, None), None);
        assert_eq!(Settings { task_no: Some(2), ask_task_no: Some(5), ..Settings::default() }.any_task_no().as_deref(), Some("2"));
        assert_eq!(Settings { ask_task_no: Some(5), ..Settings::default() }.any_task_no().as_deref(), Some("5"));
    }
}
