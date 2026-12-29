//! The base of scratchcrew, which every other crate of the workspace may use and which uses none.
//! It holds two kinds of things. The first is the computer below scratchcrew: its folders and the
//! home folder (`paths`), processes, file locks, the wrapper of git, the clock, the free memory,
//! exit statuses and the variables of a worker. The second is small helpers that no settings and
//! no plan decide: the reader of prompt files, code marks, the tokens of workers, the rule of
//! which address is public, and the layout of the folder of one worker.
//!
//! Each module owns its rule and says so in its first doc comment. A module belongs here only if
//! it reads no settings and names no worker, plan, index or sandbox.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]

pub mod before_tool;
pub mod child_text;
pub mod clock;
pub mod closed_folders;
pub mod code_marks;
pub mod crewhand_outcome;
pub mod engine;
pub mod exit;
pub mod flock;
pub mod free_memory;
pub mod git;
pub mod gitignore;
pub mod guard;
pub mod paths;
pub mod procs;
pub mod prompts;
pub mod run_dir;
pub mod scope;
pub mod shared_files;
pub mod steps;
pub mod thinking;
pub mod vars;

/// The whole part of a number that is a time or a ratio: 0 for a negative number and for one that
/// is no number, and the largest value for one that is too large.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a cast of a float to a whole number cuts the fraction and stays inside the range of the type")]
pub fn whole(number: f64) -> u64 {
    number as u64
}
