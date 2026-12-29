//! The files of a project that decide which libraries it has and that have a free name, so no pattern of
//! `Provider::build_files` can name them. A build file names them, such as a file with versions, and each
//! provider gives them in `Provider::reads`. This module owns the rule how a text names a file of the project.
//! A file that a build file names and that is not there counts too, as the build tool reads it when it comes.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use scratchcrew_index::index::build_files::in_ignored_folders;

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
    let (mut found, mut absent) = (BTreeSet::new(), BTreeSet::new());
    let mut todo = from.to_vec();
    while let Some(file) = todo.pop() {
        if !file.metadata().is_ok_and(|about| about.len() <= LONGEST) {
            continue;
        }
        // A file that cannot be read names no other one, and the build tool reports it better.
        let Ok(text) = files::text(&file) else { continue };
        for other in in_text(tree, &file, &named(&file, &text), wanted) {
            if !other.is_file() {
                absent.insert(other);
            } else if found.len() < MOST && other != file && !from.contains(&other) && found.insert(other.clone()) {
                todo.push(other);
            }
        }
    }
    // A build writes its own output, which would ask for a new list after each build.
    let output = in_ignored_folders(tree, absent.iter().map(PathBuf::as_path));
    found.extend(absent.into_iter().filter(|path| !output.contains(path)).take(MOST));
    found.into_iter().collect()
}

/// The files of `tree` that `text` names, which stands in `file`. A path starts at the folder of the file or at
/// one above it. A variable at its start mostly stands for one of these folders. The places before the first one
/// with a file count too, because a file that comes there is the nearer one.
fn in_text(tree: &Path, file: &Path, text: &str, wanted: &dyn Fn(&str) -> bool) -> BTreeSet<PathBuf> {
    static VARIABLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\$\{[^}\n]*\}|\$\([^)\n]*\)|\$\w+").expect("the pattern is valid"));
    let text = VARIABLE.replace_all(text, "/");
    let words = text.split(|c: char| c.is_whitespace() || "\"'`()<>[]{},;=|".contains(c)).map(|word| word.replace('\\', "/"));
    let words: BTreeSet<String> =
        words.map(|word| word.trim_start_matches(['/', ':']).to_string()).filter(|word| word.len() < 300 && wanted(&files::name(Path::new(word)))).collect();
    let above: Vec<&Path> = file.ancestors().skip(1).take_while(|folder| folder.starts_with(tree)).collect();
    let mut found = BTreeSet::new();
    for word in &words {
        let places: Vec<PathBuf> = above.iter().filter_map(|folder| inside(tree, &folder.join(word))).collect();
        let first = places.iter().position(|place| place.is_file());
        // A keyword such as `GIT_TAG` looks like the name of a file without an ending.
        if is_path(word) && (first.is_some() || word.contains(['.', '/'])) {
            found.extend(places.iter().take(first.unwrap_or(places.len())).filter(|place| !place.exists()).cloned());
        }
        found.extend(first.and_then(|first| places.into_iter().nth(first)));
    }
    found
}

/// False for a word that is no path, such as an address or a pattern of files.
fn is_path(word: &str) -> bool {
    !word.ends_with('/') && !word.contains(['*', '?', ':', '#', '@', '%', '&', '^', '~', '+', '!'])
}

/// `path` without `.` and `..`, if it lies below `tree` and no hidden folder of Git is in it.
pub(crate) fn inside(tree: &Path, path: &Path) -> Option<PathBuf> {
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
            ("setup.py", "open('README.md'), open('src/code.py'), open('.git/config.txt'), open('../../etc/passwd')", &[]),
        ] {
            let file = root.file(build_file, text);
            let found: Vec<PathBuf> = expected.iter().map(|path| root.join(path)).collect();
            let mut named = named(&root.0, &[file], &anywhere, &is_data);
            named.retain(|path| path.is_file());
            assert_eq!(named, found, "{build_file}");
        }
    }

    #[test]
    fn a_named_file_that_is_not_there_counts_in_each_place_where_it_can_come() {
        let root = Folder::new("scratchcrew-reads");
        scratchcrew_testing::git(&root.0, &["init", "-q"]).unwrap();
        root.file(".gitignore", "build/\nlocal.properties\n");
        root.file("VERSION", "1");
        root.file("app/data/list.txt", "");
        let file = root.file(
            "app/build.gradle",
            "GIT_TAG 'NONE'; file('deps.txt'); file('VERSION'); file('local.properties'); fileTree('*.txt'); uri('https://a.b/c.json'); \"$buildDir/../build/report.xml\"; file('data')",
        );
        let expected = ["VERSION", "app/VERSION", "app/deps.txt", "app/local.properties", "deps.txt", "local.properties"].map(|path| root.join(path));
        assert_eq!(named(&root.0, &[file], &anywhere, &is_data), expected);
    }
}
