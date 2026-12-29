//! The lines of an RBS file, as far as they say where a declaration ends. A `#`, a quote or a bracket inside a
//! text, a symbol, a name or an annotation means nothing there. So the file is read in the tokens that the lexer
//! of RBS has (`src/lexer.re` in the gem `rbs`).

use std::sync::LazyLock;

use anyhow::{Result, bail};
use regex::Regex;

/// The first form that fits counts.
static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r##"(?xs)
        %a (?: \{ [^}]* \} | \( [^)]* \) | \[ [^\]]* \] | \| [^|]* \| | < [^>]* > )
        | :? " (?: \\. | [^"\\] )* "
        | :? ' (?: \\['\\] | [^'] )* '
        | ` [^\ :`] [^`]* `
        | :? \$ (?: [0-9]+ | - \w | [~*$?!@\\/;,.=:<>"&'`+] | \w+ )
        | :\[\]=?
        | %a [{(\[|<]
        | \# [^\n]*
        | [\ \t]+
        | [\w]+
        | .
        "##,
    )
    .expect("a valid pattern")
});

enum Kind {
    End,
    Annotation,
    /// The start of an annotation or a text without its end.
    Unended,
    Comment,
    Opens,
    Closes,
    Other,
}

impl Kind {
    /// The kind of a token of [`TOKEN`]. Groups of the pattern can tell it too, but a search with groups is much slower.
    fn of(token: &str) -> Kind {
        match token {
            "\n" => Kind::End,
            "(" | "[" | "{" => Kind::Opens,
            ")" | "]" | "}" => Kind::Closes,
            "\"" | "'" => Kind::Unended,
            _ if token.starts_with('#') => Kind::Comment,
            _ if token.starts_with("%a") => {
                if token.len() == "%a{".len() {
                    Kind::Unended
                } else {
                    Kind::Annotation
                }
            }
            _ => Kind::Other,
        }
    }
}

/// One line. A text or an annotation can go over several lines of the file, which are one line here.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Line {
    pub(super) indent: String,
    /// The line without the annotations at its start and without the spaces around it.
    pub(super) text: String,
    /// The length of the text without the comment at its end.
    code: usize,
    /// How many more brackets it opens than it closes.
    pub(super) depth: i32,
    /// It has an annotation and nothing else.
    pub(super) is_annotation: bool,
    /// The place in the file, from 1.
    pub(super) number: usize,
}

impl Line {
    pub(super) fn without_comment(&self) -> &str {
        self.text.get(..self.code).unwrap_or(&self.text).trim_end()
    }
}

pub(super) fn lines(rbs: &str) -> Result<Vec<Line>> {
    let start = |number: usize| Line { number, ..Default::default() };
    let (mut found, mut line, mut number) = (Vec::new(), start(1), 1);
    for token in TOKEN.find_iter(rbs) {
        let text = token.as_str();
        let kind = Kind::of(text);
        match kind {
            Kind::End => {
                number += 1;
                found.push(std::mem::replace(&mut line, start(number)));
                continue;
            }
            Kind::Unended => bail!("line {number}: {text} has no end"),
            Kind::Annotation if line.text.is_empty() => {
                number += text.matches('\n').count();
                line.is_annotation = true;
                continue;
            }
            Kind::Other if line.text.is_empty() && text.trim().is_empty() => {
                line.indent += if line.is_annotation { "" } else { text };
                continue;
            }
            Kind::Opens => line.depth += 1,
            Kind::Closes => line.depth -= 1,
            Kind::Annotation | Kind::Comment | Kind::Other => {}
        }
        number += text.matches('\n').count();
        line.is_annotation = false;
        line.text += &text.replace('\n', " ");
        if !matches!(kind, Kind::Comment) {
            line.code = line.text.len();
        }
    }
    if line != start(number) {
        found.push(line);
    }
    for line in &mut found {
        line.text.truncate(line.text.trim_end().len());
    }
    Ok(found)
}
