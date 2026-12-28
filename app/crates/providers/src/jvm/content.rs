//! The version of a library whose archive a build tool has on this computer. The coordinate of a
//! release names one content. That of a snapshot does not, and neither does that of an archive which a
//! build put into the local repository of Maven or into a folder of the project.

use std::path::Path;

use anyhow::{Context, Result};
use scratchcrew_index::index::provider::Library;

use super::build::Coordinate;
use crate::exact::Exact;
use crate::{files, registry};

/// The file in which Maven keeps the repository of each file beside it, as `name>repository=`. The
/// repository is empty for a file that a build on this computer installed.
const ORIGINS: &str = "_remote.repositories";
/// The folder of a Gradle cache with the files that Gradle downloaded. It reads a file of the local
/// repository of Maven or of a folder in its place and keeps no copy.
const DOWNLOADED: &str = "files-2.1";

/// The version that the author of a library gave it. The index can put a mark behind a `#`, which no
/// coordinate has.
pub(super) fn number(version: &str) -> &str {
    version.split('#').next().unwrap_or(version)
}

/// Gives the library of the build at `at` the version of its archive, from which its code comes.
pub(super) fn versioned(library: Library, at: &Coordinate, archive: &Path, tree: &Path) -> Result<Library> {
    let downloaded = archive.components().any(|part| part.as_os_str() == DOWNLOADED) || came_from_a_repository(archive);
    of(library, at, archive, tree, downloaded)
}

/// As [`versioned`], for an archive that this provider downloaded from a repository.
pub(super) fn downloaded(library: Library, at: &Coordinate, archive: &Path, tree: &Path) -> Result<Library> {
    of(library, at, archive, tree, true)
}

fn of(library: Library, at: &Coordinate, archive: &Path, tree: &Path, downloaded: bool) -> Result<Library> {
    // A snapshot with a time stamp in place of the word never changes.
    if downloaded && !at.version.ends_with("-SNAPSHOT") {
        return Ok(library);
    }
    let bytes = std::fs::read(archive).with_context(|| format!("cannot read {}", archive.display()))?;
    let content = registry::hex(ring::digest::digest(&ring::digest::SHA256, &bytes).as_ref());
    // No build file names this content, so another work tree with the same build files can have another one.
    let Exact { version, .. } = Exact::marked(&at.version, Some(&content), "", tree);
    Ok(Library { version, of_tree: true, ..library })
}

/// True if Maven downloaded the file and no build installed it since then.
fn came_from_a_repository(archive: &Path) -> bool {
    let name = files::name(archive);
    let text = std::fs::read_to_string(archive.with_file_name(ORIGINS)).unwrap_or_default();
    let origins: Vec<&str> = text.lines().filter_map(|line| line.strip_prefix(&name)?.strip_prefix('>')).map(|origin| origin.trim_end_matches('=')).collect();
    !origins.is_empty() && origins.iter().all(|origin| !origin.is_empty())
}
