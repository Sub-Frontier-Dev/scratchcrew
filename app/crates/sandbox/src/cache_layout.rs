//! The layout of the cache of the code index: the folders, and the files of each project, with
//! their locks. This module owns the names. The sandbox and the room of a worker name these
//! folders too, so the module stands below them and below the index. A lock file is never deleted: a job that holds an old
//! file and a job that opens a new one would then both hold "the" lock.

use std::path::{Path, PathBuf};

/// The kind of a project in the cache: a copy of a library or of a source repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Copy {
    Library,
    Source,
}

impl Copy {
    pub const fn prefix(self) -> &'static str {
        match self {
            Copy::Library => "lib-",
            Copy::Source => "src-",
        }
    }

    /// The kind of a graph project by its name, or None for the project of a repository.
    pub fn of_project(name: &str) -> Option<Copy> {
        [Copy::Library, Copy::Source].into_iter().find(|copy| name.starts_with(copy.prefix()))
    }
}

/// The folder of a provider, below the shared one, with the downloads of each package server.
pub const SERVERS: &str = "servers";

fn folder_id(folder: &Path) -> u64 {
    scratchcrew_base::paths::hash(folder.as_os_str().as_encoded_bytes())
}

#[derive(Debug, Clone)]
pub struct Layout {
    root: PathBuf,
}

impl Layout {
    pub fn new(root: &Path) -> Layout {
        Layout { root: root.to_path_buf() }
    }

    /// The copies of libraries.
    pub fn lib(&self) -> PathBuf {
        self.root.join("lib")
    }

    /// The copies and clones of source repositories.
    pub fn src(&self) -> PathBuf {
        self.root.join("src")
    }

    /// The catalogs of repositories and work trees, and the records of their sources.
    pub fn repos(&self) -> PathBuf {
        self.root.join("repos")
    }

    /// The state of jobs: locks, logs and marks.
    pub fn state(&self) -> PathBuf {
        self.root.join("state")
    }

    /// The catalog of the index of a repository or of one of its work trees.
    pub fn catalog(&self, tree: &Path) -> PathBuf {
        self.repos().join(format!("{:016x}.json", folder_id(tree)))
    }

    /// The lock of the builds of the index of one work tree.
    pub fn build_lock(&self, tree: &Path) -> PathBuf {
        self.state().join(format!("build-{:016x}.lock", folder_id(tree)))
    }

    /// The lock of a start that builds the graph of the checkout for the work trees that read it.
    pub fn graph_lock(&self, tree: &Path) -> PathBuf {
        self.state().join(format!("graph-{:016x}.lock", folder_id(tree)))
    }

    /// The lock of a start that makes the list of libraries of a repository, by its shared git folder.
    pub fn list_lock(&self, home: &Path) -> PathBuf {
        self.state().join(format!("list-{:016x}.lock", folder_id(home)))
    }

    /// The download caches of the providers.
    pub fn shared(&self) -> PathBuf {
        self.root.join("shared")
    }

    /// The folders of downloads beside `SERVERS`. An earlier version kept them without the server that gave them, so no
    /// call reads them.
    pub fn downloads_of_no_server(&self) -> Vec<PathBuf> {
        let folders = |of: &Path| std::fs::read_dir(of).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|kind| kind.is_dir())).map(|e| e.path());
        let mut found: Vec<PathBuf> = folders(&self.shared()).flat_map(|provider| folders(&provider)).filter(|folder| !folder.ends_with(SERVERS)).collect();
        found.sort();
        found
    }

    fn folder(&self, copy: Copy) -> PathBuf {
        match copy {
            Copy::Library => self.lib(),
            Copy::Source => self.src(),
        }
    }

    pub fn copy(&self, copy: Copy, name: &str) -> PathBuf {
        self.folder(copy).join(name)
    }

    /// The mark of a finished index of a project.
    pub fn done(&self, copy: Copy, name: &str) -> PathBuf {
        self.folder(copy).join(format!("{name}.done"))
    }

    /// The lock of a project, which each job on its copy holds.
    pub fn lock(&self, copy: Copy, name: &str) -> PathBuf {
        self.folder(copy).join(format!("{name}.lock"))
    }

    /// The download of a library, which its job fills while it holds the lock of the library.
    pub fn made(&self, name: &str) -> PathBuf {
        self.lib().join(format!("{name}.made"))
    }

    /// The project of a folder of the library folder: the name of a project, also for its download.
    pub fn project_of_folder(name: &str) -> &str {
        name.strip_suffix(".made").unwrap_or(name)
    }

    /// The clone of a source repository at one ref, which all folders of that ref share.
    pub fn clone(&self, base: &str) -> PathBuf {
        self.src().join(format!("{base}.clone"))
    }

    pub fn clone_id(&self, base: &str) -> PathBuf {
        self.src().join(format!("{base}.clone-id"))
    }

    pub fn clone_lock(&self, base: &str) -> PathBuf {
        self.src().join(format!("{base}.clone.lock"))
    }

    /// True if a file name in the source folder belongs to the bookkeeping, not to a project.
    pub fn is_bookkeeping(name: &str) -> bool {
        name.ends_with(".lock") || name.ends_with(".clone") || name.ends_with(".clone-id") || name.ends_with(".done")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_file_of_a_project_has_one_name() {
        let layout = Layout::new(Path::new("/c"));
        assert_eq!(layout.lock(Copy::Library, "lib-x-1"), PathBuf::from("/c/lib/lib-x-1.lock"));
        let kinds = ["lib-maven-a.b-1", "src-github.com-o-r-v1", "home-me-repo", "library"].map(Copy::of_project);
        assert_eq!(kinds, [Some(Copy::Library), Some(Copy::Source), None, None]);
        assert_eq!(layout.done(Copy::Source, "src-h-o-r-v1"), PathBuf::from("/c/src/src-h-o-r-v1.done"));
        assert_eq!(layout.clone_lock("src-h-o-r-v1"), PathBuf::from("/c/src/src-h-o-r-v1.clone.lock"));
        assert_eq!(Layout::project_of_folder("lib-x-1.made"), "lib-x-1", "a download belongs to its library");
        assert!(Layout::is_bookkeeping("src-h-o-r-v1.clone-id") && !Layout::is_bookkeeping("src-h-o-r-v1"));
        assert_eq!(layout.catalog(Path::new("/w/tree")), PathBuf::from("/c/repos/1de73aa1052c80dc.json"));
        assert_eq!(layout.build_lock(Path::new("/w/tree")), PathBuf::from("/c/state/build-1de73aa1052c80dc.lock"));
        assert_eq!(layout.list_lock(Path::new("/w/tree")), PathBuf::from("/c/state/list-1de73aa1052c80dc.lock"));
        assert_eq!(layout.graph_lock(Path::new("/w/tree")), PathBuf::from("/c/state/graph-1de73aa1052c80dc.lock"));
    }
}
