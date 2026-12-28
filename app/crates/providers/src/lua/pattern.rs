//! The patterns of Lua for texts, such as `^(.-)%-%d+$`. A pattern with a part that this module does not
//! know, one that needs too many steps, and one whose result differs between the versions of Lua give None.

/// The most tries for one text. A pattern of someone else can need any number.
const MOST_STEPS: usize = 100_000;

/// The first result of `text:match(pattern)`. The inner None says that nothing matches.
pub(super) fn first(text: &str, pattern: &str) -> Option<Option<String>> {
    let pattern = Pattern::new(pattern)?;
    let mut search = Search { text: text.as_bytes(), parts: &pattern.parts, steps: MOST_STEPS };
    let last = if pattern.at_start { 0 } else { text.len() };
    for start in 0..=last {
        if let Some(found) = search.at(start)? {
            return Some(Some(String::from_utf8(found.group(1)?.to_vec()).ok()?));
        }
    }
    Some(None)
}

/// The first result of `text:gsub(pattern, with)`.
pub(super) fn replace(text: &str, pattern: &str, with: &str) -> Option<String> {
    let pattern = Pattern::new(pattern)?;
    let bytes = text.as_bytes();
    let mut search = Search { text: bytes, parts: &pattern.parts, steps: MOST_STEPS };
    let (mut done, mut at, mut last) = (Vec::new(), 0, None);
    loop {
        let found = search.at(at)?;
        if let Some(found) = &found {
            // Lua 5.1 replaces an empty text right after a match, and later versions do not.
            if found.end == at && last == Some(at) {
                return None;
            }
            found.fill(with, &mut done)?;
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
            done.extend_from_slice(bytes.get(at..)?);
            break;
        }
    }
    String::from_utf8(done).ok()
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

    /// Adds `with` to `done`, with the texts of the groups for `%1` and its like.
    fn fill(&self, with: &str, done: &mut Vec<u8>) -> Option<()> {
        let mut rest = with.chars();
        while let Some(next) = rest.next() {
            if next != '%' {
                done.extend_from_slice(next.encode_utf8(&mut [0; 4]).as_bytes());
                continue;
            }
            match rest.next()? {
                '%' => done.push(b'%'),
                number => done.extend_from_slice(self.group(usize::try_from(number.to_digit(10)?).ok()?)?),
            }
        }
        Some(())
    }
}

struct Search<'a> {
    text: &'a [u8],
    parts: &'a [Part],
    steps: usize,
}

impl Search<'_> {
    /// The match that starts at `start`. None if the search gave up.
    fn at(&mut self, start: usize) -> Option<Option<Found>> {
        let found = self.go(0, start, Vec::new());
        if self.steps == 0 {
            return None;
        }
        let Some((end, groups)) = found else { return Some(None) };
        if groups.iter().any(|(_, end)| end.is_none()) {
            return None;
        }
        Some(Some(Found { start, end, groups, text: self.text.get(start..end)?.to_vec() }))
    }

    /// Follows the parts from `part` on at the place `at` of the text. One call for each part is open at
    /// most, so the depth has the length of the pattern as its limit.
    fn go(&mut self, part: usize, at: usize, mut groups: Groups) -> Option<(usize, Groups)> {
        self.steps = self.steps.checked_sub(1)?;
        let parts = self.parts;
        let (class, times) = match parts.get(part) {
            None => return Some((at, groups)),
            Some(Part::End) => return (at == self.text.len()).then_some((at, groups)),
            Some(Part::Open) => {
                groups.push((at, None));
                return self.go(part + 1, at, groups);
            }
            Some(Part::Close) => {
                // Without an open group, Lua stops with an error.
                let Some(open) = groups.iter_mut().rev().find(|(_, end)| end.is_none()) else {
                    self.steps = 0;
                    return None;
                };
                open.1 = Some(at);
                return self.go(part + 1, at, groups);
            }
            Some(Part::Bytes(class, times)) => (class, times),
        };
        let (least, most) = match times {
            Times::One => (1, 1),
            Times::Maybe => (0, 1),
            Times::Most(least) => (*least, usize::MAX),
            Times::Fewest => (0, usize::MAX),
        };
        let fitting = self.text.iter().skip(at).take(most).take_while(|byte| class.holds(**byte)).count();
        self.steps = self.steps.saturating_sub(fitting);
        let mut counts: Box<dyn Iterator<Item = usize>> = match times {
            Times::Fewest => Box::new(least..=fitting),
            Times::One | Times::Maybe | Times::Most(_) => Box::new((least..=fitting).rev()),
        };
        counts.find_map(|count| self.go(part + 1, at + count, groups.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn a_pattern_that_needs_too_many_steps_is_given_up() {
        assert_eq!(first(&"a".repeat(200), &format!("{}b", "a*".repeat(30))), None);
        assert_eq!(replace(&"a".repeat(10_000), &format!("{}b", ".-".repeat(200)), ""), None);
    }
}
