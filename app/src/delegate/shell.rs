//! `scratchcrew check`: one check command of `scratchcrew run` in the work tree of a task, in the same sandbox as
//! the commands of a worker that writes. The command comes from a plan that a model wrote, so without
//! a working bwrap it does not run.

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result};

use super::sandbox;
use super::stop::{Guard, Leftovers};
use crate::config::Config;
use crate::vars::Vars;

#[derive(Debug, Clone, clap::Args)]
pub struct Check {
    /// The repository of the work tree
    pub repo: std::path::PathBuf,
    /// The work tree, where the command runs
    pub work: std::path::PathBuf,
    /// A line for bash. A failed part of a list or of a pipe fails it, so `make test | tail` cannot
    /// pass while the tests fail
    pub command: String,
}

/// Runs the check and gives its exit status.
pub fn run(config: &Config, check: &Check) -> Result<i32> {
    if !crate::sandbox_run::bwrap_works() {
        eprintln!("{}bwrap does not work here, so the check does not run. scratchcrew doctor says how to fix it", crate::sandbox_run::FAILURE);
        return Ok(crate::sandbox_run::CANNOT_START);
    }
    let left = Leftovers::watch();
    let _guard = Guard(left.clone());
    let find = |path: &Path| path.canonicalize().with_context(|| format!("cannot find {}", path.display()));
    let (repo, work, worker_dir) = (find(&check.repo)?, find(&check.work)?, find(&config.worker_dir)?);
    let scratchcrew = crate::procs::own_program()?;
    let mut vars = Vars::default();
    sandbox::show(&mut vars, &work, &repo, &worker_dir, &scratchcrew)?;
    sandbox::hide_variables(&mut vars, &config.secret_variables());
    // One network for the whole check, where the container socket of its room serves the fixed
    // ports of its containers.
    sandbox::network(&mut vars, &scratchcrew)?;
    let room = sandbox::writing_room(&vars, &scratchcrew, &work, &left)?;
    let wrapper = crate::harness::sandbox_wrapper(&worker_dir);
    let mut command = Command::new(&wrapper);
    sandbox::in_room(&vars, &room)?.give(&mut command);
    command.args(crate::sandbox_run::PROFILE).arg("--bind").args([&work, &work]).arg("--chdir").arg(&work);
    command.args(["--", "bash", "-o", "errexit", "-o", "pipefail", "-c", &check.command]).current_dir(&work);
    let status = command.status().with_context(|| format!("cannot run {}", wrapper.display()))?;
    left.hold();
    Ok(super::turns::status_of(status))
}
