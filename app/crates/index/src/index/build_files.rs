//! The build files of a work folder, by the name patterns of the providers. This module owns the
//! walk that finds them. The notes of the code index use the stamp to see a change in one folder,
//! and the takeover of a list of libraries uses the digest to compare two folders.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use scratchcrew_sandbox::sandbox::absolute;
use serde_json::Value;

use super::provider::{BuildFiles, InstallNote, is_build_file};
use super::read_json;

/// Folders that the walk does not enter: build output and downloaded dependencies.
pub(super) const SKIP: [&str; 7] = ["node_modules", "build", "target", "out", "dist", "bin", "obj"];
/// The most bytes of a file in which a build tool notes what it installed.
const MOST_NOTE_BYTES: u64 = 32 * 1024 * 1024;
/// How many folders deep the walk looks for build files.
const DEPTH: u32 = 4;

/// The build files of the folder, in a fixed order.
pub(super) fn build_files(folder: &Path, patterns: &[BuildFiles]) -> Vec<PathBuf> {
    let mut walk = Walk { patterns, found: Vec::new(), installed: BTreeMap::new() };
    walk.enter(folder, "", DEPTH);
    let Walk { mut found, installed, .. } = walk;
    found.retain(|(path, below)| counts(patterns, &installed, path, below));
    found.into_iter().map(|(path, _)| path).collect()
}

/// True if one of `files`, which are paths below `folder`, is a build file of it.
pub(super) fn any_build_file<'a>(folder: &Path, patterns: &[BuildFiles], files: impl IntoIterator<Item = &'a str>) -> bool {
    let mut named = files.into_iter().filter(|file| is_build_file(patterns, file)).peekable();
    if named.peek().is_none() {
        return false;
    }
    let mut walk = Walk { patterns, found: Vec::new(), installed: BTreeMap::new() };
    walk.enter(folder, "", DEPTH);
    named.any(|file| counts(patterns, &walk.installed, &folder.join(file), file))
}

/// The folders of the packages that a build tool installed, by the file that notes them.
type Installed<'a> = BTreeMap<&'a InstallNote, Vec<PathBuf>>;

/// True if a pattern names the file, and its build tool did not install it.
fn counts(patterns: &[BuildFiles], installed: &Installed<'_>, path: &Path, below: &str) -> bool {
    let is_installed =
        |pattern: &BuildFiles| pattern.installs.as_ref().and_then(|note| installed.get(note)).is_some_and(|folders| folders.iter().any(|folder| path.starts_with(folder)));
    patterns.iter().any(|pattern| pattern.holds(below) && !is_installed(pattern))
}

struct Walk<'a> {
    patterns: &'a [BuildFiles],
    /// The files that a pattern names, each with its path below the folder of the work tree.
    found: Vec<(PathBuf, String)>,
    installed: Installed<'a>,
}

impl Walk<'_> {
    /// `below` is the path from the folder of the work tree to `folder`, with a `/` at its end.
    fn enter(&mut self, folder: &Path, below: &str, depth: u32) {
        self.note_installed(folder);
        let Ok(entries) = std::fs::read_dir(folder) else { return };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().to_string();
            // A link to a folder is not entered: it can lead out of the work tree.
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                if depth > 0 && !name.starts_with('.') && !SKIP.contains(&name.as_str()) {
                    self.enter(&entry.path(), &format!("{below}{name}/"), depth - 1);
                } else if self.patterns.iter().any(|pattern| pattern.folder() == Some(name.as_str())) {
                    self.enter(&entry.path(), &format!("{below}{name}/"), 0);
                } else {
                    self.note_installed(&entry.path());
                }
            } else if is_build_file(self.patterns, &format!("{below}{name}")) {
                self.found.push((entry.path(), format!("{below}{name}")));
            }
        }
    }

    /// Reads which packages a build tool installed from `folder`. They can lie anywhere in the work tree.
    fn note_installed(&mut self, folder: &Path) {
        let notes: BTreeSet<&InstallNote> = self.patterns.iter().filter_map(|pattern| pattern.installs.as_ref()).collect();
        for note in notes {
            let file = folder.join(&*note.file);
            let is_usual = std::fs::symlink_metadata(&file).is_ok_and(|about| about.is_file() && about.len() <= MOST_NOTE_BYTES);
            let Some(list) = is_usual.then(|| read_json::<Value>(&file)).flatten() else { continue };
            let packages = list.get(&*note.packages).and_then(Value::as_array).into_iter().flatten();
            let base = file.parent().unwrap_or(folder);
            let folders = packages.filter_map(|package| package.get(&*note.folder)?.as_str()).map(|path| absolute(&base.join(path)));
            self.installed.entry(note).or_default().extend(folders);
        }
    }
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
        let own = BuildFiles { name: "own.json".into(), not_in: vec!["packages".into()], installs: None };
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

    /// A project chooses the folder of its packages, and a package can have a place of its own.
    #[test]
    fn a_build_file_of_an_installed_package_does_not_count_wherever_it_lies() {
        let note = InstallNote { file: "tool/list.json".into(), packages: "packages".into(), folder: "at".into() };
        let patterns = [BuildFiles { installs: Some(note), ..BuildFiles::named("own.json") }, BuildFiles::named("other.json")];
        for folder in ["vendor2", "lib/php", ".hidden", "build", "."] {
            let root = Folder::new("scratchcrew-installed");
            let tree = root.join("tree");
            root.file("tree/own.json", "x");
            root.file("tree/app/own.json", "x");
            let both = || (build_stamp(&tree, &patterns), build_digest(&tree, &patterns));
            let before = both();
            let up = if folder == "." {
                ""
            } else if folder.contains('/') {
                "../../"
            } else {
                "../"
            };
            let packages = ["../acme/one".to_string(), format!("../{up}web/modules/two"), "../../../outside".to_string()];
            let list = serde_json::json!({"packages": packages.map(|at| serde_json::json!({"at": at})), "more": 1});
            root.file(&format!("tree/{folder}/tool/list.json"), &list.to_string());
            for file in [format!("{folder}/acme/one/own.json"), format!("{folder}/acme/one/sub/own.json"), "web/modules/two/own.json".into()] {
                root.file(&format!("tree/{file}"), "x");
                assert!(!any_build_file(&tree, &patterns, [file.as_str()]), "{folder}: {file}");
            }
            assert_eq!(both(), before, "{folder}: an install changes no build file");
            for file in ["web/modules/own.json", "web/modules/two/other.json"] {
                let before = both();
                root.file(&format!("tree/{file}"), "x");
                let after = both();
                assert!(before.0 != after.0 && before.1 != after.1 && any_build_file(&tree, &patterns, ["a.txt", file]), "{folder}: {file} is of the repository");
            }
            for broken in ["{", "{}", r#"{"packages": 3}"#, r#"{"packages": [{"at": 1}, {}]}"#] {
                root.file(&format!("tree/{folder}/tool/list.json"), broken);
                assert!(any_build_file(&tree, &patterns, ["web/modules/two/own.json"]), "{broken}: nothing says that it is installed");
            }
        }
    }
}
