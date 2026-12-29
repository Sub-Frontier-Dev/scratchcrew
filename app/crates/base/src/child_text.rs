//! What a child process wrote, as text for a person, a model or a note. A tool can write the color codes
//! of a terminal also into a pipe, for example because a variable of the user asks for colors.

/// The output of a child as text, without the codes of a terminal.
pub fn plain(output: &[u8]) -> String {
    anstream::adapter::strip_str(&String::from_utf8_lossy(output)).to_string()
}

/// The last `most` lines of `text` that are not empty. A program usually ends with the reason of its failure.
pub fn last_lines(text: &str, most: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
    lines.get(lines.len().saturating_sub(most)..).unwrap_or_default().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_of_a_child_has_no_codes_of_a_terminal() {
        for (written, text) in [
            ("\u{1b}[1m\u{1b}[91merror\u{1b}[0m: no package `é`\n\tnext", "error: no package `é`\n\tnext"),
            ("\u{1b}[2m2026-01-01\u{1b}[0m \u{1b}[38;5;208mWARN\u{1b}[0m old", "2026-01-01 WARN old"),
            ("\u{1b}]8;;https://example.com\u{1b}\\the page\u{1b}]8;;\u{1b}\\", "the page"),
            ("\u{1b}[2K\u{1b}[1Gdone [1m] x", "done [1m] x"),
        ] {
            assert_eq!(plain(written.as_bytes()), text);
        }
    }

    #[test]
    fn the_last_lines_leave_out_empty_ones_and_keep_the_order() {
        assert_eq!(last_lines("one\n\ntwo\n  \nthree\n", 2), "two\nthree");
        assert_eq!(last_lines("one", 5), "one");
        assert_eq!(last_lines("\n", 5), "");
    }
}
