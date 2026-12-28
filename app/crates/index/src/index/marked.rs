//! Files whose name does not say their language, such as the header `Dense` of a C++ library. The graph
//! program chooses the language by the ending of a name, so a copy holds such a file under its name with a
//! mark at the end, and beside it a link with the real name. This module owns the mark, and it takes the
//! mark out of each answer, so that an agent reads the real name only.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::Value;

use super::provider::Library;

/// The mark, before the name of the language. A `~` is in no usual ending, so no real name has it.
const MARK: &str = ".scratchcrew~";
/// The end of the name of an entry for a whole file, after the name of the file.
const WHOLE_FILE: &str = ".__file__";
/// The settings of the graph program for one folder.
pub(super) const SETTINGS: &str = ".codebase-memory.json";

#[derive(Serialize)]
struct Settings {
    extra_extensions: BTreeMap<String, String>,
}

fn is_language(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// The files of a library that a provider gave a language.
pub(super) struct Marks<'a> {
    languages: HashMap<&'a Path, &'a str>,
}

impl<'a> Marks<'a> {
    pub(super) fn of(library: &'a Library) -> Marks<'a> {
        let known = library.languages.iter().filter(|(language, _)| is_language(language));
        Marks { languages: known.flat_map(|(language, files)| files.iter().map(move |file| (file.as_path(), language.as_str()))).collect() }
    }

    pub(super) fn holds(&self, file: &Path) -> bool {
        self.languages.contains_key(file)
    }

    /// The name of `file` in the copy, if it needs a mark.
    pub(super) fn name(&self, file: &Path) -> Option<PathBuf> {
        let language = self.languages.get(file)?;
        let name = file.file_name()?.to_string_lossy();
        Some(file.with_file_name(format!("{name}{MARK}{language}")))
    }

    /// Tell the graph program in the folder of the copy which language each mark means. False if there is no mark.
    pub(super) fn write_settings(&self, copy: &Path) -> Result<bool> {
        let extra_extensions: BTreeMap<String, String> = self.languages.values().map(|language| (format!("{MARK}{language}"), (*language).to_string())).collect();
        if extra_extensions.is_empty() {
            return Ok(false);
        }
        let file = copy.join(SETTINGS);
        std::fs::write(&file, serde_json::to_string(&Settings { extra_extensions })?).with_context(|| format!("cannot write {}", file.display()))?;
        Ok(true)
    }
}

/// `text` with the real names of the files.
fn real_names(text: &str) -> Cow<'_, str> {
    if !text.contains(MARK) {
        return Cow::Borrowed(text);
    }
    let mut parts = text.split(MARK);
    let mut real = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let rest = part.trim_start_matches(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit());
        // Without the mark, the program does not know the name of this entry. The name before it is that of
        // the entry with the text of the same file.
        real.push_str(rest.strip_prefix(WHOLE_FILE).unwrap_or(rest));
    }
    Cow::Owned(real)
}

/// An answer of the graph program with the real names of the files.
pub(super) fn cut(answer: Value) -> Value {
    match answer {
        Value::String(text) => Value::String(real_names(&text).into_owned()),
        Value::Array(items) => Value::Array(items.into_iter().map(cut).collect()),
        Value::Object(fields) => Value::Object(fields.into_iter().map(|(name, value)| (real_names(&name).into_owned(), cut(value))).collect()),
        other @ (Value::Null | Value::Bool(_) | Value::Number(_)) => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_answer_has_the_real_names_wherever_a_file_stands() {
        let text =
            "results: 2\n  lib.Eigen.Dense.scratchcrew~cpp.__file__ File Eigen/Dense.scratchcrew~cpp - 0\n  f Function src/a.cpp 2-2\nfile_path: /c/optional.scratchcrew~cpp";
        let given = json!({"content": [{"type": "text", "text": text}], "structuredContent": {"files": ["Eigen/Dense.scratchcrew~cpp"], "count": 1}, "isError": false});
        let wanted = "results: 2\n  lib.Eigen.Dense File Eigen/Dense - 0\n  f Function src/a.cpp 2-2\nfile_path: /c/optional";
        assert_eq!(cut(given), json!({"content": [{"type": "text", "text": wanted}], "structuredContent": {"files": ["Eigen/Dense"], "count": 1}, "isError": false}));
        for same in ["", "a.cpp", ".scratchcrew", "~cpp"] {
            assert_eq!(real_names(same), same);
        }
    }

    #[test]
    fn a_language_that_is_no_plain_word_gives_no_mark() {
        let files = vec![PathBuf::from("x/Dense")];
        let library = |language: &str| Library { languages: BTreeMap::from([(language.to_string(), files.clone())]), ..Library::default() };
        assert_eq!(Marks::of(&library("cpp")).name(Path::new("x/Dense")), Some("x/Dense.scratchcrew~cpp".into()));
        assert_eq!(Marks::of(&library("cpp")).name(Path::new("Dense")), None);
        for odd in ["", "../x", "C++", "a b"] {
            assert!(!Marks::of(&library(odd)).holds(Path::new("x/Dense")), "{odd}");
        }
    }
}
