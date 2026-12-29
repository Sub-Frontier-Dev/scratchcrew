//! The patterns of Lua for texts, such as `^(.-)%-%d+$`. A pattern with a part that this module does not
//! know, and one whose result differs between the versions of Lua give None. A search that the [`Budget`] of
//! the file does not cover is an error.

use std::ops::RangeInclusive;

use anyhow::Result;

use super::budget::Budget;

/// The first result of `text:match(pattern)`. The inner None says that nothing matches.
pub(super) fn first(text: &str, pattern: &str, budget: &mut Budget) -> Result<Option<Option<String>>> {
    let Some(pattern) = Pattern::new(pattern) else { return Ok(None) };
    let mut search = Search { text: text.as_bytes(), parts: &pattern.parts, budget };
    let last = if pattern.at_start { 0 } else { text.len() };
    for start in 0..=last {
        match search.at(start)? {
            Some(None) => {}
            Some(Some(found)) => return Ok(found.group(1).and_then(|group| String::from_utf8(group.to_vec()).ok()).map(Some)),
            None => return Ok(None),
        }
    }
    Ok(Some(None))
}

/// The first result of `text:gsub(pattern, with)`.
pub(super) fn replace(text: &str, pattern: &str, with: &str, budget: &mut Budget) -> Result<Option<String>> {
    let Some(pattern) = Pattern::new(pattern) else { return Ok(None) };
    let bytes = text.as_bytes();
    let mut search = Search { text: bytes, parts: &pattern.parts, budget };
    let (mut done, mut at, mut last) = (Vec::new(), 0, None);
    loop {
        let Some(found) = search.at(at)? else { return Ok(None) };
        if let Some(found) = &found {
            // Lua 5.1 replaces an empty text right after a match, and later versions do not.
            if found.end == at && last == Some(at) || !found.fill(with, &mut done, search.budget)? {
                return Ok(None);
            }
            last = Some(found.end);
        }
        match found {
            Some(found) if found.end > at => at = found.end,
            _ => {
                let Some(byte) = bytes.get(at) else { break };
                done.push(*byte);
                at += 1;
            }
        }
        if pattern.at_start {
            done.extend_from_slice(bytes.get(at..).unwrap_or_default());
            break;
        }
    }
    Ok(String::from_utf8(done).ok())
}

enum Class {
    Any,
    Byte(u8),
    /// `%a` and its like. The capital letter means all other bytes.
    Named(u8),
    Range(u8, u8),
    Set {
        is_not: bool,
        classes: Vec<Class>,
    },
}

impl Class {
    /// How many steps `holds` takes.
    fn weight(&self) -> usize {
        match self {
            Class::Set { classes, .. } => 1 + classes.len(),
            Class::Any | Class::Byte(_) | Class::Named(_) | Class::Range(..) => 1,
        }
    }

    fn holds(&self, byte: u8) -> bool {
        match self {
            Class::Any => true,
            Class::Byte(own) => *own == byte,
            Class::Range(from, to) => (*from..=*to).contains(&byte),
            Class::Set { is_not, classes } => classes.iter().any(|class| class.holds(byte)) != *is_not,
            Class::Named(name) => {
                let is_in = match name.to_ascii_lowercase() {
                    b'a' => byte.is_ascii_alphabetic(),
                    b'c' => byte.is_ascii_control(),
                    b'd' => byte.is_ascii_digit(),
                    b'g' => byte.is_ascii_graphic(),
                    b'l' => byte.is_ascii_lowercase(),
                    b'p' => byte.is_ascii_punctuation(),
                    b's' => byte.is_ascii_whitespace() || byte == 11,
                    b'u' => byte.is_ascii_uppercase(),
                    b'w' => byte.is_ascii_alphanumeric(),
                    _ => byte.is_ascii_hexdigit(),
                };
                is_in != name.is_ascii_uppercase()
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Times {
    One,
    /// At least so many, and as many as possible.
    Most(usize),
    /// `-`: as few as possible.
    Fewest,
    /// `?`
    Maybe,
}

enum Part {
    Bytes(Class, Times),
    Open,
    Close,
    /// The end of the text.
    End,
}

struct Pattern {
    at_start: bool,
    parts: Vec<Part>,
}

impl Pattern {
    fn new(text: &str) -> Option<Pattern> {
        let (at_start, text) = text.strip_prefix('^').map_or((false, text), |rest| (true, rest));
        let mut rest = text.as_bytes();
        let mut parts = Vec::new();
        while let Some((first, after)) = rest.split_first() {
            rest = after;
            let class = match first {
                b'(' if after.first() == Some(&b')') => return None,
                b'(' => {
                    parts.push(Part::Open);
                    continue;
                }
                b')' => {
                    parts.push(Part::Close);
                    continue;
                }
                b'$' if after.is_empty() => {
                    parts.push(Part::End);
                    continue;
                }
                b'.' => Class::Any,
                b'%' => escaped(&mut rest)?,
                b'[' => set(&mut rest)?,
                byte => Class::Byte(*byte),
            };
            let times = match rest.first() {
                Some(b'*') => Times::Most(0),
                Some(b'+') => Times::Most(1),
                Some(b'-') => Times::Fewest,
                Some(b'?') => Times::Maybe,
                _ => Times::One,
            };
            if !matches!(times, Times::One) {
                rest = rest.get(1..)?;
            }
            parts.push(Part::Bytes(class, times));
        }
        Some(Pattern { at_start, parts })
    }
}

/// The class after a `%`. `%b`, `%f` and `%1` are no classes.
fn escaped(rest: &mut &[u8]) -> Option<Class> {
    let (first, after) = rest.split_first()?;
    *rest = after;
    match first {
        b'a' | b'c' | b'd' | b'g' | b'l' | b'p' | b's' | b'u' | b'w' | b'x' | b'A' | b'C' | b'D' | b'G' | b'L' | b'P' | b'S' | b'U' | b'W' | b'X' => Some(Class::Named(*first)),
        other if other.is_ascii_alphanumeric() => None,
        other => Some(Class::Byte(*other)),
    }
}

/// The set after a `[`. A `]` at its start is a member.
fn set(rest: &mut &[u8]) -> Option<Class> {
    let is_not = rest.first() == Some(&b'^');
    if is_not {
        *rest = rest.get(1..)?;
    }
    let mut classes = Vec::new();
    loop {
        let (first, after) = rest.split_first()?;
        *rest = after;
        match (first, after) {
            (b']', _) if !classes.is_empty() => return Some(Class::Set { is_not, classes }),
            (b'%', _) => classes.push(escaped(rest)?),
            (from, [b'-', to, after @ ..]) if *to != b']' => {
                classes.push(Class::Range(*from, *to));
                *rest = after;
            }
            (byte, _) => classes.push(Class::Byte(*byte)),
        }
    }
}

/// The start and the end of each group. A group without an end is still open.
type Groups = Vec<(usize, Option<usize>)>;

/// Where a part of the text matches: its place, and the places of its groups.
struct Found {
    start: usize,
    end: usize,
    groups: Groups,
    text: Vec<u8>,
}

impl Found {
    /// The text of a group. Group 0 is the whole match, and so is group 1 of a pattern without groups.
    fn group(&self, number: usize) -> Option<&[u8]> {
        let (start, end) = match (number, self.groups.as_slice()) {
            (0, _) | (1, []) => (self.start, self.end),
            (_, groups) => {
                let (start, end) = groups.get(number.checked_sub(1)?)?;
                (*start, (*end)?)
            }
        };
        self.text.get(start - self.start..end - self.start)
    }

    /// Adds `with` to `done`, with the texts of the groups for `%1` and its like. False if `with` has another
    /// form.
    fn fill(&self, with: &str, done: &mut Vec<u8>, budget: &mut Budget) -> Result<bool> {
        let mut rest = with.chars();
        while let Some(next) = rest.next() {
            let mut own = [0; 4];
            let added = match next {
                '%' => match rest.next() {
                    Some('%') => Some(b"%".as_slice()),
                    number => number.and_then(|n| n.to_digit(10)).and_then(|n| self.group(usize::try_from(n).ok()?)),
                },
                _ => Some(next.encode_utf8(&mut own).as_bytes()),
            };
            let Some(added) = added else { return Ok(false) };
            budget.spend(added.len())?;
            done.extend_from_slice(added);
        }
        Ok(true)
    }
}

struct Search<'a> {
    text: &'a [u8],
    parts: &'a [Part],
    budget: &'a mut Budget,
}

/// A part of the pattern that can take several numbers of bytes, with the numbers that were not tried yet.
struct Choice {
    part: usize,
    at: usize,
    counts: RangeInclusive<usize>,
    fewest_first: bool,
    groups: Groups,
}

impl Search<'_> {
    /// The match that starts at `start`. None if Lua stops with an error there, or if a group has no end.
    fn at(&mut self, start: usize) -> Result<Option<Option<Found>>> {
        let (mut part, mut at, mut groups) = (0, start, Groups::new());
        // The choices are on the heap, because a pattern can have more parts than the stack has room for.
        let mut choices: Vec<Choice> = Vec::new();
        loop {
            self.budget.spend(1 + groups.len())?;
            let fits = match self.parts.get(part) {
                None => break,
                Some(Part::End) if at == self.text.len() => break,
                Some(Part::End) => false,
                Some(Part::Open) => {
                    groups.push((at, None));
                    true
                }
                Some(Part::Close) => {
                    let Some(open) = groups.iter_mut().rev().find(|(_, end)| end.is_none()) else { return Ok(None) };
                    open.1 = Some(at);
                    true
                }
                Some(Part::Bytes(class, times)) => {
                    choices.push(Choice { part, at, counts: self.counts(class, *times, at)?, fewest_first: matches!(times, Times::Fewest), groups: std::mem::take(&mut groups) });
                    false
                }
            };
            if fits {
                part += 1;
                continue;
            }
            let Some((choice, count)) = next_try(&mut choices) else { return Ok(Some(None)) };
            self.budget.spend(choice.groups.len())?;
            (part, at, groups) = (choice.part + 1, choice.at + count, choice.groups.clone());
        }
        if groups.iter().any(|(_, end)| end.is_none()) {
            return Ok(None);
        }
        let text = self.text.get(start..at).unwrap_or_default();
        self.budget.spend(text.len())?;
        Ok(Some(Some(Found { start, end: at, groups, text: text.to_vec() })))
    }

    /// How many bytes of the class a part can take at this place.
    fn counts(&mut self, class: &Class, times: Times, at: usize) -> Result<RangeInclusive<usize>> {
        let (least, most) = match times {
            Times::One => (1, 1),
            Times::Maybe => (0, 1),
            Times::Most(least) => (least, usize::MAX),
            Times::Fewest => (0, usize::MAX),
        };
        let mut fitting = 0;
        while fitting < most
            && let Some(byte) = self.text.get(at + fitting)
        {
            self.budget.spend(class.weight())?;
            if !class.holds(*byte) {
                break;
            }
            fitting += 1;
        }
        Ok(least..=fitting)
    }
}

/// The last choice that has a number left, and this number. The choices without one are dropped.
fn next_try(choices: &mut Vec<Choice>) -> Option<(&Choice, usize)> {
    loop {
        let choice = choices.last_mut()?;
        let count = if choice.fewest_first { choice.counts.next() } else { choice.counts.next_back() };
        match count {
            Some(count) => return choices.last().map(|choice| (choice, count)),
            None => drop(choices.pop()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(text: &str, pattern: &str) -> Option<Option<String>> {
        super::first(text, pattern, &mut Budget::of("")).unwrap()
    }

    fn replace(text: &str, pattern: &str, with: &str) -> Option<String> {
        super::replace(text, pattern, with, &mut Budget::of("")).unwrap()
    }

    /// The results are those of Lua 5.4.
    #[test]
    fn texts_are_replaced_as_lua_does_it() {
        for (text, pattern, with, wanted) in [
            ("1.0-1", "^(.*)-.-$", "%1", "1.0"),
            ("CTAN-2024.12.31", ".*%-", "", "2024.12.31"),
            ("release-1-2", "%-", ".", "release.1.2"),
            ("v007", "0+(%d)", "%1", "v7"),
            ("https://a.b/c", "https", "git", "git://a.b/c"),
            ("https://a.b/c", "^", "git+", "git+https://a.b/c"),
            ("src/tool.lua", "%.lua$", "", "src/tool"),
            ("a_b c", "[^%w]", "<%0>", "a<_>b< >c"),
            ("a]b", "[]a-]", "%%", "%%b"),
            ("aXbY", "%u?b", "-", "a-Y"),
            ("abc", "x", "y", "abc"),
            ("é1", "%d", "", "é"),
        ] {
            assert_eq!(replace(text, pattern, with).as_deref(), Some(wanted), "{text} {pattern}");
        }
        for (pattern, with) in [("%w*", "x"), ("()", "x"), ("%f[%w]", "x"), ("(b", "x"), ("b)", "x"), ("[b", "x"), ("b%", "x"), ("b", "%2"), ("b", "%x"), ("(b)%1", "x")] {
            assert_eq!(replace("abc", pattern, with), None, "{pattern}");
        }
    }

    #[test]
    fn the_first_match_counts() {
        for (text, pattern, wanted) in
            [("1.0-1", "^(.-)-", Some("1.0")), ("v1.2", "%d.*", Some("1.2")), ("abc", "^b", None), ("a1b22", "%d%d", Some("22")), ("ab", "(a)(b)", Some("a"))]
        {
            assert_eq!(first(text, pattern), Some(wanted.map(String::from)), "{text} {pattern}");
        }
        assert_eq!(first("a", "%b()"), None);
    }

    /// A pattern with a frame of the stack for each part would end the process here.
    #[test]
    fn a_long_pattern_needs_no_stack() {
        assert_eq!(first("ab", &format!("{}b", "a?".repeat(50_000))), Some(Some("ab".into())));
        assert_eq!(first("ab", &format!("^{}$", "x-".repeat(50_000))), Some(None));
    }

    #[test]
    fn a_search_without_end_is_an_error() {
        for (text, pattern) in
            [("a".repeat(200), format!("{}b", "a*".repeat(30))), ("a".repeat(10_000), format!("{}b", ".-".repeat(200))), ("a".repeat(20_000), format!("[{}]*b", "x-z".repeat(500)))]
        {
            assert!(super::first(&text, &pattern, &mut Budget::of("")).is_err(), "{pattern:.20}");
            assert!(super::replace(&text, &pattern, "", &mut Budget::of("")).is_err(), "{pattern:.20}");
        }
    }
}
