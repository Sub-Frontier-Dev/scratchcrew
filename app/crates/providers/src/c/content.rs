//! The mark of a content. The index keeps one copy of each name and version for all repositories, and a
//! version of C or C++ does not name one content: a build can patch a library, and a prefix, a compiler or
//! a folder of a project can hold its own state of it. So each version here ends in such a mark.

use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::files;

/// How much of a digest a version shows.
const LENGTH: usize = 8;

/// A digest of `files` below `root`: their paths, their sizes and their content.
pub(super) fn digest(root: &Path, files: &[PathBuf]) -> Result<String> {
    let mut names = Vec::new();
    for file in files {
        names.push(format!("{} {}\n", file.strip_prefix(root).unwrap_or(file).display(), file.metadata().map_or(0, |about| about.len())));
    }
    files::digest(&names.iter().map(String::as_str).collect::<Vec<_>>(), files)
}

/// `version` with the start of the digest. A hyphen starts the mark, so the search for the documentation
/// takes it for a variant of the version and finds the tag of the version.
pub(super) fn marked(version: &str, digest: &str) -> String {
    format!("{version}-{}", digest.get(..LENGTH).unwrap_or(digest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_digest_tells_names_places_and_borders_of_files_apart() {
        let of = |files: &[(&str, &str)]| {
            let root = scratchcrew_testing::Folder::new("c-content");
            let paths: Vec<PathBuf> = files.iter().map(|(name, text)| root.file(name, text)).collect();
            digest(&root.0, &paths).unwrap()
        };
        let first = of(&[("a.h", "ab"), ("b.h", "c")]);
        assert_eq!(first, of(&[("a.h", "ab"), ("b.h", "c")]), "the place of the root does not count");
        for other in [&[("a.h", "ab"), ("c.h", "c")][..], &[("a.h", "ab"), ("x/b.h", "c")], &[("a.h", "a"), ("b.h", "bc")], &[("a.h", "ab"), ("b.h", "d")], &[("a.h", "ab")]] {
            assert_ne!(first, of(other), "{other:?}");
        }
        assert_eq!(marked("1.0", "0123456789"), "1.0-01234567");
    }
}
