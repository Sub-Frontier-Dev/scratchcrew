//! The first time that an agent reads a library by hand, before the command runs: the
//! `before_tool` hook `scratchcrew hook before-tool`. It owns one rule. The first such command of an
//! agent for a library is refused once, with the way through the code index, and the library comes
//! into the index meanwhile. The same command runs when the agent sends it again, because the
//! index cannot answer every question, such as one about a file of a library that is no code. A
//! command runs at once when the index cannot answer for it (`bring::index_answers`).
//!
//! The notes after a command (`notes`) say the same too late for the first read: the model has
//! the output by then and goes on by hand.

use anyhow::Result;

use super::bring;
use super::commands;
use super::notes::{Input, Setup, Texts};
use scratchcrew_base::before_tool::Decision;

/// The decision for one tool call of a worker.
pub fn before_tool(setup: &Setup, input: &Input) -> Result<Decision> {
    if input.tool != "bash" {
        return Ok(scratchcrew_base::before_tool::allow());
    }
    let command = commands::command_of(&input.arguments);
    if !commands::reads_by_hand(&command) {
        return Ok(scratchcrew_base::before_tool::allow());
    }
    let libraries = commands::archives(&command);
    let named: Vec<String> = libraries.iter().map(|(_, name)| name.clone()).collect();
    if !bring::index_answers(setup, &named)? {
        return Ok(scratchcrew_base::before_tool::allow());
    }
    let Some(fresh) = bring::first_hand_read(setup, &input.session_id, libraries)? else {
        return Ok(scratchcrew_base::before_tool::allow());
    };
    let texts = Texts::load(&setup.worker_dir)?;
    let found = bring::bring_libraries(&fresh, &input.session_id, setup, &texts)?;
    // The way of this call into the index can have shown that the index cannot hold them.
    if !bring::index_answers(setup, &named)? {
        return Ok(scratchcrew_base::before_tool::allow());
    }
    Ok(scratchcrew_base::before_tool::deny(texts.get("hand-first", &[("NOTES", &found), ("HOW", &texts.how())])))
}
