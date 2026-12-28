//! The files of C and C++: which names are headers and code, and what a file includes.

use std::path::Path;

use crate::files;

/// The name endings of headers.
pub(super) const HEADERS: [&str; 10] = [".h", ".hh", ".hpp", ".hxx", ".h++", ".inl", ".ipp", ".tpp", ".tcc", ".inc"];
const CODE_CPP: [&str; 7] = [".cc", ".cpp", ".cxx", ".c++", ".C", ".cppm", ".ixx"];
/// Most files of a project include what they need in their first lines.
const LONGEST: usize = 256 * 1024;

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

/// The language that a compiler takes for a file, from its name. A header says nothing.
pub(super) fn is_cpp(name: &str) -> Option<bool> {
    match ends(name, &CODE_CPP) {
        true => Some(true),
        false => name.ends_with(".c").then_some(false),
    }
}

/// A line `#include <path>` or `#include "path"`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Include {
    pub(super) path: String,
    pub(super) quoted: bool,
}

/// What a text includes, also in a branch that the preprocessor would leave out.
pub(super) fn included(text: &str) -> Vec<Include> {
    let of = |line: &str| {
        let after = line.trim_start().strip_prefix('#')?.trim_start().strip_prefix("include")?;
        let after = after.strip_prefix("_next").unwrap_or(after).trim_start();
        let (quoted, rest) = after.strip_prefix('"').map(|rest| (true, rest)).or_else(|| after.strip_prefix('<').map(|rest| (false, rest)))?;
        let (path, _) = rest.split_once(if quoted { '"' } else { '>' })?;
        (!path.is_empty() && !path.starts_with('/')).then(|| Include { path: path.into(), quoted })
    };
    text.lines().filter_map(of).collect()
}

/// What a file includes. Nothing for a file that cannot be read.
pub(super) fn included_by(file: &Path) -> Vec<Include> {
    use std::io::Read;
    let mut bytes = Vec::new();
    match std::fs::File::open(file).and_then(|f| f.take(LONGEST as u64).read_to_end(&mut bytes)) {
        Ok(_) => included(&String::from_utf8_lossy(&bytes)),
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
        let found: Vec<_> = included(text).into_iter().map(|i| (i.path, i.quoted)).collect();
        assert_eq!(found, [("zlib.h".into(), false), ("own/a.h".into(), true), ("stdlib.h".into(), false)]);
    }

    #[test]
    fn a_name_says_the_language() {
        for (name, language) in [("a.c", Some(false)), ("a.C", Some(true)), ("a.cpp", Some(true)), ("a.h", None), ("a.hpp", None), ("a.cs", None), ("Makefile", None)] {
            assert_eq!(is_cpp(name), language, "{name}");
        }
        assert!(is_source("a.h") && is_source("a.c") && !is_source("a.cs") && !is_source("optional"));
    }
}
