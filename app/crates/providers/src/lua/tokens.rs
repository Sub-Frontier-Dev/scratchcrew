//! The words, texts, numbers and marks of a Lua file.

use anyhow::{Result, bail};

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Token {
    /// A name or a reserved word.
    Name(String),
    Text(String),
    Number(String),
    Mark(&'static str),
}

/// The longer marks first, as `..` starts like `...`.
const MARKS: [&str; 33] = [
    "...", "..", "==", "~=", "<=", ">=", "//", "::", "<<", ">>", "+", "-", "*", "/", "%", "^", "#", "&", "~", "|", "<", ">", "=", "(", ")", "{", "}", "[", "]", ";", ":", ",", ".",
];

/// The tokens of a file, each with its line.
pub(crate) fn tokens(text: &str) -> Result<Vec<(Token, usize)>> {
    let mut rest = text.strip_prefix('\u{feff}').unwrap_or(text);
    if rest.starts_with('#') {
        rest = rest.split_once('\n').map_or("", |(_, after)| after);
    }
    let (mut found, mut line, mut counted) = (Vec::new(), 1, text);
    while let Some(first) = rest.chars().next() {
        let passed = counted.get(..counted.len() - rest.len()).unwrap_or_default();
        line += passed.matches('\n').count();
        counted = rest;
        if first.is_whitespace() {
            rest = rest.trim_start();
        } else if let Some(comment) = rest.strip_prefix("--") {
            rest = match long_text(comment, line)? {
                Some((_, after)) => after,
                None => comment.split_once('\n').map_or("", |(_, after)| after),
            };
        } else if let Some((text, after)) = long_text(rest, line)? {
            found.push((Token::Text(text), line));
            rest = after;
        } else if let Some(quote @ ('"' | '\'')) = Some(first) {
            let (text, after) = quoted(rest, quote, line)?;
            found.push((Token::Text(text), line));
            rest = after;
        } else if first.is_ascii_digit() || first == '.' && rest.chars().nth(1).is_some_and(|c| c.is_ascii_digit()) {
            let (number, after) = number(rest);
            found.push((Token::Number(number.into()), line));
            rest = after;
        } else if first.is_alphabetic() || first == '_' {
            let (name, after) = split_while(rest, |c| c.is_alphanumeric() || c == '_');
            found.push((Token::Name(name.into()), line));
            rest = after;
        } else if let Some((mark, after)) = MARKS.iter().find_map(|mark| Some((*mark, rest.strip_prefix(mark)?))) {
            found.push((Token::Mark(mark), line));
            rest = after;
        } else {
            bail!("line {line}: the character {first:?} is no Lua");
        }
    }
    Ok(found)
}

fn split_while(text: &str, wanted: impl Fn(char) -> bool) -> (&str, &str) {
    text.split_at(text.find(|c| !wanted(c)).unwrap_or(text.len()))
}

/// A number, with the sign of its exponent, such as `1e-5` or `0x1p+4`.
fn number(text: &str) -> (&str, &str) {
    let exponent: [char; 2] = if text.starts_with("0x") || text.starts_with("0X") { ['p', 'P'] } else { ['e', 'E'] };
    let mut before = ' ';
    let end = text.find(|c: char| {
        let is_part = c.is_ascii_alphanumeric() || c == '.' || matches!(c, '+' | '-') && exponent.contains(&before);
        before = c;
        !is_part
    });
    text.split_at(end.unwrap_or(text.len()))
}

/// The text in long brackets, such as `[[text]]` or `[==[text]==]`, at the start of `text`, and what
/// follows. None if no long bracket starts here.
fn long_text(text: &str, line: usize) -> Result<Option<(String, &str)>> {
    let Some(inner) = text.strip_prefix('[') else { return Ok(None) };
    let (level, inner) = split_while(inner, |c| c == '=');
    let Some(inner) = inner.strip_prefix('[') else { return Ok(None) };
    let Some((content, after)) = inner.split_once(&format!("]{level}]")) else { bail!("line {line}: the long bracket has no end") };
    // Lua reads each kind of line end as one `\n`.
    let content = content.replace("\r\n", "\n").replace('\r', "\n");
    Ok(Some((content.strip_prefix('\n').unwrap_or(&content).into(), after)))
}

/// The text in quotes at the start of `text`, with its escapes replaced, and what follows.
fn quoted(text: &str, quote: char, line: usize) -> Result<(String, &str)> {
    let mut rest = text.strip_prefix(quote).unwrap_or(text);
    // An escape can name one byte of a character, so the characters come from the bytes at the end.
    let mut bytes = Vec::new();
    loop {
        let (plain, special) = split_while(rest, |c| c != quote && c != '\\' && c != '\n');
        bytes.extend_from_slice(plain.as_bytes());
        if let Some(after) = special.strip_prefix(quote) {
            return Ok((String::from_utf8_lossy(&bytes).into_owned(), after));
        }
        let Some(escape) = special.strip_prefix('\\') else { bail!("line {line}: the text in quotes has no end") };
        let Some(after) = unescape(escape, &mut bytes) else { bail!("line {line}: the text in quotes has an unknown escape") };
        rest = after;
    }
}

/// Adds the bytes that an escape stands for, whose text follows the backslash. Gives what follows it.
fn unescape<'a>(escape: &'a str, bytes: &mut Vec<u8>) -> Option<&'a str> {
    let first = escape.chars().next()?;
    let after = escape.strip_prefix(first)?;
    let plain = match first {
        'a' => 7,
        'b' => 8,
        'f' => 12,
        'n' | '\n' => b'\n',
        'r' => b'\r',
        't' => b'\t',
        'v' => 11,
        '\\' | '"' | '\'' => u8::try_from(first).ok()?,
        'z' => return Some(after.trim_start()),
        'x' => {
            let (digits, after) = after.split_at_checked(2)?;
            bytes.push(u8::from_str_radix(digits, 16).ok()?);
            return Some(after);
        }
        'u' => {
            let (digits, after) = after.strip_prefix('{')?.split_once('}')?;
            let character = char::from_u32(u32::from_str_radix(digits, 16).ok()?).unwrap_or(char::REPLACEMENT_CHARACTER);
            bytes.extend_from_slice(character.encode_utf8(&mut [0; 4]).as_bytes());
            return Some(after);
        }
        '0'..='9' => {
            let length = escape.chars().take(3).take_while(char::is_ascii_digit).count();
            let (digits, after) = escape.split_at_checked(length)?;
            bytes.push(digits.parse().ok()?);
            return Some(after);
        }
        _ => return None,
    };
    bytes.push(plain);
    Some(after)
}
