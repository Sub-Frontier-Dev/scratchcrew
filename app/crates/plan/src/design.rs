//! The design of a plan: the place in the project whose shape the change follows, and each thing
//! that the change adds beside it, with the sentence of the goal that demands it. This module owns
//! the form of the design. `plan_make` measures it in the skeleton, before the planner fixes the
//! files and the tasks, and `plan_check` refuses a plan for a goal without the section. A script
//! cannot tell whether the precedent is the closest one, or whether a sentence is a demand: the
//! plan review asks that. A script can tell which files of product code a skeleton creates, so it
//! asks for each of them under `New:`. Then no new type reaches the tickets without the question
//! of what the precedent does without it.

use crate::plan;
use crate::skeleton::{self, Measure, Row};
use crate::texts::Texts;
use scratchcrew_base::code_marks::{self, Fences};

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
/// A line of a code block ends the design only if the design itself stands in a block.
fn body(text: &str) -> Option<Vec<&str>> {
    let lines: Vec<&str> = text.lines().collect();
    let at = lines.iter().position(|l| plain(l).trim_end_matches(':').eq_ignore_ascii_case(SECTION))?;
    let mut fences = Fences::default();
    let code: Vec<bool> = lines.iter().map(|l| fences.takes(l)).collect();
    let in_code = code.get(at).copied().unwrap_or_default();
    let ends = |l: &str| l.starts_with("## ") || l.trim_start().starts_with('|') || skeleton::is_parts_line(l);
    Some(lines.iter().zip(code).skip(at + 1).take_while(|(l, code)| (*code && !in_code) || !ends(l)).map(|(l, _)| *l).collect())
}

/// The design of a text, or what its form lacks. None for a text without a design.
pub fn read(text: &str, texts: &Texts) -> Option<Result<Design, Vec<String>>> {
    let lines = body(text)?;
    let mut errors = Vec::new();
    let precedent = match field(&lines, PRECEDENT) {
        None => {
            errors.push(texts.say("design-the-design-has-no-line", &[("PRECEDENT", &PRECEDENT)]));
            Vec::new()
        }
        Some((_, value)) if is_none(value) => Vec::new(),
        Some((_, value)) => {
            let files: Vec<String> = code_marks::spans(value).into_iter().map(String::from).collect();
            if files.is_empty() {
                errors.push(texts.say("design-names-no-file-of-the", &[("PRECEDENT", &PRECEDENT), ("NONE", &NONE)]));
            }
            files
        }
    };
    match field(&lines, SHAPE).map(|(_, value)| value.split_whitespace().count()) {
        None | Some(0) => errors.push(texts.say("design-the-design-has-no-line-2", &[("SHAPE", &SHAPE)])),
        Some(words) if words > MOST_SHAPE_WORDS => {
            errors.push(texts.say("design-has-words-and-a-design", &[("SHAPE", &SHAPE), ("WORDS", &words), ("MOST_SHAPE_WORDS", &MOST_SHAPE_WORDS)]))
        }
        Some(_) => {}
    }
    let mut new = Vec::new();
    match field(&lines, NEW) {
        None => errors.push(texts.say("design-the-design-has-no-line-3", &[("NEW", &NEW)])),
        Some((_, value)) if is_none(value) => {}
        Some((at, _)) => {
            let other_field = |l: &&&str| [PRECEDENT, SHAPE].iter().any(|name| field(&[**l], name).is_some());
            let items: Vec<&str> = lines.iter().skip(at + 1).filter(|l| !l.trim().is_empty()).take_while(|l| !other_field(l)).map_while(|l| skeleton::list_item(l)).collect();
            if items.is_empty() {
                errors.push(texts.say("design-lists-nothing-below-it-and", &[("NEW", &NEW), ("NONE", &NONE)]));
            }
            for item in items {
                let name = name_of(item);
                let words = quoted(item).map_or(0, |q| q.split_whitespace().count());
                if words < FEWEST_WORDS {
                    errors.push(texts.say("design-under-quotes-no-sentence-of", &[("NAME", &name), ("NEW", &NEW)]));
                } else if words > MOST_WORDS {
                    errors.push(texts.say("design-under-quotes-words-quote-the", &[("NAME", &name), ("NEW", &NEW), ("WORDS", &words), ("MOST_WORDS", &MOST_WORDS)]));
                }
                if item.split_once(WITHOUT).is_none_or(|(_, rest)| rest.split_whitespace().count() < FEWEST_WORDS) {
                    errors.push(texts.say("design-under-does-not-say-after", &[("NAME", &name), ("NEW", &NEW), ("WITHOUT", &WITHOUT)]));
                }
                new.push(name);
            }
        }
    }
    Some(if errors.is_empty() { Ok(Design { precedent, new }) } else { Err(errors) })
}

/// The design as one line of the measures of a skeleton. None for a text without a design.
pub fn measure(text: &str, texts: &Texts) -> Option<Measure> {
    let target = texts.say("design-a-precedent-in-the-project", &[]);
    Some(match read(text, texts)? {
        Ok(design) => {
            let after = if design.precedent.is_empty() { "no precedent".to_string() } else { format!("after `{}`", design.precedent.join("`, `")) };
            Measure {
                met: true,
                what: texts.say("design-design-new-beside-it", &[("AFTER", &after), ("NEW", &if design.new.is_empty() { NONE.to_string() } else { design.new.join(", ") })]),
                target,
                speed: false,
            }
        }
        Err(errors) => Measure { met: false, what: errors.join("; "), target, speed: false },
    })
}

/// The text below `New:` of a design, or None for a text without a design or without the line.
fn new_text(text: &str) -> Option<String> {
    let lines = body(text)?;
    let (at, value) = field(&lines, NEW)?;
    Some(std::iter::once(value).chain(lines.iter().skip(at + 1).copied()).collect::<Vec<_>>().join("\n"))
}

/// The files of product code that the rows of a skeleton create and that the text below `New:` of
/// `design` does not name, by their path or by their name without its ending. `exists` says
/// whether a file is in the project already. A test or a document is no product code. A design
/// without a precedent is a new product, where each file is new, so it has no such files.
pub fn unlisted_files(design: &str, rows: &[Row], exists: impl Fn(&str) -> bool) -> Vec<String> {
    // The line of the precedent alone decides, also in a design whose other lines miss their form.
    let no_precedent = body(design).is_some_and(|lines| field(&lines, PRECEDENT).is_some_and(|(_, value)| is_none(value)));
    let Some(listed) = new_text(design).filter(|_| !no_precedent) else { return Vec::new() };
    let named = |file: &str| {
        let stem = std::path::Path::new(file).file_stem().and_then(|s| s.to_str()).unwrap_or(file);
        let word = |c: char| c.is_alphanumeric() || c == '_';
        // A name of one word must stand as a word: `Api` is not named by `SonarrApi`.
        listed.contains(file) || if stem.chars().all(word) { listed.split(|c| !word(c)).any(|w| w == stem) } else { listed.contains(stem) }
    };
    let created: std::collections::BTreeSet<&String> = rows.iter().flat_map(|row| &row.files).collect();
    // A task that changes no file says `none` in its cell.
    created.into_iter().filter(|file| !is_none(file) && !skeleton::proves(file) && !exists(file) && !named(file)).cloned().collect()
}

/// The measure of the new files of product code of a skeleton. None for a skeleton without a design.
pub fn measure_files(design: &str, rows: &[Row], exists: impl Fn(&str) -> bool, texts: &Texts) -> Option<Measure> {
    body(design)?;
    let unlisted = unlisted_files(design, rows, exists);
    let target = texts.say("design-none-an-item-of-names", &[("NEW", &NEW), ("WITHOUT", &WITHOUT)]);
    let what = if unlisted.is_empty() { NONE.to_string() } else { format!("`{}`", unlisted.join("`, `")) };
    Some(Measure { met: unlisted.is_empty(), what: texts.say("design-new-files-of-product-code", &[("NEW", &NEW), ("WHAT", &what)]), target, speed: false })
}

/// The measure of a skeleton that states no design.
pub fn missing(texts: &Texts) -> Measure {
    Measure {
        met: false,
        what: texts.say("design-no-lines-above-the-parts", &[("SECTION", &SECTION)]),
        target: texts.say("design-and-as-the-planning-method", &[("PRECEDENT", &PRECEDENT), ("SHAPE", &SHAPE), ("NEW", &NEW)]),
        speed: false,
    }
}

/// What the section `## Design` of a plan lacks, as errors of the plan check.
pub fn errors_of_plan(text: &str, texts: &Texts) -> Vec<String> {
    let Some(section) = plan::sections_named(text, SECTION).next() else {
        return vec![texts.say("design-the-plan-has-no-section", &[("SECTION", &SECTION)])];
    };
    match read(section, texts) {
        Some(Err(errors)) => errors.into_iter().map(|e| format!("`## {SECTION}`: {e}.")).collect(),
        Some(Ok(_)) | None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::texts::tests::shipped;

    const GOOD: &str = "Design:\n- Precedent: `src/media/EmbyConfig.kt`, `src/media/JellyfinConfig.kt`\n- Shape: a second client beside the first, chosen by a setting.\n- New:\n  \
        - `Version` setting: \"The user must be able to choose the version of the server.\" Without it: the precedent has one fixed version, so a second server cannot be chosen.\n\nIndependent parts:\n- one: `a.kt`\n";

    #[test]
    fn a_design_names_its_precedent_and_each_new_thing() {
        let design = read(GOOD, &shipped()).unwrap().unwrap();
        assert_eq!(design, Design { precedent: vec!["src/media/EmbyConfig.kt".into(), "src/media/JellyfinConfig.kt".into()], new: vec!["Version".into()] });
        let measure = measure(GOOD, &shipped()).unwrap();
        assert!(measure.met && measure.what.contains("new beside it: Version"), "{measure:?}");
    }

    #[test]
    fn a_text_without_a_design_has_none_and_a_plan_without_the_section_is_an_error() {
        assert_eq!(read("Independent parts:\n- one: `a.kt`\n", &shipped()), None);
        assert!(errors_of_plan("# Plan\n\n## Chosen values\n\nnone\n", &shipped())[0].contains("no section `## Design`"));
    }

    #[test]
    fn a_code_block_in_the_design_does_not_end_it_and_holds_no_design() {
        for block in ["```\n## Client\n| a | b |\n```", "~~~\n| a | b |\n~~~", "````md\n```\nx\n```\n## Client\n````"] {
            let design = format!("## Design\n\nPrecedent: `src/a.kt`\nShape: as this:\n{block}\nNew: none\n");
            assert_eq!(errors_of_plan(&design, &shipped()), Vec::<String>::new(), "{block}");
            assert_eq!(errors_of_plan(&format!("## Conventions\n\n````\n{design}````\n"), &shipped()).len(), 1, "{block}");
        }
        let whole = "```\nDesign:\nPrecedent: `src/a.kt`\nShape: as it.\nNew: none\n```\n| Task | Files |\n";
        assert_eq!(body(whole).unwrap().last(), Some(&"```"), "a table after a design in a code block ends it");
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
            let errors = errors_of_plan(plan, &shipped());
            match expected {
                None => assert!(errors.is_empty(), "{plan}: {errors:?}"),
                Some(text) => assert!(errors.iter().any(|e| e.contains(text)), "{plan}: {errors:?}"),
            }
        }
    }

    #[test]
    fn each_new_file_of_product_code_of_a_skeleton_is_named_under_new() {
        let skeleton = |new: &str, rows: &[&str]| {
            let head = format!("| {} |\n|---|---|---|---|---|---|---|\n", skeleton::COLUMNS.join(" | "));
            let rows: String = rows.iter().map(|row| format!("| {row} |\n")).collect();
            format!("Design:\n- Precedent: `src/main/media/EmbyClient.kt`\n- Shape: a second client beside the first.\n- New:{new}\n\n{head}{rows}")
        };
        let item = |name: &str| format!("\n  - {name}: \"The user must be able to choose the version of the server.\" Without it: the precedent has one fixed version.");
        let exists = |file: &str| file.ends_with("EmbyClient.kt") || file.ends_with("Config.kt") || file.ends_with("application.yml");
        let unlisted = |text: &str| unlisted_files(text, &skeleton::parse(text), exists);
        // A small change: one new type that the design names, and the files of the project that it changes.
        let lean = skeleton(
            &item("`ServerV2Client`"),
            &[
                "1 | Client | senior | M | `src/main/media/ServerV2Client.kt`, `src/main/media/Config.kt`, `src/main/resources/application.yml` | C1 | none",
                "2 | Tests | coder | M | `src/test/media/ServerV2ClientTest.kt`, `src/test/media/FakeServer.kt`, `docs/server-v2.md` | C2 | 1",
            ],
        );
        assert_eq!(unlisted(&lean), Vec::<String>::new(), "a named type, changed files, tests and documents");
        // The same change with a layer of types that the design names nowhere.
        let heavy = skeleton(
            &item("`ServerV2Client`"),
            &[
                "1 | Base | senior | L | `src/main/media/AbstractServerClient.kt`, `src/main/media/ServerApi.kt`, `src/main/media/ServerV1Client.kt`, `src/main/media/ServerV2Client.kt`, `src/main/media/Config.kt` | C1 | none",
                "2 | Settings | coder | M | `src/main/resources/application-v2.yml`, `src/main/media/Api.kt` | C2 | 1",
            ],
        );
        assert_eq!(
            unlisted(&heavy),
            [
                "src/main/media/AbstractServerClient.kt",
                "src/main/media/Api.kt",
                "src/main/media/ServerApi.kt",
                "src/main/media/ServerV1Client.kt",
                "src/main/resources/application-v2.yml"
            ],
            "each new file of product code that no item names, and `Api` is not named by `ServerApi`"
        );
        let measure = measure_files(&heavy, &skeleton::parse(&heavy), exists, &shipped()).unwrap();
        assert!(!measure.met && measure.what.contains("`src/main/media/Api.kt`"), "{}", measure.what);
        // An item names a file by its path, by its type in the text of the item, or by a name that is no single word.
        let named = format!(
            "{}{}{}",
            item("`src/main/media/Api.kt` and `ServerApi`"),
            item("the base `AbstractServerClient` with `ServerV1Client`, and `application-v2`"),
            item("`ServerV2Client`")
        );
        let all = skeleton(
            &named,
            &[
                "1 | Base | senior | L | `src/main/media/AbstractServerClient.kt`, `src/main/media/ServerApi.kt`, `src/main/media/ServerV1Client.kt`, `src/main/media/ServerV2Client.kt`, `src/main/media/Api.kt`, `src/main/resources/application-v2.yml` | C1 | none",
            ],
        );
        assert_eq!(unlisted(&all), Vec::<String>::new());
        assert!(measure_files(&all, &skeleton::parse(&all), exists, &shipped()).unwrap().met);
        // A new product has no precedent, and each of its files is new. That holds also while
        // another line of its design misses its form, and when the line names a folder to look at.
        let table = lean.split_once("\n\n").unwrap().1;
        for design in [
            "Design:\n- Precedent: none, a new product\n- Shape: three services.\n- New: none\n\n",
            "Design:\n- Precedent: none - the project holds only `SPEC.md`, and `../other` gives its conventions\n- New:\n  - `Build`: no quote\n\n",
        ] {
            assert_eq!(unlisted(&format!("{design}{table}")), Vec::<String>::new(), "{design}");
        }
        // A task without a file names `none`, which is no file.
        let end = skeleton(&item("`ServerV2Client`"), &["1 | Client | senior | M | `src/main/media/ServerV2Client.kt` | C1 | none", "2 | End | senior | M | `none` | C2 | 1"]);
        assert_eq!(unlisted(&end), Vec::<String>::new());
        // `New: none` with a precedent names nothing, and a text without a design has no measure.
        let none = skeleton(" none", &["1 | Client | senior | M | `src/main/media/ServerV2Client.kt` | C1 | none"]);
        assert_eq!(unlisted(&none), ["src/main/media/ServerV2Client.kt"]);
        assert!(measure_files("| Task |\n", &[], exists, &shipped()).is_none());
    }

    #[test]
    fn the_design_of_a_plan_ends_at_its_next_section() {
        let plan = "## Design\n\nPrecedent: `a.kt`\nShape: x\nNew: none\n\n## Task 1: a\n\nNew:\n- `Later`: no quote\n";
        assert_eq!(errors_of_plan(plan, &shipped()), Vec::<String>::new());
    }
}
