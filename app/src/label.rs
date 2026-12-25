//! Labeled lines in text that models write: `Label: value`, in the forms that models use. A label
//! can stand after a heading mark, a quote mark, a list mark or a number, in bold or in code marks,
//! in any case, with a colon or a dash after it. This module owns that reading.

/// The text in front of a label: white space, heading and quote marks, and a list mark. A number
/// does not count: in a ticket, a step such as "2. Check: run the tests" is no field.
fn after_marks(line: &str) -> &str {
    let mut rest = line.trim_start();
    loop {
        let before = rest;
        rest = rest.trim_start_matches(['#', '>']).trim_start();
        if let Some(after) = rest.strip_prefix(['-', '*', '+']).filter(|a| a.starts_with(char::is_whitespace)) {
            rest = after.trim_start();
        }
        if rest == before {
            return rest;
        }
    }
}

/// The value after a label at the start of `text`, which starts with the label itself.
fn value_after(text: &str, name_len: usize) -> Option<&str> {
    let after = text.get(name_len..)?.trim_start_matches(['*', '`', '_']);
    if let Some(note) = after.trim_start().strip_prefix('(').filter(|_| after.starts_with(char::is_whitespace) || after.starts_with('(')) {
        // A note in brackets between the label and its colon, as in "Role (why): coder".
        let (_, closed) = note.split_once(')')?;
        let value = closed.trim_start_matches(['*', '`', '_']).strip_prefix(':')?;
        return Some(value.trim_start_matches(|c: char| c.is_whitespace() || c == '*'));
    }
    let value = if let Some(value) = after.strip_prefix(':') {
        value
    } else {
        let spaced = after.trim_start();
        if spaced.len() == after.len() {
            return None;
        }
        let dash = spaced.strip_prefix(['-', '\u{2013}', '\u{2014}'])?;
        if !dash.starts_with(char::is_whitespace) {
            return None;
        }
        dash
    };
    // Code marks stay: a field such as `Check` holds its command in them.
    Some(value.trim_start_matches(|c: char| c.is_whitespace() || c == '*'))
}

/// The label of `names` that starts the line, and its value. A longer name must come before a
/// name that starts it in `names`.
pub fn labeled<'a>(line: &'a str, names: &[&'static str]) -> Option<(&'static str, &'a str)> {
    let rest = after_marks(line).trim_start_matches(['*', '`', '_']);
    let name = names.iter().find(|name| rest.get(..name.len()).is_some_and(|start| start.eq_ignore_ascii_case(name)))?;
    Some((name, value_after(rest, name.len())?))
}

/// The value of one label at the start of a line, in any case.
pub fn value<'a>(line: &'a str, name: &'static str) -> Option<&'a str> {
    labeled(line, &[name]).map(|(_, value)| value)
}

/// The label as written at the start of a line, for a check of its exact case.
pub fn written(line: &str, len: usize) -> Option<&str> {
    after_marks(line).trim_start_matches(['*', '`', '_']).get(..len)
}

/// Whether the text at byte `at` of a line stands after the end of a sentence and outside code
/// marks, where a label inside a line may stand.
fn after_sentence(line: &str, at: usize) -> bool {
    let Some(before) = line.get(..at) else { return false };
    let before = before.trim_end_matches(['*', '_']);
    let ends_sentence = before.trim_end().ends_with(['.', ';', '\u{2014}', '\u{2013}', '!', '?']) && before.ends_with(char::is_whitespace);
    ends_sentence && !scratchcrew_base::code_marks::inside(line, at)
}

/// The labels of `names` inside a line, each at the start of a word after the end of a sentence
/// and outside code marks, as in "Depends on: 1. Acceptance tests: yes": the byte at which each
/// starts, in order. A label in code marks is a quote of a label, as in "write `Base: yes`". A
/// longer name must come before a name that starts it in `names`.
pub fn inner_labels(line: &str, names: &[&'static str]) -> Vec<usize> {
    line.char_indices()
        .skip(1)
        .map(|(at, _)| at)
        .filter(|&at| line.split_at_checked(at).is_some_and(|(before, rest)| before.ends_with(char::is_whitespace) && !rest.starts_with('`') && labeled(rest, names).is_some()))
        .filter(|&at| after_sentence(line, at))
        .collect()
}

/// The value of a label inside a line, after the end of a sentence, such as "... passes. Check
/// wrong: the reason". A label in code marks or after another word, as in "I wrote no `Check
/// wrong:` line" or "No check wrong: ...", does not count. The value needs `words` words or more.
pub fn inside<'a>(line: &'a str, name: &str, words: usize) -> Option<&'a str> {
    // The search runs on the line itself. A copy in small letters can have other byte places.
    let starts = |rest: &str| rest.get(..name.len()).is_some_and(|start| start.eq_ignore_ascii_case(name));
    let places = line.char_indices().filter_map(|(at, _)| Some((at, line.get(at..)?))).filter(|(_, rest)| starts(rest));
    places.filter(|(at, _)| after_sentence(line, *at)).filter_map(|(_, rest)| value_after(rest, name.len())).find(|value| value.split_whitespace().count() >= words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_inside_a_line_is_found_at_its_own_place_also_after_letters_whose_small_form_has_another_length() {
        // The small form of the Kelvin sign is two bytes shorter, and that of the dotted capital I one byte longer.
        for space in [" ", "\u{2003}"] {
            let shorter = format!("300 \u{212a} is cold.{space}Check wrong: the unit is not the reason");
            assert_eq!(inside(&shorter, "Check wrong", 3), Some("the unit is not the reason"), "{space:?}");
        }
        let longer = "\u{130}stanbul passes. Check wrong: the city is not the reason";
        assert_eq!(inside(longer, "Check wrong", 3), Some("the city is not the reason"));
        assert_eq!(inside("It passes. CHECK WRONG: the case of the label", "Check wrong", 3), Some("the case of the label"));
    }

    #[test]
    fn a_label_is_read_in_the_forms_that_models_write() {
        for line in ["Status: done", "**Status:** done", "**Status**: done", "## Status: done", "- `Status`: done", "> Status - done", "status \u{2014} done"] {
            assert_eq!(value(line, "Status").map(|v| v.trim_matches(['*', '`'])), Some("done"), "{line}");
        }
        assert_eq!(labeled("Role (why it is a senior): senior", &["Role"]), Some(("Role", "senior")));
        assert_eq!(value("Statusbar: no", "Status"), None, "a longer word is no label");
        assert_eq!(value("The Status: done", "Status"), None, "a label stands at the start");
        assert_eq!(value("2. Check: run the tests", "Check"), None, "a numbered step is no label");
        assert_eq!(written("**Status:** done", 6), Some("Status"));
    }

    #[test]
    fn labels_inside_a_line_stand_after_a_sentence_at_the_start_of_a_word() {
        let names = ["Depends on", "Base"];
        assert_eq!(inner_labels("Role: senior. Base: yes. Depends on: 1.", &names), [14, 25]);
        assert_eq!(inner_labels("Depends on: 1. **Base:** yes", &names), [15], "the bold marks start the label");
        assert_eq!(inner_labels("Check: `` a`b ``. Base: yes", &names), [18], "double marks hold a single backtick");
        for text in [
            "Role: senior, the Base: yes",
            "Check: `make`. `Base: yes`x",
            "Check: `x`. `` a`. Base: yes ``",
            "Check: ` x. Base: yes",
            "Role: senior.Base: yes",
            "Role: x. Based: yes",
            "Base: yes",
        ] {
            assert!(inner_labels(text, &names).is_empty(), "{text}");
        }
    }

    #[test]
    fn a_label_inside_a_line_counts_only_after_a_sentence() {
        let line = "3. The check passes \u{2014} with the corrected command. Check wrong: the check forbids the default that the spec asks for";
        assert_eq!(inside(line, "Check wrong", 3), Some("the check forbids the default that the spec asks for"));
        for denial in [
            "No Check wrong: the check is right and my code now passes it.",
            "I followed the rule: write a line `Check wrong: <the reason>` only when sure.",
            "The check passed, so I wrote no `Check wrong:` line.",
            "Done. Check wrong: no.",
        ] {
            assert_eq!(inside(denial, "Check wrong", 3), None, "{denial}");
        }
    }
}
