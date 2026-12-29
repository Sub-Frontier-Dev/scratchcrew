//! What is code in a Python file and what is text. A comment is neither.

#[derive(Debug, PartialEq)]
pub(crate) enum Part<'a> {
    Code(&'a str),
    /// A text without its quotes. Its escapes and values stay as they are written.
    Text(&'a str),
}

/// The parts of a file in their order.
pub(crate) fn parts(text: &str) -> Vec<Part<'_>> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(['#', '"', '\'']) {
        let (code, from) = rest.split_at(at);
        found.push(Part::Code(code));
        let Some(quote) = ["\"\"\"", "'''", "\"", "'"].into_iter().find(|quote| from.starts_with(quote)) else {
            rest = from.find('\n').and_then(|end| from.get(end..)).unwrap_or_default();
            continue;
        };
        let inner = from.strip_prefix(quote).unwrap_or(from);
        let end = end_of_text(inner, quote);
        found.push(Part::Text(inner.get(..end).unwrap_or(inner)));
        let after = inner.get(end..).unwrap_or_default();
        rest = after.strip_prefix(quote).unwrap_or(after);
    }
    found.push(Part::Code(rest));
    found.retain(|part| *part != Part::Code(""));
    found
}

/// Where the text ends that `quote` opened. Three quotes hold several lines, and one holds a line.
fn end_of_text(inner: &str, quote: &str) -> usize {
    let mut is_escaped = false;
    for (at, c) in inner.char_indices() {
        if is_escaped {
            is_escaped = false;
        } else if c == '\\' {
            is_escaped = true;
        } else if inner.get(at..).is_some_and(|rest| rest.starts_with(quote)) || c == '\n' && quote.len() == 1 {
            return at;
        }
    }
    inner.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_comment_and_a_text_are_no_code() {
        use Part::{Code, Text};
        for (text, wanted) in [
            ("a(\"b/1\") # c(\"d\")\ne", vec![Code("a("), Text("b/1"), Code(") "), Code("\ne")]),
            ("\"\"\"a('b')\n# c\"\"\"\nd", vec![Text("a('b')\n# c"), Code("\nd")]),
            ("x = '''it's'''", vec![Code("x = "), Text("it's")]),
            ("x = 'a # \\' b' + \"\"", vec![Code("x = "), Text("a # \\' b"), Code(" + "), Text("")]),
            ("x = 'open\ny", vec![Code("x = "), Text("open"), Code("\ny")]),
            ("# only", vec![]),
            ("\"\"\"open", vec![Text("open")]),
        ] {
            assert_eq!(parts(text), wanted, "{text}");
        }
    }
}
