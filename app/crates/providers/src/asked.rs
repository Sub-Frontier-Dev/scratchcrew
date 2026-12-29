//! Whether a version is one that a build file asks for. This module owns the reading of version ranges in the forms of
//! the package managers. An installation or a lock file can be older than the build files, and a list then has versions
//! that the project no longer wants. Only a sure "no" counts, because a word that is always there says nothing.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use scratchcrew_index::index::provider::{Library, OtherBuild};

use crate::exact::released;

/// The package manager whose ranges a text has. One sign can mean different things: `1.2` is one version for Composer,
/// each version `1.2.x` for npm, and all versions from 1.2 up to 2 for Cargo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Form {
    Npm,
    Composer,
    /// The form of pip, with the further signs of Poetry.
    Python,
    Ruby,
    Cargo,
    NuGet,
}

/// The listed versions that the build files refuse, by the name of the library in small letters and the version without a
/// mark. The value is the version that they name instead, if they name one.
#[derive(Debug, Default)]
pub(crate) struct Refused(BTreeMap<(String, String), Option<String>>);

impl Refused {
    pub(crate) fn add(&mut self, name: &str, version: &str, named: Option<String>) {
        self.0.insert((name.to_lowercase(), released(version).to_string()), named);
    }

    /// Compares the only version that a part of a project has of a library with the ranges for it. The files of a project
    /// can hold several of them, of which one counts, such as for two systems. An exact one counts before the others.
    pub(crate) fn compare<'a>(&mut self, form: Form, name: &str, version: &str, ranges: impl IntoIterator<Item = &'a str>) {
        self.compare_all(form, name, &[version], ranges);
    }

    /// The same for a library of which the project has several `versions`, of which one must fit.
    pub(crate) fn compare_all<'a>(&mut self, form: Form, name: &str, versions: &[&str], ranges: impl IntoIterator<Item = &'a str>) {
        if let Some(named) = refusal(form, versions, ranges) {
            versions.iter().for_each(|version| self.add(name, version, named.clone()));
        }
    }

    /// Compares an installed version with those that a lock file has of the library. None of them says nothing.
    pub(crate) fn compare_locked(&mut self, name: &str, version: &str, locked: &[&str]) {
        let version = released(version);
        if !locked.is_empty() && !locked.iter().any(|locked| is_same(locked, version)) {
            let named = if let [one] = locked { Some(one.to_string()) } else { None };
            self.add(name, version, named);
        }
    }

    /// The library, with the word if the build files refuse its version.
    pub(crate) fn said(&self, library: Library) -> Library {
        match self.0.get(&(library.name.to_lowercase(), released(&library.version).to_string())) {
            Some(named) => Library { other_build: Some(OtherBuild { named: named.clone(), is_own: true }), ..library },
            None => library,
        }
    }
}

/// Some if no range allows any of the versions, with the version that they name instead, if they name one.
pub(crate) fn refusal<'a>(form: Form, versions: &[&str], ranges: impl IntoIterator<Item = &'a str>) -> Option<Option<String>> {
    let (exact, others): (Vec<&str>, Vec<&str>) = ranges.into_iter().partition(|range| exact(form, range).is_some());
    let ranges = if exact.is_empty() { others } else { exact };
    let is_refused = |version: &&str| ranges.iter().all(|range| allows(form, range, released(version)) == Some(false));
    if ranges.is_empty() || !versions.iter().all(is_refused) {
        return None;
    }
    Some(if let [one] = ranges.as_slice() { self::exact(form, one).map(String::from) } else { None })
}

/// A version as its numbers and the rest, such as `rc.1`. None for a text that is no version.
fn split(version: &str) -> Option<(Vec<u64>, String)> {
    let version = version.trim().trim_start_matches(['v', 'V', '=']).trim_start();
    let version = version.split('+').next()?;
    let end = version.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(version.len());
    let (numbers, rest) = version.split_at(end);
    let numbers = numbers.trim_end_matches('.').split('.').map(|part| part.parse().ok()).collect::<Option<Vec<u64>>>()?;
    Some((numbers, rest.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_lowercase()))
}

/// Missing numbers count as zero.
fn order(one: &[u64], other: &[u64]) -> Ordering {
    let number = |numbers: &[u64], at: usize| numbers.get(at).copied().unwrap_or_default();
    (0..one.len().max(other.len())).map(|at| number(one, at).cmp(&number(other, at))).find(|order| order.is_ne()).unwrap_or(Ordering::Equal)
}

/// True for two texts of one version, such as `1.0` and `1.0.0`.
pub(crate) fn is_same(one: &str, other: &str) -> bool {
    one == other || matches!((split(one), split(other)), (Some((one, rest)), Some((other, end))) if order(&one, &other).is_eq() && rest == end)
}

/// The first version after all that start with the first `count` numbers.
fn after(numbers: &[u64], count: usize) -> Vec<u64> {
    let mut next: Vec<u64> = numbers.iter().take(count.max(1)).copied().collect();
    if let Some(last) = next.last_mut() {
        *last = last.saturating_add(1);
    }
    next
}

/// The one version that a range names, if it names only one.
fn exact(form: Form, range: &str) -> Option<&str> {
    let range = range.trim();
    let version = match form {
        Form::Python => range.trim_start_matches('='),
        Form::NuGet => range.strip_prefix('[').and_then(|range| range.strip_suffix(']')).unwrap_or(range),
        Form::Ruby | Form::Npm | Form::Composer | Form::Cargo => range.strip_prefix('=').unwrap_or(range),
    };
    let version = version.trim();
    let (numbers, _) = split(version)?;
    let is_word = version.chars().all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c));
    let is_whole = match form {
        Form::Npm => numbers.len() > 2,
        Form::Cargo => numbers.len() > 2 && range.starts_with('='),
        Form::Composer | Form::Python | Form::Ruby | Form::NuGet => true,
    };
    (is_word && is_whole && !has_open_end(version)).then_some(version)
}

/// True for `1.*`, `1.x` and `*`.
fn has_open_end(version: &str) -> bool {
    version.split('.').any(|part| matches!(part, "*" | "x" | "X"))
}

/// True if the range allows the version. None if this reader does not know the form of one of them.
pub(crate) fn allows(form: Form, range: &str, version: &str) -> Option<bool> {
    let or = |answers: Vec<Option<bool>>| if answers.contains(&Some(true)) { Some(true) } else { answers.into_iter().collect::<Option<Vec<_>>>().map(|_| false) };
    match form {
        Form::NuGet => in_brackets(range.trim(), version),
        Form::Npm | Form::Composer | Form::Python if range.contains('|') => {
            or(range.split('|').map(str::trim).filter(|part| !part.is_empty()).map(|part| allows(form, part, version)).collect())
        }
        Form::Npm | Form::Composer | Form::Python | Form::Ruby | Form::Cargo => {
            let answers: Vec<Option<bool>> = match range.split_once(" - ") {
                Some((from, to)) => vec![one_allows(form, &format!(">={}", from.trim()), version), up_to(to, version)],
                None => terms(range).iter().map(|term| one_allows(form, term, version)).collect(),
            };
            // One sure "no" is enough, also beside a term that is not known.
            if answers.contains(&Some(false)) { Some(false) } else { answers.into_iter().collect::<Option<Vec<_>>>().map(|_| true) }
        }
    }
}

/// The parts of a range that all must hold: `>= 1.2, < 2` and `>=1.2 <2`.
fn terms(range: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for word in range.split([',', ' ']).filter(|word| !word.is_empty()) {
        match found.last_mut().filter(|last| last.ends_with(['=', '<', '>', '~', '^', '!'])) {
            Some(last) => last.push_str(word),
            None => found.push(word.into()),
        }
    }
    if found.is_empty() { vec!["*".into()] } else { found }
}

/// The end of a range with a hyphen, which holds all versions that start with it.
fn up_to(to: &str, version: &str) -> Option<bool> {
    let ((to, rest), (numbers, end)) = (split(to)?, split(version)?);
    (rest.is_empty() && end.is_empty()).then(|| if to.len() > 2 { order(&numbers, &to).is_le() } else { order(&numbers, &after(&to, to.len())).is_lt() })
}

/// The signs before a version. A longer one stands before its start.
const SIGNS: [&str; 12] = ["===", "==", "!=", "~=", "~>", ">=", "<=", "^", "~", ">", "<", "="];

fn one_allows(form: Form, term: &str, version: &str) -> Option<bool> {
    let (sign, text) = SIGNS.iter().find_map(|sign| Some((*sign, term.strip_prefix(sign)?))).unwrap_or(("", term));
    if has_open_end(text) {
        let start = text.split('.').take_while(|part| !has_open_end(part)).collect::<Vec<_>>().join(".");
        if start.is_empty() {
            return Some(true);
        }
        let (numbers, _) = split(version)?;
        let holds = is_within(&numbers, &split(&start)?.0, None);
        return match sign {
            "" | "=" | "==" => Some(holds),
            "!=" => Some(!holds),
            _ => None,
        };
    }
    let ((asked, rest), (numbers, end)) = (split(text)?, split(version)?);
    let is_equal = order(&numbers, &asked).is_eq() && rest == end;
    let starts_like = |count: usize| order(&numbers, &asked).is_ge() && order(&numbers, &after(&asked, count)).is_lt();
    let compared = || {
        let order = order(&numbers, &asked);
        match (sign, form) {
            (">=", _) => order.is_ge(),
            (">", _) => order.is_gt(),
            ("<=", _) => order.is_le(),
            ("<", _) => order.is_lt(),
            ("^", _) | ("", Form::Cargo) => starts_like(asked.iter().position(|number| *number > 0).map_or(asked.len(), |at| at + 1)),
            ("~", Form::Composer) | ("~=" | "~>", _) => starts_like(asked.len().saturating_sub(1)),
            ("~", _) => starts_like(asked.len().min(2)),
            _ => starts_like(asked.len()),
        }
    };
    match (sign, form) {
        ("!=", _) => Some(!is_equal),
        ("===" | "==", _) | ("" | "=", Form::Composer | Form::Python | Form::Ruby) => Some(is_equal),
        ("" | "=", Form::Npm) | ("=", Form::Cargo) if asked.len() > 2 => Some(is_equal),
        // The order of versions such as `2.0.0-rc.1` differs between the package managers.
        _ if !rest.is_empty() || !end.is_empty() => None,
        _ => Some(compared()),
    }
}

fn is_within(numbers: &[u64], start: &[u64], count: Option<usize>) -> bool {
    order(numbers, start).is_ge() && order(numbers, &after(start, count.unwrap_or(start.len()))).is_lt()
}

/// A version of a project file of .NET as the only one that fits. NuGet itself reads it as the lowest one, and takes a
/// higher one only if another package needs it.
pub(crate) fn only(version: &str) -> String {
    if version.starts_with(|c: char| c.is_ascii_digit()) && !version.contains('*') { format!("[{version}]") } else { version.into() }
}

/// The ranges of NuGet: `[1.0,2.0)`, `[1.0]`, `1.0.*`, and `1.0` for the lowest version that a restore takes.
fn in_brackets(range: &str, version: &str) -> Option<bool> {
    if range.ends_with('*') {
        return if range.contains('-') { None } else { one_allows(Form::Python, range, version) };
    }
    let (numbers, end) = split(version)?;
    let Some(inner) = range.strip_prefix(['[', '(']).and_then(|range| range.strip_suffix([']', ')'])) else {
        let (asked, rest) = split(range)?;
        return (rest.is_empty() && end.is_empty()).then(|| order(&numbers, &asked).is_ge());
    };
    let Some((from, to)) = inner.split_once(',') else { return Some(is_same(inner, version)) };
    let holds = |bound: &str, fits: &dyn Fn(Ordering) -> bool| match bound.trim() {
        "" => Some(true),
        bound => split(bound).filter(|(_, rest)| rest.is_empty() && end.is_empty()).map(|(bound, _)| fits(order(&numbers, &bound))),
    };
    let from = holds(from, &|order| if range.starts_with('[') { order.is_ge() } else { order.is_gt() })?;
    let to = holds(to, &|order| if range.ends_with(']') { order.is_le() } else { order.is_lt() })?;
    Some(from && to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_means_what_its_package_manager_says() {
        use Form::{Cargo, Composer, Npm, NuGet, Python, Ruby};
        // The range, versions that it allows, and versions that it refuses.
        let known: [(Form, &str, &[&str], &[&str]); 46] = [
            (Npm, "2.1.2", &["2.1.2"], &["2.1.3", "2.1.2-rc.1"]),
            (Npm, "=2.1.2", &["2.1.2"], &["2.1.3"]),
            (Npm, "2.1", &["2.1.0", "2.1.9"], &["2.2.0", "2.0.9"]),
            (Npm, "^2.1.2", &["2.1.2", "2.9.0"], &["2.1.1", "3.0.0"]),
            (Npm, "^0.2.3", &["0.2.9"], &["0.3.0", "0.2.2"]),
            (Npm, "^0.0.3", &["0.0.3"], &["0.0.4"]),
            (Npm, "^0.0", &["0.0.9"], &["0.1.0"]),
            (Npm, "~1.2", &["1.2.9"], &["1.3.0"]),
            (Npm, "~1.2.3", &["1.2.9"], &["1.3.0", "1.2.2"]),
            (Npm, "1.x || >=2.5.0 <3", &["1.9.0", "2.6.0"], &["2.4.0", "3.0.0"]),
            (Npm, "1.2.3 - 2.3", &["1.2.3", "2.3.9"], &["2.4.0", "1.2.2"]),
            (Npm, "*", &["1.0.0", "2.0.0-rc.1"], &[]),
            (Npm, "", &["1.0.0"], &[]),
            (Npm, ">= 1.2.0", &["1.2.0"], &["1.1.9"]),
            (Composer, "3.0.0", &["3.0.0", "v3.0.0"], &["3.0.2"]),
            (Composer, "3.0", &["3.0.0"], &["3.0.1"]),
            (Composer, "~1.2", &["1.2.0", "1.9.0"], &["2.0.0", "1.1.0"]),
            (Composer, "~1.2.3", &["1.2.9"], &["1.3.0"]),
            (Composer, "~1", &["1.9.0"], &["2.0.0"]),
            (Composer, "^2.0|^3.0", &["2.1.0", "v3.9.0"], &["4.0.0", "1.0.0"]),
            (Composer, "1.0.*", &["1.0.9"], &["1.1.0"]),
            (Composer, ">=1.0 <1.1 || >=1.2", &["1.0.5", "1.3.0"], &["1.1.5"]),
            (Composer, "1.0 - 2.0", &["2.0.9"], &["2.1.0"]),
            (Python, "==1.16.0", &["1.16.0", "1.16"], &["1.17.0", "1.16.0rc1"]),
            (Python, "== 1.16.*", &["1.16.4"], &["1.17.0"]),
            (Python, "~=1.4.2", &["1.4.9"], &["1.5.0", "1.4.1"]),
            (Python, "~= 1.4", &["1.9"], &["2.0"]),
            (Python, ">=1.10, !=1.12, <2", &["1.11"], &["1.12", "2.0", "1.9"]),
            (Python, "^1.16", &["1.17.0"], &["2.0.0"]),
            (Python, "~1.16", &["1.16.9"], &["1.17.0"]),
            (Python, "==2.1.0", &["2.1.0+cu118"], &["2.2.0+cu118"]),
            (Python, "===1.0", &["1.0"], &["1.1"]),
            (Ruby, "3.0.0", &["3.0.0"], &["3.1.1"]),
            (Ruby, "= 3.0", &["3.0.0"], &["3.0.1"]),
            (Ruby, "~> 3.0", &["3.9"], &["4.0", "2.9"]),
            (Ruby, "~> 3.0.1", &["3.0.9"], &["3.1.0", "3.0.0"]),
            (Ruby, "~> 3", &["3.9"], &["4.0"]),
            (Ruby, ">= 1.2, < 2", &["1.9"], &["2.0", "1.1"]),
            (Cargo, "1.0", &["1.0.0", "1.9.0"], &["2.0.0", "0.9.0"]),
            (Cargo, "0.3.1", &["0.3.9"], &["0.4.0", "0.3.0"]),
            (Cargo, "=1.0.9", &["1.0.9"], &["1.0.10"]),
            (Cargo, ">=1.2, <1.5", &["1.4.9"], &["1.5.0"]),
            (NuGet, "[13.0.1,14.0)", &["13.0.1", "13.9.0"], &["14.0.0", "13.0.0"]),
            (NuGet, "(,2.0]", &["2.0.0", "1.0"], &["2.0.1"]),
            (NuGet, "13.0.*", &["13.0.4"], &["13.1.0"]),
            (NuGet, "13.0.3", &["13.0.3", "13.0.4"], &["13.0.1"]),
        ];
        for (form, range, fits, not) in known {
            fits.iter().for_each(|version| assert_eq!(allows(form, range, version), Some(true), "{form:?} {range} allows {version}"));
            not.iter().for_each(|version| assert_eq!(allows(form, range, version), Some(false), "{form:?} {range} refuses {version}"));
        }
    }

    #[test]
    fn a_text_that_is_no_known_range_refuses_nothing() {
        for (form, range, version) in [
            (Form::Npm, "latest", "1.0.0"),
            (Form::Npm, "workspace:^", "1.0.0"),
            (Form::Npm, "github:owner/name#v2.0.0", "1.0.0"),
            (Form::Npm, "file:../lib", "1.0.0"),
            (Form::Npm, "^2.0.0", "2.0.0-rc.1"),
            (Form::Composer, "dev-main", "dev-main"),
            (Form::Composer, "^2.0@dev", "1.0.0"),
            (Form::Composer, "2.0.x-dev", "2.0.x-dev"),
            (Form::Python, ">=1.0rc1", "0.9"),
            (Form::Cargo, "2.0.0-alpha", "2.0.0-alpha.1"),
            (Form::NuGet, "$(Version)", "1.0.0"),
            (Form::NuGet, "1.0.*-*", "1.1.0"),
        ] {
            assert_ne!(allows(form, range, version), Some(false), "{form:?} {range} {version}");
        }
    }

    #[test]
    fn only_a_library_that_no_range_of_the_project_allows_gets_the_word() {
        let library = |version: &str| Library { ecosystem: "x".into(), name: "One".into(), version: version.into(), ..Library::default() };
        let word = |refused: &Refused, version: &str| refused.said(library(version)).other_build.map(|other| (other.named, other.is_own));
        for (what, ranges, expected) in [
            ("one version", vec!["==1.17"], Some((Some("1.17".to_string()), true))),
            ("a range", vec![">=2"], Some((None, true))),
            ("a range beside an old version", vec![">=1", "==1.17"], Some((Some("1.17".into()), true))),
            ("two versions of which one fits", vec!["==1.17", "==1.16"], None),
            ("two ranges of which one fits", vec![">=2", "<2"], None),
            ("a word", vec!["@ https://example.org/one.whl"], None),
            ("nothing", vec![], None),
        ] {
            let mut refused = Refused::default();
            refused.compare(Form::Python, "one", "1.16", ranges);
            assert_eq!((word(&refused, "1.16"), word(&refused, "1.16#abc"), word(&refused, "1.15")), (expected.clone(), expected, None), "{what}");
        }
        let mut refused = Refused::default();
        refused.compare_locked("one", "1.16", &["1.16.0", "2.0"]);
        refused.compare_locked("one", "1.15", &[]);
        assert!(refused.0.is_empty());
        refused.compare_locked("one", "1.16", &["1.17"]);
        assert_eq!(word(&refused, "1.16"), Some((Some("1.17".into()), true)));
        let mut refused = Refused::default();
        refused.compare_all(Form::Cargo, "one", &["1.0.1", "2.0.0"], ["2"]);
        assert!(refused.0.is_empty(), "one of two versions fits");
        refused.compare_all(Form::Cargo, "one", &["1.0.1", "2.0.0"], ["3"]);
        assert_eq!(refused.0.len(), 2);
    }
}
