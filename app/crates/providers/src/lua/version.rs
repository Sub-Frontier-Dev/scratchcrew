//! Versions of rocks and the constraints on them, by the rules of LuaRocks. A version ends with the
//! revision of its rockspec, such as `-1` in `3.1.0-1`.

use std::cmp::Ordering;

/// The words of a version that LuaRocks knows. One for a development version is newer than each
/// number, and one for a version before a release is older.
const WORDS: [(&str, i64); 7] = [("dev", 120_000_000), ("scm", 110_000_000), ("cvs", 100_000_000), ("rc", -1000), ("pre", -10_000), ("beta", -100_000), ("alpha", -1_000_000)];
/// A number after a word, as in `rc1`, counts as this part of one.
const PART: i64 = 100_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Version {
    parts: Vec<i64>,
    revision: Option<u64>,
    /// It has one of `WORDS`, so it is no release.
    has_word: bool,
}

/// `3.1.0-1` as `3.1.0` and its revision.
pub(super) fn split_revision(text: &str) -> (&str, Option<u64>) {
    match text.rsplit_once('-').and_then(|(version, revision)| Some((version, revision.parse().ok()?))) {
        Some((version, revision)) => (version, Some(revision)),
        None => (text, None),
    }
}

/// True for a version of the code in development, such as `scm-1`. Its code moves on under the same version.
pub(super) fn moves_on(version: &str) -> bool {
    version.split(|c: char| !c.is_ascii_alphabetic()).any(|word| WORDS.iter().any(|(name, place)| *name == word && *place > 0))
}

impl Version {
    pub(super) fn new(text: &str) -> Version {
        let (mut rest, revision) = split_revision(text.trim());
        let (mut parts, mut word, mut has_word) = (Vec::new(), None, false);
        while let Some(first) = rest.chars().next() {
            let same = |c: char| if first.is_ascii_digit() { c.is_ascii_digit() } else { c.is_ascii_alphabetic() };
            let (token, after) = rest.split_at(rest.find(|c| !same(c)).unwrap_or(rest.len()));
            rest = if token.is_empty() { after.strip_prefix(first).unwrap_or_default() } else { after };
            if let Ok(number) = token.parse::<i64>() {
                // The number after a word belongs to the word.
                parts.push(word.take().map_or(number.saturating_mul(PART), |word: i64| word.saturating_add(number)));
            } else if !token.is_empty() {
                parts.extend(word.take());
                let known = WORDS.iter().find(|(name, _)| *name == token);
                has_word |= known.is_some();
                word = Some(known.map_or(i64::from(u32::from(first)) * (PART / 1000), |(_, number)| number * PART));
            }
        }
        parts.extend(word);
        Version { parts, revision, has_word }
    }

    /// True for a version that its author released: no `scm`, `rc` or `beta`.
    pub(super) fn is_release(&self) -> bool {
        !self.has_word
    }

    fn part(&self, at: usize) -> i64 {
        self.parts.get(at).copied().unwrap_or_default()
    }

    /// The order of LuaRocks. The revision counts only if both have one.
    pub(super) fn compare(&self, other: &Version) -> Ordering {
        let parts = (0..self.parts.len().max(other.parts.len())).map(|at| self.part(at).cmp(&other.part(at))).find(|order| order.is_ne());
        parts.unwrap_or_else(|| self.revision.zip(other.revision).map_or(Ordering::Equal, |(a, b)| a.cmp(&b)))
    }

    fn starts_with(&self, start: &Version) -> bool {
        start.parts.iter().enumerate().all(|(at, part)| *part == self.part(at)) && (start.revision.is_none() || start.revision == self.revision)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Operator {
    Equal,
    Unequal,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
    /// `~> 3.0`: each version that starts with `3.0`.
    StartsWith,
}

const OPERATORS: [(&str, Operator); 9] = [
    ("==", Operator::Equal),
    ("~=", Operator::Unequal),
    ("!=", Operator::Unequal),
    ("<=", Operator::LessOrEqual),
    (">=", Operator::GreaterOrEqual),
    ("~>", Operator::StartsWith),
    ("<", Operator::Less),
    (">", Operator::Greater),
    ("=", Operator::Equal),
];

#[derive(Debug, Clone, PartialEq)]
struct Constraint {
    operator: Operator,
    version: Version,
}

impl Constraint {
    fn allows(&self, version: &Version) -> bool {
        let order = version.compare(&self.version);
        match self.operator {
            Operator::Equal => order.is_eq(),
            Operator::Unequal => order.is_ne(),
            Operator::Less => order.is_lt(),
            Operator::LessOrEqual => order.is_le(),
            Operator::Greater => order.is_gt(),
            Operator::GreaterOrEqual => order.is_ge(),
            Operator::StartsWith => version.starts_with(&self.version),
        }
    }
}

/// A line of the dependencies of a rockspec, such as `luasocket >= 3.0, < 4`.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Dependency {
    /// The name in small letters, as LuaRocks compares it. It can have a namespace: `user/name`.
    pub(super) name: String,
    constraints: Vec<Constraint>,
}

impl Dependency {
    /// None for a line that LuaRocks does not accept.
    pub(super) fn new(line: &str) -> Option<Dependency> {
        let line = line.trim();
        let (name, rest) = line.split_at(line.find(|c: char| !(c.is_ascii_alphanumeric() || "._-/".contains(c))).unwrap_or(line.len()));
        let constraints = rest.split(',').map(str::trim).filter(|c| !c.is_empty()).map(constraint).collect::<Option<_>>()?;
        super::is_name(name).then(|| Dependency { name: name.to_lowercase(), constraints })
    }

    pub(super) fn allows(&self, version: &str) -> bool {
        let version = Version::new(version);
        self.constraints.iter().all(|constraint| constraint.allows(&version))
    }

    /// True if each version is allowed.
    pub(super) fn is_open(&self) -> bool {
        self.constraints.is_empty()
    }
}

fn constraint(text: &str) -> Option<Constraint> {
    let (operator, version) = OPERATORS.iter().find_map(|(mark, operator)| Some((*operator, text.strip_prefix(mark)?))).unwrap_or((Operator::Equal, text));
    let version = version.trim();
    super::is_version(version).then(|| Constraint { operator, version: Version::new(version) })
}

/// The newest of some versions: a release if there is one.
pub(super) fn newest<'a>(versions: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let parsed = versions.map(|text| (text, Version::new(text)));
    parsed.max_by(|(_, a), (_, b)| a.is_release().cmp(&b.is_release()).then_with(|| a.compare(b))).map(|(text, _)| text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_have_the_order_of_luarocks() {
        let order = ["1.0alpha1-1", "1.0beta2-1", "1.0rc1-2", "1.0rc2-1", "1.0-1", "1.0-2", "1.0.1-1", "1.0.1b-1", "1.2-1", "1.10-1", "cvs-1", "scm-1", "dev-1", "dev-2"];
        for (at, low) in order.iter().enumerate() {
            for high in &order[at + 1..] {
                assert_eq!(Version::new(low).compare(&Version::new(high)), Ordering::Less, "{low} {high}");
            }
        }
        assert_eq!(Version::new("1.0").compare(&Version::new("1.0-7")), Ordering::Equal, "without a revision, each one is the same");
        assert_eq!(newest(["2.0rc1-1", "1.9-1", "1.10-1", "scm-1"].into_iter()), Some("1.10-1"));
        assert_eq!(newest(["scm-1", "2.0rc1-1"].into_iter()), Some("scm-1"));
        assert_eq!(split_revision("3.0-rc1"), ("3.0-rc1", None));
    }

    #[test]
    fn a_dependency_allows_the_versions_that_luarocks_allows() {
        for (line, version, allowed) in [
            ("lua >= 5.1, < 5.4", "5.3", true),
            ("lua >= 5.1, < 5.4", "5.4-1", false),
            ("LuaSocket ~> 3.0", "3.0.4-1", true),
            ("luasocket ~> 3.0", "3.1.0-1", false),
            ("luasocket~>3", "3.1.0-1", true),
            ("luasocket 3.0.0-1", "3.0.0-1", true),
            ("luasocket 3.0.0-1", "3.0.0-2", false),
            ("luasocket == 3.0", "3.0-2", true),
            ("luasocket ~= 3.0", "3.0-2", false),
            ("luasocket != 3.0", "3.1-2", true),
            ("luasocket > 3.0, <= 3.2", "3.2-1", true),
            ("user/luasocket", "0-1", true),
        ] {
            let dependency = Dependency::new(line).unwrap_or_else(|| panic!("{line}"));
            assert_eq!(dependency.allows(version), allowed, "{line} {version}");
            assert!(dependency.name.ends_with("lua") || dependency.name.ends_with("luasocket"), "{dependency:?}");
        }
        for line in ["", ">= 5.1", "../x", "lua >= ", "lua >= a b", "a/b/c"] {
            assert_eq!(Dependency::new(line), None, "{line}");
        }
    }
}
