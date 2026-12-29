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
    written: Lines,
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

fn digest(format: &str, contents: &Contents, written: &Lines) -> String {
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

/// The lines of each file by their number.
type Lines = BTreeMap<PathBuf, BTreeSet<usize>>;

/// What changed in the build files while a build ran.
#[derive(Default)]
struct Changes {
    lines: Lines,
    /// The files that are new or gone, or that have another number of lines, so nothing tells which line became which.
    whole: BTreeSet<PathBuf>,
}

impl Changes {
    fn between(before: &Contents, after: &Contents) -> Changes {
        let mut changes = Changes::default();
        for file in before.keys().chain(after.keys()) {
            match (before.get(file), after.get(file)) {
                (Some(old), Some(new)) if old == new => {}
                (Some(old), Some(new)) if lines(old).count() == lines(new).count() => {
                    let changed = lines(old).zip(lines(new)).enumerate().filter(|(_, (old, new))| old != new);
                    changes.lines.insert(file.clone(), changed.map(|(number, _)| number).collect());
                }
                _ => drop(changes.whole.insert(file.clone())),
            }
        }
        changes
    }

    fn are_all_in(&self, known: &Lines) -> bool {
        self.whole.is_empty() && self.lines.iter().all(|(file, lines)| known.get(file).is_some_and(|known| lines.is_subset(known)))
    }

    /// The lines of `next` that changed here too.
    fn also_in(&self, next: &Changes) -> Lines {
        let both = |(file, lines): (&PathBuf, &BTreeSet<usize>)| match self.lines.get(file) {
            Some(here) => Some((file.clone(), here & lines)),
            None => self.whole.contains(file).then(|| (file.clone(), lines.clone())),
        };
        next.lines.iter().filter_map(both).collect()
    }
}

/// The build files of a build that runs. A person can edit them at the same time, and such an edit must count. A second
/// build tells the two apart: it changes the lines of the build again, and it reads the edit of the person.
pub(crate) struct Watch<'a> {
    format: &'a str,
    folder: &'a Path,
    /// The work tree is the folder of the build, and no copy that nobody edits.
    is_shared: bool,
    /// The lines that earlier builds changed.
    known: Lines,
    /// What the build that runs now reads.
    read: Contents,
    first: Option<Changes>,
}

impl<'a> Watch<'a> {
    /// Before a build in `folder` for the work tree `tree`. `last`: the mark of the build before this one.
    pub(crate) fn start(format: &'a str, folder: &'a Path, files: &[PathBuf], tree: &Path, last: Mark) -> Result<Watch<'a>> {
        Ok(Watch { format, folder, is_shared: folder == tree, known: last.written, read: contents(folder, files)?, first: None })
    }

    /// After a build that worked: its mark, or None if the build must run once more. `files` are those of now.
    pub(crate) fn ended(&mut self, files: &[PathBuf]) -> Result<Option<Mark>> {
        let now = contents(self.folder, files)?;
        let changes = Changes::between(&self.read, &now);
        let (given, written) = match self.first.take() {
            // What a build writes into a copy does not reach the work tree.
            _ if !self.is_shared => (&self.read, changes.lines),
            None if changes.are_all_in(&self.known) => (&now, changes.lines),
            None => {
                (self.first, self.read) = (Some(changes), now);
                return Ok(None);
            }
            Some(first) => {
                // A build that gives a file other lines each time would else ask for the next one without an end.
                for file in first.whole.intersection(&changes.whole) {
                    match now.get(file) {
                        Some(bytes) => drop(self.read.insert(file.clone(), bytes.clone())),
                        None => drop(self.read.remove(file)),
                    }
                }
                (&self.read, first.also_in(&changes))
            }
        };
        Ok(Some(Mark { digest: digest(self.format, given, &written), written }))
    }
}

/// The libraries of a call, and of each one the word if another build gave its version.
pub(crate) fn told(libraries: Vec<Library>, provider: &dyn Provider, at: &Place) -> Result<Vec<Library>> {
    let Some(named) = provider.other_build(at)? else { return Ok(libraries) };
    // The JDK or an API of the build tool is that of this computer, and not of the build.
    let is_of_build = |library: &Library| library.is_library() && !library.standard && Some(library.ecosystem.as_str()) == provider.registry();
    Ok(libraries.into_iter().map(|library| if is_of_build(&library) { said(library, &named) } else { library }).collect())
}

/// The library with the word that another build gave its version, unless `named` has that version.
pub(crate) fn said(library: Library, named: &Named) -> Library {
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

    const START: &str = "#Mon\nleft=1.0\nbuild=4\n";

    fn files(tree: &Folder) -> Vec<PathBuf> {
        ["own.lock", "version.properties"].map(|name| tree.join(name)).into_iter().filter(|file| file.is_file()).collect()
    }

    fn fits(mark: &Mark, tree: &Folder) -> bool {
        mark.fits("1", &tree.0, &files(tree)).unwrap()
    }

    /// The mark after builds in `folder`, and how many ran. `write` gets the number of each build.
    fn build(folder: &Folder, tree: &Folder, last: &Mark, write: impl Fn(usize)) -> (Mark, usize) {
        let mut watch = Watch::start("1", &folder.0, &files(folder), &tree.0, last.clone()).unwrap();
        (1..)
            .find_map(|run| {
                write(run);
                watch.ended(&files(folder)).unwrap().map(|mark| (mark, run))
            })
            .unwrap()
    }

    /// A build that changes files of its folder asks for no other build, and each change of a person still counts.
    #[test]
    fn what_a_build_itself_writes_does_not_count() {
        let [own, other, copy] = &std::array::from_fn(|_| Folder::new("scratchcrew-mark"));
        [own, other, copy].iter().for_each(|tree| drop(tree.file("version.properties", START)));
        let number = |tree: &Folder, text: &str| drop(tree.file("version.properties", &format!("#{text}\nleft=1.0\nbuild={text}\n")));

        let (mark, runs) = build(own, own, &Mark::default(), |run| number(own, &run.to_string()));
        assert!(fits(&mark, own) && fits(&mark, other) && runs == 2, "a build number");
        assert!(!mark.fits("2", &own.0, &files(own)).unwrap(), "an answer in another form");
        let (mark, runs) = build(own, own, &mark, |_| number(own, "9"));
        assert!(fits(&mark, own) && runs == 1, "the lines are known");
        other.file("version.properties", "#Mon\nleft=2.0\nbuild=4\n");
        assert!(!fits(&mark, other), "a version in the same file");
        other.file("version.properties", START);
        other.file("own.lock", "left=2.0\n");
        assert!(!fits(&mark, other), "a new file");

        let (mark, _) = build(own, own, &mark, |run| drop((own.file("own.lock", "left=1.0\n"), own.file("version.properties", &"left=1.0\n".repeat(run)))));
        assert!(fits(&mark, own), "a new file, and one that grows with each build");
        own.file("own.lock", "left=1.1\n");
        assert!(!fits(&mark, own), "a change of a file that the build wrote as a whole");

        own.file("version.properties", START);
        std::fs::remove_file(own.join("own.lock")).unwrap();
        let (mark, runs) = build(copy, own, &Mark::default(), |_| drop((copy.file("own.lock", "left=1.0\n"), copy.file("version.properties", "left=1.0\n"))));
        assert!(fits(&mark, own) && runs == 1, "a build in a copy writes nothing into the work tree");
    }

    /// The last build read the edit, or the mark does not fit and asks for a new build.
    #[test]
    fn what_a_person_changes_while_a_build_runs_counts() {
        for (name, edit) in [("another version", "#Mon\nleft=2.0\nbuild=4\n"), ("a new line", "#Mon\nleft=1.0\nbuild=4\nright=1.0\n"), ("no line", "")] {
            for writes_number in [false, true] {
                for edited_in in [1, 2] {
                    let own = &Folder::new("scratchcrew-mark");
                    own.file("version.properties", START);
                    let read = std::cell::RefCell::new(String::new());
                    let (mark, _) = build(own, own, &Mark::default(), |run| {
                        let text = std::fs::read_to_string(own.join("version.properties")).unwrap();
                        read.replace(text.clone());
                        let text = if run == edited_in { edit.to_string() } else { text };
                        own.file("version.properties", &if writes_number { text.replace("build=4", "build=5").replace("#Mon", &format!("#{run}")) } else { text });
                    });
                    let (now, read) = (std::fs::read_to_string(own.join("version.properties")).unwrap(), read.into_inner());
                    let versions = |text: &str| text.lines().filter(|line| line.contains("t=")).map(String::from).collect::<Vec<_>>();
                    assert!(!fits(&mark, own) || versions(&now) == versions(&read), "{name}, in build {edited_in}, with a number: {writes_number}");
                    own.file("version.properties", "#Mon\nleft=3.0\nbuild=4\n");
                    assert!(!fits(&mark, own), "{name}: a later edit of the same line");
                }
            }
        }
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
