//! Whether a version is one that a build file asks for. This module owns the reading of version ranges in the forms of
//! the package managers. An installation or a lock file can be older than the build files, and a list then has versions
//! that the project no longer wants. Only a sure "no" counts, because a word that is always there says nothing.
//! So a text that is not read completely gives [`Answer::Unknown`], and never a guess.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::Regex;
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

/// What a range says of a version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Answer {
    Fits,
    Refused,
    /// The range has a sign, a property or a version in a form that this module does not read.
    Unknown,
}

impl Answer {
    fn of(fits: bool) -> Answer {
        if fits { Answer::Fits } else { Answer::Refused }
    }

    /// For parts that all must hold.
    fn all(answers: &[Answer]) -> Answer {
        [Answer::Unknown, Answer::Refused].into_iter().find(|answer| answers.contains(answer)).unwrap_or(Answer::Fits)
    }

    /// For parts of which one must hold.
    fn any(answers: &[Answer]) -> Answer {
        [Answer::Fits, Answer::Unknown].into_iter().find(|answer| answers.contains(answer)).unwrap_or(Answer::Refused)
    }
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
    /// can hold several of them, of which one counts, such as for two systems. None is a request that the provider does
    /// not read completely, such as one with a condition.
    pub(crate) fn compare<'a>(&mut self, form: Form, name: &str, version: &str, ranges: impl IntoIterator<Item = Option<&'a str>>) {
        self.compare_all(form, name, &[version], ranges);
    }

    /// The same for a library of which the project has several `versions`, of which one must fit.
    pub(crate) fn compare_all<'a>(&mut self, form: Form, name: &str, versions: &[&str], ranges: impl IntoIterator<Item = Option<&'a str>>) {
        if let Some(named) = refusal(form, versions, ranges) {
            versions.iter().for_each(|version| self.add(name, version, named.clone()));
        }
    }

    /// Compares an installed version with those that a lock file has of the library. None of them says nothing.
    pub(crate) fn compare_locked(&mut self, form: Form, name: &str, version: &str, locked: &[&str]) {
        let version = released(version);
        if !locked.is_empty() && locked.iter().all(|locked| is_same(form, locked, version) == Answer::Refused) {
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

/// Some if each range surely refuses all of the versions, with the version that they name instead, if they name one.
pub(crate) fn refusal<'a>(form: Form, versions: &[&str], ranges: impl IntoIterator<Item = Option<&'a str>>) -> Option<Option<String>> {
    let ranges: Vec<&str> = ranges.into_iter().collect::<Option<_>>()?;
    let is_refused = |version: &&str| ranges.iter().all(|range| allows(form, range, released(version)) == Answer::Refused);
    if ranges.is_empty() || !versions.iter().all(is_refused) {
        return None;
    }
    let named: BTreeSet<&str> = ranges.iter().filter_map(|range| exact(form, range)).collect();
    Some(if named.len() == 1 { named.first().map(|version| version.to_string()) } else { None })
}

struct Version {
    numbers: Vec<u64>,
    /// Such as `rc1`, in one form for all ways to write it.
    rest: String,
}

/// The version in a text. None for a form that the package manager does not have or that this module does not read.
fn parse(form: Form, text: &str) -> Option<Version> {
    static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[vV]?(\d+(?:\.\d+)*)([^+]*)(?:\+[\w.-]+)?$").expect("the pattern is valid"));
    static OF_SEMVER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^-[0-9A-Za-z.-]+$").expect("the pattern is valid"));
    static OF_WORDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[-._]?[A-Za-z][\w.-]*$").expect("the pattern is valid"));
    let found = VERSION.captures(text.trim())?;
    let numbers = found[1].split('.').map(|part| part.parse().ok()).collect::<Option<Vec<u64>>>()?;
    let rest = match (form, &found[2]) {
        (_, "") => String::new(),
        (Form::Python, rest) => python_rest(rest)?,
        (Form::Npm | Form::Cargo | Form::NuGet, rest) => OF_SEMVER.is_match(rest).then(|| rest.to_lowercase())?,
        // A branch, such as `2.0.x-dev`, has no fixed version.
        (Form::Composer | Form::Ruby, rest) => OF_WORDS.is_match(rest).then(|| rest.to_lowercase().replace(['.', '-', '_'], "")).filter(|rest| !rest.contains("dev"))?,
    };
    let is_known = !matches!(form, Form::Npm | Form::Cargo) || numbers.len() <= 3;
    is_known.then_some(Version { numbers, rest })
}

/// The end of a version of Python in its normal form: `-beta.1` and `b1` are one version.
fn python_rest(rest: &str) -> Option<String> {
    static REST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:[-_.]?(alpha|a|beta|b|preview|pre|c|rc)[-_.]?(\d*))?(?:-(\d+)|[-_.]?(?:post|rev|r)[-_.]?(\d*))?(?:[-_.]?dev[-_.]?(\d*))?$")
            .expect("the pattern is valid")
    });
    let found = REST.captures(rest)?;
    let number = |at: usize| found.get(at).map(|number| number.as_str().trim_start_matches('0')).map(|number| if number.is_empty() { "0" } else { number });
    let kind = found.get(1).map(|kind| match kind.as_str().to_lowercase().as_str() {
        "alpha" | "a" => "a",
        "beta" | "b" => "b",
        _ => "rc",
    });
    let part = |kind: Option<&str>, number: Option<&str>| kind.zip(number).map(|(kind, number)| format!("{kind}{number}")).unwrap_or_default();
    Some(part(kind, number(2)) + &part(Some("post"), number(3).or(number(4))) + &part(Some("dev"), number(5)))
}

/// Missing numbers count as zero.
fn order(one: &[u64], other: &[u64]) -> Ordering {
    let number = |numbers: &[u64], at: usize| numbers.get(at).copied().unwrap_or_default();
    (0..one.len().max(other.len())).map(|at| number(one, at).cmp(&number(other, at))).find(|order| order.is_ne()).unwrap_or(Ordering::Equal)
}

/// Compares two texts of a version, such as `1.0` and `1.0.0`, which are the same.
pub(crate) fn is_same(form: Form, one: &str, other: &str) -> Answer {
    match (parse(form, one), parse(form, other)) {
        _ if one == other => Answer::Fits,
        (Some(one), Some(other)) => equal(form, &one, &other),
        _ => Answer::Unknown,
    }
}

fn equal(form: Form, one: &Version, other: &Version) -> Answer {
    match order(&one.numbers, &other.numbers).is_eq() {
        true if one.rest == other.rest => Answer::Fits,
        // These two have several words for one kind of release, such as `p1` and `pl1`.
        true if matches!(form, Form::Composer | Form::Ruby) => Answer::Unknown,
        _ => Answer::Refused,
    }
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
    let numbers = parse(form, version)?.numbers;
    let is_whole = match form {
        Form::Npm => numbers.len() > 2,
        Form::Cargo => numbers.len() > 2 && range.starts_with('='),
        Form::Composer | Form::Python | Form::Ruby | Form::NuGet => true,
    };
    is_whole.then_some(version.trim())
}

/// Whether the range allows the version.
pub(crate) fn allows(form: Form, range: &str, version: &str) -> Answer {
    let Some(version) = parse(form, version) else { return Answer::Unknown };
    let range = range.trim();
    let parts: Vec<&str> = match form {
        Form::NuGet => return in_brackets(range, &version),
        Form::Npm | Form::Python => range.split("||").collect(),
        Form::Composer => range.split('|').filter(|part| !part.is_empty()).collect(),
        Form::Ruby | Form::Cargo => vec![range],
    };
    Answer::any(&parts.into_iter().map(|part| part_allows(form, part.trim(), &version)).collect::<Vec<_>>())
}

/// A range without alternatives. Only npm and Composer have a range with a hyphen, whose end holds all versions that
/// start with it.
fn part_allows(form: Form, range: &str, version: &Version) -> Answer {
    if let (Form::Npm | Form::Composer, Some((from, to))) = (form, range.split_once(" - ")) {
        let Some(to) = parse(form, to).filter(|to| to.rest.is_empty() && version.rest.is_empty()) else { return Answer::Unknown };
        let is_below = if to.numbers.len() > 2 { order(&version.numbers, &to.numbers).is_le() } else { order(&version.numbers, &after(&to.numbers, to.numbers.len())).is_lt() };
        return Answer::all(&[one_allows(form, &format!(">={}", from.trim()), version), Answer::of(is_below)]);
    }
    Answer::all(&terms(form, range).iter().map(|term| one_allows(form, term, version)).collect::<Vec<_>>())
}

/// The parts of a range that all must hold: `>= 1.2, < 2` and `>=1.2 <2`. A part with another separator than that of the
/// package manager stays one part, which is then no known text.
fn terms(form: Form, range: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    if !matches!(form, Form::Npm | Form::Composer) {
        let without_space = |part: &str| {
            let version = part.trim_start_matches(IN_SIGNS);
            format!("{}{}", part.strip_suffix(version).unwrap_or_default(), version.trim_start())
        };
        return range.split(',').map(str::trim).filter(|part| !part.is_empty()).map(without_space).collect();
    }
    for word in range.split(|c: char| c.is_whitespace() || c == ',' && form == Form::Composer).filter(|word| !word.is_empty()) {
        match found.last_mut().filter(|last| last.ends_with(IN_SIGNS)) {
            Some(last) => last.push_str(word),
            None => found.push(word.into()),
        }
    }
    found
}

const IN_SIGNS: [char; 6] = ['=', '<', '>', '~', '^', '!'];

/// The signs that a package manager knows before a version. A longer one stands before its start.
fn signs(form: Form) -> &'static [&'static str] {
    match form {
        Form::Npm | Form::Cargo => &[">=", "<=", "^", "~", ">", "<", "="],
        Form::Composer => &["==", "!=", ">=", "<=", "^", "~", ">", "<", "="],
        Form::Python => &["===", "==", "!=", "~=", ">=", "<=", "^", "~", ">", "<", "="],
        Form::Ruby => &["~>", "!=", ">=", "<=", ">", "<", "="],
        Form::NuGet => &[],
    }
}

fn one_allows(form: Form, term: &str, version: &Version) -> Answer {
    let (sign, text) = signs(form).iter().find_map(|sign| Some((*sign, term.strip_prefix(sign)?))).unwrap_or(("", term));
    if text.split('.').any(|part| matches!(part, "*" | "x" | "X")) {
        return open_end_allows(form, sign, text, version);
    }
    let Some(asked) = parse(form, text) else { return Answer::Unknown };
    // For npm and Cargo, a version with missing numbers stands for all that start with it. For the others it is one
    // version with zeros.
    let is_group = matches!(form, Form::Npm | Form::Cargo) && asked.numbers.len() < 3;
    let is_exact = matches!(sign, "=" | "==" | "===") || sign.is_empty() && form != Form::Cargo;
    if is_exact && !is_group {
        return equal(form, version, &asked);
    }
    if sign == "!=" {
        return match equal(form, version, &asked) {
            Answer::Fits => Answer::Refused,
            Answer::Refused => Answer::Fits,
            Answer::Unknown => Answer::Unknown,
        };
    }
    // The order of versions such as `2.0.0-rc.1` differs between the package managers.
    if !asked.rest.is_empty() || !version.rest.is_empty() {
        return Answer::Unknown;
    }
    let (asked, count) = (&asked.numbers, asked.numbers.len());
    let order = order(&version.numbers, asked);
    let is_before = |end: &[u64]| self::order(&version.numbers, end).is_lt();
    let starts_like = |count: usize| order.is_ge() && is_before(&after(asked, count));
    Answer::of(match sign {
        ">=" => order.is_ge(),
        "<" => order.is_lt(),
        ">" if is_group => !is_before(&after(asked, count)),
        ">" => order.is_gt(),
        "<=" if is_group => is_before(&after(asked, count)),
        "<=" => order.is_le(),
        "~" if form != Form::Composer => starts_like(count.min(2)),
        "~=" if count < 2 => return Answer::Unknown,
        "~" | "~=" | "~>" => starts_like(count.saturating_sub(1)),
        "=" | "" if is_group && is_exact => starts_like(count),
        // `^`, and a version without a sign for Cargo.
        _ => starts_like(asked.iter().position(|number| *number > 0).map_or(count, |at| at + 1)),
    })
}

/// The answer of `1.*`, `1.x` and `*`.
fn open_end_allows(form: Form, sign: &str, text: &str, version: &Version) -> Answer {
    let is_open = |part: &&str| matches!(*part, "*" | "x" | "X");
    let (start, end): (Vec<&str>, Vec<&str>) = text.split('.').partition(|part| !is_open(part));
    let is_known = match (form, sign) {
        (Form::Ruby, _) => false,
        (_, "") | (Form::Npm | Form::Cargo, "=") | (Form::Python, "==" | "!=") => text.ends_with(&end.join(".")),
        _ => false,
    };
    if !is_known {
        return Answer::Unknown;
    }
    if start.is_empty() {
        return if sign == "!=" { Answer::Unknown } else { Answer::Fits };
    }
    let Some(start) = parse(form, &start.join(".")).filter(|start| start.rest.is_empty()) else { return Answer::Unknown };
    if !version.rest.is_empty() {
        return Answer::Unknown;
    }
    let starts_like = order(&version.numbers, &start.numbers).is_ge() && order(&version.numbers, &after(&start.numbers, start.numbers.len())).is_lt();
    Answer::of(starts_like != (sign == "!="))
}

/// A version of a project file of .NET as the only one that fits. NuGet itself reads it as the lowest one, and takes a
/// higher one only if another package needs it.
pub(crate) fn only(version: &str) -> String {
    if version.starts_with(|c: char| c.is_ascii_digit()) && !version.contains('*') { format!("[{version}]") } else { version.into() }
}

/// The ranges of NuGet: `[1.0,2.0)`, `[1.0]`, `1.0.*`, and `1.0` for the lowest version that a restore takes.
fn in_brackets(range: &str, version: &Version) -> Answer {
    if range.ends_with('*') {
        return open_end_allows(Form::NuGet, "", range, version);
    }
    let bound = |text: &str, fits: &dyn Fn(Ordering) -> bool| match parse(Form::NuGet, text) {
        _ if text.trim().is_empty() => Answer::Fits,
        Some(bound) if bound.rest.is_empty() && version.rest.is_empty() => Answer::of(fits(order(&version.numbers, &bound.numbers))),
        _ => Answer::Unknown,
    };
    let Some(inner) = range.strip_prefix(['[', '(']).and_then(|range| range.strip_suffix([']', ')'])) else {
        return if range.is_empty() { Answer::Unknown } else { bound(range, &Ordering::is_ge) };
    };
    let (is_from, is_to) = (range.starts_with('['), range.ends_with(']'));
    match inner.split_once(',') {
        Some((from, to)) => Answer::all(&[bound(from, &|order| order.is_gt() || is_from && order.is_eq()), bound(to, &|order| order.is_lt() || is_to && order.is_eq())]),
        None if is_from && is_to => parse(Form::NuGet, inner).map_or(Answer::Unknown, |asked| equal(Form::NuGet, version, &asked)),
        None => Answer::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_means_what_its_package_manager_says() {
        use Form::{Cargo, Composer, Npm, NuGet, Python, Ruby};
        // The range, versions that it allows, and versions that it refuses.
        let known: [(Form, &str, &[&str], &[&str]); 71] = [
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
            (Npm, "<=5.4", &["5.4.5", "5.3.0"], &["5.5.0"]),
            (Npm, ">=4.7 <=5", &["5.9.0"], &["6.0.0"]),
            (Npm, "<5.4", &["5.3.9"], &["5.4.0"]),
            (Npm, ">5.4", &["5.5.0"], &["5.4.5", "5.4.0"]),
            (Npm, "^1 ||", &["3.0.0"], &[]),
            (Composer, "<=5.4", &["5.4.0"], &["5.4.5"]),
            (Composer, ">5.4", &["5.4.5"], &["5.4.0"]),
            (Composer, "!=1.2", &["1.2.1"], &["1.2.0"]),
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
            (Python, "<=5.4", &["5.4"], &["5.4.5"]),
            (Python, ">5.4", &["5.4.5"], &["5.4.0"]),
            (Python, "==1.0.0-beta1", &["1.0.0b1", "1.0.0.beta.1"], &["1.0.0b2", "1.0.0"]),
            (Python, "==1.0rc1", &["1.0c1", "1.0.0-preview1"], &["1.0a1"]),
            (Python, "==1.0.post1", &["1.0-1", "1.0.r1"], &["1.0"]),
            (Python, "==1.0.0.dev0", &["1.0.dev"], &["1.0"]),
            (Python, "!=1.2.*", &["1.3"], &["1.2.4"]),
            (Ruby, "<= 5.4", &["5.4.0"], &["5.4.5"]),
            (Ruby, "> 5.4", &["5.4.5"], &["5.4.0"]),
            (Ruby, "!= 1.2", &["1.3"], &["1.2.0"]),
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
            (Cargo, "<=1.2", &["1.2.7"], &["1.3.0"]),
            (Cargo, ">1.2", &["1.3.0"], &["1.2.7"]),
            (Cargo, "<1.2", &["1.1.9"], &["1.2.0"]),
            (Cargo, "=1.2", &["1.2.7"], &["1.3.0"]),
            (Cargo, "~1.2", &["1.2.7"], &["1.3.0"]),
            (NuGet, "[1.0.0-beta1]", &["1.0.0-Beta1"], &["1.0.0", "1.0.0-beta2"]),
            (NuGet, "(1.0,2.0)", &["1.0.1"], &["1.0.0", "2.0.0"]),
            (NuGet, "[13.0.1,14.0)", &["13.0.1", "13.9.0"], &["14.0.0", "13.0.0"]),
            (NuGet, "(,2.0]", &["2.0.0", "1.0"], &["2.0.1"]),
            (NuGet, "13.0.*", &["13.0.4"], &["13.1.0"]),
            (NuGet, "13.0.3", &["13.0.3", "13.0.4"], &["13.0.1"]),
        ];
        for (form, range, fits, not) in known {
            fits.iter().for_each(|version| assert_eq!(allows(form, range, version), Answer::Fits, "{form:?} {range} allows {version}"));
            not.iter().for_each(|version| assert_eq!(allows(form, range, version), Answer::Refused, "{form:?} {range} refuses {version}"));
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
            (Form::Npm, "~>1.2", "2.0.0"),
            (Form::Npm, ">=2, <3", "1.0.0"),
            (Form::Npm, "^2.0.0 next", "1.0.0"),
            (Form::Composer, "dev-main", "1.0.0"),
            (Form::Composer, "^2.0@dev", "1.0.0"),
            (Form::Composer, "2.0.x-dev", "1.0.0"),
            (Form::Composer, "dev-main as 2.0.0", "1.0.0"),
            (Form::Composer, "2.0.0-p1", "2.0.0-pl1"),
            (Form::Python, ">=1.0rc1", "0.9"),
            (Form::Python, "@ https://example.org/one.whl", "1.0"),
            (Form::Python, "~=2", "1.0"),
            (Form::Python, "==1!2.0", "2.0"),
            (Form::Python, "1.0 - 2.0", "3.0"),
            (Form::Python, ">=", "1.0"),
            (Form::Ruby, "~> #{VERSION}", "1.0"),
            (Form::Ruby, "^2.0", "1.0"),
            (Form::Cargo, "2.0.0-alpha", "2.0.0-alpha.1"),
            (Form::Cargo, ">=2 <3", "1.0.0"),
            (Form::Cargo, "!=1.0.0", "1.0.0"),
            (Form::NuGet, "$(Version)", "1.0.0"),
            (Form::NuGet, "[8.0.$(Patch)]", "8.0.1"),
            (Form::NuGet, "8.0.$(Patch)", "7.0.1"),
            (Form::NuGet, "[$(Low),9.0)", "10.0.0"),
            (Form::NuGet, "1.0.*-*", "1.1.0"),
        ] {
            assert_eq!(allows(form, range, version), Answer::Unknown, "{form:?} {range} {version}");
        }
    }

    #[test]
    fn only_a_library_that_no_range_of_the_project_allows_gets_the_word() {
        let library = |version: &str| Library { ecosystem: "x".into(), name: "One".into(), version: version.into(), ..Library::default() };
        let word = |refused: &Refused, version: &str| refused.said(library(version)).other_build.map(|other| (other.named, other.is_own));
        for (what, ranges, expected) in [
            ("one version", vec!["==1.17"], Some((Some("1.17".to_string()), true))),
            ("a range", vec![">=2"], Some((None, true))),
            ("a range that fits beside another version", vec![">=1", "==1.17"], None),
            ("a range and a version that both refuse", vec![">=1.17", "==1.17"], Some((Some("1.17".into()), true))),
            ("an unknown text beside another version", vec!["==1.17", "==1!2"], None),
            ("two versions of which one fits", vec!["==1.17", "==1.16"], None),
            ("two ranges of which one fits", vec![">=2", "<2"], None),
            ("a word", vec!["@ https://example.org/one.whl"], None),
            ("nothing", vec![], None),
        ] {
            let mut refused = Refused::default();
            refused.compare(Form::Python, "one", "1.16", ranges.into_iter().map(Some));
            assert_eq!((word(&refused, "1.16"), word(&refused, "1.16#abc"), word(&refused, "1.15")), (expected.clone(), expected, None), "{what}");
        }
        let mut refused = Refused::default();
        refused.compare_locked(Form::Python, "one", "1.16", &["1.16.0", "2.0"]);
        refused.compare_locked(Form::Python, "one", "1.15", &[]);
        refused.compare_locked(Form::Python, "one", "1.0.0b1", &["1.0.0-beta1"]);
        refused.compare_locked(Form::Npm, "one", "1.0.0", &["https://example.org/one.tgz"]);
        refused.compare(Form::Python, "one", "1.16", [Some("==1.17"), None]);
        assert!(refused.0.is_empty());
        refused.compare_locked(Form::Python, "one", "1.16", &["1.17"]);
        assert_eq!(word(&refused, "1.16"), Some((Some("1.17".into()), true)));
        let mut refused = Refused::default();
        refused.compare_all(Form::Cargo, "one", &["1.0.1", "2.0.0"], [Some("2")]);
        assert!(refused.0.is_empty(), "one of two versions fits");
        refused.compare_all(Form::Cargo, "one", &["1.0.1", "2.0.0"], [Some("3")]);
        assert_eq!(refused.0.len(), 2);
    }
}
