//! `scratchcrew check`: the check commands of `scratchcrew run` in the work tree of a task, in the same sandbox as
//! the commands of a worker of the role of the task that writes: the `Check` of the task, then the check
//! of the project. The facts of a plan run here too. A command comes from a plan that a model wrote, so
//! without a working bwrap none runs.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use super::sandbox;
use super::stop::{Guard, Leftovers};
use scratchcrew_base::child_text::plain;
use scratchcrew_base::run_dir::RunDir;
use scratchcrew_base::vars::Vars;
use scratchcrew_config::config::Config;

#[derive(Debug, Clone, clap::Args)]
pub struct Check {
    /// The role whose sandbox the commands get, with its settings of [sandbox], such as containers
    #[arg(long)]
    pub role: String,
    /// The repository of the work tree
    pub repo: std::path::PathBuf,
    /// The work tree, where the command runs
    pub work: std::path::PathBuf,
    /// Lines for bash, run one after the other until one fails. A failed part of a list or of a
    /// pipe fails a line, so `make test | tail` cannot pass while the tests fail
    #[arg(required = true)]
    pub commands: Vec<String>,
}

/// Runs the commands and gives the exit status of the first that fails, or 0. A sandbox that cannot be
/// set up as the role demands runs no command, and says why, as a command that cannot start.
pub fn run(config: &Config, check: &Check) -> Result<i32> {
    if !scratchcrew_sandbox::sandbox_run::bwrap_works() {
        eprintln!("{}bwrap does not work here, so the check does not run. scratchcrew doctor says how to fix it", scratchcrew_sandbox::sandbox_run::FAILURE);
        return Ok(scratchcrew_sandbox::sandbox_run::CANNOT_START);
    }
    let left = Leftovers::watch();
    let _guard = Guard(left.clone());
    let sandbox = match set_up(config, check, &left) {
        Ok(sandbox) => sandbox,
        Err(error) => {
            eprintln!("{}{error:#}, so the check does not run", scratchcrew_sandbox::sandbox_run::FAILURE);
            return Ok(scratchcrew_sandbox::sandbox_run::CANNOT_START);
        }
    };
    let mut status = 0;
    for line in &check.commands {
        let mut command = Command::new(&sandbox.wrapper);
        sandbox.vars.give(&mut command);
        command.args(scratchcrew_sandbox::sandbox_run::PROFILE).arg("--bind").args([&sandbox.work, &sandbox.work]).arg("--chdir").arg(&sandbox.work);
        command.args(["--", "bash", "-o", "errexit", "-o", "pipefail", "-c", line]).current_dir(&sandbox.work);
        status = super::turns::status_of(command.status().with_context(|| format!("cannot run {}", sandbox.wrapper.display()))?);
        if status != 0 {
            break;
        }
    }
    left.hold();
    Ok(status)
}

/// The time limit of a check that runs before the review of a worker: the default limit of a
/// check of `scratchcrew run`, whose flag `--check-minutes` sets it there.
pub const CHECK_MINUTES: u64 = 30;

/// How a command with a time limit ended, and all that it printed.
pub struct Limited {
    pub status: ExitStatus,
    /// The time limit ended the command. The status does not tell this: a command that uses
    /// `timeout` by itself ends with the same one.
    pub stopped: bool,
    pub output: String,
}

/// Runs `scratchcrew check` as the check of a task of `role` runs: `command` in the work tree `work`
/// of `repo`, stopped after `seconds`.
pub fn limited(role: &str, (repo, work): (&Path, &Path), command: &str, seconds: u64) -> Result<Limited> {
    let program = scratchcrew_base::procs::own_program()?;
    within(seconds, &[program.as_os_str(), "check".as_ref(), "--role".as_ref(), role.as_ref(), repo.as_ref(), work.as_ref(), "--".as_ref(), command.as_ref()])
}

fn within(seconds: u64, command: &[&OsStr]) -> Result<Limited> {
    let start = Instant::now();
    let out = Command::new("timeout").args(["--kill-after=10", &seconds.to_string()]).args(command).stdin(std::process::Stdio::null()).output().context("cannot run timeout")?;
    let output = format!("{}{}", plain(&out.stdout), plain(&out.stderr));
    Ok(Limited { status: out.status, stopped: stopped(out.status, start.elapsed(), Duration::from_secs(seconds)), output })
}

/// True if the time limit ended a command that took so long. `timeout` never gives success then.
fn stopped(status: ExitStatus, took: Duration, limit: Duration) -> bool {
    took >= limit && !status.success()
}

/// The sandbox of the commands of a check: its runner, its work tree and the variables of its room.
struct Sandbox {
    wrapper: PathBuf,
    work: PathBuf,
    vars: Vars,
}

fn set_up(config: &Config, check: &Check, left: &Leftovers) -> Result<Sandbox> {
    let find = |path: &Path| path.canonicalize().with_context(|| format!("cannot find {}", path.display()));
    let (repo, work, worker_dir) = (find(&check.repo)?, find(&check.work)?, find(&config.worker_dir)?);
    let scratchcrew = scratchcrew_base::procs::own_program()?;
    let mut vars = Vars::default();
    let run = RunDir::make()?;
    left.run(&run.0);
    // Before the room: its container socket reads the settings too.
    sandbox::of_role(&mut vars, &run, &config.sandbox, &check.role)?;
    sandbox::show(&mut vars, &work, &repo, &worker_dir, &scratchcrew)?;
    sandbox::hide_variables(&mut vars, &config.secret_variables());
    // One network for the whole check, where the container socket of its room serves the fixed
    // ports of its containers.
    sandbox::network(&mut vars, &scratchcrew)?;
    let room = sandbox::writing_room(&vars, &scratchcrew, &work, left)?;
    Ok(Sandbox { wrapper: crate::harness::sandbox_wrapper(&worker_dir), vars: sandbox::in_room(&vars, &room)?, work })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    #[test]
    fn only_the_time_limit_itself_counts_as_the_time_limit() {
        for (line, seconds, code, stopped) in [
            ("exit 0", 20, 0, false),
            ("exit 124", 20, 124, false),
            ("timeout 0.1 sleep 20", 20, 124, false),
            ("exit 137", 20, 137, false),
            ("sleep 20", 1, 124, true),
            ("trap 'exit 0' TERM; sleep 20 & wait", 1, 124, true),
        ] {
            let end = within(seconds, &["bash".as_ref(), "-c".as_ref(), line.as_ref()]).unwrap();
            assert_eq!((end.status.code(), end.stopped), (Some(code), stopped), "{line}");
        }
    }

    #[test]
    fn a_command_that_had_to_be_killed_at_the_limit_was_stopped() {
        let limit = Duration::from_secs(60);
        let killed = ExitStatus::from_raw(9);
        assert!(stopped(killed, limit + Duration::from_secs(10), limit));
        assert!(!stopped(killed, limit / 2, limit), "something else killed it");
    }
}
