//! The lines of an RBS file, as far as they say where a declaration ends. A `#`, a quote or a bracket inside a
//! text, a symbol, a name or an annotation means nothing there. So the file is read in the tokens that the lexer
//! of RBS has (`src/lexer.re` in the gem `rbs`).

use std::sync::LazyLock;

use anyhow::{Result, bail};
use regex::Regex;

/// The first form that fits counts. The names are those of the groups that `lines` asks for.
static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r##"(?xs)
        (?P<annotation> %a (?: \{ [^}]* \} | \( [^)]* \) | \[ [^\]]* \] | \| [^|]* \| | < [^>]* > ) )
        | :? " (?: \\. | [^"\\] )* "
        | :? ' (?: \\['\\] | [^'] )* '
        | ` [^\ :`] [^`]* `
        | :? \$ (?: [0-9]+ | - \w | [~*$?!@\\/;,.=:<>"&'`+] | \w+ )
        | :\[\]=?
        | (?P<unended> ["'] | %a [{(\[|<] )
        | (?P<comment> \# [^\n]* )
        | (?P<opens> [(\[{] )
        | (?P<closes> [)\]}] )
        | (?P<end> \n )
        | [\w]+
        | .
        "##,
    )
    .expect("a valid pattern")
});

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
    for token in TOKEN.captures_iter(rbs) {
        let Some(text) = token.get(0).map(|whole| whole.as_str()) else { continue };
        let is = |kind: &str| token.name(kind).is_some();
        if is("end") {
            number += 1;
            found.push(std::mem::replace(&mut line, start(number)));
            continue;
        }
        if is("unended") {
            bail!("line {number}: {text} has no end");
        }
        number += text.matches('\n').count();
        if line.text.is_empty() {
            if is("annotation") {
                line.is_annotation = true;
                continue;
            }
            if text.trim().is_empty() {
                line.indent += if line.is_annotation { "" } else { text };
                continue;
            }
        }
        line.is_annotation = false;
        line.depth += i32::from(is("opens")) - i32::from(is("closes"));
        line.text += &text.replace('\n', " ");
        if !is("comment") {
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
