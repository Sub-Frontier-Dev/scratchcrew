//! The scenario tests of the orchestrate skill, and the stand-in of scratchcrew that they put on
//! the PATH of the agent. See `skills/orchestrate/eval/README.md`.

fn main() {
    std::process::exit(scratchcrew::skill_eval::main());
}
