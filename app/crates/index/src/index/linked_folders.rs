//! The folders that a project has as links, such as the packages of a workspace that lie next to the repository. This
//! module owns the rule which of them belong to the project: each one that a build file names. A link that no build
//! file names can lead to a disk full of data, so nobody looks into it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use scratchcrew_sandbox::sandbox::absolute;

use super::provider::glob;

/// The links to folders that no build file named so far.
#[derive(Default)]
pub(super) struct Links {
    left: BTreeSet<PathBuf>,
    /// The real folders behind the links that were given. Links in a circle end here.
    given: BTreeSet<PathBuf>,
}

impl Links {
    /// Adds those of `links` that lead to a folder.
    pub(super) fn add(&mut self, links: impl IntoIterator<Item = PathBuf>) {
        self.left.extend(links.into_iter().filter(|link| link.is_dir()));
    }

    /// Those links that one of the `texts` names, each once. A text has the folder of its file.
    pub(super) fn named<'a>(&mut self, tree: &Path, texts: impl Iterator<Item = (&'a Path, &'a str)>) -> Vec<PathBuf> {
        if self.left.is_empty() {
            return Vec::new();
        }
        let mut named = BTreeSet::new();
        for (folder, text) in texts {
            named.extend(in_text(&self.left, text, [folder, tree]));
            self.left.retain(|link| !named.contains(link));
        }
        named.into_iter().filter(|link| link.canonicalize().is_ok_and(|real| self.given.insert(real))).collect()
    }
}

/// Those of `links` that a text names by their own name, or by a path from one of the `folders`.
fn in_text(links: &BTreeSet<PathBuf>, text: &str, folders: [&Path; 2]) -> BTreeSet<PathBuf> {
    let links: Vec<(String, Vec<String>, &PathBuf)> = links.iter().filter_map(|link| Some((parts(link).pop()?, parts(link), link))).collect();
    let is_end = |c: char| c.is_whitespace() || "\"'`<>(),;=:|".contains(c);
    let is_path = |word: &&str| word.len() < 256 && (word.contains(['/', '\\', '*']) || links.iter().any(|(name, ..)| name == word));
    let mut found = BTreeSet::new();
    for word in text.split(is_end).filter(is_path).collect::<BTreeSet<_>>() {
        let word = word.replace('\\', "/");
        // A variable at the start is usually the folder of the project or of the file.
        let word = if word.starts_with('$') { word.split_once('/').map_or("", |(_, rest)| rest) } else { &word }.trim_start_matches('/');
        let paths = folders.map(|folder| parts(&absolute(&folder.join(word))));
        let is_named = |name: &str, link: &[String]| name == word || paths.iter().any(|path| leads_to(path, link));
        found.extend(links.iter().filter(|(name, link, _)| !word.is_empty() && is_named(name, link)).map(|(.., link)| (*link).clone()));
    }
    found
}

fn parts(path: &Path) -> Vec<String> {
    path.iter().map(|part| part.to_string_lossy().into_owned()).collect()
}

/// True if a path of a build file, which can have a `*`, names the folder `link` or something in it.
fn leads_to(path: &[String], link: &[String]) -> bool {
    let Some((name, below)) = link.split_first() else { return true };
    let Some((part, rest)) = path.split_first() else { return false };
    if part == "**" {
        return leads_to(rest, link) || leads_to(path, below);
    }
    // Build tools have more signs for a choice of names, such as `{a,b}` and `[ab]`.
    let is_open = part.contains(['{', '}', '[', ']', '?', '!', '$']);
    (is_open || glob(part.as_bytes(), name.as_bytes())) && leads_to(rest, below)
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn a_link_belongs_to_the_project_if_a_build_file_names_it() {
        let root = Folder::new("scratchcrew-links");
        let tree = root.join("tree");
        root.file("tree/app/x", "");
        root.file("shared/lib/x", "");
        root.file("tree/file", "");
        for link in ["packages", "app/one", "other"] {
            std::os::unix::fs::symlink(root.join("shared"), tree.join(link)).unwrap();
        }
        std::os::unix::fs::symlink(tree.join("file"), tree.join("app/file")).unwrap();
        let named = |text: &str, folder: &str| {
            let mut links = Links::default();
            links.add(["packages", "app/one", "app/file"].map(|link| tree.join(link)));
            in_text(&links.left, text, [&tree.join(folder), &tree]).iter().map(|link| link.strip_prefix(&tree).unwrap().display().to_string()).collect::<BTreeSet<_>>()
        };
        for (text, folder, link) in [
            ("\"workspaces\": [\"packages/*\"]", "", "packages"),
            ("{\"workspaces\": [\"./packages/lib\"]}", "", "packages"),
            ("use ../packages/lib", "app", "packages"),
            ("members = [\"packages\"]", "", "packages"),
            ("  - 'app/*'", "", "app/one"),
            ("  - app/{one,two}", "", "app/one"),
            ("[app/one/**]", "", "app/one"),
            ("**/lib/*.csproj", "app", "app/one"),
            ("include ':app:one'", "", "app/one"),
            ("Include=\"$(Root)\\app\\one\\x.csproj\"", "", "app/one"),
        ] {
            assert!(named(text, folder).contains(link), "{link} in {text}");
        }
        for text in ["", "packages-old/*", "app", "lib/one-more", "https://host.example/other"] {
            assert_eq!(named(text, ""), BTreeSet::new(), "{text}");
        }
        assert_eq!(named("app/*", "").len(), 1, "a link to a file is no folder");
    }

    #[test]
    fn a_folder_with_two_links_comes_once() {
        let root = Folder::new("scratchcrew-links");
        root.file("shared/x", "");
        let links = ["one", "two"].map(|link| root.join(link));
        links.iter().for_each(|link| std::os::unix::fs::symlink(root.join("shared"), link).unwrap());
        let mut left = Links::default();
        left.add(links);
        assert_eq!(left.named(&root.0, [(root.0.as_path(), "one/* two/*")].into_iter()).len(), 1);
        assert_eq!(left.named(&root.0, [(root.0.as_path(), "one/* two/*")].into_iter()).len(), 0);
    }
}
