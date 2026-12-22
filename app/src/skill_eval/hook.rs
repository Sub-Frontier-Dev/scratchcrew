//! The `before_tool` hook of the agent of a skill test. The orchestrator of the skill works through
//! one shell, so the hook allows the shell and its background jobs and denies each other tool. It
//! records each call, which the grade reads for the commands of the agent.

use std::io::{Read, Write};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::TOOLS_VAR;

/// The tools of the shell: a command, and the commands that run in the background.
const SHELL: [&str; 4] = ["bash", "job_output", "job_kill", "job_list"];
const DENIED: &str = "This agent has only the shell tool bash. Run a command with bash.";

#[derive(Debug, Deserialize)]
struct Input {
    tool: String,
    #[serde(default)]
    arguments: Arguments,
}

/// Only the field that the grade reads. A tool with other arguments has none of it.
#[derive(Debug, Default, Deserialize)]
struct Arguments {
    #[serde(default)]
    command: Option<String>,
}

/// One tool call of the agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct ToolRecord {
    pub tool: String,
    pub command: Option<String>,
    pub allowed: bool,
}

#[derive(Serialize)]
struct Output {
    decision: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
}

/// A failure denies the call, as crewhand does for a hook that fails.
pub(crate) fn main() -> i32 {
    match run() {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("skill-eval hook: {error:#}");
            1
        }
    }
}

fn run() -> Result<()> {
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text).context("cannot read the call")?;
    let input: Input = serde_json::from_str(&text).context("the call does not parse")?;
    let allowed = SHELL.contains(&input.tool.as_str());
    let record = ToolRecord { tool: input.tool, command: input.arguments.command, allowed };
    let file = std::env::var(TOOLS_VAR).with_context(|| format!("{TOOLS_VAR} is not set"))?;
    let line = serde_json::to_string(&record)? + "\n";
    std::fs::OpenOptions::new().create(true).append(true).open(&file)?.write_all(line.as_bytes()).with_context(|| format!("cannot write {file}"))?;
    let output = if allowed { Output { decision: "allow", reason: None } } else { Output { decision: "deny", reason: Some(DENIED) } };
    println!("{}", serde_json::to_string(&output)?);
    Ok(())
}

/// The tool calls of an attempt. A missing file holds none.
pub(crate) fn records(file: &std::path::Path) -> Result<Vec<ToolRecord>> {
    match std::fs::read_to_string(file) {
        Ok(text) => text.lines().map(|line| serde_json::from_str(line).context("a tool call of the record does not parse")).collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", file.display())),
    }
}
