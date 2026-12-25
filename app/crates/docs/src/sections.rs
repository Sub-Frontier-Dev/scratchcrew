//! Splits a documentation page into sections at its headings. A section is what a search finds and an
//! agent reads. This knows the headings of Markdown, AsciiDoc and reStructuredText, and it never
//! splits inside a block of code.

/// A part of a page under one heading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Section {
    /// The headings above it and its own, from the top of the page.
    pub trail: Vec<String>,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Markdown,
    AsciiDoc,
    Rst,
}

impl Format {
    /// By the ending of a file name. None for a file that is no documentation.
    pub(crate) fn of(path: &str) -> Option<Format> {
        match path.rsplit_once('.')?.1 {
            "md" | "mdx" | "markdown" => Some(Format::Markdown),
            "adoc" | "asciidoc" => Some(Format::AsciiDoc),
            "rst" => Some(Format::Rst),
            _ => None,
        }
    }
}

/// A section with less text says nothing on its own.
const LEAST: usize = 40;
/// A longer section is cut between two paragraphs, as an agent pays for each character.
const MOST: usize = 6000;

/// The sections of a page. `page` is the name of the page, for the text before its first heading.
pub(crate) fn split(text: &str, format: Format, page: &str) -> Vec<Section> {
    let mut page = Page { found: Vec::new(), trail: Vec::new(), name: page.to_string(), text: String::new() };
    match format {
        Format::Markdown | Format::AsciiDoc => by_mark(text, format, &mut page),
        Format::Rst => by_underline(text, &mut page),
    }
    page.flush();
    page.found
}

struct Page {
    found: Vec<Section>,
    /// The open headings with their levels.
    trail: Vec<(usize, String)>,
    name: String,
    text: String,
}

impl Page {
    fn line(&mut self, line: &str) {
        match line.find(";base64,") {
            // A picture in the text of a page. Nobody reads it, and it is longer than the whole page.
            Some(at) => self.text.push_str(line.split_at(at).0),
            None => self.text.push_str(line),
        }
        self.text.push('\n');
    }

    fn heading(&mut self, level: usize, title: &str) {
        self.flush();
        self.trail.retain(|(l, _)| *l < level);
        self.trail.push((level, title.to_string()));
    }

    fn flush(&mut self) {
        let text = std::mem::take(&mut self.text);
        if text.trim().len() < LEAST {
            return;
        }
        let trail: Vec<String> = if self.trail.is_empty() { vec![self.name.clone()] } else { self.trail.iter().map(|(_, title)| title.clone()).collect() };
        self.found.extend(parts(text.trim()).into_iter().map(|text| Section { trail: trail.clone(), text }));
    }
}

/// Cut a long text at empty lines outside of blocks of code.
fn parts(text: &str) -> Vec<String> {
    let (mut found, mut part, mut fence) = (Vec::new(), String::new(), None);
    for line in text.lines() {
        if line.trim().is_empty() && fence.is_none() && part.len() > MOST {
            found.push(std::mem::take(&mut part));
            continue;
        }
        step(&mut fence, line);
        part.push_str(line);
        part.push('\n');
    }
    if part.trim().len() >= LEAST || found.is_empty() {
        found.push(part);
    }
    found.iter().map(|p| p.trim_matches('\n').to_string()).collect()
}

/// The marks that open and close a block of code, by their first three characters.
fn fence_of(line: &str) -> Option<&'static str> {
    let line = line.trim_start();
    let long = |mark: &str, c: char| line.starts_with(mark) && line.trim_end().chars().all(|l| l == c);
    if line.starts_with("```") {
        Some("```")
    } else if line.starts_with("~~~") {
        Some("~~~")
    } else if long("----", '-') {
        Some("----")
    } else if long("....", '.') {
        Some("....")
    } else {
        None
    }
}

/// Follow the fences: true while `line` is inside a block or opens or closes one.
fn step(fence: &mut Option<&'static str>, line: &str) -> bool {
    let mark = fence_of(line);
    match (*fence, mark) {
        (None, Some(open)) => *fence = Some(open),
        (Some(open), Some(close)) if open == close => *fence = None,
        (None, None) => return false,
        _ => {}
    }
    true
}

/// Headings that start with a mark: `## Title` or `== Title`.
fn by_mark(text: &str, format: Format, page: &mut Page) {
    let mark = if format == Format::AsciiDoc { '=' } else { '#' };
    let mut fence = None;
    let mut lines = text.lines().peekable();
    // The settings at the top of a page. Its title is a heading as good as one in the text.
    if format == Format::Markdown && lines.next_if(|l| l.trim_end() == "---").is_some() {
        for line in lines.by_ref().take_while(|l| l.trim_end() != "---") {
            if let Some(title) = line.strip_prefix("title:") {
                page.trail.push((0, title.trim().trim_matches(['"', '\'']).to_string()));
            }
        }
    }
    for line in lines {
        // A line of dashes can also underline a heading or part two paragraphs in Markdown.
        let is_rule = format == Format::Markdown && line.trim_start().starts_with('-');
        if !is_rule && step(&mut fence, line) || fence.is_some() {
            page.line(line);
            continue;
        }
        let level = line.chars().take_while(|c| *c == mark).count();
        match line.trim_start_matches(mark).strip_prefix(' ').map(str::trim).filter(|t| (1..=6).contains(&level) && !t.is_empty()) {
            Some(title) => page.heading(level, &plain_title(title)),
            None => page.line(line),
        }
    }
}

/// A title without the anchor that some pages add, such as `{#name}` or `{id="name"}`, and without links.
fn plain_title(title: &str) -> String {
    let title = match title.rsplit_once('{') {
        Some((before, id)) if title.ends_with('}') && (id.starts_with('#') || id.starts_with("id=")) => before.trim_end(),
        _ => title.trim_end_matches('#').trim_end(),
    };
    let mut plain = String::new();
    let mut rest = title;
    while let Some((before, text, after)) = rest.split_once('[').and_then(|(before, link)| {
        let (text, target) = link.split_once("](")?;
        Some((before, text, target.split_once(')')?.1))
    }) {
        plain = plain + before + text;
        rest = after;
    }
    // Some websites put a sign with a link to the heading beside it.
    (plain + rest).trim().trim_end_matches(['¶', '§', '#', '\u{200b}']).trim_end().to_string()
}

/// The directives of reStructuredText that describe one name of an API.
const ENTRIES: [&str; 13] =
    ["function", "method", "class", "data", "attribute", "module", "decorator", "exception", "classmethod", "staticmethod", "coroutinemethod", "option", "envvar"];
/// The level of a directive. Headings come above it.
const ENTRY_LEVEL: usize = 10;

/// `.. py:function:: name(arguments)` as its indent and its name.
fn entry(line: &str) -> Option<(usize, &str)> {
    let text = line.trim_start();
    let (kind, name) = text.strip_prefix(".. ")?.split_once("::")?;
    let kind = kind.rsplit(':').next()?;
    (ENTRIES.contains(&kind) && !name.trim().is_empty()).then(|| (line.len() - text.len(), name.trim()))
}

/// Headings with a line of marks below them, whose order in the page gives the level.
fn by_underline(text: &str, page: &mut Page) {
    let lines: Vec<&str> = text.lines().collect();
    let mut marks: Vec<char> = Vec::new();
    let is_line = |line: &str| line.trim_end().len() >= 3 && line.starts_with(|c: char| "=-~^\"*#+".contains(c)) && line.trim_end().chars().all(|c| line.starts_with(c));
    let mut at = 0;
    while let Some(line) = lines.get(at) {
        let below = lines.get(at + 1).copied().unwrap_or_default();
        let is_title = !line.trim().is_empty() && !line.starts_with(' ') && !is_line(line) && is_line(below) && below.trim_end().chars().count() >= line.trim_end().chars().count();
        if is_title {
            let mark = below.chars().next().unwrap_or_default();
            let level = marks.iter().position(|m| *m == mark).unwrap_or_else(|| {
                marks.push(mark);
                marks.len() - 1
            });
            page.heading(level + 1, line.trim());
            at += 1;
        } else if let Some((indent, name)) = entry(line) {
            page.heading(ENTRY_LEVEL + indent, name);
        // A heading can have a line of marks above it too.
        } else if !is_line(line) {
            page.line(line);
        }
        at += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: &str = "This sentence is long enough to count as a section.";

    fn trails(text: &str, format: Format) -> Vec<String> {
        split(text, format, "page").iter().map(|s| s.trail.join(" > ")).collect()
    }

    #[test]
    fn a_title_has_no_links_and_no_anchor() {
        for (title, plain) in [
            ("Cards {#cards}", "Cards"),
            ("[Cards](#cards)", "Cards"),
            ("Pay [with cards](/cards) or cash", "Pay with cards or cash"),
            ("Cards[¶](#cards \"Link to this heading\")", "Cards"),
            ("list[int] and [x]", "list[int] and [x]"),
            ("Cards ##", "Cards"),
        ] {
            assert_eq!(plain_title(title), plain);
        }
    }

    #[test]
    fn markdown_splits_at_headings_outside_of_code() {
        let text = format!("---\ntitle: \"Guide\"\n---\n{LONG}\n# One {{#one}}\n{LONG}\n```sh\n# no heading\n```\n## Two ##\n{LONG}\n#tag is text\n# Three\nshort\n");
        assert_eq!(trails(&text, Format::Markdown), ["Guide", "Guide > One", "Guide > One > Two"]);
        assert!(split(&text, Format::Markdown, "page")[1].text.contains("# no heading"));
    }

    #[test]
    fn a_rule_of_markdown_opens_no_block() {
        assert_eq!(trails(&format!("# A\n{LONG}\n\n----\n\n# B\n{LONG}\n"), Format::Markdown), ["A", "B"]);
    }

    #[test]
    fn asciidoc_keeps_its_blocks_together() {
        let text = format!("= Guide\n{LONG}\n== Start\n[source,java]\n----\n== no heading, but long enough for a section\n----\n=== Deep\n{LONG}\n== End\n{LONG}\n");
        assert_eq!(trails(&text, Format::AsciiDoc), ["Guide", "Guide > Start", "Guide > Start > Deep", "Guide > End"]);
    }

    #[test]
    fn rst_takes_levels_from_the_marks_and_splits_at_api_entries() {
        let text = format!(
            "=====\nTools\n=====\n{LONG}\n\nCache\n-----\n{LONG}\n\n.. function:: cache(user_function)\n\n   {LONG}\n\n   .. method:: clear()\n\n      {LONG}\n\nOther\n-----\n{LONG}\n"
        );
        assert_eq!(
            trails(&text, Format::Rst),
            ["Tools", "Tools > Cache", "Tools > Cache > cache(user_function)", "Tools > Cache > cache(user_function) > clear()", "Tools > Other"]
        );
    }

    #[test]
    fn a_long_section_is_cut_between_paragraphs() {
        let text = format!("# A\n{}", format!("{LONG}\n\n").repeat(300));
        let found = split(&text, Format::Markdown, "page");
        assert!(found.len() > 1 && found.iter().all(|s| s.text.len() < MOST + 200 && s.trail == ["A"]));
        assert_eq!(found.iter().map(|s| s.text.matches(LONG).count()).sum::<usize>(), 300);
    }

    #[test]
    fn a_picture_in_the_text_is_left_out() {
        let found = split(&format!("# A\n{LONG}\n![x](data:image/png;base64,{})\n", "A".repeat(90_000)), Format::Markdown, "page");
        assert!(found.len() == 1 && found[0].text.len() < 200);
    }

    #[test]
    fn text_before_the_first_heading_has_the_name_of_the_page() {
        assert_eq!(trails(LONG, Format::Markdown), ["page"]);
        assert!(trails("", Format::Rst).is_empty());
    }
}
