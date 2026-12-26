//! Text in code marks, read as CommonMark reads a code span: a run of backticks opens a span, and only
//! a run of the same length closes it, so a span that opens with two backticks holds a single one. A
//! span stays on its line, and a fenced code block holds none. Every reader of code marks in plans,
//! skeletons, designs and reports calls `spans` or `command`, and every writer of a command into code
//! marks calls `wrap`, so that a reader gets back the whole command that a writer gave.

use std::ops::Range;

/// What a field that names one command in code marks holds, such as the `Check` of a task.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Command {
    #[default]
    Missing,
    Given(String),
    /// More than one span, or a backtick without its pair. A command that holds a backtick inside
    /// single marks reads as two spans, so no part of the text is surely the command.
    Unclear,
}

impl Command {
    pub fn given(&self) -> Option<&str> {
        match self {
            Command::Given(command) => Some(command),
            Command::Missing | Command::Unclear => None,
        }
    }
}

/// The spans of one line, with the range of each span and its marks, and the backticks that open
/// no span.
struct Line {
    spans: Vec<Range<usize>>,
    strays: Vec<usize>,
}

impl Line {
    fn of(line: &str) -> Line {
        let bytes = line.as_bytes();
        let run = |at: usize| bytes.iter().skip(at).take_while(|b| **b == b'`').count();
        let closer = |mut at: usize, len: usize| {
            while let Some(byte) = bytes.get(at) {
                match byte {
                    b'`' if run(at) == len => return Some(at),
                    b'`' => at += run(at),
                    _ => at += 1,
                }
            }
            None
        };
        let (mut spans, mut strays, mut at) = (Vec::new(), Vec::new(), 0);
        while let Some(byte) = bytes.get(at) {
            match byte {
                // A backslash outside a span escapes the next character, so `\`` is no mark.
                b'\\' => at += 2,
                b'`' => {
                    let len = run(at);
                    match closer(at + len, len) {
                        Some(close) => {
                            spans.push(at..close + len);
                            at = close + len;
                        }
                        None => {
                            strays.push(at);
                            at += len;
                        }
                    }
                }
                _ => at += 1,
            }
        }
        Line { spans, strays }
    }

    /// The text of each span without its marks and the spaces around it, if it is not empty.
    fn texts<'a>(&self, line: &'a str) -> impl Iterator<Item = &'a str> {
        self.spans.iter().filter_map(move |span| line.get(span.clone())).map(|text| text.trim_matches('`').trim()).filter(|text| !text.is_empty())
    }
}

/// Follows the fenced code blocks of a text, line by line from its start. As in CommonMark, a block
/// ends at a fence of the same mark that is at least as long and has no text after it, so a block can
/// hold a shorter one. A line that starts with three backticks and holds another backtick after them
/// is a code span, not a fence.
#[derive(Debug, Default)]
pub struct Fences {
    /// The mark and the length of the fence that opened the block.
    open: Option<(char, usize)>,
}

impl Fences {
    /// True if the next line of the text opens or closes a block, or stands in one.
    pub fn takes(&mut self, line: &str) -> bool {
        let line = line.trim();
        let mark = if line.starts_with('~') { '~' } else { '`' };
        let after = line.trim_start_matches(mark);
        let length = line.len() - after.len();
        match self.open {
            Some((open, least)) => {
                if open == mark && length >= least && after.is_empty() {
                    self.open = None;
                }
                true
            }
            None => {
                if length >= 3 && !(mark == '`' && after.contains('`')) {
                    self.open = Some((mark, length));
                }
                self.open.is_some()
            }
        }
    }
}

/// The lines of a text outside fenced code blocks.
pub fn prose(text: &str) -> impl Iterator<Item = &str> {
    let mut fences = Fences::default();
    text.lines().filter(move |line| !fences.takes(line))
}

/// The texts in code marks, in order, without their marks and the spaces inside them.
pub fn spans(text: &str) -> Vec<&str> {
    prose(text).flat_map(|line| Line::of(line).texts(line).collect::<Vec<_>>()).collect()
}

/// The command of a field that names one command in code marks.
pub fn command(text: &str) -> Command {
    let lines: Vec<(&str, Line)> = prose(text).map(|line| (line, Line::of(line))).collect();
    if lines.iter().any(|(_, line)| !line.strays.is_empty()) {
        return Command::Unclear;
    }
    let mut texts = lines.iter().flat_map(|(text, line)| line.texts(text));
    match (texts.next(), texts.next()) {
        (None, _) => Command::Missing,
        (Some(command), None) => Command::Given(command.to_string()),
        (Some(_), Some(_)) => Command::Unclear,
    }
}

/// Whether byte `at` of a line stands in code marks. A backtick without its pair counts as an open
/// quote up to the end of the line, so a label after it is not read as a label.
pub fn inside(line: &str, at: usize) -> bool {
    let marks = Line::of(line);
    marks.spans.iter().any(|span| span.start < at && at < span.end) || marks.strays.iter().any(|stray| *stray < at)
}

/// A command in code marks that `command` reads back whole: the marks are one backtick longer than
/// the longest run of backticks in the command.
pub fn wrap(command: &str) -> String {
    let longest = command.split(|c: char| c != '`').map(str::len).max().unwrap_or_default();
    let marks = "`".repeat(longest + 1);
    if longest == 0 { format!("{marks}{command}{marks}") } else { format!("{marks} {command} {marks}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_block_ends_at_a_fence_of_its_own_kind_and_length() {
        for (text, expected) in [
            ("a\n```\nb\n```\nc", "a c"),
            ("a\n  ```sh\nb\n  ```\nc", "a c"),
            ("a\n~~~\n```\nb\n~~~\nc", "a c"),
            ("a\n````md\n```sh\nb\n```\nb\n````\nc", "a c"),
            ("a\n```\nb\n```sh\nb\n```\nc", "a c"),
            ("a\n```\nb\n`````\nc", "a c"),
            ("a\n``` b ``` c\nd", "a ``` b ``` c d"),
            ("a\n```\nb", "a"),
        ] {
            assert_eq!(prose(text).collect::<Vec<_>>().join(" "), expected, "{text}");
        }
    }

    #[test]
    fn a_command_is_the_one_span_of_its_field_or_unclear() {
        let given = |command: &str| Command::Given(command.to_string());
        let cases = [
            ("`make test`", given("make test")),
            ("`make test` passes.", given("make test")),
            ("`` grep -F '`Status: done`' README.md ``", given("grep -F '`Status: done`' README.md")),
            ("``grep -c '`' notes.md``", given("grep -c '`' notes.md")),
            ("``` sh -c 'echo ``x``' ```", given("sh -c 'echo ``x``'")),
            ("`grep -F '`Status: done`' README.md`", Command::Unclear),
            ("`make test && grep -q '`' out.txt`", Command::Unclear),
            ("`make test` and then `make lint`", Command::Unclear),
            ("`make test`\n`make lint`", Command::Unclear),
            ("`` grep -F '`x`' a.md `", Command::Unclear),
            ("`echo \\`date\\``", Command::Unclear),
            ("run the tests with `make test", Command::Unclear),
            ("none, the review decides", Command::Missing),
            ("\\`make\\` by hand", Command::Missing),
            ("` `", Command::Missing),
            ("\n```sh\nmake `x` test\n```", Command::Missing),
        ];
        for (text, expected) in cases {
            assert_eq!(command(text), expected, "{text}");
        }
    }

    #[test]
    fn a_wrapped_command_reads_back_whole() {
        let cases = [
            ("make test", "`make test`"),
            ("grep -F '`Status: done`' README.md", "`` grep -F '`Status: done`' README.md ``"),
            ("sh -c 'echo ``x``'", "``` sh -c 'echo ``x``' ```"),
            ("echo `date`", "`` echo `date` ``"),
        ];
        for (raw, wrapped) in cases {
            assert_eq!(wrap(raw), wrapped);
            assert_eq!(command(&format!("Check: {wrapped}")), Command::Given(raw.to_string()), "{raw}");
        }
    }

    #[test]
    fn spans_follow_the_length_of_their_marks_and_skip_code_blocks() {
        let text = "Read `a.kt` and `` b`c.kt ``.\n```\n`fenced.kt`\n```\nThen `d.kt`, \\`e\\` and one stray ` mark.\n`f.kt`";
        assert_eq!(spans(text), vec!["a.kt", "b`c.kt", "d.kt", "f.kt"]);
    }

    #[test]
    fn a_place_after_an_open_mark_is_inside_code() {
        let line = "Write `` a`b `` here. And `x` there, then ` open";
        let at = |text: &str| line.find(text).unwrap();
        assert!(inside(line, at("a`b")) && inside(line, at("b ``")));
        assert!(!inside(line, at("here")) && !inside(line, at("there")) && !inside(line, at("And")));
        assert!(inside(line, at("x")) && inside(line, at("open")));
    }
}
