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
    /// Without the values of `written`.
    digest: String,
    /// The values that each build changes, such as a build number. They do not count, because else each build would
    /// ask for the next one.
    written: BTreeMap<PathBuf, Written>,
}

/// The values of a file that each build changes, by their number.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Written {
    values: BTreeSet<usize>,
    /// The rest of the file. With another rest, the numbers can mean other values.
    rest: String,
}

impl Mark {
    /// The mark of a build that changes none of `files`, such as a question to an installed Python.
    pub(crate) fn of(format: &str, root: &Path, files: &[PathBuf]) -> Result<Mark> {
        Ok(Mark::without(format, &contents(root, files)?, &Values::new()))
    }

    fn without(format: &str, contents: &Contents, written: &Values) -> Mark {
        let of_file = |(file, values): (&PathBuf, &BTreeSet<usize>)| {
            let rest = rest_of(contents.get(file)?, values);
            Some((file.clone(), Written { values: values.clone(), rest }))
        };
        let written: BTreeMap<_, _> = written.iter().filter(|(_, values)| !values.is_empty()).filter_map(of_file).collect();
        Mark { digest: digest(format, contents, &written), written }
    }

    /// True if `files`, those of the folder `root`, are those of the build. `format`: what else decides an answer.
    pub(crate) fn fits(&self, format: &str, root: &Path, files: &[PathBuf]) -> Result<bool> {
        Ok(self.digest == digest(format, &contents(root, files)?, &self.written))
    }

    /// The values that each build changes, in the files whose rest is still the same.
    fn still_written(self, contents: &Contents) -> Values {
        let same = |(file, written): &(PathBuf, Written)| contents.get(file).is_some_and(|bytes| rest_of(bytes, &written.values) == written.rest);
        self.written.into_iter().filter(same).map(|(file, written)| (file, written.values)).collect()
    }
}

/// The bytes of files by their path below a folder.
type Contents = BTreeMap<PathBuf, Vec<u8>>;

fn contents(root: &Path, files: &[PathBuf]) -> Result<Contents> {
    let read = |file: &PathBuf| Ok((file.strip_prefix(root).unwrap_or(file).to_path_buf(), std::fs::read(file).with_context(|| format!("cannot read {}", file.display()))?));
    files.iter().map(read).collect()
}

/// What stands between two values in the usual formats of build files. A space, a colon or a slash is part of a value,
/// so a time or the address of a library is one value.
fn is_between(byte: u8) -> bool {
    b"\n\r\"'`=,;()[]{}<>|&".contains(&byte)
}

fn values(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split(|byte| is_between(*byte))
}

fn signs(bytes: &[u8]) -> impl Iterator<Item = u8> {
    bytes.iter().copied().filter(|byte| is_between(*byte))
}

fn hash<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> String {
    let mut digest = Context::new(&SHA256);
    for part in parts {
        digest.update(&part.len().to_le_bytes());
        digest.update(part);
    }
    hex(digest.finish().as_ref())
}

/// A checksum of a file without the values with these numbers.
fn rest_of(bytes: &[u8], without: &BTreeSet<usize>) -> String {
    let signs: Vec<u8> = signs(bytes).collect();
    let kept = values(bytes).enumerate().filter(|(number, _)| !without.contains(number)).map(|(_, value)| value);
    hash(std::iter::once(signs.as_slice()).chain(kept))
}

fn digest(format: &str, contents: &Contents, written: &BTreeMap<PathBuf, Written>) -> String {
    let none = BTreeSet::new();
    let rests: Vec<_> = contents.iter().map(|(file, bytes)| (file, rest_of(bytes, written.get(file).map_or(&none, |written| &written.values)))).collect();
    let files = rests.iter().flat_map(|(file, rest)| [file.as_os_str().as_encoded_bytes(), rest.as_bytes()]);
    hash(std::iter::once(format.as_bytes()).chain(files))
}

/// Values of each file by their number.
type Values = BTreeMap<PathBuf, BTreeSet<usize>>;

/// What a run of the build tool changed in a build file.
enum Change {
    Values(BTreeSet<usize>),
    /// The file is new or gone, or it has more or fewer values, so nothing tells which value became which.
    Whole,
}

type Changes = BTreeMap<PathBuf, Change>;

fn changes(before: &Contents, after: &Contents) -> Changes {
    let of_file = |file: &PathBuf| match (before.get(file), after.get(file)) {
        (Some(old), Some(new)) if old == new => None,
        (Some(old), Some(new)) if signs(old).eq(signs(new)) => {
            Some(Change::Values(values(old).zip(values(new)).enumerate().filter(|(_, (old, new))| old != new).map(|(number, _)| number).collect()))
        }
        _ => Some(Change::Whole),
    };
    before.keys().chain(after.keys()).filter_map(|file| Some((file.clone(), of_file(file)?))).collect()
}

/// True if a file went from `two` to `next` in the way it went from `one` to `two`: it still has each value that these
/// share, and it grew by no more.
fn goes_on(one: &[u8], two: &[u8], next: &[u8]) -> bool {
    let count = |bytes| {
        let mut count = BTreeMap::new();
        values(bytes).for_each(|value| *count.entry(value).or_insert(0_usize) += 1);
        count
    };
    let grows_alike = values(next).count() + values(one).count() <= 2 * values(two).count();
    let (one, two, next) = (count(one), count(two), count(next));
    let least = |value: &[u8]| one.get(value).min(two.get(value)).copied().unwrap_or_default();
    grows_alike && one.keys().all(|value| next.get(value).copied().unwrap_or_default() >= least(value))
}

/// The build files of a build that runs. A person can edit them at the same time, and such an edit must count. A second
/// run tells the two apart: it changes the values of the build again, and it reads the edit of the person.
pub(crate) struct Watch<'a> {
    format: &'a str,
    folder: &'a Path,
    /// The build runs in a copy of the work tree, so what it writes does not reach the work tree.
    is_copy: bool,
    /// The values that each build changes, as far as they are known.
    written: Values,
    /// What the run of now reads.
    read: Contents,
    /// What the first run read and changed.
    first: Option<(Contents, Changes)>,
}

impl<'a> Watch<'a> {
    /// Before a build in `folder` for the work tree `tree`. `last`: the mark of the build before this one.
    pub(crate) fn start(format: &'a str, folder: &'a Path, files: &[PathBuf], tree: &Path, last: Mark) -> Result<Watch<'a>> {
        let read = contents(folder, files)?;
        Ok(Watch { format, folder, is_copy: folder != tree, written: last.still_written(&read), read, first: None })
    }

    /// After a run that worked: the mark of the build, or None if the build tool must run once more. `files` are those
    /// of now.
    pub(crate) fn ended(&mut self, files: &[PathBuf]) -> Result<Option<Mark>> {
        let now = contents(self.folder, files)?;
        let changes = changes(&self.read, &now);
        let is_known = |(file, change): (&PathBuf, &Change)| matches!((change, self.written.get(file)), (Change::Values(values), Some(known)) if values.is_subset(known));
        let Some((before, first)) = self.first.take() else {
            if !changes.iter().all(is_known) {
                self.written.retain(|file, _| !matches!(changes.get(file), Some(Change::Whole)));
                self.first = Some((std::mem::replace(&mut self.read, now), changes));
                return Ok(None);
            }
            return Ok(Some(Mark::without(self.format, &self.read, &self.written)));
        };
        for (file, change) in &changes {
            match (first.get(file), change) {
                (Some(Change::Values(one)), Change::Values(two)) => self.written.entry(file.clone()).or_default().extend(one & two),
                // A build that gives a file more values each time would else ask for the next one without an end.
                (Some(Change::Whole), Change::Whole) => {
                    if let (Some(one), Some(two), Some(next)) = (before.get(file), self.read.get(file), now.get(file))
                        && goes_on(one, two, next)
                    {
                        self.read.insert(file.clone(), next.clone());
                    }
                }
                // The mark holds what the last run read, so such a change asks for the next build.
                _ => {}
            }
        }
        Ok(Some(Mark::without(self.format, if self.is_copy { &before } else { &self.read }, &self.written)))
    }
}

/// The libraries of a call, and of each one the word if another build gave its version, or if the build files refuse it.
pub(crate) fn told(libraries: Vec<Library>, provider: &dyn Provider, at: &Place) -> Result<Vec<Library>> {
    let (named, refused) = (provider.other_build(at)?, provider.refused(at)?);
    // The JDK or an API of the build tool is that of this computer, and not of the build.
    let is_of_build = |library: &Library| library.is_library() && !library.standard && Some(library.ecosystem.as_str()) == provider.registry();
    let with_word = |library: Library| match &named {
        _ if !is_of_build(&library) => library,
        Some(named) => said(library, named),
        None => refused.said(library),
    };
    Ok(libraries.into_iter().map(with_word).collect())
}

/// The library with the word that another build gave its version, unless `named` has that version.
pub(crate) fn said(library: Library, named: &Named) -> Library {
    let named = named.get(&library.name.to_lowercase()).cloned();
    // The build files name the version that the library has.
    if named.as_deref() == Some(released(&library.version)) {
        return library;
    }
    Library { other_build: Some(OtherBuild { named, is_own: false }), ..library }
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
        assert!(fits(&mark, own) && runs == 1, "the values are known");
        other.file("version.properties", "#Mon\nleft=2.0\nbuild=4\n");
        assert!(!fits(&mark, other), "a version in the same file");
        other.file("version.properties", START);
        other.file("own.lock", "left=2.0\n");
        assert!(!fits(&mark, other), "a new file");

        let (mark, _) = build(own, own, &mark, |run| drop((own.file("own.lock", "left=1.0\n"), own.file("version.properties", &format!("{START}{}", "left=1.0\n".repeat(run))))));
        assert!(fits(&mark, own), "a new file, and one that grows with each build");
        own.file("own.lock", "left=1.1\n");
        assert!(!fits(&mark, own), "a change of a file that the build wrote as a whole");

        own.file("version.properties", START);
        std::fs::remove_file(own.join("own.lock")).unwrap();
        let (mark, runs) = build(copy, own, &Mark::default(), |_| drop((copy.file("own.lock", "left=1.0\n"), copy.file("version.properties", "left=1.0\n"))));
        assert!(fits(&mark, own) && runs == 2, "a build in a copy writes nothing into the work tree");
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

    /// Files that hold a version and a number of the build in one line: VERSION and NUMBER stand for them.
    const IN_ONE_LINE: [(&str, &str); 5] = [
        ("JSON", r#"{"io":"VERSION","build":NUMBER}"#),
        ("XML", "<project><io>VERSION</io><build>NUMBER</build></project>"),
        ("TOML", "app = { io = 'VERSION', build = 'NUMBER' }\n"),
        ("code", "io = lib('org.io:io:VERSION', NUMBER)\n"),
        ("a time", "io=VERSION;made=Mon Dec 29 12:00:NUMBER CET 2026"),
    ];

    fn one_line(form: &str, version: &str, number: usize) -> String {
        form.replace("VERSION", version).replace("NUMBER", &number.to_string())
    }

    #[test]
    fn a_version_beside_a_number_of_the_build_counts() {
        for (name, form) in IN_ONE_LINE {
            let [own, other] = &std::array::from_fn(|_| Folder::new("scratchcrew-mark"));
            let write = |tree: &Folder, version: &str, number: usize| drop(tree.file("version.properties", &one_line(form, version, number)));
            write(own, "2.15.0", 10);
            let (first, runs) = build(own, own, &Mark::default(), |run| write(own, "2.15.0", 10 + run));
            let (mark, again) = build(own, own, &first, |run| write(own, "2.15.0", 20 + run));
            assert_eq!((runs, again), (2, 1), "{name}: the number is known after the first build");
            write(own, "2.15.0", 40);
            write(other, "2.15.0", 7);
            assert!(fits(&mark, own) && fits(&mark, other), "{name}: only the number differs");
            for tree in [own, other] {
                write(tree, "2.15.1", 40);
                assert!(!fits(&mark, tree), "{name}: another version");
            }
            let (mark, runs) = build(own, own, &mark, |run| write(own, "2.15.1", 40 + run));
            assert!(fits(&mark, own) && !fits(&first, own) && runs == 2, "{name}: the next build read the edit");
        }
    }

    #[test]
    fn an_edit_beside_a_number_counts_while_the_build_runs() {
        for (name, form) in IN_ONE_LINE {
            for builds_before in [0, 2] {
                for edited_in in [1, 2] {
                    let own = &Folder::new("scratchcrew-mark");
                    let (version, number, read) = (std::cell::Cell::new("2.15.0"), std::cell::Cell::new(10), std::cell::Cell::new(""));
                    let run = || {
                        read.set(version.get());
                        number.set(number.get() + 1);
                    };
                    let write = || drop(own.file("version.properties", &one_line(form, version.get(), number.get())));
                    write();
                    let mut mark = Mark::default();
                    for _ in 0..builds_before {
                        mark = build(own, own, &mark, |_| (run(), write()).1).0;
                    }
                    let (mark, runs) = build(own, own, &mark, |at| {
                        run();
                        if at == edited_in {
                            version.set("2.15.1");
                        }
                        write();
                    });
                    assert_eq!(fits(&mark, own), read.get() == version.get(), "{name}: {builds_before} builds before, edited in run {edited_in} of {runs}");
                }
            }
        }
    }

    /// What a build in a copy wrote only once is no value of each build, so another work tree that has another one gets
    /// the word.
    #[test]
    fn a_build_in_a_copy_hides_no_version_of_another_work_tree() {
        let [own, other, copy] = &std::array::from_fn(|_| Folder::new("scratchcrew-mark"));
        for (name, form) in IN_ONE_LINE.into_iter().chain([("one version in a line", "io:\n  VERSION\nbuild:\n  NUMBER\n")]) {
            for writes_number in [false, true] {
                let write = |tree: &Folder, version: &str, number: usize| drop(tree.file("own.lock", &one_line(form, version, number)));
                [own, copy].iter().for_each(|tree| write(tree, "12.0.3", 10));
                let (mark, runs) = build(copy, own, &Mark::default(), |run| write(copy, "13.0.4", if writes_number { 10 + run } else { 10 }));
                assert!(fits(&mark, own) && runs == 2, "{name}: the work tree has what the build read");
                write(other, "13.0.1", 10);
                assert!(!fits(&mark, other), "{name}: another version");
                write(other, "12.0.3", 11);
                assert_eq!(fits(&mark, other), writes_number, "{name}: another number");
            }
        }
    }

    /// A build that writes more values each time runs twice, and an edit in the second run still counts.
    #[test]
    fn an_edit_of_a_file_that_grows_with_each_build_counts() {
        for (name, old, new) in
            [("another version", "io=2.15.0", "io=2.15.1"), ("a line that goes", "left=1.0\n", ""), ("a comment", "io=", "// io="), ("a new line", "io=", "right=1.0\nio=")]
        {
            for edited_in in [0, 1, 2] {
                let own = &Folder::new("scratchcrew-mark");
                let text = std::cell::RefCell::new("left=1.0\nio=2.15.0\n".to_string());
                own.file("version.properties", &text.borrow());
                let grow = |run: usize, edited_in: usize| {
                    text.borrow_mut().push_str("ran\n");
                    if run == edited_in {
                        let edited = text.borrow().replace(old, new);
                        text.replace(edited);
                    }
                    own.file("version.properties", &text.borrow());
                };
                let (mark, runs) = build(own, own, &Mark::default(), |run| grow(run, edited_in));
                assert!(runs == 2 && (edited_in != 2 || !fits(&mark, own)), "{name}, in run {edited_in}");
                let (mark, runs) = build(own, own, &mark, |run| grow(run, 0));
                assert!(fits(&mark, own) && runs == 2, "{name}: the build after the edit in run {edited_in}");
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
