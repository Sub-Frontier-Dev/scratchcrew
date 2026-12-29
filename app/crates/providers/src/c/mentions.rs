//! Which files of a project a text names, such as a command that patches a library. The name of a file can hold
//! spaces, quotes and brackets, so the text does not say where a path ends. The folders of the project do: this
//! module looks for the files that are there, and the longest name counts.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::files;

/// The names in one folder by their first word.
type Names = HashMap<String, Vec<String>>;

/// The files of the project in `tree`. It reads each folder once.
pub(super) struct Files<'a> {
    tree: &'a Path,
    folders: RefCell<BTreeMap<PathBuf, Rc<Names>>>,
}

fn is_of_word(c: char) -> bool {
    c.is_alphanumeric() || "._+-@%~".contains(c)
}

fn first_word(text: &str) -> &str {
    text.split(|c| !is_of_word(c)).next().unwrap_or_default()
}

impl<'a> Files<'a> {
    pub(super) fn of(tree: &'a Path) -> Files<'a> {
        Files { tree, folders: RefCell::default() }
    }

    /// The files and folders that `text` names with their full path.
    pub(super) fn with_full_path(&self, text: &str) -> BTreeSet<PathBuf> {
        let start = format!("{}/", self.tree.display());
        self.in_each_form(text, |text| {
            let after = text.match_indices(&start).filter_map(|(at, _)| text.get(at + start.len()..));
            after.filter_map(|rest| self.named_first(self.tree, rest)).collect()
        })
    }

    /// The files that `text` names by a path from one of the `folders`, often after a variable: `${DIR}/a.h`. A
    /// word without a dot and a slash is no path.
    pub(super) fn below(&self, folders: &BTreeSet<PathBuf>, text: &str) -> BTreeSet<PathBuf> {
        self.in_each_form(text, |text| {
            let mut found = BTreeSet::new();
            let mut before = ['\0', ' '];
            for (at, c) in text.char_indices() {
                let is_start = match before[1] {
                    '/' => before[0] == '}',
                    other => !is_of_word(other),
                };
                before = [before[1], c];
                let Some(rest) = text.get(at..).filter(|_| is_start && c != '/') else { continue };
                for folder in folders {
                    let is_path = |path: &PathBuf| path.is_file() && path.strip_prefix(folder).map_or(true, |path| path.to_string_lossy().contains(['.', '/']));
                    found.extend(self.named_first(folder, rest).filter(is_path));
                }
            }
            found
        })
    }

    /// What `find` finds in the text, and in the text as a shell reads it, in which `\ ` is a space.
    fn in_each_form(&self, text: &str, find: impl Fn(&str) -> BTreeSet<PathBuf>) -> BTreeSet<PathBuf> {
        let mut found = find(text);
        if text.contains('\\') {
            found.extend(find(&text.replace('\\', "")));
        }
        found
    }

    /// The file or folder with the longest path below `folder` with which `text` starts.
    fn named_first(&self, folder: &Path, text: &str) -> Option<PathBuf> {
        if let Some(rest) = text.strip_prefix("./") {
            return self.named_first(folder, rest);
        }
        if let Some(rest) = text.strip_prefix("../") {
            return self.named_first(folder.parent().filter(|parent| parent.starts_with(self.tree))?, rest);
        }
        let names = self.names(folder);
        for name in names.get(first_word(text))? {
            let Some(rest) = text.strip_prefix(name.as_str()) else { continue };
            let path = folder.join(name);
            if let Some(below) = rest.strip_prefix('/').filter(|_| path.is_dir()) {
                let inside = self.named_first(&path, below);
                if inside.is_some() || !below.starts_with(is_of_word) {
                    return inside.or(Some(path));
                }
            } else if !rest.starts_with(is_of_word) {
                return Some(path);
            }
        }
        None
    }

    fn names(&self, folder: &Path) -> Rc<Names> {
        if let Some(known) = self.folders.borrow().get(folder) {
            return known.clone();
        }
        let mut names = Names::new();
        for path in files::entries(folder, |_| true) {
            let name = files::name(&path);
            names.entry(first_word(&name).to_string()).or_default().push(name);
        }
        names.values_mut().for_each(|names| names.sort_by_key(|name| std::cmp::Reverse(name.len())));
        let names = Rc::new(names);
        self.folders.borrow_mut().insert(folder.to_path_buf(), names.clone());
        names
    }
}
