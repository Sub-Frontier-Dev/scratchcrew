//! The design of a plan: the place in the project whose shape the change follows, and each thing
//! that the change adds beside it, with the sentence of the goal that demands it. This module owns
//! the form of the design. `plan_make` measures it in the skeleton, before the planner fixes the
//! files and the tasks, and `plan_check` refuses a plan for a goal without the section. A script
//! cannot tell whether the precedent is the closest one, or whether a sentence is a demand: the
//! plan review asks that.

use crate::skeleton::{self, Measure};
use scratchcrew_base::code_marks;

/// The heading of the section in a plan, and of the lines in a skeleton.
pub const SECTION: &str = "Design";
const PRECEDENT: &str = "Precedent";
const SHAPE: &str = "Shape";
const NEW: &str = "New";
const NONE: &str = "none";
const WITHOUT: &str = "Without it:";
/// The fewest and the most words of a quoted sentence. A shorter quote is a name, and a longer one
/// is a paragraph that says nothing about the one thing.
const FEWEST_WORDS: usize = 4;
const MOST_WORDS: usize = 40;
/// The most words of the shape. A longer text is the plan itself, not its design.
const MOST_SHAPE_WORDS: usize = 150;

/// The design that a text states.
#[derive(Debug, PartialEq)]
pub struct Design {
    /// The files of the precedent. Empty for a change without one, such as a new product.
    pub precedent: Vec<String>,
    /// The names of the things that the change adds and the precedent does not have.
    pub new: Vec<String>,
}

fn plain(line: &str) -> &str {
    line.trim().trim_start_matches(['#', '-', '*', ' ']).trim_end_matches(['*', ' '])
}

fn is_none(value: &str) -> bool {
    value.trim().trim_matches(['*', '`']).get(..NONE.len()).is_some_and(|start| start.eq_ignore_ascii_case(NONE))
}

/// The value of the field `name` in the lines, and the index of its line.
fn field<'a>(lines: &[&'a str], name: &str) -> Option<(usize, &'a str)> {
    lines.iter().enumerate().find_map(|(i, l)| Some((i, plain(l).strip_prefix(name)?.trim_start_matches('*').strip_prefix(':')?.trim_start_matches('*').trim())))
}

/// The longest text in double quotes, straight or curly.
fn quoted(item: &str) -> Option<&str> {
    item.split(['"', '\u{201c}', '\u{201d}']).skip(1).step_by(2).max_by_key(|q| q.len())
}

fn name_of(item: &str) -> String {
    code_marks::spans(item)
        .first()
        .map(|name| name.to_string())
        .unwrap_or_else(|| item.split([':', '"', '\u{201c}']).next().unwrap_or_default().trim().trim_matches('*').to_string())
}

/// The lines of the design in a text: from its heading to the next heading, the parts or the table.
fn body(text: &str) -> Option<Vec<&str>> {
    let lines: Vec<&str> = text.lines().collect();
    let at = lines.iter().position(|l| plain(l).trim_end_matches(':').eq_ignore_ascii_case(SECTION))?;
    let ends = |l: &&str| l.starts_with("## ") || l.trim_start().starts_with('|') || skeleton::is_parts_line(l);
    Some(lines.iter().skip(at + 1).copied().take_while(|l| !ends(l)).collect())
}

/// The design of a text, or what its form lacks. None for a text without a design.
pub fn read(text: &str) -> Option<Result<Design, Vec<String>>> {
    let lines = body(text)?;
    let mut errors = Vec::new();
    let precedent = match field(&lines, PRECEDENT) {
        None => {
            errors.push(format!("the design has no line `{PRECEDENT}:`"));
            Vec::new()
        }
        Some((_, value)) if is_none(value) => Vec::new(),
        Some((_, value)) => {
            let files: Vec<String> = code_marks::spans(value).into_iter().map(String::from).collect();
            if files.is_empty() {
                errors.push(format!("`{PRECEDENT}:` names no file of the project in code marks, and does not say `{NONE}`"));
            }
            files
        }
    };
    match field(&lines, SHAPE).map(|(_, value)| value.split_whitespace().count()) {
        None | Some(0) => errors.push(format!("the design has no line `{SHAPE}:` with the change in a few sentences")),
        Some(words) if words > MOST_SHAPE_WORDS => errors.push(format!("`{SHAPE}:` has {words} words, and a design says its shape in at most {MOST_SHAPE_WORDS}")),
        Some(_) => {}
    }
    let mut new = Vec::new();
    match field(&lines, NEW) {
        None => errors.push(format!("the design has no line `{NEW}:`")),
        Some((_, value)) if is_none(value) => {}
        Some((at, _)) => {
            let other_field = |l: &&&str| [PRECEDENT, SHAPE].iter().any(|name| field(&[**l], name).is_some());
            let items: Vec<&str> = lines.iter().skip(at + 1).filter(|l| !l.trim().is_empty()).take_while(|l| !other_field(l)).map_while(|l| skeleton::list_item(l)).collect();
            if items.is_empty() {
                errors.push(format!("`{NEW}:` lists nothing below it, and does not say `{NONE}`"));
            }
            for item in items {
                let name = name_of(item);
                let words = quoted(item).map_or(0, |q| q.split_whitespace().count());
                if words < FEWEST_WORDS {
                    errors.push(format!("`{name}` under `{NEW}:` quotes no sentence of the specification that demands it"));
                } else if words > MOST_WORDS {
                    errors.push(format!("`{name}` under `{NEW}:` quotes {words} words: quote the one sentence that demands it, in at most {MOST_WORDS} words"));
                }
                if item.split_once(WITHOUT).is_none_or(|(_, rest)| rest.split_whitespace().count() < FEWEST_WORDS) {
                    errors.push(format!("`{name}` under `{NEW}:` does not say after `{WITHOUT}` how the shape of the precedent meets that sentence without it, and what is lost"));
                }
                new.push(name);
            }
        }
    }
    Some(if errors.is_empty() { Ok(Design { precedent, new }) } else { Err(errors) })
}

/// The design as one line of the measures of a skeleton. None for a text without a design.
pub fn measure(text: &str) -> Option<Measure> {
    let target = "a precedent in the project or `none`, the shape, and for each new thing the quoted sentence that demands it and what the precedent does without it".to_string();
    Some(match read(text)? {
        Ok(design) => {
            let after = if design.precedent.is_empty() { "no precedent".to_string() } else { format!("after `{}`", design.precedent.join("`, `")) };
            Measure { met: true, what: format!("design {after}, new beside it: {}", if design.new.is_empty() { NONE.to_string() } else { design.new.join(", ") }), target }
        }
        Err(errors) => Measure { met: false, what: errors.join("; "), target },
    })
}

/// The measure of a skeleton that states no design.
pub fn missing() -> Measure {
    Measure { met: false, what: format!("no lines `{SECTION}:` above the parts"), target: format!("`{PRECEDENT}:`, `{SHAPE}:` and `{NEW}:`, as the planning method says") }
}

/// What the section `## Design` of a plan lacks, as errors of the plan check.
pub fn errors_of_plan(plan: &str) -> Vec<String> {
    let section = plan.lines().position(|l| l.strip_prefix("## ").is_some_and(|h| h.trim().eq_ignore_ascii_case(SECTION)));
    let Some(at) = section else {
        return vec![format!(
            "The plan has no section `## {SECTION}`. Name the precedent in the project that the change follows, the shape of the change, and each new thing beside the precedent with the quoted sentence of the specification that demands it."
        )];
    };
    let text: String = plan.lines().skip(at).collect::<Vec<_>>().join("\n");
    match read(&text) {
        Some(Err(errors)) => errors.into_iter().map(|e| format!("`## {SECTION}`: {e}.")).collect(),
        Some(Ok(_)) | None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "Design:\n- Precedent: `src/media/EmbyConfig.kt`, `src/media/JellyfinConfig.kt`\n- Shape: a second client beside the first, chosen by a setting.\n- New:\n  \
        - `Version` setting: \"The user must be able to choose the version of the server.\" Without it: the precedent has one fixed version, so a second server cannot be chosen.\n\nIndependent parts:\n- one: `a.kt`\n";

    #[test]
    fn a_design_names_its_precedent_and_each_new_thing() {
        let design = read(GOOD).unwrap().unwrap();
        assert_eq!(design, Design { precedent: vec!["src/media/EmbyConfig.kt".into(), "src/media/JellyfinConfig.kt".into()], new: vec!["Version".into()] });
        let measure = measure(GOOD).unwrap();
        assert!(measure.met && measure.what.contains("new beside it: Version"), "{measure:?}");
    }

    #[test]
    fn a_text_without_a_design_has_none_and_a_plan_without_the_section_is_an_error() {
        assert_eq!(read("Independent parts:\n- one: `a.kt`\n"), None);
        assert!(errors_of_plan("# Plan\n\n## Chosen values\n\nnone\n")[0].contains("no section `## Design`"));
    }

    #[test]
    fn the_form_of_each_line_is_checked() {
        let cases = [
            ("## Design\n\nPrecedent: none, a new product\nShape: three services.\nNew: none\n\n## Task 1: a\n", None),
            ("## Design\n\n**Precedent:** `a.kt`\n**Shape:** as `a.kt`.\n**New:** none\n", None),
            ("## Design\n\nShape: x\nNew: none\n", Some("no line `Precedent:`")),
            ("## Design\n\nPrecedent: the media servers\nShape: x\nNew: none\n", Some("names no file of the project")),
            ("## Design\n\nPrecedent: `a.kt`\nNew: none\n", Some("no line `Shape:`")),
            ("## Design\n\nPrecedent: `a.kt`\nShape: x\n", Some("no line `New:`")),
            ("## Design\n\nPrecedent: `a.kt`\nShape: x\nNew:\n\n## Task 1: a\n", Some("lists nothing below it")),
            (
                "## Design\n\nPrecedent: `a.kt`\nShape: x\nNew:\n- `Router`: it is cleaner. Without it: one more setting does the same.\n",
                Some("`Router` under `New:` quotes no sentence"),
            ),
            (
                "## Design\n\nPrecedent: `a.kt`\nShape: x\nNew:\n- `Router`: \"SPEC 3\" Without it: one more setting does the same.\n",
                Some("`Router` under `New:` quotes no sentence"),
            ),
            ("## Design\n\nPrecedent: `a.kt`\nShape: x\nNew:\n- `Router`: \"Both versions must work at once.\"\n", Some("does not say after `Without it:`")),
            (
                &format!("## Design\n\nPrecedent: `a.kt`\nShape: x\nNew:\n- `Router`: \"{}\" Without it: one more setting does the same.\n", "word ".repeat(41)),
                Some("quotes 41 words"),
            ),
            (&format!("## Design\n\nPrecedent: `a.kt`\nShape: {}\nNew: none\n", "word ".repeat(151)), Some("`Shape:` has 151 words")),
            (
                "## Design\n\nPrecedent: `a.kt`\nShape: x\nNew:\n- `Router`: \u{201c}Both versions must work at once.\u{201d} Without it: a setting picks one version for each start.\n",
                None,
            ),
        ];
        for (plan, expected) in cases {
            let errors = errors_of_plan(plan);
            match expected {
                None => assert!(errors.is_empty(), "{plan}: {errors:?}"),
                Some(text) => assert!(errors.iter().any(|e| e.contains(text)), "{plan}: {errors:?}"),
            }
        }
    }

    #[test]
    fn the_design_of_a_plan_ends_at_its_next_section() {
        let plan = "## Design\n\nPrecedent: `a.kt`\nShape: x\nNew: none\n\n## Task 1: a\n\nNew:\n- `Later`: no quote\n";
        assert_eq!(errors_of_plan(plan), Vec::<String>::new());
    }
}
