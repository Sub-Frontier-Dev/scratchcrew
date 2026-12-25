//! `scratchcrew check`: the check commands of `scratchcrew run` in the work tree of a task, in the same sandbox as
//! the commands of a worker of the role of the task that writes: the `Check` of the task, then the check
//! of the project. The facts of a plan run here too. A command comes from a plan that a model wrote, so
//! without a working bwrap none runs.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};

use super::sandbox;
use super::stop::{Guard, Leftovers};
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

/// The exit status of `timeout` when the time limit stopped the command.
pub const TIME_OVER: i32 = 124;

/// Runs `scratchcrew check` as the check of a task of `role` runs: `command` in the work tree `work`
/// of `repo`, stopped after `seconds`. Gives the exit status and all that it printed.
pub fn limited(role: &str, (repo, work): (&Path, &Path), command: &str, seconds: u64) -> Result<(std::process::ExitStatus, String)> {
    let mut limited = Command::new("timeout");
    limited.args(["--kill-after=10", &seconds.to_string()]).arg(scratchcrew_base::procs::own_program()?).args(["check", "--role", role]);
    limited.args([repo, work]).arg("--").arg(command);
    let out = limited.stdin(std::process::Stdio::null()).output().context("cannot run timeout")?;
    Ok((out.status, format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))))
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
