//! What a list of libraries is made from besides the build files: files of the work tree that a library is
//! made from, such as a patch, and the names that the code takes from outside. This module owns the rule
//! when a list does not fit a work tree because of them, and with it when the index is built again.

use std::collections::BTreeSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use super::build_files::{SKIP, build_files, stamp_of};
use super::build_folder::{BuildMark, is_made};
use super::provider::{self, BuildFiles, Library};
use super::{Catalog, Indexer, build_allowed, enabled};

/// The most files of a folder that count.
const MOST_FILES: usize = 50_000;

/// The names that the code of a work tree takes from outside, for languages in which the code and no build
/// file names a library of the system.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Uses {
    /// No provider of the work tree has such names.
    #[default]
    None,
    Names(BTreeSet<String>),
    /// A provider failed.
    Unknown,
}

impl Uses {
    /// True if a list for these names has all libraries for the names `wanted`. Any doubt is false.
    pub(super) fn cover(&self, wanted: &Uses) -> bool {
        match (self, wanted) {
            (_, Uses::None) => true,
            (Uses::Names(own), Uses::Names(wanted)) => wanted.is_subset(own),
            (Uses::None, Uses::Names(wanted)) => wanted.is_empty(),
            (Uses::Unknown, Uses::Names(_)) | (_, Uses::Unknown) => false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MadeFrom {
    /// Files and folders below the work tree. See `Library::inputs`.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    inputs: BTreeSet<PathBuf>,
    /// Their state when the list was made.
    stamp: String,
    uses: Uses,
}

impl MadeFrom {
    pub(super) fn of(tree: &Path, libraries: &[Library], uses: Uses) -> MadeFrom {
        let inputs = libraries.iter().flat_map(|library| &library.inputs).cloned().collect();
        let mut made_from = MadeFrom { inputs, stamp: String::new(), uses };
        made_from.stamp = made_from.stamp_now(tree);
        made_from
    }

    /// The state of the inputs in the work tree of the list.
    pub(super) fn stamp_now(&self, tree: &Path) -> String {
        let mut files = Vec::new();
        for path in &self.inputs {
            walk(&tree.join(path), &mut files);
        }
        stamp_of(&files)
    }

    /// True if the inputs of the list are in `tree` as they were. A list with inputs belongs to one work tree.
    pub(super) fn inputs_are_current(&self, tree: &Path) -> bool {
        self.inputs.is_empty() || self.stamp_now(tree) == self.stamp
    }

    pub(super) fn covers(&self, uses: &Uses) -> bool {
        self.uses.cover(uses)
    }

    /// True if a change of the code can change the list.
    pub(super) fn has_uses(&self) -> bool {
        self.uses != Uses::None
    }
}

/// Adds `path`, or the files below it, in a fixed order. A link to a folder is not entered.
fn walk(path: &Path, found: &mut Vec<PathBuf>) {
    if !std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()) {
        found.push(path.to_path_buf());
        return;
    }
    let mut entries: Vec<PathBuf> = std::fs::read_dir(path).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    entries.sort();
    for entry in entries {
        if found.len() < MOST_FILES {
            walk(&entry, found);
        }
    }
}

/// The time of the last change of a file in the work tree, in nanoseconds, or 0 without a file. It is the
/// time at which the file came or changed there, which a copy with its old time does not hide. The folders
/// that a build made hold no code, by the marks of the `patterns`.
pub(super) fn last_change(tree: &Path, patterns: &[BuildFiles]) -> i64 {
    let marks: BTreeSet<&[BuildMark]> = patterns.iter().map(|pattern| pattern.marks.as_slice()).collect();
    let mut last = 0;
    let mut folders = vec![tree.to_path_buf()];
    let mut left = MOST_FILES;
    while let Some(folder) = folders.pop() {
        let entries: Vec<_> =
            std::fs::read_dir(&folder).into_iter().flatten().flatten().take(left).map(|entry| (entry.file_name().to_string_lossy().into_owned(), entry)).collect();
        let names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
        if folder != tree && marks.iter().any(|marks| is_made(marks, &folder, &names)) {
            continue;
        }
        for (name, entry) in &entries {
            left = left.saturating_sub(1);
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() && !name.starts_with('.') && !SKIP.contains(&name.as_str()) {
                folders.push(entry.path());
            } else if meta.is_file() {
                last = last.max(meta.ctime().saturating_mul(1_000_000_000).saturating_add(meta.ctime_nsec()));
            }
        }
    }
    last
}

impl Indexer {
    /// The names that the code of `tree` takes from outside, from each provider with a build file there.
    pub(super) async fn uses(&self, tree: &Path) -> Uses {
        let mut found = Uses::None;
        for program in self.providers.find().into_iter().filter(provider::Program::can_name_uses) {
            let patterns = provider::build_files(&program, &self.plain_call(&program, tree, None)).await.unwrap_or_default();
            if build_files(tree, &patterns).is_empty() {
                continue;
            }
            match provider::uses(&program, tree, &self.call(&program, tree, None).await).await {
                Ok(names) if names.is_empty() => {}
                Ok(names) => match &mut found {
                    Uses::Names(all) => all.extend(names),
                    Uses::None => found = Uses::Names(names),
                    Uses::Unknown => {}
                },
                Err(e) => {
                    tracing::debug!("provider {} does not say what the code uses: {e:#}", program.name());
                    found = Uses::Unknown;
                }
            }
        }
        found
    }

    /// True if the list of libraries of `tree` does not fit it any more, though no build file changed. A
    /// doubt is false here, because each later question would then build the index again.
    pub async fn is_outdated(&self, tree: &Path) -> bool {
        let Some(catalog) = self.catalog(tree) else { return false };
        if !catalog.made_from.inputs_are_current(tree) {
            return true;
        }
        let uses = self.uses(tree).await;
        uses != Uses::Unknown && !catalog.made_from.covers(&uses)
    }

    /// Build the index of `tree` again if one of the changed `files` is a build file or changes in another
    /// way what the libraries are, so that the next workers find the libraries of the change. The build tool
    /// runs in `tree` unless `SCRATCHCREW_BUILD=0`. Gives None if the list stays or if `SCRATCHCREW_INDEX=0`, and
    /// the error of [`Self::require`] if the graph program cannot build it.
    pub async fn after_change(self: &Arc<Self>, tree: &Path, patterns: &[BuildFiles], files: &[String]) -> Option<Result<Catalog>> {
        self.rebuild_if(tree, files.iter().any(|f| provider::is_build_file(patterns, f))).await
    }

    /// As [`Self::after_change`], for a caller that knows whether a build file changed.
    pub async fn rebuild_if(self: &Arc<Self>, tree: &Path, build_file_changed: bool) -> Option<Result<Catalog>> {
        if !enabled() || !build_file_changed && !self.is_outdated(tree).await {
            return None;
        }
        if let Err(missing) = self.require() {
            return Some(Err(missing));
        }
        let build_in = build_allowed().then_some(tree);
        Some(self.build(tree, &[], build_in).await)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    fn names(names: &[&str]) -> Uses {
        Uses::Names(names.iter().map(|name| name.to_string()).collect())
    }

    #[test]
    fn a_list_fits_only_code_that_uses_nothing_more() {
        for (own, wanted, fits) in [
            (names(&["a.h", "b.h"]), names(&["a.h"]), true),
            (names(&["a.h"]), names(&["a.h"]), true),
            (names(&["a.h"]), names(&["a.h", "b.h"]), false),
            (Uses::None, names(&["a.h"]), false),
            (names(&["a.h"]), Uses::None, true),
            (Uses::None, Uses::None, true),
            (Uses::Unknown, names(&["a.h"]), false),
            (names(&["a.h"]), Uses::Unknown, false),
            (Uses::Unknown, Uses::Unknown, false),
        ] {
            assert_eq!(own.cover(&wanted), fits, "{own:?} for {wanted:?}");
        }
    }

    #[test]
    fn a_changed_a_new_and_a_missing_input_make_a_list_old() {
        let root = Folder::new("scratchcrew-inputs");
        root.file("fixes/a.patch", "1");
        root.file("ports/x/port.json", "1");
        let library = |inputs: &[&str]| Library { inputs: inputs.iter().map(PathBuf::from).collect(), ..Library::default() };
        let list = || MadeFrom::of(&root.0, &[library(&["fixes/a.patch"]), library(&["ports"])], Uses::None);
        let mut made = list();
        assert!(made.inputs_are_current(&root.0));
        for change in ["fixes/a.patch", "ports/x/port.json", "ports/y/new"] {
            root.file(change, "changed");
            assert!(!made.inputs_are_current(&root.0), "{change}");
            made = list();
        }
        std::fs::remove_file(root.0.join("fixes/a.patch")).unwrap();
        assert!(!made.inputs_are_current(&root.0), "a file that is gone");
        assert!(MadeFrom::default().inputs_are_current(&root.0));
    }

    #[test]
    fn a_new_file_with_an_old_time_is_a_change() {
        let root = Folder::new("scratchcrew-last-change");
        root.file("src/a.c", "");
        let before = last_change(&root.0, &[]);
        assert!(before > 0 && last_change(&root.0, &[]) == before);
        std::thread::sleep(std::time::Duration::from_millis(20));
        root.file("build/x.o", "");
        assert_eq!(last_change(&root.0, &[]), before, "the output of a build is no code");
        let marked = BuildFiles { marks: vec![BuildMark { path: "State.txt".into(), ..BuildMark::default() }], ..BuildFiles::named("x") };
        let made = root.file("made-x/State.txt", "x");
        assert_eq!(last_change(&root.0, &[marked]), before, "a build made this folder");
        std::fs::remove_dir_all(made.parent().unwrap()).unwrap();
        let new = root.0.join("src/deep/b.c");
        root.file("src/deep/b.c", "");
        std::fs::File::options().write(true).open(&new).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
        assert!(last_change(&root.0, &[]) > before);
    }
}
