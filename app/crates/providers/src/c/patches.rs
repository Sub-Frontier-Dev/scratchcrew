//! The patch files of a project. A build file or a script can apply one in many ways, and the build tool does not see
//! that it changed. So each patch file of the project counts like a build file, whoever uses it, also a new one.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::Result;

use super::{SKIP, SOURCE_DEPTH, has_name, sources};
use crate::files;

const PATCHES: [&str; 2] = ["*.patch", "*.diff"];

pub(super) fn of_project(tree: &Path) -> Result<Vec<PathBuf>> {
    files::of_project(tree, &SKIP, SOURCE_DEPTH, &|name| has_name(&PATCHES, name))
}

/// The places of the patch files, for `Library::reads`. A folder stands for its patches, so that a new one counts, but
/// not if a change of the code would count too.
pub(super) fn places(tree: &Path) -> Result<BTreeSet<PathBuf>> {
    let holds_no_code = |folder: &Path| files::entries(folder, |_| true).iter().all(|path| !path.is_dir() && !sources::is_source(&files::name(path)));
    let place = |patch: PathBuf| match patch.parent().filter(|folder| *folder != tree && holds_no_code(folder)) {
        Some(folder) => folder.to_path_buf(),
        None => patch,
    };
    Ok(of_project(tree)?.into_iter().map(place).collect())
}
