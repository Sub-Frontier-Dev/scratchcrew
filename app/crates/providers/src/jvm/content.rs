//! The version of a library whose archive a build tool has on this computer. The coordinate of a
//! release in a public repository names one content. That of a snapshot does not, and neither does that of an
//! archive which another repository gave, or which a build put into the local repository of Maven or into a folder
//! of the project.

use std::path::Path;

use anyhow::{Context, Result};
use scratchcrew_index::index::provider::Library;

use super::build::Coordinate;
use super::maven;
use crate::exact::{Exact, is_digest};
use crate::{files, registry};

/// The file in which Maven keeps the repository of each file beside it, as `name>repository=`. The
/// repository is empty for a file that a build on this computer installed.
const ORIGINS: &str = "_remote.repositories";
/// The folder of a Gradle cache with the files that Gradle downloaded. It reads a file of the local
/// repository of Maven or of a folder in its place and keeps no copy.
const DOWNLOADED: &str = "files-2.1";
/// The digits of a SHA-1.
const SHA_1: usize = 40;
/// A shorter name of a folder is no checksum: not even one of a billion starts with so many zeros.
const SHORTEST: usize = 30;

/// Gives the library of the build at `at` the version of its archive, from which its code comes.
pub(super) fn versioned(library: Library, at: &Coordinate, archive: &Path) -> Result<Library> {
    let is_public = library.public;
    of(library, at, archive, was_downloaded(archive), is_public)
}

fn was_downloaded(archive: &Path) -> bool {
    archive.components().any(|part| part.as_os_str() == DOWNLOADED) || came_from_a_repository(archive)
}

/// True for an archive that lies neither in the work tree of its build nor in a store of the build tool. A path in
/// the work tree is relative.
pub(super) fn is_beside(archive: &Path) -> Result<bool> {
    Ok(archive.is_absolute() && !was_downloaded(archive) && !archive.starts_with(maven::store()?))
}

/// As [`versioned`], for an archive that this provider downloaded from a repository, which can be a public one.
pub(super) fn downloaded(library: Library, at: &Coordinate, archive: &Path, is_public: bool) -> Result<Library> {
    of(library, at, archive, true, is_public)
}

fn of(library: Library, at: &Coordinate, archive: &Path, downloaded: bool, is_public: bool) -> Result<Library> {
    // A snapshot with a time stamp in place of the word never changes.
    let is_release = downloaded && !at.version.ends_with("-SNAPSHOT");
    if is_release && is_public {
        return Ok(library);
    }
    // No build file names the content of another archive, so another work tree with the same build files can have
    // another one.
    let Exact { version, of_tree, .. } = Exact::of_files(&at.version, &digest(archive)?, !is_release);
    Ok(Library { version, of_tree, ..library })
}

/// The SHA-1 of an archive. In the cache of Gradle it is the name of its folder, without the zeros at the start.
fn digest(archive: &Path) -> Result<String> {
    if archive.components().any(|part| part.as_os_str() == DOWNLOADED) {
        let folder = archive.parent().map(files::name).unwrap_or_default();
        let digest = format!("{folder:0>SHA_1$}");
        if folder.len() >= SHORTEST && is_digest(&digest) {
            return Ok(digest);
        }
    }
    let bytes = std::fs::read(archive).with_context(|| format!("cannot read {}", archive.display()))?;
    Ok(registry::hex(ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, &bytes).as_ref()))
}

/// True if Maven downloaded the file and no build installed it since then.
fn came_from_a_repository(archive: &Path) -> bool {
    let name = files::name(archive);
    let text = std::fs::read_to_string(archive.with_file_name(ORIGINS)).unwrap_or_default();
    let origins: Vec<&str> = text.lines().filter_map(|line| line.strip_prefix(&name)?.strip_prefix('>')).map(|origin| origin.trim_end_matches('=')).collect();
    !origins.is_empty() && origins.iter().all(|origin| !origin.is_empty())
}
