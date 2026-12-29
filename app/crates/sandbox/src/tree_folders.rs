//! A folder for each work tree in `workers` or beside it, for the packages of a tool that a build of one work
//! tree must not give to another one. All rooms of a work tree have the same folder, and it goes
//! away after the work tree is gone. This module owns the names, the file that names the work
//! tree, and the end of such a folder. The module of each tool names its variables.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// The file in the folder of a work tree with the path of that work tree.
const TREE_FILE: &str = "tree";

/// The most characters of the owner in the name of the folder of its work tree.
const NAME_CHARS: usize = 16;

/// The folders of all work trees for one tool, in the folder `name` in `workers`. A tool whose folder the
/// sandbox shows at another place names the folder of the cache in place of `workers`.
pub(crate) struct TreeFolders<'a> {
    pub(crate) workers: &'a Path,
    pub(crate) name: &'static str,
}

impl TreeFolders<'_> {
    pub(crate) fn folder(&self) -> PathBuf {
        self.workers.join(self.name)
    }

    /// The folder of the work tree with this `owner` (`Room::owner`). Its name starts with the safe
    /// characters of the owner and ends with a number of the whole owner, so that it is short, a
    /// valid name of a folder, and the name of one owner only.
    pub(crate) fn of(&self, owner: &str) -> PathBuf {
        let start: String = owner.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).take(NAME_CHARS).collect();
        self.workers.join(self.name).join(format!("{start}.{:012x}", scratchcrew_base::paths::hash(owner.as_bytes()) & 0xffff_ffff_ffff))
    }

    /// Makes the folder `inside` in the folder of the work tree `work`, and removes the folders of
    /// work trees that are gone.
    pub(crate) fn prepare(&self, owner: &str, inside: &str, work: &Path) -> Result<()> {
        self.remove_gone();
        let folder = self.of(owner).join(inside);
        std::fs::create_dir_all(&folder).with_context(|| format!("cannot make {}", folder.display()))?;
        let work = work.canonicalize().unwrap_or_else(|_| work.to_path_buf());
        let (file, path) = (self.of(owner).join(TREE_FILE), work.as_os_str().as_encoded_bytes());
        // Another room reads this file at any moment, so it is never empty or half written: a new
        // file takes its place in one step. Two rooms can write at the same moment, so each one has
        // a name of its own for the new file.
        if std::fs::read(&file).is_ok_and(|written| written == path) {
            return Ok(());
        }
        let new = file.with_extension(scratchcrew_base::paths::random_hex(6));
        std::fs::write(&new, path).and_then(|()| std::fs::rename(&new, &file)).with_context(|| format!("cannot write {}", file.display()))
    }

    /// Removes the folder of each work tree that is gone. A folder without the file of its work tree
    /// stays: a room is making it at this moment. A link is no folder, as a command can put it there.
    fn remove_gone(&self) {
        let entries = std::fs::read_dir(self.workers.join(self.name)).into_iter().flatten().flatten();
        for folder in entries.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir())).map(|entry| entry.path()) {
            let Ok(work) = std::fs::read_to_string(folder.join(TREE_FILE)) else { continue };
            // Two rooms can remove the same folder at the same moment.
            if is_gone(&work)
                && let Err(e) = scratchcrew_base::shared_files::remove_tree(&folder)
                && folder.exists()
            {
                eprintln!("scratchcrew: cannot remove {}: {e:#}", folder.display());
            }
        }
    }
}

/// Copies the folder `from` with its plain files and folders to `to`. A link is left out.
pub(crate) fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    copy_or(from, to, &mut |_, e| Err(e))
}

/// Like [`copy`], but `unreadable` decides about a file or a folder that this user cannot read. If it gives no
/// error, the copy goes on without it.
pub(crate) fn copy_or(from: &Path, to: &Path, unreadable: &mut dyn FnMut(&Path, std::io::Error) -> std::io::Result<()>) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(from) {
        Ok(entries) => entries,
        Err(e) => return unreadable(from, e),
    };
    std::fs::create_dir(to)?;
    for entry in entries {
        let entry = entry?;
        let (from, kind, to) = (entry.path(), entry.file_type()?, to.join(entry.file_name()));
        if kind.is_dir() {
            copy_or(&from, &to, unreadable)?;
        } else if kind.is_file() {
            // `std::fs::copy` does not tell which of the two files its error is about.
            match std::fs::File::open(&from) {
                Ok(_) => std::fs::copy(&from, &to).map(|_| ())?,
                Err(e) => unreadable(&from, e)?,
            }
        }
    }
    Ok(())
}

/// True if the file of a work tree says that this work tree is gone. Only a full path that
/// certainly names nothing says so. A work tree that cannot be read for another reason still has
/// files that name its folder.
fn is_gone(work: &str) -> bool {
    Path::new(work).is_absolute() && matches!(std::fs::symlink_metadata(work), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    fn trees(workers: &Path) -> TreeFolders<'_> {
        TreeFolders { workers, name: "tool-trees" }
    }

    #[test]
    fn the_folder_of_a_work_tree_goes_when_the_work_tree_is_gone() {
        let root = Folder::new("scratchcrew-tree-folders");
        let workers = root.0.join("workers");
        let (stays, goes) = (root.0.join("trees/stays"), root.0.join("trees/goes"));
        for work in [&stays, &goes] {
            std::fs::create_dir_all(work).unwrap();
        }
        // The file holds the real path of the work tree, also for a path with a detour.
        trees(&workers).prepare("stays.1", "packages", &root.0.join("trees/goes/../stays")).unwrap();
        trees(&workers).prepare("goes.2", "packages", &goes).unwrap();
        std::fs::create_dir_all(trees(&workers).of("goes.2").join("packages").join("from.folder/1.0.0")).unwrap();
        assert!(trees(&workers).of("stays.1").join("packages").is_dir());
        assert_eq!(std::fs::read_to_string(trees(&workers).of("stays.1").join(TREE_FILE)).unwrap(), stays.canonicalize().unwrap().to_str().unwrap());
        // These folders stay: one that a room is making, which has no file of its work tree yet,
        // and those whose file does not name a place that is certainly gone.
        std::fs::create_dir_all(trees(&workers).of("new.3").join("packages")).unwrap();
        let file = root.file("trees/a-file", "");
        for (owner, work) in [("empty.4", ""), ("relative.5", "no/such/folder"), ("file.6", file.to_str().unwrap())] {
            std::fs::create_dir_all(trees(&workers).of(owner).join("packages")).unwrap();
            std::fs::write(trees(&workers).of(owner).join(TREE_FILE), work).unwrap();
        }
        assert!(is_gone(root.0.join("no-such").to_str().unwrap()) && !is_gone("") && !is_gone("no/such/folder") && !is_gone(file.to_str().unwrap()));
        // A path below a file gives another error than "not found".
        assert!(!is_gone(file.join("below").to_str().unwrap()));
        std::fs::remove_dir_all(&goes).unwrap();
        trees(&workers).prepare("stays.1", "packages", &stays).unwrap();
        let folder = |owner: &str| trees(&workers).of(owner).is_dir();
        assert!(!folder("goes.2"), "the folder of a work tree that is gone stays");
        assert!(["stays.1", "new.3", "empty.4", "relative.5", "file.6"].into_iter().all(folder));
        assert!(trees(&workers).of("stays.1").join("packages").is_dir());
    }

    #[test]
    fn a_second_write_leaves_no_rest_in_the_folder_of_a_work_tree() {
        let root = Folder::new("scratchcrew-tree-folders");
        let workers = root.0.join("workers");
        std::fs::create_dir_all(&workers).unwrap();
        // The folder of a work tree holds its packages and the file of its work tree, and no
        // rest of a write.
        trees(&workers).prepare("tree.f00d", "packages", &root.0).unwrap();
        trees(&workers).prepare("tree.f00d", "packages", &workers).unwrap();
        let mut held: Vec<String> = std::fs::read_dir(trees(&workers).of("tree.f00d")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        held.sort();
        assert_eq!(held, ["packages", "tree"]);
        assert_eq!(std::fs::read_to_string(trees(&workers).of("tree.f00d").join(TREE_FILE)).unwrap(), workers.canonicalize().unwrap().to_str().unwrap());
    }

    #[test]
    fn the_folder_of_a_work_tree_has_a_short_and_safe_name_of_its_own() {
        let workers = Path::new("/cache/workers");
        let name = |owner: &str| trees(workers).of(owner).file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(name("coder-1a2b3c.0123456789ab"), format!("coder-1a2b3c0123.{:012x}", scratchcrew_base::paths::hash(b"coder-1a2b3c.0123456789ab") & 0xffff_ffff_ffff));
        let long = "x".repeat(300);
        assert!(name(&long).len() == 16 + 1 + 12 && name(&long) != name(&"x".repeat(301)), "{}", name(&long));
        let odd = name(" a tree/with\u{fc} marks.f00d");
        assert!(odd.starts_with("atreewithmarksf0.") && odd.chars().all(|c| c.is_ascii_alphanumeric() || c == '.'), "{odd}");
        assert_ne!(name(" tree.f00d"), name("tree.f00d"));
    }
}
