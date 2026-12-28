//! The version of a library whose archive a build tool has on this computer. The coordinate of a
//! release names one content. That of a snapshot does not, and neither does that of an archive which a
//! build put into the local repository of Maven or into a folder of the project.

use std::path::Path;

use anyhow::{Context, Result};
use scratchcrew_index::index::provider::Library;

use super::build::Coordinate;
use super::maven;
use crate::exact::Exact;
use crate::{files, registry};

/// The file in which Maven keeps the repository of each file beside it, as `name>repository=`. The
/// repository is empty for a file that a build on this computer installed.
const ORIGINS: &str = "_remote.repositories";
/// The folder of a Gradle cache with the files that Gradle downloaded. It reads a file of the local
/// repository of Maven or of a folder in its place and keeps no copy.
const DOWNLOADED: &str = "files-2.1";

/// Gives the library of the build at `at` the version of its archive, from which its code comes.
pub(super) fn versioned(library: Library, at: &Coordinate, archive: &Path) -> Result<Library> {
    of(library, at, archive, was_downloaded(archive))
}

fn was_downloaded(archive: &Path) -> bool {
    archive.components().any(|part| part.as_os_str() == DOWNLOADED) || came_from_a_repository(archive)
}

/// True for an archive that lies neither in the work tree of its build nor in a store of the build tool. A path in
/// the work tree is relative.
pub(super) fn is_beside(archive: &Path) -> Result<bool> {
    Ok(archive.is_absolute() && !was_downloaded(archive) && !archive.starts_with(maven::store()?))
}

/// As [`versioned`], for an archive that this provider downloaded from a repository.
pub(super) fn downloaded(library: Library, at: &Coordinate, archive: &Path) -> Result<Library> {
    of(library, at, archive, true)
}

fn of(library: Library, at: &Coordinate, archive: &Path, downloaded: bool) -> Result<Library> {
    // A snapshot with a time stamp in place of the word never changes.
    if downloaded && !at.version.ends_with("-SNAPSHOT") {
        return Ok(library);
    }
    let bytes = std::fs::read(archive).with_context(|| format!("cannot read {}", archive.display()))?;
    let content = registry::hex(ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref());
    // No build file names this content, so another work tree with the same build files can have another one.
    let Exact { version, of_tree, .. } = Exact::of_files(&at.version, &content, true);
    Ok(Library { version, of_tree, ..library })
}

/// True if Maven downloaded the file and no build installed it since then.
fn came_from_a_repository(archive: &Path) -> bool {
    let name = files::name(archive);
    let text = std::fs::read_to_string(archive.with_file_name(ORIGINS)).unwrap_or_default();
    let origins: Vec<&str> = text.lines().filter_map(|line| line.strip_prefix(&name)?.strip_prefix('>')).map(|origin| origin.trim_end_matches('=')).collect();
    !origins.is_empty() && origins.iter().all(|origin| !origin.is_empty())
}
