//! The files of a project that a downloaded library is made from, such as a patch or an archive. They are no
//! build files, so nothing else tells that such a library changed when one of them did.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::mentions::Files;
use crate::content;
use crate::files;

/// Files that name no other file. Any other one can be a script.
const NO_SCRIPT: [&str; 11] = ["patch", "diff", "zip", "tar", "gz", "tgz", "xz", "bz2", "zst", "h", "hpp"];
/// The longest script that is read for names of files.
const LONGEST: u64 = 1024 * 1024;

/// Files and folders of a project, and their state at the time of the build.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Inputs {
    /// The paths below the folder of the project.
    pub(super) paths: BTreeSet<PathBuf>,
    /// An archive outside the project. Its size and its time stand for its content.
    #[serde(default)]
    archive: Option<PathBuf>,
    /// Nobody knows which files count, so these are all. Their times stand for their content then.
    #[serde(default)]
    is_all: bool,
    pub(super) digest: String,
}

impl Inputs {
    /// `paths` with their state of now. One that is not in the project does not count.
    pub(super) fn of(tree: &Path, paths: BTreeSet<PathBuf>) -> Inputs {
        let mut inputs = Inputs { paths: Inputs::below(tree, &paths), ..Inputs::default() };
        inputs.digest = inputs.state(tree);
        inputs
    }

    /// The files of the project that commands name, such as `patch -i /project/a.patch`, and those that a
    /// script among them names.
    pub(super) fn named_in(tree: &Path, commands: &[String]) -> Inputs {
        let (files, root) = (Files::of(tree), BTreeSet::from([tree.to_path_buf()]));
        let mut found = BTreeSet::new();
        for command in commands {
            for path in files.with_full_path(command).union(&files.below(&root, command)) {
                add(&files, tree, path, &mut found);
            }
        }
        Inputs::of(tree, found)
    }

    /// These files without those for which `skip` is true for the full path.
    pub(super) fn without(self, tree: &Path, skip: impl Fn(&Path) -> bool) -> Inputs {
        Inputs::of(tree, self.paths.iter().map(|path| tree.join(path)).filter(|path| !skip(path)).collect()).with_archive(tree, self.archive)
    }

    /// These files and an archive of a download. One in the project is among the files.
    pub(super) fn with_archive(mut self, tree: &Path, archive: Option<PathBuf>) -> Inputs {
        self.archive = archive.filter(|archive| !archive.starts_with(tree));
        self.digest = self.state(tree);
        self
    }

    /// These files and those of `more`, which can also lie in a folder of these.
    pub(super) fn and(mut self, tree: &Path, more: &BTreeSet<PathBuf>) -> Inputs {
        let is_of_before = self.digest.is_empty() && !self.paths.is_empty();
        self.paths.extend(Inputs::below(tree, more));
        if !is_of_before {
            self.digest = self.state(tree);
        }
        self
    }

    /// These files and all others of the project, without its folders with the `builds`.
    pub(super) fn and_all(self, tree: &Path, builds: &[PathBuf]) -> Inputs {
        let is_own = |path: &PathBuf| !super::SKIP.contains(&files::name(path).as_str()) && !builds.iter().any(|build| build.starts_with(path));
        let all = files::entries(tree, |name| name != ".git").into_iter().filter(is_own).collect();
        Inputs { is_all: true, ..self }.and(tree, &all)
    }

    /// These files and the folder of each script among them, as a script often finds the others beside itself.
    pub(super) fn with_folders_of_scripts(self, tree: &Path) -> Inputs {
        let folders: BTreeSet<PathBuf> = self.scripts().filter_map(|script| tree.join(script).parent().map(Path::to_path_buf)).collect();
        self.and(tree, &folders)
    }

    /// The files that can name others or look for them.
    pub(super) fn scripts(&self) -> impl Iterator<Item = &PathBuf> {
        self.paths.iter().filter(|path| is_script(path))
    }

    fn below(tree: &Path, paths: &BTreeSet<PathBuf>) -> BTreeSet<PathBuf> {
        paths.iter().filter_map(|path| path.strip_prefix(tree).ok()).filter(|path| !path.as_os_str().is_empty()).map(Path::to_path_buf).collect()
    }

    /// The same files, in a state of before that nobody knows.
    pub(super) fn of_before(self) -> Inputs {
        Inputs { digest: String::new(), ..self }
    }

    /// The time of the last change of one of the files.
    pub(super) fn last_change(&self, tree: &Path) -> Option<SystemTime> {
        self.files(tree).iter().chain(&self.archive).filter_map(|file| file.metadata().ok()?.modified().ok()).max()
    }

    /// The files of the project that a call in a build file names. `folders` are those of the build files.
    pub(super) fn named_by(tree: &Path, folders: &BTreeSet<PathBuf>, call: &str) -> Inputs {
        let mut found = BTreeSet::new();
        let files = Files::of(tree);
        for path in files.below(folders, call) {
            add(&files, tree, &path, &mut found);
        }
        Inputs::of(tree, found)
    }

    /// True if the files are as they were at the time of the build.
    pub(super) fn is_current(&self, tree: &Path) -> bool {
        self.paths.is_empty() && self.archive.is_none() || self.state(tree) == self.digest
    }

    /// The files, and those in the folders.
    fn files(&self, tree: &Path) -> Vec<PathBuf> {
        let below = |path: &PathBuf| match tree.join(path) {
            folder if folder.is_dir() => files::find(&folder, &[], usize::MAX, &|_| true).unwrap_or_default(),
            file => vec![file],
        };
        self.paths.iter().flat_map(below).filter(|path| path.is_file()).collect()
    }

    /// The state of the files. One that is missing is a state too.
    fn state(&self, tree: &Path) -> String {
        let files = self.files(tree);
        let of_files = if self.is_all { content::digest_of_state("", &files) } else { content::digest(tree, &files) }.unwrap_or_else(|e| format!("{e:#}"));
        let Some(archive) = &self.archive else { return of_files };
        let about = archive.metadata().and_then(|about| Ok((about.len(), about.modified()?)));
        format!("{of_files} {} {about:?}", archive.display())
    }
}

/// Adds `path` and the files that it names, if it lies in the project.
fn add(files: &Files, tree: &Path, path: &Path, found: &mut BTreeSet<PathBuf>) {
    if path == tree || !found.insert(path.to_path_buf()) || !path.is_file() {
        return;
    }
    if is_script(path)
        && let Ok(text) = script(path)
    {
        let folders = path.parent().map(Path::to_path_buf).into_iter().chain([tree.to_path_buf()]).collect();
        for named in files.below(&folders, &text) {
            add(files, tree, &named, found);
        }
    }
}

pub(super) fn is_script(path: &Path) -> bool {
    !path.extension().is_some_and(|end| NO_SCRIPT.iter().any(|no_script| end == *no_script))
}

pub(super) fn script(path: &Path) -> Result<String> {
    let is_long = path.metadata().with_context(|| format!("cannot read {}", path.display()))?.len() > LONGEST;
    if is_long { Ok(String::new()) } else { files::text(path) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    fn shown(inputs: &Inputs) -> Vec<String> {
        inputs.paths.iter().map(|path| path.display().to_string()).collect()
    }

    #[test]
    fn a_command_names_its_files_and_a_script_names_more() {
        let root = Folder::new("c-inputs");
        let tree = &root.0.join("my [own] prö'ject");
        for (name, text) in [
            ("fixes/a.patch", "--- a/fixes/no.h\n"),
            ("fixes/no.h", ""),
            ("fixes/run.cmake", "file(COPY \"${CMAKE_CURRENT_LIST_DIR}/extra.h\" DESTINATION x)\ninclude(${ROOT}/cmake/more.cmake)\n"),
            ("fixes/extra.h", ""),
            ("cmake/more.cmake", "include(fixes/run.cmake)\n"),
            ("third/z.zip", "PK"),
            ("whole/b.h", ""),
            ("my fixes/it's [1] (ä).patch", ""),
            ("my fixes/it's", ""),
            ("my fixes/run it.sh", "patch -i '../third/my part.h'; . \"${HERE}/plain.sh\"\n"),
            ("my fixes/plain.sh", ""),
            ("third/my part.h", ""),
        ] {
            root.file(&format!("my [own] prö'ject/{name}"), text);
        }
        let at = tree.display();
        for (command, files) in [
            (format!("command=patch;-p1;<;{at}/fixes/a.patch"), &["fixes/a.patch"][..]),
            (format!("command=sh;-c;\"git apply {at}/fixes/a.patch\""), &["fixes/a.patch"]),
            (format!("command=cmake;-P;{at}/fixes/run.cmake"), &["cmake/more.cmake", "fixes/extra.h", "fixes/run.cmake"]),
            (format!("url(s)='{at}/third/z.zip'"), &["third/z.zip"]),
            (format!("command=cp;-r;{at}/whole/;."), &["whole"]),
            (format!("command=ls;{at}/;{at}/none.patch;{at}/../x;/etc/passwd"), &[]),
            (format!("command=git;apply;{at}/my fixes/it's [1] (ä).patch;--quiet"), &["my fixes/it's [1] (ä).patch"]),
            (format!("command=sh;-c;git apply {at}/my\\ fixes/it\\'s\\ \\[1\\]\\ \\(ä\\).patch"), &["my fixes/it's [1] (ä).patch"]),
            (format!("command=sh;{at}/my fixes/run it.sh"), &["my fixes/plain.sh", "my fixes/run it.sh", "third/my part.h"]),
            ("url(s)=third/z.zip".into(), &["third/z.zip"]),
            ("command=git;apply;../x/fixes/a.patch.old;/usr/fixes/a.patch".into(), &[]),
            ("command=".into(), &[]),
        ] {
            assert_eq!(shown(&Inputs::named_in(tree, std::slice::from_ref(&command))), files, "{command}");
        }
    }

    #[test]
    fn a_changed_a_new_and_a_missing_file_are_each_another_state() {
        let root = Folder::new("c-inputs-state");
        root.file("fixes/a.patch", "1");
        let file = Inputs::of(&root.0, BTreeSet::from([root.0.join("fixes/a.patch")]));
        let folder = Inputs::of(&root.0, BTreeSet::from([root.0.join("fixes")]));
        assert!(file.is_current(&root.0) && folder.is_current(&root.0));
        root.file("fixes/b.patch", "");
        assert!(file.is_current(&root.0) && !folder.is_current(&root.0));
        root.file("fixes/a.patch", "2");
        assert!(!file.is_current(&root.0));
        std::fs::remove_file(root.0.join("fixes/a.patch")).unwrap();
        assert!(!file.is_current(&root.0) && Inputs::default().is_current(&root.0));
    }
}
