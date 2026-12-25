//! Scenario tests of the skill of the orchestrator, `skills/orchestrate/SKILL.md`, by the program
//! `skill-eval`. Started as `scratchcrew`, it is the stand-in that replays the outputs of a scenario
//! (`stand_in`). Else it runs crewhand as the orchestrator against that stand-in (`driver`) and
//! grades the calls (`grade`). The contract test keeps each canned output equal to what the real
//! command prints for the same state. This crate owns the layout of the folder of an attempt.
//!
//! It uses the worker and the run loop only to hold its canned outputs against the real ones. No
//! other crate uses it: its program `skill-eval` is a tool for the people who change the skill.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]
#![deny(unreachable_pub)]

#[cfg(test)]
mod contract;
mod driver;
mod grade;
mod hook;
mod sandbox;
mod scenario;
mod stand_in;
mod stats;

use std::path::{Path, PathBuf};

/// The name under which the program is the stand-in.
const STAND_IN: &str = "scratchcrew";
/// The variables that tell the stand-in and the hook where the attempt is.
const WORK_VAR: &str = "SKILL_EVAL_WORK";
const REPLIES_VAR: &str = "SKILL_EVAL_REPLIES";
const TOOLS_VAR: &str = "SKILL_EVAL_TOOLS";

/// Runs the program with its arguments, and gives its exit status.
pub fn main() -> i32 {
    let args: Vec<String> = std::env::args().collect();
    let name = args.first().and_then(|a| Path::new(a).file_name()).and_then(|n| n.to_str()).unwrap_or_default();
    if name == STAND_IN {
        return stand_in::main(args.get(1..).unwrap_or_default());
    }
    match args.get(1).map(String::as_str) {
        Some("hook") => hook::main(),
        Some("sandbox") => sandbox::main(args.get(2..).unwrap_or_default()),
        _ => driver::main(&args),
    }
}

/// The folder of one attempt of one scenario.
#[derive(Debug, Clone)]
struct Attempt(PathBuf);

impl Attempt {
    /// The folder with the stand-in, the only `scratchcrew` on the PATH of the agent.
    fn bin(&self) -> PathBuf {
        self.0.join("bin")
    }

    fn work(&self) -> Work {
        Work(self.0.join("work"))
    }

    /// Each tool call of the agent, as the hook saw it, outside the folders that the agent can write.
    fn tools(&self) -> PathBuf {
        self.0.join("tools.jsonl")
    }

    /// The replies of the scenario without its checks, next to the stand-in. The commands see this
    /// folder only to read, and not the rest of the attempt.
    fn replies(&self) -> PathBuf {
        self.bin().join("replies.json")
    }

    fn sessions(&self) -> PathBuf {
        self.0.join("sessions")
    }

    fn config(&self) -> PathBuf {
        self.0.join("crewhand.json")
    }

    fn output(&self, turn: usize) -> PathBuf {
        self.0.join(format!("turn-{turn}.json"))
    }

    fn errors(&self, turn: usize) -> PathBuf {
        self.0.join(format!("turn-{turn}.err"))
    }
}

/// The work folder of the agent: the repository, the run folder, and the state of the stand-in.
#[derive(Debug, Clone)]
struct Work(PathBuf);

impl Work {
    fn run(&self) -> PathBuf {
        self.0.join("run")
    }

    fn repo(&self) -> PathBuf {
        self.0.join("repo")
    }

    /// The state of the stand-in. It runs in the sandbox of the commands, which can write only in
    /// the work folder.
    fn stand_in(&self) -> PathBuf {
        self.0.join(".scratchcrew")
    }

    fn calls(&self) -> PathBuf {
        self.stand_in().join("calls.jsonl")
    }

    fn world(&self) -> PathBuf {
        self.stand_in().join("state.json")
    }

    fn lock(&self) -> PathBuf {
        self.stand_in().join("state.lock")
    }

    /// `text` with the folders of this attempt at their placeholders.
    fn fill(&self, text: &str) -> String {
        scratchcrew_base::prompts::fill(text, &[("RUN", &self.run().display().to_string()), ("REPO", &self.repo().display().to_string()), ("WORK", &self.0.display().to_string())])
    }
}
