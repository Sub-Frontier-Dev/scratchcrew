//! The sentences that the plan check, the measures of a skeleton and the notes below a plan say to a
//! planner. They are the parts of `worker/prompts/plan-check.md`, and this module fills their
//! values. Users: `plan_check`, `skeleton`, `design`, `plan::splice` and
//! `plan::head`.
//!
//! The build puts the file into the program. The check of a plan needs no settings and no folder
//! of prompts, and a folder of an older version cannot leave an error without its words.

use std::fmt::Display;

use scratchcrew_base::prompts::Parts;

pub struct Texts(Parts);

impl Texts {
    pub fn built_in() -> Texts {
        Texts(Parts::of("plan-check.md", FILE))
    }

    /// The part `name`, with each value at its place in braces.
    pub(crate) fn say(&self, name: &str, values: &[(&str, &dyn Display)]) -> String {
        self.0.say(name, values)
    }
}

const FILE: &str = include_str!("../../../../worker/prompts/plan-check.md");

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn shipped() -> Texts {
        Texts::built_in()
    }
}
