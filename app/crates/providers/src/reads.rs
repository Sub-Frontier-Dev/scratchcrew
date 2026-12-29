//! The files of a project that decide which libraries it has and that have a free name, so no pattern of
//! `Provider::build_files` can name them. A build file names them, such as a file with versions, and each
//! provider gives them in `Provider::reads`. This module owns the rule how a text names a file of the project.
//! A new file of this kind needs no search, because a build file must change to name it.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use crate::files;

/// The endings of files that can hold versions. A build file also names code and pages, which decide no library.
const DATA: [&str; 25] = [
    "cfg",
    "cmake",
    "conf",
    "csv",
    "env",
    "gradle",
    "groovy",
    "in",
    "ini",
    "json",
    "kts",
    "list",
    "lock",
    "lockfile",
    "properties",
    "props",
    "targets",
    "toml",
    "txt",
    "version",
    "versions",
    "wrap",
    "xml",
    "yaml",
    "yml",
];
/// The longest file that is searched for names of further files.
const LONGEST: u64 = 1024 * 1024;
/// The most files of one project.
const MOST: usize = 500;

/// Files in capital letters that are for people.
const PAGES: [&str; 8] = ["AUTHORS", "CHANGELOG", "CHANGES", "CONTRIBUTORS", "COPYING", "LICENSE", "NOTICE", "README"];

/// True for the name of a file that can hold versions, by its ending. A word without one names a file such as
/// `VERSION` only in capital letters.
pub(crate) fn is_data(name: &str) -> bool {
    match name.rsplit_once('.') {
        Some((_, end)) => DATA.contains(&end.to_lowercase().as_str()),
        None => name.contains(|c: char| c.is_ascii_uppercase()) && !name.contains(|c: char| c.is_ascii_lowercase()) && !PAGES.contains(&name),
    }
}

/// The files of `tree` that the build files `from` name, and those that these files name. `named` gives the parts
/// of a text that can name a file, and `wanted` decides by the name of a file whether it counts.
pub(crate) fn named(tree: &Path, from: &[PathBuf], named: &dyn Fn(&Path, &str) -> String, wanted: &dyn Fn(&str) -> bool) -> Vec<PathBuf> {
    let mut found: BTreeSet<PathBuf> = BTreeSet::new();
    let mut todo = from.to_vec();
    while let Some(file) = todo.pop() {
        if !file.metadata().is_ok_and(|about| about.len() <= LONGEST) {
            continue;
        }
        // A file that cannot be read names no other one, and the build tool reports it better.
        let Ok(text) = files::text(&file) else { continue };
        for other in in_text(tree, &file, &named(&file, &text), wanted) {
            if found.len() < MOST && other != file && !from.contains(&other) && found.insert(other.clone()) {
                todo.push(other);
            }
        }
    }
    found.into_iter().collect()
}

/// The files of `tree` that `text` names, which stands in `file`. A path starts at the folder of the file or at
/// one above it. A variable at its start mostly stands for one of these folders.
fn in_text(tree: &Path, file: &Path, text: &str, wanted: &dyn Fn(&str) -> bool) -> BTreeSet<PathBuf> {
    static VARIABLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\$\{[^}\n]*\}|\$\([^)\n]*\)|\$\w+").expect("the pattern is valid"));
    let text = VARIABLE.replace_all(text, "/");
    let words = text.split(|c: char| c.is_whitespace() || "\"'`()<>[]{},;=|".contains(c)).map(|word| word.replace('\\', "/"));
    let words: BTreeSet<String> =
        words.map(|word| word.trim_start_matches(['/', ':']).to_string()).filter(|word| word.len() < 300 && wanted(&files::name(Path::new(word)))).collect();
    let above: Vec<&Path> = file.ancestors().skip(1).take_while(|folder| folder.starts_with(tree)).collect();
    let of = |word: &String| above.iter().filter_map(|folder| inside(tree, &folder.join(word))).find(|path| path.is_file());
    words.iter().filter_map(of).collect()
}

/// `path` without `.` and `..`, if it lies below `tree` and no hidden folder of Git is in it.
fn inside(tree: &Path, path: &Path) -> Option<PathBuf> {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                plain.pop();
            }
            Component::CurDir => {}
            part @ (Component::Normal(_) | Component::RootDir | Component::Prefix(_)) => plain.push(part),
        }
    }
    (plain != tree && plain.starts_with(tree) && !plain.components().any(|part| part.as_os_str() == ".git")).then_some(plain)
}

/// The whole text, for a build file whose language can name a file anywhere.
pub(crate) fn anywhere(_: &Path, text: &str) -> String {
    text.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn a_build_file_names_its_files_in_each_language() {
        let root = Folder::new("scratchcrew-reads");
        for (file, text) in [
            ("eng/versions.xml", ""),
            ("gradle/deps.txt", ""),
            ("VERSION", "1"),
            ("req/base.in", "-r more.in\n-c ../limits.txt\n"),
            ("req/more.in", "a==1\n"),
            ("limits.txt", ""),
            ("README.md", ""),
            ("src/code.py", ""),
            (".git/config.txt", ""),
        ] {
            root.file(file, text);
        }
        for (build_file, text, expected) in [
            ("app/a.csproj", "<Import Project=\"$(RepoRoot)eng\\versions.xml\" />", &["eng/versions.xml"][..]),
            ("app/b.csproj", "<Import Project=\"$([MSBuild]::GetPath('x'))/../eng/versions.xml\" />", &["eng/versions.xml"]),
            ("app/build.gradle.kts", "file(\"${rootDir}/gradle/deps.txt\").readLines(); rootProject.file('VERSION')", &["VERSION", "gradle/deps.txt"]),
            ("app/build.gradle", "apply from: \"$rootDir/gradle/deps.txt\"", &["gradle/deps.txt"]),
            ("req/dev.txt", "-r base.in", &["limits.txt", "req/base.in", "req/more.in"]),
            ("setup.py", "open('README.md'), open('src/code.py'), open('.git/config.txt'), open('../../etc/passwd'), open('none.txt')", &[]),
        ] {
            let file = root.file(build_file, text);
            let found: Vec<PathBuf> = expected.iter().map(|path| root.join(path)).collect();
            assert_eq!(named(&root.0, &[file], &anywhere, &is_data), found, "{build_file}");
        }
    }
}
