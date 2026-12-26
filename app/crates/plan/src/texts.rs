//! The sentences that the plan check, the measures of a skeleton and the notes below a plan say to a
//! planner. They are the parts of `worker/prompts/plan-check.md`, and this module fills their
//! values. Users: `plan_check`, `skeleton`, `design` and `plan::splice`.
//!
//! The build puts the file into the program. The check of a plan needs no settings and no folder
//! of prompts, and a folder of an older version cannot leave an error without its words.

use std::fmt::Display;

use scratchcrew_base::prompts::Parts;

pub struct Texts(Parts);

impl Texts {
    pub fn built_in() -> Texts {
        Texts(Parts::of(FILE))
    }

    /// The part `name`, with each value at its place in braces.
    pub(crate) fn say(&self, name: &str, values: &[(&str, &dyn Display)]) -> String {
        let written: Vec<(&str, String)> = values.iter().map(|(key, value)| (*key, value.to_string())).collect();
        let values: Vec<(&str, &str)> = written.iter().map(|(key, value)| (*key, value.as_str())).collect();
        self.0.get(name, &values)
    }
}

const FILE: &str = include_str!("../../../../worker/prompts/plan-check.md");

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn shipped() -> Texts {
        Texts::built_in()
    }

    /// The names in `say("...")` calls of the sources of this crate.
    fn said() -> Vec<String> {
        let sources = [include_str!("plan_check/mod.rs"), include_str!("skeleton.rs"), include_str!("design.rs"), include_str!("plan/splice.rs")];
        let named = |rest: &str| rest.trim_start().strip_prefix('"').and_then(|rest| rest.split_once('"')).map(|(name, _)| name.to_string());
        sources.iter().flat_map(|source| source.split("texts.say(").skip(1)).filter_map(named).collect()
    }

    #[test]
    fn each_sentence_that_the_code_says_is_a_part_of_the_file_and_each_part_is_said() {
        let parts: Vec<&str> = scratchcrew_base::prompts::parts(FILE).into_iter().map(|(name, _)| name).collect();
        let said = said();
        assert!(said.len() > 50, "the sources name their parts: {}", said.len());
        for name in &said {
            assert_eq!(parts.iter().filter(|part| *part == name).count(), 1, "the part `{name}` is in the file once");
        }
        for part in parts {
            assert!(said.iter().any(|name| name == part), "no code says the part `{part}`");
        }
    }
}
