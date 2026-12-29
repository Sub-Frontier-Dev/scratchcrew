//! The build files of a work folder, by the name patterns of the providers. This module owns the
//! walk that finds them. The notes of the code index use the stamp to see a change in one folder,
//! and the takeover of a list of libraries uses the digest to compare two folders.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use scratchcrew_sandbox::sandbox::absolute;
use serde_json::Value;

use super::provider::{BuildFiles, InstallNote, glob, is_build_file};
use super::read_json;

/// Folders of build output and downloaded dependencies. A provider that comes with scratchcrew has its
/// own list of the folders that it does not read.
pub(super) const SKIP: [&str; 7] = ["node_modules", "build", "target", "out", "dist", "bin", "obj"];
/// The most bytes of a file in which a build tool notes what it installed.
const MOST_NOTE_BYTES: u64 = 32 * 1024 * 1024;
/// How many folders deep a build file counts, if the provider does not say it.
pub(super) const DEPTH: usize = 4;

/// The build files of the folder, in a fixed order.
pub(super) fn build_files(folder: &Path, patterns: &[BuildFiles]) -> Vec<PathBuf> {
    let found = walked(folder, patterns);
    let installed = installed(&found, patterns);
    found.into_iter().filter(|(path, below)| counts(patterns, &installed, path, below)).map(|(path, _)| path).collect()
}

/// True if one of `files`, which are paths below `folder`, is a build file of it.
pub(super) fn any_build_file<'a>(folder: &Path, patterns: &[BuildFiles], files: impl IntoIterator<Item = &'a str>) -> bool {
    let mut named = files.into_iter().filter(|file| is_build_file(patterns, file)).peekable();
    if named.peek().is_none() {
        return false;
    }
    let installed = installed(&walked(folder, patterns), patterns);
    named.any(|file| counts(patterns, &installed, &folder.join(file), file))
}

/// A file that a pattern names, with its path below the folder of the work tree.
type Found = (PathBuf, String);

/// The folders of the packages that a build tool installed, by the file that notes them.
type Installed<'a> = BTreeMap<&'a InstallNote, Vec<PathBuf>>;

/// True if a pattern names the file, and its build tool did not install it.
fn counts(patterns: &[BuildFiles], installed: &Installed<'_>, path: &Path, below: &str) -> bool {
    let is_installed =
        |pattern: &BuildFiles| pattern.installs.as_ref().and_then(|note| installed.get(note)).is_some_and(|folders| folders.iter().any(|folder| path.starts_with(folder)));
    patterns.iter().any(|pattern| pattern.holds(below) && !is_installed(pattern))
}

/// Reads the folders level by level, and a level with many folders in more than one thread, because a hook
/// waits for this after each command. The files are sorted by path, as a folder gives its entries in any order.
fn walked(folder: &Path, patterns: &[BuildFiles]) -> Vec<Found> {
    let names = Names::of(patterns);
    let mut level = vec![Entered { path: folder.to_path_buf(), below: String::new(), depth: Some(0), patterns: patterns.iter().collect() }];
    let mut found = Vec::new();
    while !level.is_empty() {
        let threads = level.len().div_ceil(FOR_ONE_THREAD).min(MOST_THREADS);
        let mut parts = level.chunks(level.len().div_ceil(threads));
        let first = parts.next().unwrap_or_default();
        let read: Vec<Read<'_>> = std::thread::scope(|scope| {
            let others: Vec<_> = parts.map(|part| scope.spawn(|| read_all(part, &names))).collect();
            let first = read_all(first, &names);
            let others = others.into_iter().map(|thread| thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)));
            [first].into_iter().chain(others).collect()
        });
        level = Vec::new();
        for (files, inside) in read {
            found.extend(files);
            level.extend(inside);
        }
    }
    found.sort();
    found
}

/// The files that a pattern names in some folders, and the folders to read next.
type Read<'a> = (Vec<Found>, Vec<Entered<'a>>);

fn read_all<'a>(folders: &[Entered<'a>], names: &Names<'_>) -> Read<'a> {
    let mut read = Read::default();
    folders.iter().for_each(|folder| folder.read(names, &mut read));
    read
}

/// How many folders one thread reads before a second one is worth its start.
const FOR_ONE_THREAD: usize = 200;
const MOST_THREADS: usize = 8;

/// The file names of all patterns. A folder of build output can hold thousands of files, and most names are
/// refused here at once.
struct Names<'a> {
    whole: HashSet<&'a str>,
    /// Patterns with a `*`.
    open: Vec<&'a str>,
}

impl<'a> Names<'a> {
    fn of(patterns: &'a [BuildFiles]) -> Names<'a> {
        let (open, whole): (BTreeSet<&str>, BTreeSet<&str>) = patterns.iter().map(BuildFiles::file_name).partition(|name| name.contains('*'));
        Names { whole: whole.into_iter().collect(), open: open.into_iter().collect() }
    }

    fn hold(&self, name: &str) -> bool {
        self.whole.contains(name) || self.open.iter().any(|pattern| glob(pattern.as_bytes(), name.as_bytes()))
    }
}

struct Entered<'a> {
    path: PathBuf,
    /// The path from the folder of the work tree, with a `/` at its end.
    below: String,
    /// The number of the folders in `below`. None: only the files in the folder itself count.
    depth: Option<usize>,
    /// The patterns that can count here.
    patterns: Vec<&'a BuildFiles>,
}

impl<'a> Entered<'a> {
    fn read(&self, names: &Names<'_>, (found, inside): &mut Read<'a>) {
        let parent = self.below.trim_end_matches('/').rsplit('/').next().filter(|name| !name.is_empty());
        for entry in std::fs::read_dir(&self.path).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            // A link to a folder is not entered: it can lead out of the work tree.
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                let Some(depth) = self.depth.map(|depth| depth + 1) else { continue };
                // Only the patterns that count in the folder go on, so that a folder without one is not read.
                let patterns: Vec<&BuildFiles> = self.patterns.iter().filter(|pattern| pattern.folder() == Some(&*name) || pattern.enters(&name, depth)).copied().collect();
                if !patterns.is_empty() {
                    let goes_on = patterns.iter().any(|pattern| pattern.enters(&name, depth));
                    inside.push(Entered { path: entry.path(), below: format!("{}{name}/", self.below), depth: goes_on.then_some(depth), patterns });
                }
            } else if names.hold(&name) && self.patterns.iter().any(|pattern| pattern.names(parent, &name)) {
                found.push((entry.path(), format!("{}{name}", self.below)));
            }
        }
    }
}

/// Reads which packages a build tool installed for the projects in `found`. They can lie anywhere in the
/// work tree.
fn installed<'a>(found: &[Found], patterns: &'a [BuildFiles]) -> Installed<'a> {
    let notes: BTreeSet<&InstallNote> = patterns.iter().filter_map(|pattern| pattern.installs.as_ref()).collect();
    let mut installed = Installed::new();
    for note in notes {
        for project in found.iter().filter(|(path, _)| path.file_name().is_some_and(|name| name == &*note.manifest)).filter_map(|(path, _)| path.parent()) {
            let file = note.packages_of(project).join(&*note.file);
            let is_usual = std::fs::symlink_metadata(&file).is_ok_and(|about| about.is_file() && about.len() <= MOST_NOTE_BYTES);
            let Some(list) = is_usual.then(|| read_json::<Value>(&file)).flatten() else { continue };
            let packages = list.get(&*note.packages).and_then(Value::as_array).into_iter().flatten();
            let base = file.parent().unwrap_or(project);
            let folders = packages.filter_map(|package| package.get(&*note.folder)?.as_str()).map(|path| absolute(&base.join(path)));
            installed.entry(note).or_default().extend(folders);
        }
    }
    installed
}

/// Changes when a build file of the folder changes: the path, size and change time of each.
pub(super) fn build_stamp(folder: &Path, patterns: &[BuildFiles]) -> String {
    stamp_of(&build_files(folder, patterns))
}

/// The path, size and change time of each file.
pub(super) fn stamp_of(files: &[PathBuf]) -> String {
    let mut stamp = String::new();
    for path in files {
        if let Ok(meta) = std::fs::metadata(path) {
            let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis());
            stamp += &format!("{} {} {modified}\n", path.display(), meta.len());
        }
    }
    stamp
}

/// The most bytes of one build file that the digest reads.
const MOST_BYTES: u64 = 4 * 1024 * 1024;

/// A number for the build files of the folder: the path below the folder and the bytes of each.
/// Two work trees of a repository with the same digest have the same build files. None without a
/// pattern, and for a build file that is no plain file of a usual size: a link could lead anywhere.
pub(super) fn build_digest(folder: &Path, patterns: &[BuildFiles]) -> Option<String> {
    if patterns.is_empty() {
        return None;
    }
    let mut all = Vec::new();
    for path in build_files(folder, patterns) {
        // A file that cannot be read gives no digest, so the caller builds its own list.
        let meta = std::fs::symlink_metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > MOST_BYTES {
            return None;
        }
        let bytes = std::fs::read(&path).ok()?;
        all.extend_from_slice(path.strip_prefix(folder).ok()?.as_os_str().as_encoded_bytes());
        all.push(0);
        all.extend_from_slice(bytes.len().to_string().as_bytes());
        all.push(0);
        all.extend_from_slice(&bytes);
    }
    Some(format!("{:016x}", super::hash(&all)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn a_link_to_a_folder_is_not_entered_by_the_stamp() {
        let root = Folder::new("scratchcrew-stamp");
        std::fs::create_dir_all(root.join("work/sub")).unwrap();
        std::fs::create_dir_all(root.join("outside")).unwrap();
        std::fs::write(root.join("outside/pom.xml"), "x").unwrap();
        std::fs::write(root.join("work/sub/pom.xml"), "x").unwrap();
        std::os::unix::fs::symlink(root.join("outside"), root.join("work/link")).unwrap();
        let stamp = build_stamp(&root.join("work"), &[BuildFiles::named("pom.xml")]);
        assert!(stamp.contains("sub/pom.xml") && !stamp.contains("link"), "{stamp}");
        // A build file counts by the patterns of the providers, also one of a tool that scratchcrew does
        // not know itself, and a file of no pattern does not count.
        std::fs::write(root.join("work/sub/app-1.0.rockspec"), "x").unwrap();
        std::fs::write(root.join("work/sub/Cargo.toml"), "x").unwrap();
        let stamp = build_stamp(&root.join("work"), &[BuildFiles::named("*.rockspec")]);
        assert!(stamp.contains("app-1.0.rockspec") && !stamp.contains("Cargo.toml") && !stamp.contains("pom.xml"), "{stamp}");
    }

    /// A build tool can keep its settings in a folder whose name starts with a dot.
    #[test]
    fn a_hidden_folder_counts_only_if_a_pattern_names_it() {
        let root = Folder::new("scratchcrew-hidden");
        let patterns = [".tool/settings*.toml", "pom.xml"].map(BuildFiles::named);
        let both = || (build_stamp(&root.0, &patterns), build_digest(&root.0, &patterns));
        for (file, counts) in [
            (".tool/settings.toml", true),
            ("sub/.tool/settings-2.toml", true),
            (".tool/other.toml", false),
            (".tool/sub/settings.toml", false),
            (".tool/sub/pom.xml", false),
            (".other/settings.toml", false),
            (".other/pom.xml", false),
            ("settings.toml", false),
        ] {
            let before = both();
            root.file(file, "x");
            let after = both();
            assert_eq!((before.0 != after.0, before.1 != after.1), (counts, counts), "{file}");
        }
    }

    #[test]
    fn two_folders_with_the_same_build_files_have_the_same_digest() {
        let root = scratchcrew_testing::Folder::new("scratchcrew-digest");
        let patterns = [BuildFiles::named("pom.xml")];
        for name in ["one", "two"] {
            std::fs::create_dir_all(root.0.join(name).join("sub")).unwrap();
            std::fs::write(root.0.join(name).join("sub/pom.xml"), "<a/>").unwrap();
            std::fs::write(root.0.join(name).join("code.x"), name).unwrap();
        }
        let digest = |name: &str| build_digest(&root.0.join(name), &patterns);
        let same = digest("one").expect("plain build files");
        assert_eq!(digest("two"), Some(same.clone()), "the folder and the other files do not count");
        assert_eq!(build_digest(&root.0.join("one"), &[]), None, "no provider names a build file");
        std::fs::write(root.0.join("two/sub/pom.xml"), "<b/>").unwrap();
        assert_ne!(digest("two"), Some(same.clone()), "other bytes");
        std::fs::write(root.0.join("two/sub/pom.xml"), "<a/>").unwrap();
        std::fs::write(root.0.join("two/pom.xml"), "<a/>").unwrap();
        assert_ne!(digest("two"), Some(same.clone()), "one more build file");
        std::fs::remove_file(root.0.join("two/pom.xml")).unwrap();
        std::fs::rename(root.0.join("two/sub"), root.0.join("two/other")).unwrap();
        assert_ne!(digest("two"), Some(same), "the same bytes at another path");
        std::fs::remove_file(root.0.join("one/sub/pom.xml")).unwrap();
        std::os::unix::fs::symlink("/dev/zero", root.0.join("one/sub/pom.xml")).unwrap();
        assert_eq!(digest("one"), None, "a link is not read");
    }

    /// A folder in which one build tool installs its packages can hold code of the repository for another.
    #[test]
    fn a_folder_that_one_pattern_leaves_out_still_counts_for_the_others() {
        // The folder of the work tree itself can lie in a folder of that name.
        let root = Folder::new("scratchcrew-not-in");
        let tree = root.join("packages/tree");
        let own = BuildFiles { name: "own.json".into(), not_in: vec!["packages".into()], depth: DEPTH, installs: None };
        let patterns = [own, BuildFiles::named("pom.xml")];
        std::fs::create_dir_all(tree.join("sub/packages/a/b")).unwrap();
        std::fs::write(tree.join("own.json"), "1").unwrap();
        let both = || (build_stamp(&tree, &patterns), build_digest(&tree, &patterns).unwrap());
        let before = both();
        assert!(before.0.contains("own.json"));
        for installed in ["sub/packages/own.json", "sub/packages/a/b/own.json"] {
            std::fs::write(tree.join(installed), "2").unwrap();
            assert_eq!(both(), before, "{installed}");
        }
        for code in ["sub/own.json", "sub/packages/pom.xml", "sub/packages/a/b/pom.xml"] {
            let before = both();
            std::fs::write(tree.join(code), "3").unwrap();
            let now = both();
            assert!(now.0 != before.0 && now.1 != before.1, "{code}");
        }
    }

    /// The search in the folders and the rule for one path answer the same question.
    #[test]
    fn a_build_file_counts_in_the_folders_that_its_provider_reads_and_in_no_other() {
        let patterns = [
            BuildFiles { name: "own.json".into(), not_in: vec!["out".into(), "packages".into()], depth: 4, installs: None },
            BuildFiles { name: "*.deep".into(), not_in: vec!["bin".into()], depth: 6, installs: None },
            BuildFiles { name: ".tool/set.toml".into(), not_in: vec!["out".into()], depth: 4, installs: None },
            BuildFiles { name: "own/list.txt".into(), not_in: vec!["own".into()], depth: 4, installs: None },
            BuildFiles::named("other.txt"),
        ];
        for (file, counts) in [
            ("own.json", true),
            ("build/x/own.json", true),
            ("bin/x/own.json", true),
            ("out/x/own.json", false),
            ("a/packages/b/own.json", false),
            ("out/x/a.deep", true),
            ("bin/x/a.deep", false),
            ("a/b/c/d/own.json", true),
            ("a/b/c/d/e/own.json", false),
            ("a/b/c/d/e/f/a.deep", true),
            ("a/b/c/d/e/f/g/a.deep", false),
            ("build/.tool/set.toml", true),
            ("out/.tool/set.toml", false),
            (".tool/own.json", false),
            ("a/own/list.txt", true),
            ("list.txt", false),
            ("own/x/list.txt", false),
            ("own/x/own/list.txt", false),
            (".hidden/own.json", false),
            (".hidden/x/own.json", false),
            ("a/other.txt", true),
            ("build/other.txt", false),
            ("target/other.txt", false),
        ] {
            let root = Folder::new("scratchcrew-counts");
            root.file("first.txt", "x");
            let before = build_digest(&root.0, &patterns);
            root.file(file, "x");
            assert_eq!(build_files(&root.0, &patterns), if counts { vec![root.join(file)] } else { Vec::new() }, "{file}");
            assert_eq!(build_digest(&root.0, &patterns) != before, counts, "{file}");
            assert_eq!(any_build_file(&root.0, &patterns, [file]), counts, "{file}: the rule for one path");
        }
    }

    #[test]
    fn a_level_with_more_folders_than_one_thread_reads_gives_each_build_file_in_order() {
        let root = Folder::new("scratchcrew-many");
        let mut files: Vec<PathBuf> = (0..FOR_ONE_THREAD * 3 + 1).map(|n| root.file(&format!("part{n}/sub/own.json"), "x")).collect();
        files.sort();
        assert_eq!(build_files(&root.0, &[BuildFiles::named("own.json")]), files);
    }

    /// A project chooses the folder of its packages, and a package can have a place of its own.
    #[test]
    fn a_build_file_of_an_installed_package_does_not_count_wherever_it_lies() {
        let note = InstallNote {
            manifest: "own.json".into(),
            chosen: vec!["config".into(), "packages-in".into()].into(),
            variable: "SCRATCHCREW_TEST_IS_NOT_SET".into(),
            usual: "usual".into(),
            file: "tool/list.json".into(),
            packages: "packages".into(),
            folder: "at".into(),
        };
        let not_in = ["usual", "skipped"].map(String::from).to_vec();
        let patterns = [BuildFiles { installs: Some(note), not_in, ..BuildFiles::named("own.json") }, BuildFiles::named("other.json")];
        for folder in ["usual", "vendor2", "lib/php", ".hidden/x", "build", "skipped/x/y", "a/b/c/d/e/f", ".", "app/../lib"] {
            let root = Folder::new("scratchcrew-installed");
            let tree = root.join("tree");
            let choice = if folder == "usual" { "{}".into() } else { serde_json::json!({"config": {"packages-in": folder}}).to_string() };
            root.file("tree/own.json", &choice);
            root.file("tree/app/own.json", "x");
            let both = || (build_stamp(&tree, &patterns), build_digest(&tree, &patterns));
            let before = both();
            let at = absolute(&tree.join(folder));
            let up = "../".repeat(at.strip_prefix(&tree).unwrap().components().count());
            let packages = ["../acme/one".to_string(), format!("../{up}web/modules/two"), "../../../outside".to_string()];
            let list = serde_json::json!({"packages": packages.map(|at| serde_json::json!({"at": at})), "more": 1});
            let write = |text: &str| {
                std::fs::create_dir_all(at.join("tool")).unwrap();
                std::fs::write(at.join("tool/list.json"), text).unwrap();
            };
            write(&list.to_string());
            for file in [at.join("acme/one/own.json"), at.join("acme/one/sub/own.json"), tree.join("web/modules/two/own.json")] {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(&file, "x").unwrap();
                let below = file.strip_prefix(&tree).unwrap().to_str().unwrap();
                assert!(!any_build_file(&tree, &patterns, [below]), "{folder}: {below}");
            }
            assert_eq!(both(), before, "{folder}: an install changes no build file");
            for file in ["web/modules/own.json", "web/modules/two/other.json"] {
                let before = both();
                root.file(&format!("tree/{file}"), "x");
                let after = both();
                assert!(before.0 != after.0 && before.1 != after.1 && any_build_file(&tree, &patterns, ["a.txt", file]), "{folder}: {file} is of the repository");
            }
            for broken in ["{", "{}", r#"{"packages": 3}"#, r#"{"packages": [{"at": 1}, {}]}"#] {
                write(broken);
                assert!(any_build_file(&tree, &patterns, ["web/modules/two/own.json"]), "{broken}: nothing says that it is installed");
            }
        }
    }
}
