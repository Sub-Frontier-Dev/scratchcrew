//! An installed package that changed after its installation, by hand or by a patch of the project. It keeps
//! its version and its package manager notes nothing, so it would pass for the release that all work trees
//! share. This module owns the rule that tells it, by the times of its files.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::content;
use crate::exact::Exact;

/// The package managers write all files of a package within seconds, or give them the times of the archive,
/// which are older. A slow computer gets some more time.
const INSTALLATION: Duration = Duration::from_secs(60);

/// `exact` for a package as it was installed. For one that changed, the version has a mark of its content,
/// and it belongs to its work tree. The installation wrote the `manifest` together with the `files` in `root`.
pub(crate) fn exact(exact: Exact, version: &str, manifest: &Path, root: &Path, files: &[PathBuf]) -> Exact {
    if is_edited(manifest, files) { of_content(exact, version, root, files) } else { exact }
}

/// The version of a package that is known to have other content than its release.
pub(crate) fn of_content(exact: Exact, version: &str, root: &Path, files: &[PathBuf]) -> Exact {
    match content::digest(root, files) {
        Ok(digest) => Exact::of_files(version, &digest, true),
        Err(e) => {
            eprintln!("{e:#}");
            Exact::marked(&exact.version, None, &root.to_string_lossy(), root)
        }
    }
}

fn is_edited(manifest: &Path, files: &[PathBuf]) -> bool {
    let changed = |path: &Path| path.metadata().and_then(|about| about.modified()).ok();
    let times: Vec<SystemTime> = files.iter().filter_map(|file| changed(file)).collect();
    let written = changed(manifest).or_else(|| times.iter().min().copied());
    written.zip(times.iter().max()).is_some_and(|(written, last)| *last > written + INSTALLATION)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_is_newer_than_the_installation_gives_the_package_a_mark_of_its_content() {
        let at = |seconds: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 + seconds);
        let of = |files: &[(&str, &str, u64)]| {
            let root = scratchcrew_testing::Folder::new("scratchcrew-edited");
            let paths: Vec<PathBuf> = files.iter().map(|(name, text, _)| root.file(name, text)).collect();
            for (path, (.., seconds)) in paths.iter().zip(files) {
                std::fs::File::options().write(true).open(path).unwrap().set_modified(at(*seconds)).unwrap();
            }
            exact(Exact::release("1.0.0"), "1.0.0", &root.join("about.json"), &root.0, &paths)
        };
        for installed in [
            &[("about.json", "{}", 0), ("a.js", "a", 0)][..],
            &[("about.json", "{}", 0), ("a.js", "a", 50)],
            // An archive or a store that several projects share can have older files.
            &[("about.json", "{}", 900_000), ("a.js", "a", 0)],
            &[("a.js", "a", 0), ("b.js", "b", 3)],
            &[],
        ] {
            assert_eq!(of(installed), Exact::release("1.0.0"), "{installed:?}");
        }
        let edited = |text: &str| of(&[("about.json", "{}", 0), ("a.js", text, 90), ("b.js", "b", 0)]);
        assert!(edited("one").of_tree && !edited("one").public && edited("one").version.starts_with("1.0.0#"));
        assert_ne!(edited("one").version, edited("two").version);
        assert_eq!(edited("one"), edited("one"), "the content counts and not the time");
        assert!(of(&[("a.js", "a", 0), ("b.js", "b", 90)]).of_tree, "a package without the manifest");
    }
}
