//! Which versions of Ruby a `Gemfile` allows. The version in the lock file only notes the Ruby that made it, and
//! Bundler runs with each one that the `Gemfile` allows. This module reads the line `ruby ">= 3.2"` and runs nothing.

use std::cmp::Ordering;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use super::engine::Engine;
use crate::files;

/// What a `Gemfile` says about Ruby.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Allowed {
    /// All of these rules hold, such as `>=` and `3.2`. Without a rule, each version is right.
    Rules(Vec<(String, Vec<u64>)>),
    /// Only its code tells it, or there is no `Gemfile`.
    Unknown,
}

impl Allowed {
    pub(super) fn of(folder: &Path) -> Allowed {
        ["gems.rb", "Gemfile"].iter().find_map(|name| files::text(&folder.join(name)).ok()).map_or(Allowed::Unknown, |text| Allowed::parse(&text))
    }

    fn parse(text: &str) -> Allowed {
        static LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*ruby\b\s*\(?([^#]*)").expect("the pattern is valid"));
        static RULE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^\s*["']\s*(>=|<=|~>|!=|=|>|<)?\s*(\d+(?:\.\d+)*)\s*["']\s*$"#).expect("the pattern is valid"));
        // Another file can hold the line.
        if text.lines().any(|line| line.trim_start().starts_with("eval_gemfile")) {
            return Allowed::Unknown;
        }
        let asked = text.lines().filter_map(|line| Some(LINE.captures(line)?.get(1)?.as_str().trim_end().trim_end_matches(')')));
        let rule = |part: &str| RULE.captures(part).and_then(|found| Some((found.get(1).map_or("=", |mark| mark.as_str()).to_string(), crate::numbers(found.get(2)?.as_str()))));
        asked.flat_map(|line| line.split(',').map(rule)).collect::<Option<Vec<_>>>().map_or(Allowed::Unknown, Allowed::Rules)
    }

    pub(super) fn has(&self, engine: &Engine) -> bool {
        // A version before its release, such as `4.1.0-preview1`, is older than the numbers say.
        let is_release = engine.version.chars().all(|c| c.is_ascii_digit() || c == '.');
        let version = crate::numbers(&engine.version);
        match self {
            Allowed::Rules(rules) => (is_release || rules.is_empty()) && rules.iter().all(|(mark, wanted)| fits(&version, mark, wanted)),
            Allowed::Unknown => false,
        }
    }
}

fn fits(version: &[u64], mark: &str, wanted: &[u64]) -> bool {
    let order = compare(version, wanted);
    match mark {
        ">=" => order.is_ge(),
        "<=" => order.is_le(),
        ">" => order.is_gt(),
        "<" => order.is_lt(),
        "!=" => order.is_ne(),
        // All numbers but the last one stay.
        "~>" => order.is_ge() && wanted.iter().take(wanted.len().saturating_sub(1).max(1)).eq(version.iter().take(wanted.len().saturating_sub(1).max(1))),
        _ => order.is_eq(),
    }
}

/// `3.4` and `3.4.0` are the same version.
fn compare(one: &[u64], other: &[u64]) -> Ordering {
    let at = |numbers: &[u64], place: usize| numbers.get(place).copied().unwrap_or(0);
    (0..one.len().max(other.len())).map(|place| at(one, place).cmp(&at(other, place))).find(|order| order.is_ne()).unwrap_or(Ordering::Equal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_of_a_gemfile_allows_versions() {
        let known = ["3.1.9", "3.2.0", "3.4.8", "4.1.0"];
        for (text, allowed) in [
            ("gem 'rake'\n", &known[..]),
            ("source 'x'\nruby \">= 3.2\" # the oldest\n", &["3.2.0", "3.4.8", "4.1.0"]),
            ("ruby '>= 3.2', '< 4'", &["3.2.0", "3.4.8"]),
            ("ruby('~> 3.2')", &["3.2.0", "3.4.8"]),
            ("ruby '~> 3.4.0'", &["3.4.8"]),
            ("ruby '~> 3'", &["3.1.9", "3.2.0", "3.4.8"]),
            ("  ruby \"3.2\"", &["3.2.0"]),
            ("ruby '!= 3.4.8', '> 3.2', '<= 4.1'", &["4.1.0"]),
            // Only the code of the file tells these.
            ("ruby file: '.ruby-version'", &[]),
            ("ruby ENV.fetch('RUBY', '3.4.8')", &[]),
            ("ruby '3.1.4', engine: 'jruby', engine_version: '9.4.8.0'", &[]),
            ("eval_gemfile 'other'", &[]),
        ] {
            let found = Allowed::parse(text);
            let versions: Vec<&str> = known.into_iter().filter(|version| found.has(&Engine::new("ruby", version))).collect();
            assert_eq!(versions, allowed, "{text}");
        }
        assert!(!Allowed::parse("ruby '>= 4.1'").has(&Engine::new("ruby", "4.1.0-preview1")));
        assert_eq!(Allowed::of(Path::new("/nonexistent")), Allowed::Unknown);
    }
}
