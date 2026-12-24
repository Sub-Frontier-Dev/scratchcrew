//! The hooks of the user in `[hooks]` of `scratchcrew.toml`: crewhand hooks for the workers of some
//! roles (`worker`), and a program that hears of the events of `scratchcrew run` (`run`). This module
//! owns their settings and the check of their programs. Users: `crewhand::worker`, which puts the
//! worker hooks before those of scratchcrew, and `run::notify`, which runs the program of a run.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde::Deserialize;

use crewhand_protocol::hooks::Event as HookEvent;

/// The time limit of a worker hook without `timeout_secs`, as crewhand has it.
pub const WORKER_HOOK_SECS: u64 = 30;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Hooks {
    /// A program and its arguments. It gets one JSON object on standard input for each escalation,
    /// each merged task and the end of each run. Empty: none.
    pub run: Vec<String>,
    pub worker: Vec<WorkerHook>,
}

/// A crewhand hook for the workers of some roles. The fields other than `roles` are those of a hook
/// of crewhand.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerHook {
    pub event: HookEvent,
    pub command: Vec<String>,
    /// The roles whose workers get the hook. Empty: every role.
    #[serde(default)]
    pub roles: Vec<String>,
    /// Glob patterns of the tool names that the hook sees. Empty: all.
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default = "WorkerHook::default_secs")]
    pub timeout_secs: u64,
}

impl WorkerHook {
    fn default_secs() -> u64 {
        WORKER_HOOK_SECS
    }

    pub(crate) fn applies_to(&self, role: &str) -> bool {
        self.roles.is_empty() || self.roles.iter().any(|r| r == role)
    }
}

impl Hooks {
    /// Checks the roles and makes each program path full: `~/` starts in `home`. `known` says
    /// whether a role exists.
    pub(crate) fn resolve(&mut self, home: impl Fn() -> Result<PathBuf>, known: impl Fn(&str) -> bool) -> Result<()> {
        if !self.run.is_empty() {
            program(&mut self.run, "run", &home)?;
        }
        for hook in &mut self.worker {
            program(&mut hook.command, "worker", &home)?;
            if let Some(role) = hook.roles.iter().find(|r| !known(r)) {
                bail!("a hook of [hooks] worker names the role \"{role}\", which scratchcrew does not know");
            }
        }
        Ok(())
    }
}

/// The program of a command, made full. A relative path would start in the work tree or the
/// repository, which workers change, so only a full path, a path in the home folder or a name that
/// `PATH` finds is taken.
fn program(command: &mut [String], place: &str, home: &impl Fn() -> Result<PathBuf>) -> Result<()> {
    let Some(first) = command.first_mut() else { bail!("a command of [hooks] {place} is empty") };
    if let Some(rest) = first.strip_prefix("~/") {
        *first = home()?.join(rest).display().to_string();
    }
    if first.contains('/') && !Path::new(first.as_str()).is_absolute() {
        bail!("the program {first} of [hooks] {place} is a relative path. Give a full path, outside every folder that a worker can change");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Hooks> {
        let mut hooks: Hooks = toml::from_str::<crate::config::Config>(text)?.hooks;
        hooks.resolve(|| Ok(PathBuf::from("/h")), |r| ["coder", "senior", "mine"].contains(&r))?;
        Ok(hooks)
    }

    #[test]
    fn worker_hooks_take_the_fields_of_crewhand_and_the_roles() {
        let hooks = read(
            "[hooks]\nrun = [\"~/bin/tell\", \"--quiet\"]\n[[hooks.worker]]\nevent = \"before_tool\"\ncommand = [\"/opt/fix\"]\nroles = [\"coder\", \"mine\"]\ntools = [\"read\"]\n\
             [[hooks.worker]]\nevent = \"after_compact\"\ncommand = [\"restate\"]\ntimeout_secs = 5\n",
        )
        .unwrap();
        assert_eq!(hooks.run, ["/h/bin/tell", "--quiet"]);
        let (fix, restate) = (&hooks.worker[0], &hooks.worker[1]);
        assert_eq!((fix.event, fix.timeout_secs, fix.tools.clone()), (HookEvent::BeforeTool, WORKER_HOOK_SECS, vec!["read".to_string()]));
        assert!(fix.applies_to("coder") && fix.applies_to("mine") && !fix.applies_to("senior"));
        assert_eq!((restate.event, restate.timeout_secs, restate.command.clone()), (HookEvent::AfterCompact, 5, vec!["restate".to_string()]));
        assert!(restate.applies_to("senior"), "no roles: every role");
        assert!(read("").unwrap().worker.is_empty() && read("").unwrap().run.is_empty());
    }

    #[test]
    fn a_hook_that_a_worker_could_change_or_that_names_nothing_is_refused() {
        for (text, why) in [
            ("[hooks]\nrun = [\"./tell.sh\"]", "relative path"),
            ("[hooks]\nrun = [\"bin/tell\"]", "relative path"),
            ("[[hooks.worker]]\nevent = \"before_tool\"\ncommand = [\"hooks/fix\"]", "relative path"),
            ("[[hooks.worker]]\nevent = \"before_tool\"\ncommand = []", "is empty"),
            ("[[hooks.worker]]\nevent = \"before_tool\"\ncommand = [\"/f\"]\nroles = [\"codr\"]", "the role \"codr\""),
            ("[[hooks.worker]]\nevent = \"before_tools\"\ncommand = [\"/f\"]", "unknown variant"),
            ("[[hooks.worker]]\nevent = \"before_tool\"\ncommand = [\"/f\"]\nrole = [\"coder\"]", "unknown field"),
            ("[hooks]\nruns = [\"/f\"]", "unknown field"),
            ("[[hooks.worker]]\nevent = \"before_tool\"\ncommand = [\"~/fix\"]\nroles = [\"coder\"]\nhelpers = false", "unknown field"),
        ] {
            let error = format!("{:#}", read(text).unwrap_err());
            assert!(error.contains(why), "{text}: {error}");
        }
    }
}
