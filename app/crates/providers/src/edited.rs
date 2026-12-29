//! An installed package that is not as its package manager installed it: somebody edited it, or a patch of the
//! project changed it. It keeps its version and no package manager notes the change, so it would pass for the
//! release that all work trees share. This module owns the rule that tells such a package, by the times of its
//! files. Git gives all files of a checkout one time, so a package in a commit counts by its content alone.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use scratchcrew_base::git::{At, output};
use scratchcrew_index::index::copy::files_of;
use scratchcrew_index::index::provider::Library;

use crate::content;
use crate::exact::Exact;

/// The package managers write all files of a package within seconds, or give them the times of the archive,
/// which are older. A slow computer gets some more time.
const INSTALLATION: Duration = Duration::from_secs(60);

/// An installed package.
pub(crate) struct Package<'a> {
    /// The version of its author.
    pub(crate) version: &'a str,
    /// Its folder.
    pub(crate) folder: &'a Path,
    /// The file in it that the package manager wrote together with the others.
    pub(crate) manifest: &'a str,
    /// The folder of all packages of the project, such as `node_modules`.
    pub(crate) packages: &'a Path,
    /// The file that the package manager writes at the end of each installation.
    pub(crate) note: Option<&'a Path>,
}

/// The packages in commits, by the folder of all packages.
#[derive(Default)]
pub(crate) struct Edits {
    in_git: BTreeMap<PathBuf, InGit>,
}

enum InGit {
    Manifests(BTreeSet<PathBuf>),
    /// Git does not answer for a folder of a repository.
    Unknown,
}

impl Edits {
    /// `library` for the package as it is now. A package that somebody edited gets a version with a mark of its
    /// content, and it belongs to its work tree. The registry that has the release knows its name all the same.
    pub(crate) fn checked(&mut self, library: Library, package: &Package) -> Library {
        // The index has only these files, and a build of the package can write others at any time.
        let files = files_of(&library, package.folder);
        if self.is_in_git(package) || is_newer(package, &files) { of_content(library, package, &files) } else { library }
    }

    fn is_in_git(&mut self, package: &Package) -> bool {
        let in_git = self.in_git.entry(package.packages.to_path_buf()).or_insert_with(|| InGit::of(package.packages, package.manifest));
        match in_git {
            InGit::Manifests(manifests) => manifests.contains(&package.folder.join(package.manifest)),
            InGit::Unknown => true,
        }
    }
}

impl InGit {
    fn of(packages: &Path, manifest: &str) -> InGit {
        if !packages.ancestors().any(|folder| folder.join(".git").exists()) {
            return InGit::Manifests(BTreeSet::new());
        }
        match output(At::Repo(packages), &["ls-files", "-z", "--", &format!(":(glob)**/{manifest}")], None) {
            Ok(listed) => {
                let names = String::from_utf8_lossy(&listed);
                InGit::Manifests(names.split('\0').filter(|name| !name.is_empty()).map(|name| packages.join(name)).collect())
            }
            Err(e) => {
                eprintln!("the packages in {} count by their content: {e:#}", packages.display());
                InGit::Unknown
            }
        }
    }
}

/// The library of a package that is known to have other content than its release.
pub(crate) fn patched(library: Library, package: &Package) -> Library {
    let files = files_of(&library, package.folder);
    of_content(library, package, &files)
}

fn of_content(library: Library, package: &Package, files: &[PathBuf]) -> Library {
    let Exact { version, of_tree, .. } = exact(package.version, package.folder, files);
    Library { version, of_tree, ..library }
}

/// The version of a package in `root` by the content of its `files`.
pub(crate) fn exact(version: &str, root: &Path, files: &[PathBuf]) -> Exact {
    match content::digest(root, files) {
        Ok(digest) => Exact::of_files(version, &digest, true),
        Err(e) => {
            eprintln!("{e:#}");
            Exact::marked(version, None, &root.to_string_lossy(), root)
        }
    }
}

fn is_newer(package: &Package, files: &[PathBuf]) -> bool {
    let changed = |path: &Path| path.metadata().and_then(|about| about.modified()).ok();
    let manifest = changed(&package.folder.join(package.manifest));
    let last = files.iter().filter_map(|file| changed(file)).max();
    let is_after = |written: Option<SystemTime>, last: Option<SystemTime>| written.zip(last).is_some_and(|(written, last)| last > written + INSTALLATION);
    // The note also tells an edit of the manifest itself, until the next installation.
    is_after(manifest, last) || is_after(package.note.and_then(changed), last.max(manifest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn a_file_that_is_newer_than_the_installation_gives_the_package_a_mark_of_its_content() {
        let at = |seconds: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 + seconds);
        let of = |files: &[(&str, &str, u64)]| {
            let root = Folder::new("scratchcrew-edited");
            for (name, text, seconds) in files {
                std::fs::File::options().write(true).open(root.file(name, text)).unwrap().set_modified(at(*seconds)).unwrap();
            }
            let library = Library { version: "1.0.0".into(), public: true, include: vec![".js".into(), "about.json".into()], ..Library::default() };
            let package = Package { version: "1.0.0", folder: &root.join("a"), manifest: "about.json", packages: &root.0, note: Some(&root.join("note")) };
            let found = Edits::default().checked(library, &package);
            assert!(found.public, "the registry knows the name: {files:?}");
            assert_eq!(found.of_tree, found.version != "1.0.0");
            found.version
        };
        for installed in [
            &[("a/about.json", "{}", 0), ("a/a.js", "a", 0), ("note", "", 9)][..],
            &[("a/about.json", "{}", 0), ("a/a.js", "a", 50)],
            // An archive or a store that several projects share can have older files.
            &[("a/about.json", "{}", 900_000), ("a/a.js", "a", 0), ("note", "", 900_000)],
            // A build of the package writes files that the index does not take.
            &[("a/about.json", "{}", 0), ("a/a.js", "a", 0), ("a/build/a.o", "", 900), ("a/build/a.node", "", 900), ("note", "", 5)],
            &[("a/a.js", "a", 0)],
        ] {
            assert_eq!(of(installed), "1.0.0", "{installed:?}");
        }
        let edited = |text: &str, seconds: u64| of(&[("a/about.json", "{}", 0), ("a/a.js", text, seconds), ("a/b.js", "b", 0)]);
        assert!(edited("one", 90).starts_with("1.0.0#"));
        assert_ne!(edited("one", 90), edited("two", 90));
        assert_eq!(edited("one", 90), edited("one", 95), "the content counts and not the time");
        let manifest = of(&[("a/about.json", "{\"main\": \"b\"}", 900), ("a/a.js", "a", 0), ("note", "", 5)]);
        assert!(manifest.starts_with("1.0.0#"), "an edited manifest");
    }
}
