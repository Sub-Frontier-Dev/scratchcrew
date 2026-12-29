//! The digest of files, for a library whose version does not name one content: a build can patch it, and a
//! prefix, a compiler or a folder of a project can hold its own state of it. The version of such a library
//! gets its mark from this digest, in the form of [`crate::exact`].

use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::files;

/// A digest of `files` below `root`: their paths, their sizes and their content.
pub(crate) fn digest(root: &Path, files: &[PathBuf]) -> Result<String> {
    // A folder gives its files in any order.
    let mut files = files.to_vec();
    files.sort();
    let mut names = Vec::new();
    for file in &files {
        names.push(format!("{} {}\n", file.strip_prefix(root).unwrap_or(file).display(), file.metadata().map_or(0, |about| about.len())));
    }
    files::digest(&names.iter().map(String::as_str).collect::<Vec<_>>(), &files)
}

/// A digest of `state`, which names the content of `files`, and of their paths, sizes and times.
pub(super) fn digest_of_state(state: &str, files: &[PathBuf]) -> Result<String> {
    let about = |file: &PathBuf| file.metadata().map(|about| (about.len(), about.modified().ok())).ok();
    let names: Vec<String> = files.iter().map(|file| format!("{} {:?}\n", file.display(), about(file))).collect();
    files::digest(&std::iter::once(state).chain(names.iter().map(String::as_str)).collect::<Vec<_>>(), &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_digest_tells_names_places_and_borders_of_files_apart() {
        let of = |files: &[(&str, &str)]| {
            let root = scratchcrew_testing::Folder::new("scratchcrew-content");
            let paths: Vec<PathBuf> = files.iter().map(|(name, text)| root.file(name, text)).collect();
            digest(&root.0, &paths).unwrap()
        };
        let first = of(&[("a.h", "ab"), ("b.h", "c")]);
        assert_eq!(first, of(&[("a.h", "ab"), ("b.h", "c")]), "the place of the root does not count");
        assert_eq!(first, of(&[("b.h", "c"), ("a.h", "ab")]), "the order does not count");
        for other in [&[("a.h", "ab"), ("c.h", "c")][..], &[("a.h", "ab"), ("x/b.h", "c")], &[("a.h", "a"), ("b.h", "bc")], &[("a.h", "ab"), ("b.h", "d")], &[("a.h", "ab")]] {
            assert_ne!(first, of(other), "{other:?}");
        }
    }
}
