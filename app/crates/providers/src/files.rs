//! The files of a project, as the providers look for them.

use std::fs::{DirEntry, FileType};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// The depth to which most providers look for build files.
pub(crate) const DEPTH: usize = 4;

/// The folder in a build folder of CMake with the downloaded code of other projects, which can have build
/// files of each language.
pub(crate) const DEPS_OF_CMAKE: &str = "_deps";

/// The files below `root` whose name is wanted, sorted by path. Links, folders that start with a dot
/// and the folders `skip` stay out.
pub(crate) fn find(root: &Path, skip: &[&str], depth: usize, wanted: &dyn Fn(&str) -> bool) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    walk(root, skip, depth, &|entry, kind| kind.is_file() && wanted(&name(&entry.path())), &mut found)?;
    Ok(found)
}

/// Like [`find`], with the links to files whose real place lies below `home`.
pub(crate) fn find_linked(root: &Path, home: &Path, skip: &[&str], depth: usize, wanted: &dyn Fn(&str) -> bool) -> Result<Vec<PathBuf>> {
    let home = std::fs::canonicalize(home).with_context(|| format!("cannot find the folder {}", home.display()))?;
    let leads_home = |link: &Path| std::fs::canonicalize(link).is_ok_and(|target| target.starts_with(&home) && target.is_file());
    let mut found = Vec::new();
    walk(root, skip, depth, &|entry, kind| wanted(&name(&entry.path())) && (kind.is_file() || kind.is_symlink() && leads_home(&entry.path())), &mut found)?;
    Ok(found)
}

fn walk(folder: &Path, skip: &[&str], depth: usize, wanted: &dyn Fn(&DirEntry, FileType) -> bool, found: &mut Vec<PathBuf>) -> Result<()> {
    let read = || format!("cannot read the folder {}", folder.display());
    let mut entries: Vec<_> = std::fs::read_dir(folder).with_context(read)?.collect::<Result<_, _>>().with_context(read)?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let kind = entry.file_type().with_context(read)?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if kind.is_dir() && depth > 0 && !skip.contains(&name.as_ref()) && !name.starts_with('.') {
            walk(&entry.path(), skip, depth - 1, wanted, found)?;
        } else if wanted(&entry, kind) {
            found.push(entry.path());
        }
    }
    Ok(())
}

/// The entries of a folder whose name is wanted, sorted. Nothing if there is no such folder.
pub(crate) fn entries(folder: &Path, wanted: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder).into_iter().flatten().flatten().filter(|e| wanted(&e.file_name().to_string_lossy())).map(|e| e.path()).collect();
    found.sort();
    found
}

/// The name of a file or folder.
pub(crate) fn name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The text of a file of a project. Bytes that are not UTF-8 get a replacement mark.
pub(crate) fn text(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// A mark of the texts `first` and of the content of the files `paths`.
pub(crate) fn digest(first: &[&str], paths: &[PathBuf]) -> Result<String> {
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    first.iter().for_each(|text| digest.update(text.as_bytes()));
    for path in paths {
        digest.update(&std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?);
    }
    Ok(crate::registry::hex(digest.finish().as_ref()))
}

/// A TOML file of a project. One that is missing or broken counts as empty: the build tool of the
/// project reports it better, and the other files still count.
pub(crate) fn toml(path: &Path) -> toml::Table {
    text(path).ok().and_then(|t| t.parse().ok()).unwrap_or_default()
}
