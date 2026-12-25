//! The environment variables of one worker: those of scratchcrew itself, with the changes that the start of
//! the worker makes. scratchcrew reads them here and gives them to each process of the worker, so both see
//! the same values, and the environment of scratchcrew itself never changes while other threads read it.

use std::collections::BTreeMap;
use std::process::Command;

/// The variables that name the proxy for the commands of a worker. The web cache sets them, and
/// the network of the sandbox reads them.
pub const PROXY: [&str; 4] = ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"];

#[derive(Debug, Clone, Default)]
pub struct Vars {
    /// None: the worker does not get the variable.
    changed: BTreeMap<String, Option<String>>,
}

impl Vars {
    pub fn set(&mut self, name: &str, value: impl Into<String>) {
        self.changed.insert(name.to_string(), Some(value.into()));
    }

    pub fn remove(&mut self, name: &str) {
        self.changed.insert(name.to_string(), None);
    }

    /// The value of a variable. An empty value counts as unset, as it does in the shell.
    pub fn get(&self, name: &str) -> Option<String> {
        let value = match self.changed.get(name) {
            Some(changed) => changed.clone(),
            None => std::env::var(name).ok(),
        };
        value.filter(|v| !v.is_empty())
    }

    pub fn give(&self, command: &mut Command) {
        for (name, value) in &self.changed {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_gets_the_values_that_scratchcrew_reads() {
        let mut vars = Vars::default();
        assert!(vars.get("PATH").is_some(), "an unchanged variable is that of scratchcrew");
        vars.set("SCRATCHCREW_TEST_SET", "a b");
        vars.set("SCRATCHCREW_TEST_EMPTY", "");
        vars.remove("PATH");
        assert_eq!((vars.get("SCRATCHCREW_TEST_SET").as_deref(), vars.get("SCRATCHCREW_TEST_EMPTY"), vars.get("PATH")), (Some("a b"), None, None));
        let mut command = Command::new("/usr/bin/env");
        vars.give(&mut command);
        let text = String::from_utf8(command.output().unwrap().stdout).unwrap();
        assert!(text.lines().any(|l| l == "SCRATCHCREW_TEST_SET=a b") && !text.lines().any(|l| l.starts_with("PATH=")), "{text}");
    }
}
