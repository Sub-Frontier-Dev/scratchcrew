//! The folder of the documentation index, next to the code index. This module owns its names.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use super::choice::Pick;
use scratchcrew_base::paths::hash;
use scratchcrew_index::index::{Catalog, project_name, related};

pub(crate) struct Layout {
    root: PathBuf,
}

/// In place of the version, for pages that are for all versions.
pub(crate) const NEWEST: &str = "newest";

/// The name of a documentation without its version. All versions share one index.
pub(crate) fn family(pick: &Pick) -> String {
    match pick {
        Pick::DevDocs { doc, .. } => project_name(&format!("devdocs-{}", doc.name())),
        Pick::Repository { url, .. } => project_name(url.trim_start_matches("https://").trim_end_matches(".git")),
        Pick::Website(url) => project_name(&format!("site-{}", url.trim_start_matches("https://").trim_end_matches('/'))),
        Pick::Archive(path) => project_name(&format!("archive-{}", path.file_stem().unwrap_or_default().to_string_lossy())),
    }
}

/// The id of a documentation: the same source in the same version has the same id in every repository.
pub(crate) fn id(pick: &Pick, version: &str) -> String {
    let version = match pick {
        Pick::DevDocs { doc, .. } => doc.describes(),
        Pick::Repository { .. } | Pick::Archive(_) | Pick::Website(_) => version,
    };
    project_name(&format!("{}-{version}", family(pick)))
}

impl Layout {
    pub(crate) fn new(cache: &Path) -> Layout {
        Layout { root: cache.join("docs") }
    }

    pub(crate) fn make(&self) -> Result<()> {
        let folder = self.root.join("repos");
        std::fs::create_dir_all(&folder).with_context(|| format!("cannot make the folder {}", folder.display()))
    }

    /// The record of the documentations of a repository with these direct libraries.
    pub(crate) fn record(&self, catalog: &Catalog) -> PathBuf {
        self.root.join("repos").join(format!("{}.json", related::key(catalog)))
    }

    /// What the agents of a repository asked for. `home` is its shared git folder.
    pub(crate) fn asked(&self, home: &Path) -> PathBuf {
        self.root.join("repos").join(format!("asked-{:016x}.json", hash(home.as_os_str().as_encoded_bytes())))
    }

    /// The file whose lock a job for one request holds.
    pub(crate) fn asked_job(&self, home: &Path, library: &str) -> PathBuf {
        let name = format!("{}\n{library}", home.display());
        self.root.join("repos").join(format!("asked-{:016x}.job", hash(name.as_bytes())))
    }

    /// The requests of all repositories.
    pub(crate) fn all_asked(&self) -> Vec<PathBuf> {
        let files = std::fs::read_dir(self.root.join("repos")).into_iter().flatten().flatten().map(|e| e.path());
        files.filter(|f| f.file_name().is_some_and(|n| n.to_string_lossy().starts_with("asked-")) && f.extension().is_some_and(|e| e == "json")).collect()
    }

    /// The ids of the documentations that are here, sorted.
    pub(crate) fn ids(&self) -> Vec<String> {
        let files = std::fs::read_dir(&self.root).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned());
        let mut ids: Vec<String> = files.filter_map(|n| n.strip_suffix(".json").map(String::from)).collect();
        ids.sort();
        ids
    }

    /// The search index of all versions of a documentation.
    pub(crate) fn folder(&self, family: &str) -> PathBuf {
        self.root.join(family)
    }

    /// What is known about it. The file is written last, so without it there is no documentation.
    pub(crate) fn about(&self, id: &str) -> PathBuf {
        self.root.join(format!("{id}.json"))
    }

    /// The answers of context7.
    pub(crate) fn context7(&self) -> PathBuf {
        self.root.join("context7")
    }

    /// The lock of a documentation in all its versions.
    pub(crate) fn lock(&self, family: &str) -> PathBuf {
        self.root.join(format!("{family}.lock"))
    }

    /// A folder for a download, which only one job uses.
    pub(crate) fn part(&self, id: &str) -> PathBuf {
        self.root.join(format!(".{id}.{}", scratchcrew_base::paths::random_hex(6)))
    }
}

/// Removes a folder when the job is done with it, also after an error.
pub(crate) struct Cleared(pub PathBuf);

impl Drop for Cleared {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("cannot remove {}: {e}", self.0.display());
        }
    }
}
