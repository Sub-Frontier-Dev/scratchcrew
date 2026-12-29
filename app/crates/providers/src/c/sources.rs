//! The files of C and C++: which names are headers and code, and what a file includes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::files;

/// The name endings of headers.
pub(super) const HEADERS: [&str; 10] = [".h", ".hh", ".hpp", ".hxx", ".h++", ".inl", ".ipp", ".tpp", ".tcc", ".inc"];
const CODE_CPP: [&str; 7] = [".cc", ".cpp", ".cxx", ".c++", ".C", ".cppm", ".ixx"];
/// Most files of a project include what they need in their first lines.
const LONGEST: u64 = 256 * 1024;
/// The start of a header with its comments, which can hold a whole license.
const START: u64 = 32 * 1024;

fn ends(name: &str, endings: &[&str]) -> bool {
    endings.iter().any(|end| name.ends_with(end))
}

/// The name endings of all files with code.
pub(super) fn endings() -> impl Iterator<Item = &'static str> {
    HEADERS.into_iter().chain(CODE_CPP).chain([".c"])
}

pub(super) fn is_source(name: &str) -> bool {
    ends(name, &HEADERS) || ends(name, &CODE_CPP) || name.ends_with(".c")
}

pub(super) fn is_header(name: &str) -> bool {
    ends(name, &HEADERS)
}

/// True for a name without an ending, which many headers of C++ have, such as `optional` or `Dense`.
pub(super) fn has_no_ending(path: &Path) -> bool {
    !files::name(path).contains('.')
}

/// The files `headers` of a library for [`Library::languages`], as no name of theirs says that they are C++.
pub(super) fn cpp(headers: Vec<PathBuf>) -> BTreeMap<String, Vec<PathBuf>> {
    Some(headers).filter(|headers| !headers.is_empty()).map(|headers| ("cpp".to_string(), headers)).into_iter().collect()
}

/// True if a file without an ending is a header by its text: its first words after the comments are those
/// of the preprocessor or of C++, or its first line names the language for an editor. A license, a script and
/// a file of `make` start in another way.
pub(super) fn is_header_text(text: &str) -> bool {
    if text.lines().next().is_some_and(|line| line.contains("-*-") && line.contains("C++")) {
        return true;
    }
    let mut rest = text.trim_start();
    while let Some(after) = rest.strip_prefix("//").map(|line| line.split_once('\n')).or_else(|| rest.strip_prefix("/*").map(|block| block.split_once("*/"))) {
        let Some((_, after)) = after else { return false };
        rest = after.trim_start();
    }
    let word = |text: &str| text.trim_start().split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or_default().to_string();
    match rest.strip_prefix('#') {
        Some(line) if word(line) == "include" => !included(rest.lines().next().unwrap_or_default()).is_empty(),
        // A comment of a script can start with the words "if" and "define", after a space.
        Some(line) => ["pragma", "ifndef", "ifdef"].contains(&word(line).as_str()) || (!line.starts_with(' ') && ["if", "define"].contains(&word(line).as_str())),
        None => ["namespace", "template"].contains(&word(rest).as_str()),
    }
}

/// The headers of `files` that have no ending. One that cannot be read is none.
pub(super) fn without_ending(files: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    files.into_iter().filter(|file| has_no_ending(file) && start_of(file, START).is_ok_and(|text| is_header_text(&text))).collect()
}

/// The language that a compiler takes for a file, from its name. A header says nothing.
pub(super) fn is_cpp(name: &str) -> Option<bool> {
    match ends(name, &CODE_CPP) {
        true => Some(true),
        false => name.ends_with(".c").then_some(false),
    }
}

/// A line `#include <path>` or `#include "path"`.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Include {
    pub(super) path: String,
    pub(super) quoted: bool,
    /// `#include_next`: the file behind the one with this name that the compiler finds first.
    pub(super) is_next: bool,
}

/// What a text includes, also in a branch that the preprocessor would leave out.
pub(super) fn included(text: &str) -> Vec<Include> {
    let of = |line: &str| {
        let after = line.trim_start().strip_prefix('#')?.trim_start().strip_prefix("include")?;
        let (is_next, after) = after.strip_prefix("_next").map_or((false, after), |after| (true, after));
        let after = after.trim_start();
        let (quoted, rest) = after.strip_prefix('"').map(|rest| (true, rest)).or_else(|| after.strip_prefix('<').map(|rest| (false, rest)))?;
        let (path, _) = rest.split_once(if quoted { '"' } else { '>' })?;
        (!path.is_empty() && !path.starts_with('/')).then(|| Include { path: path.into(), quoted, is_next })
    };
    text.lines().filter_map(of).collect()
}

fn start_of(file: &Path, most: u64) -> std::io::Result<String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(file)?.take(most).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// What a file includes. Nothing for a file that cannot be read.
pub(super) fn included_by(file: &Path) -> Vec<Include> {
    match start_of(file, LONGEST) {
        Ok(text) => included(&text),
        Err(e) => {
            eprintln!("{} is not read: {e}", files::name(file));
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_form_of_an_include_line_is_read() {
        let text = "#include <zlib.h>\n  #  include \"own/a.h\" // why\n#include_next <stdlib.h>\n#include MACRO\n// include <no.h>\n#include </abs.h>\n#include <>\n#include <open\n#includes";
        let found: Vec<_> = included(text).into_iter().map(|i| (i.path, i.quoted, i.is_next)).collect();
        assert_eq!(found, [("zlib.h".into(), false, false), ("own/a.h".into(), true, false), ("stdlib.h".into(), false, true)]);
    }

    #[test]
    fn a_header_without_an_ending_is_known_by_its_text() {
        let license = "// This file is part of a library.\n//\n/* MPL * 2.0 */\n\n";
        for text in ["#include \"Core\"\n", "#ifndef A\n#define A\n", "# pragma once\n", "namespace gsl {", "template <class T> struct A;", "#if 1\n"] {
            assert!(is_header_text(text) && is_header_text(&format!("{license}{text}")), "{text}");
        }
        assert!(is_header_text("// -*- C++ -*-\nint a;\n"));
        for text in [
            "",
            "MIT License\n",
            "#!/bin/sh\n#include <a>\n",
            "# include the rules\nall:\n",
            "#include ../rules.mk\n",
            "# if you build\n",
            "# define what\n",
            "// only a comment",
            "/* open",
            "all: a.o\n",
            "templates\n",
        ] {
            assert!(!is_header_text(text), "{text}");
        }
    }

    #[test]
    fn a_name_says_the_language() {
        for (name, language) in [("a.c", Some(false)), ("a.C", Some(true)), ("a.cpp", Some(true)), ("a.h", None), ("a.hpp", None), ("a.cs", None), ("Makefile", None)] {
            assert_eq!(is_cpp(name), language, "{name}");
        }
        assert!(is_source("a.h") && is_source("a.c") && !is_source("a.cs") && !is_source("optional"));
    }
}
