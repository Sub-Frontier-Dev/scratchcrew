//! The answer of a build tool, saved for the calls that run no build. All work trees of a repository read it, so a
//! work tree without a build of its own can get other versions than its build files name. This module owns what
//! a list then says. A provider that takes a saved answer says in
//! [`Provider::other_build`] whether the answer fits.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use ring::digest::{Context, SHA256};
use scratchcrew_index::index::build_files::build_files;
use scratchcrew_index::index::provider::{Library, OtherBuild};
use serde::{Deserialize, Serialize};

use crate::exact::released;
use crate::registry::hex;
use crate::{Place, Provider, built_in_of};

/// The one version that the build files of a work tree name for a library, by the name in small letters.
pub(crate) type Named = BTreeMap<String, String>;

/// The build files of `tree`, and those that they name.
pub(crate) fn files_of(provider: &'static dyn Provider, tree: &Path) -> Result<Vec<PathBuf>> {
    let mut paths: Vec<PathBuf> = build_files(tree, &built_in_of(provider).patterns());
    paths.extend(provider.reads(tree)?.into_iter().filter(|path| path.is_file()));
    paths.sort();
    paths.dedup();
    Ok(paths)
}

/// A mark of the build files that a build had, saved with its answer. Another work tree with the same files fits.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Mark {
    /// Without the lines of `written`.
    digest: String,
    /// The lines that the build itself changed, such as a build number. They do not count, because else each
    /// build would ask for the next one.
    written: BTreeMap<PathBuf, BTreeSet<usize>>,
}

impl Mark {
    /// The mark of a build that changes none of `files`, such as a question to an installed Python.
    pub(crate) fn of(format: &str, root: &Path, files: &[PathBuf]) -> Result<Mark> {
        Ok(Mark { digest: digest(format, &contents(root, files)?, &BTreeMap::new()), written: BTreeMap::new() })
    }

    /// True if `files`, those of the folder `root`, are those of the build. `format`: what else decides an answer.
    pub(crate) fn fits(&self, format: &str, root: &Path, files: &[PathBuf]) -> Result<bool> {
        Ok(self.digest == digest(format, &contents(root, files)?, &self.written))
    }
}

/// The bytes of files by their path below a folder.
type Contents = BTreeMap<PathBuf, Vec<u8>>;

fn contents(root: &Path, files: &[PathBuf]) -> Result<Contents> {
    let read = |file: &PathBuf| Ok((file.strip_prefix(root).unwrap_or(file).to_path_buf(), std::fs::read(file).with_context(|| format!("cannot read {}", file.display()))?));
    files.iter().map(read).collect()
}

fn lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split(|byte| *byte == b'\n')
}

fn digest(format: &str, contents: &Contents, written: &BTreeMap<PathBuf, BTreeSet<usize>>) -> String {
    let mut digest = Context::new(&SHA256);
    let mut add = |part: &[u8]| {
        digest.update(&part.len().to_le_bytes());
        digest.update(part);
    };
    add(format.as_bytes());
    for (file, bytes) in contents {
        add(file.as_os_str().as_encoded_bytes());
        match written.get(file) {
            Some(written) => lines(bytes).enumerate().filter(|(number, _)| !written.contains(number)).for_each(|(_, line)| add(line)),
            None => add(bytes),
        }
    }
    hex(digest.finish().as_ref())
}

/// The build files in the folder of a build, read before it runs.
pub(crate) struct Before(Contents);

impl Before {
    pub(crate) fn read(folder: &Path, files: &[PathBuf]) -> Result<Before> {
        contents(folder, files).map(Before)
    }

    /// The mark of a build in `folder` that ended, for the work tree `tree`. `files` are those of now.
    pub(crate) fn ended(self, format: &str, folder: &Path, files: &[PathBuf], tree: &Path) -> Result<Mark> {
        let now = contents(folder, files)?;
        let mut written = BTreeMap::new();
        for (file, before) in &self.0 {
            let Some(after) = now.get(file).filter(|after| *after != before) else { continue };
            // With another number of lines, nothing tells which line became which. The file then counts as a whole.
            if lines(before).count() == lines(after).count() {
                let changed = lines(before).zip(lines(after)).enumerate().filter(|(_, (before, after))| before != after);
                written.insert(file.clone(), changed.map(|(number, _)| number).collect());
            }
        }
        // What a build writes into a copy of the work tree does not reach the work tree.
        let given = if folder == tree { &now } else { &self.0 };
        Ok(Mark { digest: digest(format, given, &written), written })
    }
}

/// The libraries of a call, and of each one the word if another build gave its version.
pub(crate) fn told(libraries: Vec<Library>, provider: &dyn Provider, at: &Place) -> Result<Vec<Library>> {
    let Some(named) = provider.other_build(at)? else { return Ok(libraries) };
    // The JDK or an API of the build tool is that of this computer, and not of the build.
    let is_of_build = |library: &Library| library.is_library() && !library.standard && Some(library.ecosystem.as_str()) == provider.registry();
    Ok(libraries.into_iter().map(|library| if is_of_build(&library) { said(library, &named) } else { library }).collect())
}

fn said(library: Library, named: &Named) -> Library {
    let named = named.get(&library.name.to_lowercase()).cloned();
    // The build files name the version that the library has.
    if named.as_deref() == Some(released(&library.version)) {
        return library;
    }
    Library { other_build: Some(OtherBuild { named }), ..library }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    /// A build that changes files of its folder asks for no other build, and each change of a person still counts.
    #[test]
    fn what_a_build_itself_writes_does_not_count() {
        let trees = [Folder::new("scratchcrew-mark"), Folder::new("scratchcrew-mark"), Folder::new("scratchcrew-mark")];
        let files = |tree: &Folder| ["own.lock", "version.properties"].map(|name| tree.join(name)).into_iter().filter(|file| file.is_file()).collect::<Vec<_>>();
        let fits = |mark: &Mark, tree: &Folder| mark.fits("1", &tree.0, &files(tree)).unwrap();
        let [own, other, copy] = &trees;
        let start = "#Mon\nleft=1.0\nbuild=4\n";
        trees.iter().for_each(|tree| drop(tree.file("version.properties", start)));
        let build = |folder: &Folder, tree: &Folder, writes: &[(&str, &str)]| {
            let before = Before::read(&folder.0, &files(folder)).unwrap();
            writes.iter().for_each(|(name, text)| drop(folder.file(name, text)));
            before.ended("1", &folder.0, &files(folder), &tree.0).unwrap()
        };

        let mark = build(own, own, &[("version.properties", "#Tue\nleft=1.0\nbuild=5\n")]);
        assert!(fits(&mark, own) && fits(&mark, other), "a build number");
        assert!(!mark.fits("2", &own.0, &files(own)).unwrap(), "an answer in another form");
        other.file("version.properties", "#Mon\nleft=2.0\nbuild=4\n");
        assert!(!fits(&mark, other), "a version in the same file");
        other.file("version.properties", start);
        other.file("own.lock", "left=2.0\n");
        assert!(!fits(&mark, other), "a new file");

        let mark = build(own, own, &[("own.lock", "left=1.0\n"), ("version.properties", "left=1.0\n")]);
        assert!(fits(&mark, own), "a new file and other lines of the build");
        own.file("own.lock", "left=1.1\n");
        assert!(!fits(&mark, own), "a change of a file that the build wrote as a whole");

        let mark = build(copy, own, &[("own.lock", "left=1.0\n"), ("version.properties", "left=1.0\n")]);
        own.file("version.properties", start);
        std::fs::remove_file(own.join("own.lock")).unwrap();
        assert!(fits(&mark, own), "a build in a copy writes nothing into the work tree");
    }

    #[test]
    fn a_library_of_another_build_says_so_unless_the_project_names_its_version() {
        let named = Named::from([("one".into(), "1.0".into()), ("two".into(), "2.0".into())]);
        let of = |library: Library| said(library, &named).other_build.map(|other| other.named);
        let library = |name: &str, version: &str| Library { ecosystem: "x".into(), name: name.into(), version: version.into(), ..Library::default() };
        assert_eq!(of(library("One", "1.0")), None);
        assert_eq!(of(library("One", "1.0#abc")), None, "a mark of the content is no other version");
        assert_eq!(of(library("Two", "1.0")), Some(Some("2.0".into())));
        assert_eq!(of(library("three", "1.0")), Some(None));
    }
}
