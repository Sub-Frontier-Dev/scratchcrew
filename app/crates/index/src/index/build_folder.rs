//! Which folders a build made. Their names are free, so a file that the build tool leaves in them tells it.
//! This module owns the rule, for the walk that finds build files and for the providers that read projects.

use std::borrow::Cow;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::provider::glob;

/// A file or folder that a build tool puts into each folder that it makes, such as `CMakeCache.txt`.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(default)]
pub struct BuildMark {
    /// Its path in the folder. The first name can have a `*`, if it is the only one.
    pub path: Cow<'static, str>,
    /// Other names that must all be next to it, if its own name is one that people use too.
    pub with: Cow<'static, [Cow<'static, str>]>,
    /// Files of a project. Next to one, the mark tells of a build in the folder of the project itself, which
    /// does not hide the project. A `*` stands for any text.
    pub unless: Cow<'static, [Cow<'static, str>]>,
}

impl BuildMark {
    /// `names` are those of the entries of `folder`.
    fn is_in(&self, folder: &Path, names: &[impl AsRef<str>]) -> bool {
        let has = |pattern: &str| match pattern.contains('*') {
            true => names.iter().any(|name| glob(pattern.as_bytes(), name.as_ref().as_bytes())),
            false => names.iter().any(|name| name.as_ref() == pattern),
        };
        let is_there = match self.path.split_once('/') {
            Some((first, _)) => has(first) && folder.join(&*self.path).exists(),
            None => has(&self.path),
        };
        is_there && self.with.iter().all(|name| has(name)) && !self.unless.iter().any(|file| has(file))
    }
}

/// True if a build made `folder`, whose entries have the `names`. It is no question for the folder of the
/// whole repository, which is one of a project in any case.
pub fn is_made(marks: &[BuildMark], folder: &Path, names: &[impl AsRef<str>]) -> bool {
    marks.iter().any(|mark| mark.is_in(folder, names))
}

/// The names of the entries of a folder. None for a folder that is not there.
pub(super) fn names(folder: &Path) -> Vec<String> {
    std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_tells_a_folder_of_a_build_from_a_project_that_was_built_in_its_own_folder() {
        let mark = |path: &'static str, unless: &'static [Cow<'static, str>]| BuildMark { path: path.into(), unless: unless.into(), ..BuildMark::default() };
        let marks = [mark("State.txt", &[Cow::Borrowed("Lists.txt"), Cow::Borrowed("*.project")]), mark("*.made.json", &[]), mark("tmp/jar/LIST", &[])];
        let folder = scratchcrew_testing::Folder::new("scratchcrew-marks");
        folder.file("tmp/jar/LIST", "x");
        let made = |names: &[&str]| is_made(&marks, &folder.0, names);
        assert!(made(&["a", "State.txt"]));
        assert!(!made(&["Lists.txt", "State.txt"]) && !made(&["own.project", "State.txt"]), "a build in the folder of the project");
        assert!(made(&["own.made.json"]) && !made(&["made.json"]));
        assert!(made(&["tmp"]) && !made(&["a"]));
        assert!(!is_made(&marks, &folder.0.join("other"), &["tmp"]), "the folder tmp alone says nothing");
        let packages = [BuildMark { path: "packages".into(), with: vec!["info".into(), "cache".into()].into(), ..BuildMark::default() }];
        assert!(is_made(&packages, &folder.0, &["cache", "info", "packages"]) && !is_made(&packages, &folder.0, &["cache", "packages"]));
        assert!(!made(&[]) && !is_made(&[], &folder.0, &["State.txt"]));
    }
}
