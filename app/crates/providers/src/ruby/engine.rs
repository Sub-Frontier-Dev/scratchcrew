//! The names of Ruby programs. The language Ruby has several of them, and each has a standard library and
//! gems of its own: `3.4.1` or `ruby-3.4.1` is the program of the Ruby project, and `jruby-10.0.2.0` is
//! JRuby. The files of version managers, their folders and the lock file name a program in this way.

use super::is_part;

/// The program of the Ruby project, which a bare version means.
const USUAL: &str = "ruby";

/// A program and its own version. An empty version is any version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Engine {
    pub name: String,
    pub version: String,
}

impl Engine {
    pub(super) fn new(name: &str, version: &str) -> Engine {
        Engine { name: name.into(), version: version.into() }
    }

    /// From `3.4.1`, `ruby-3.4.1`, `jruby-9.4` or `jruby`. None for a text that names no program.
    pub(super) fn parse(text: &str) -> Option<Engine> {
        let starts_with_digit = |text: &str| text.starts_with(|c: char| c.is_ascii_digit());
        let engine = match text.split_once('-').filter(|(_, version)| starts_with_digit(version)) {
            _ if starts_with_digit(text) => Engine::new(USUAL, text),
            Some((name, version)) => Engine::new(name, version),
            None => Engine::new(text, ""),
        };
        (is_part(text) && is_part(&engine.name)).then_some(engine)
    }

    /// The program of a line of a lock file: `ruby 3.4.1p0`, or `ruby 3.1.4 (jruby 9.4.8.0)`, where the first
    /// number is the version of the language.
    pub(super) fn of_lock(line: &str) -> Option<Engine> {
        let rest = line.strip_prefix("ruby ")?;
        let (name, version) = match rest.split_once(" (") {
            Some((_, engine)) => engine.strip_suffix(')')?.split_once(' ')?,
            None => (USUAL, rest),
        };
        let end = version.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(version.len());
        let version = version.get(..end)?.trim_end_matches('.');
        (is_part(name) && is_part(version)).then(|| Engine::new(name, version))
    }

    pub(super) fn is_usual(&self) -> bool {
        self.name == USUAL
    }

    /// Any version of the same series of this program, such as `3.4` for `3.4.7`. The versions of a series have the
    /// same library but for repairs.
    pub(super) fn series(&self) -> Engine {
        Engine::new(&self.name, &self.version.split('.').take(2).collect::<Vec<_>>().join("."))
    }

    /// True for a program that a project gets if it asks for `wanted`, which can be the start of a version.
    pub(super) fn is(&self, wanted: &Engine) -> bool {
        self.name == wanted.name && (wanted.version.is_empty() || self.version == wanted.version || self.version.starts_with(&format!("{}.", wanted.version)))
    }
}

impl std::fmt::Display for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.is_usual(), self.version.is_empty()) {
            (true, false) => f.write_str(&self.version),
            (_, true) => f.write_str(&self.name),
            (false, false) => write!(f, "{}-{}", self.name, self.version),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_names_a_program_and_its_version() {
        for (text, name, version) in [
            ("3.4.1", "ruby", "3.4.1"),
            ("3.5.0-preview1", "ruby", "3.5.0-preview1"),
            ("ruby-3.4", "ruby", "3.4"),
            ("jruby-9.4.8.0", "jruby", "9.4.8.0"),
            ("jruby", "jruby", ""),
            ("truffleruby-24.1.0", "truffleruby", "24.1.0"),
        ] {
            assert_eq!(Engine::parse(text), Some(Engine::new(name, version)), "{text}");
        }
        for text in ["", "../3.4", "3.4 or later", "-3.4"] {
            assert_eq!(Engine::parse(text), None, "{text}");
        }
        assert_eq!(["3.4.1", "jruby-9.4", "jruby"].map(|text| Engine::parse(text).unwrap().to_string()), ["3.4.1", "jruby-9.4", "jruby"]);
    }

    #[test]
    fn a_program_fits_the_start_of_its_version_and_no_other_program() {
        let engine = |text: &str| Engine::parse(text).unwrap();
        for (have, wanted, fits) in [
            ("3.4.13", "3.4", true),
            ("3.4.13", "ruby-3.4.13", true),
            ("3.4.13", "3.4.1", false),
            ("jruby-9.4.8.0", "jruby-9.4", true),
            ("jruby-9.4.8.0", "jruby", true),
            ("jruby-9.4.8.0", "9.4", false),
            ("9.4.8", "jruby", false),
        ] {
            assert_eq!(engine(have).is(&engine(wanted)), fits, "{have} for {wanted}");
        }
    }

    #[test]
    fn a_lock_file_names_the_program_that_made_it() {
        for (line, engine) in [
            ("ruby 3.4.1p0", Some("3.4.1")),
            ("ruby 3.3.0.rc1", Some("3.3.0")),
            ("ruby 3.1.4p0 (jruby 9.4.8.0)", Some("jruby-9.4.8.0")),
            ("ruby 4.0.9 (jruby 10.1.3.1)", Some("jruby-10.1.3.1")),
            ("ruby 3.1.4 (../x 1)", None),
            ("ruby 3.1.4 (jruby", None),
            ("ruby ", None),
            ("", None),
        ] {
            assert_eq!(Engine::of_lock(line).map(|engine| engine.to_string()).as_deref(), engine, "{line}");
        }
    }
}
