//! The scenario tests of the orchestrate skill, and the stand-in of scratchcrew that they put on
//! the PATH of the agent. See `skills/orchestrate/eval/README.md`.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]

fn main() {
    std::process::exit(scratchcrew::skill_eval::main());
}
