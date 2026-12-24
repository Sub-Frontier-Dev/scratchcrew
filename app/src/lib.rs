//! scratchcrew: the harness of coding agents. It offers web tools and a code index over MCP, decides the
//! sandbox of the workers, checks and makes plans, runs them, and chooses the models.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]

pub mod ask;
pub mod before_tool;
pub mod browser;
pub mod cache_layout;
pub mod change;
pub mod clock;
pub mod code_marks;
pub mod config;
pub mod ctl;
pub mod dash;
pub mod delegate;
pub mod design;
pub mod docs;
pub mod doctor;
pub mod events;
pub mod exit;
pub mod fence;
pub mod fetch;
pub mod flock;
pub mod free_memory;
pub mod git;

pub mod crewhand;
pub mod crewhand_outcome;
pub mod gitignore;
pub mod guard;
pub mod harness;
pub mod index;
pub mod inspect;
pub mod label;
pub mod lookups;
pub mod own_cache;
pub mod paths;
pub mod plan;
pub mod plan_change;
pub mod plan_check;
pub mod plan_facts;
pub mod plan_fix;
pub mod plan_fixes;
pub mod plan_make;
pub mod plan_marks;
pub mod plan_revise;
pub mod procs;
pub mod prompts;
pub mod providers;
pub mod reach;
pub mod report;
pub mod review_task;
pub mod roles;
pub mod room;
pub mod run;
pub mod run_dir;
pub mod sandbox;
pub mod sandbox_containers;
pub mod sandbox_net;
pub mod sandbox_run;
pub mod sched;
pub mod schedule;
pub mod scope;
pub mod search;
pub mod server;
pub mod shared_files;
pub mod skeleton;
pub mod skill_eval;
pub mod source_fetch;
pub mod stages;
pub mod steps;
pub mod take;
pub mod testing;
pub mod thinking;
pub mod user_hooks;
pub mod vars;
pub mod web_note;
pub mod webcache;
pub mod workers;

/// The whole part of a number that is a time or a ratio: 0 for a negative number and for one that
/// is no number, and the largest value for one that is too large.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a cast of a float to a whole number cuts the fraction and stays inside the range of the type")]
pub(crate) fn whole(number: f64) -> u64 {
    number as u64
}
