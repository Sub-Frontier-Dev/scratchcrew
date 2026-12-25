//! The comment above a definition, such as its Javadoc. The graph program gives the source of a
//! definition without it, and the comment often says what the code does not: the default, the unit or
//! when a call fails.

use serde_json::Value;

/// The most text of a comment, in bytes. The first sentences tell the purpose.
const MOST: usize = 2000;
/// The most lines between a comment and its definition, such as the attributes of a Rust function.
const MOST_BETWEEN: usize = 20;

/// An answer of `get_code_snippet` with the comment above the definition, read from the file that the
/// answer names. The answer stays as it is if there is none.
pub(crate) fn added(answer: String) -> String {
    if let Ok(Value::Object(mut fields)) = serde_json::from_str(&answer) {
        let found = fields.get("file_path").and_then(Value::as_str).zip(fields.get("start_line").and_then(Value::as_u64));
        let Some(comment) = found.and_then(|(file, line)| read(file, line)) else { return answer };
        fields.insert("comment".into(), comment.into());
        return Value::Object(fields).to_string();
    }
    let field = |name: &str| answer.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(": "));
    let found = field("file_path").zip(field("start_line").and_then(|l| l.parse().ok()));
    let Some(comment) = found.and_then(|(file, line)| read(file, line)) else { return answer };
    const SOURCE: &str = "\nsource: ";
    let Some((before, after)) = answer.split_once(SOURCE) else { return answer };
    let shown: String = comment.lines().map(|l| format!("\n  {l}")).collect();
    format!("{before}\ncomment: |{shown}{SOURCE}{after}")
}

fn read(file: &str, start: u64) -> Option<String> {
    // A file that is gone or no text has no comment to show.
    let text = std::fs::read_to_string(file).ok()?;
    let lines: Vec<&str> = text.lines().collect();
    let above = lines.get(..usize::try_from(start).ok()?.checked_sub(1)?)?;
    above_definition(above).map(|comment| shortened(&comment))
}

/// The comment that ends where the definition starts. `above` holds all lines before the definition.
fn above_definition(above: &[&str]) -> Option<String> {
    let mut end = above.len();
    // Attributes and annotations can stand between the comment and the definition.
    for _ in 0..MOST_BETWEEN {
        let line = above.get(end.checked_sub(1)?)?.trim();
        if line.is_empty() {
            return None;
        }
        if is_comment(line) || line.ends_with("*/") {
            break;
        }
        let first = above.get(..end)?.iter().rposition(|l| is_attribute(l.trim()))?;
        // An attribute can have several lines. Then its first one leaves a bracket open.
        let is_open = |line: &str| line.matches(['(', '[', '{']).count() > line.matches([')', ']', '}']).count();
        if end - first > 1 && !(is_open(above.get(first)?) && line.ends_with([']', ')'])) {
            return None;
        }
        end = first;
    }
    let last = above.get(end.checked_sub(1)?)?.trim();
    let start = if last.ends_with("*/") {
        above.get(..end)?.iter().rposition(|l| l.trim_start().starts_with("/*"))?
    } else if is_comment(last) {
        above.get(..end)?.iter().rposition(|l| !is_comment(l.trim())).map_or(0, |at| at + 1)
    } else {
        return None;
    };
    Some(above.get(start..end)?.iter().map(|l| l.trim()).collect::<Vec<_>>().join("\n"))
}

/// A line that is a comment as a whole, in one of the languages of the index.
fn is_comment(line: &str) -> bool {
    line.starts_with("//") || line.starts_with("--") || line == "#" || line.starts_with("# ") || line.starts_with("##")
}

fn is_attribute(line: &str) -> bool {
    line.starts_with("#[") || line.starts_with('[') || line.starts_with('@')
}

/// The start of a long comment, cut at a line.
fn shortened(comment: &str) -> String {
    if comment.len() <= MOST {
        return comment.to_string();
    }
    let end = (0..=MOST).rev().find(|at| comment.is_char_boundary(*at)).unwrap_or(0);
    let start = comment.get(..end).unwrap_or_default();
    let start = start.rsplit_once('\n').map_or(start, |(whole, _)| whole);
    format!("{start}\n(cut here, the file has the rest above this definition)")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn above(text: &str) -> Option<String> {
        above_definition(&text.lines().collect::<Vec<_>>())
    }

    #[test]
    fn the_comment_next_to_a_definition_belongs_to_it() {
        for (text, comment) in [
            ("class Order {\n    /**\n     * Pays the order.\n     */", Some("/**\n* Pays the order.\n*/")),
            ("}\n\n/** One line. */", Some("/** One line. */")),
            ("x := 1\n// Pay pays the order.\n// It fails without a card.", Some("// Pay pays the order.\n// It fails without a card.")),
            ("/// Pays.\n#[must_use]\n#[cfg(\n    feature = \"pay\",\n)]", Some("/// Pays.")),
            ("/// <summary>Pays.</summary>\n[Obsolete]", Some("/// <summary>Pays.</summary>")),
            ("/** Pays. */\n@Override", Some("/** Pays. */")),
            ("# Pays the order.", Some("# Pays the order.")),
            ("// About the line before.\n", None),
            ("// Another function.\nlet a = 1;", None),
            ("/** Another one. */\nvoid other() { call(a[0]); }", None),
            ("/** Another one. */\n@Test\nfun other() = call(1)", None),
            ("#include <shop.h>", None),
            ("", None),
        ] {
            // An empty line at the end gets lost in lines(), so the test states it.
            let text = if text.ends_with('\n') { format!("{text}\n") } else { text.to_string() };
            assert_eq!(above(&text).as_deref(), comment, "{text}");
        }
    }

    #[test]
    fn an_answer_gets_the_comment_in_both_forms() {
        let file = std::env::temp_dir().join(format!("comments-{}.go", scratchcrew_base::paths::random_hex(6)));
        std::fs::write(&file, "package shop\n\n// Pay pays the order.\nfunc Pay() {}\n").unwrap();
        let path = file.display();
        let text = format!("name: Pay\nfile_path: {path}\nstart_line: 4\nend_line: 4\nsource: |\n  func Pay() {{}}\ncallers: 0");
        assert_eq!(
            added(text),
            format!("name: Pay\nfile_path: {path}\nstart_line: 4\nend_line: 4\ncomment: |\n  // Pay pays the order.\nsource: |\n  func Pay() {{}}\ncallers: 0")
        );
        let json = serde_json::json!({"file_path": file, "start_line": 4, "source": "func Pay() {}"}).to_string();
        assert_eq!(serde_json::from_str::<Value>(&added(json)).unwrap()["comment"], "// Pay pays the order.");
        std::fs::remove_file(&file).unwrap();
        let gone = "file_path: /no/such/file\nstart_line: 4\nsource: |\n  x".to_string();
        assert_eq!(added(gone.clone()), gone);
    }

    #[test]
    fn a_long_comment_is_cut_at_a_line() {
        let long = "// é word\n".repeat(400);
        let cut = shortened(&long);
        assert!(cut.len() < MOST + 100 && cut.ends_with("above this definition)") && cut.lines().rev().nth(1) == Some("// é word"));
    }
}
