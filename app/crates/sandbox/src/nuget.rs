//! The packages of NuGet for the commands of workers. NuGet takes a package from its packages
//! folder by name and version alone, and asks no source again. So a package that a build of one
//! worker made and restored from a folder would be the package of that name for all workers.
//!
//! Each work tree has a packages folder of its own, which NuGet writes. It has one place for all
//! rooms of the work tree, because the files that a restore writes into the work tree name it,
//! and a check or a later worker of the task reads those files. NuGet reads the folder that all
//! workers share as a fallback folder, which it never writes. A package that came from a site is
//! the same for each worker, so it gets a copy in the shared folder (`hand_over`).
//!
//! This module owns the folders, their variables, the rule which packages are shared, and the
//! end of the folder of a work tree that is gone. The room uses it, and so does a provider of the
//! code index that restores packages and names their files.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

/// The file that NuGet writes last into the folder of a package.
const ORIGIN_FILE: &str = ".nupkg.metadata";
/// The folder in `workers` with one folder for each work tree.
const TREES: &str = "nuget-trees";
/// The folder in `workers` with the packages that all workers read.
const SHARED: &str = "nuget-shared";
/// The packages folder in the folder of a work tree.
const PACKAGES: &str = "packages";
/// The file in the folder of a work tree with the path of that work tree.
const TREE_FILE: &str = "tree";

/// The packages folder of the work tree with this `owner` (`Room::owner`).
pub(crate) fn own(workers: &Path, owner: &str) -> PathBuf {
    workers.join(TREES).join(owner).join(PACKAGES)
}

/// The folder with the packages that all workers read.
pub(crate) fn shared(workers: &Path) -> PathBuf {
    workers.join(SHARED)
}

/// The variables of NuGet for the commands of a room of the work tree with this `owner`.
pub(crate) fn variables(workers: &Path, owner: &str) -> [(String, String); 2] {
    [("NUGET_PACKAGES".to_string(), own(workers, owner).display().to_string()), ("NUGET_FALLBACK_PACKAGES".to_string(), shared(workers).display().to_string())]
}

/// Makes the two folders for a room of the work tree `work`, and removes the folders of work
/// trees that are gone. NuGet refuses a fallback folder that is missing.
pub(crate) fn prepare(workers: &Path, owner: &str, work: &Path) -> Result<()> {
    remove_gone(workers);
    for folder in [own(workers, owner), shared(workers)] {
        std::fs::create_dir_all(&folder).with_context(|| format!("cannot make {}", folder.display()))?;
    }
    let work = work.canonicalize().unwrap_or_else(|_| work.to_path_buf());
    let file = workers.join(TREES).join(owner).join(TREE_FILE);
    std::fs::write(&file, work.as_os_str().as_encoded_bytes()).with_context(|| format!("cannot write {}", file.display()))
}

/// Removes the folder of each work tree that is gone. A folder without the file of its work tree
/// stays: a room is making it at this moment. So does the folder of a work tree that cannot be
/// read for another reason, because the files of that work tree still name it.
fn remove_gone(workers: &Path) {
    for folder in folders(&workers.join(TREES)) {
        let Ok(work) = std::fs::read_to_string(folder.join(TREE_FILE)) else { continue };
        let gone = matches!(std::fs::symlink_metadata(&work), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
        if gone && let Err(e) = scratchcrew_base::shared_files::remove_tree(&folder) {
            eprintln!("scratchcrew: cannot remove {}: {e:#}", folder.display());
        }
    }
}

/// Where a package came from, as NuGet wrote it down.
#[derive(Deserialize)]
struct Origin {
    source: String,
}

impl Origin {
    /// True for a package of a site, which is the same for each worker. A package of a folder
    /// can be a build of the work tree. So can one of a feed on this computer, because each
    /// worker has a loopback of its own. An address that does not parse counts as such a one.
    fn is_shared(&self) -> bool {
        let Ok(address) = url::Url::parse(&self.source) else { return false };
        let own_computer = match address.host() {
            Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost") || name.to_ascii_lowercase().ends_with(".localhost"),
            Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_unspecified(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback() || ip.is_unspecified(),
            None => true,
        };
        matches!(address.scheme(), "http" | "https") && !own_computer
    }
}

/// The folders in `folder`. A link is none, as a command can put it there.
fn folders(folder: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir())).map(|entry| entry.path()).collect()
}

/// Copies the folder `from` with its plain files and folders to `to`. A link is left out.
fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (kind, target) = (entry.file_type()?, to.join(entry.file_name()));
        if kind.is_dir() {
            copy(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Gives the shared folder a copy of each package in `own` that came from a site and that it
/// lacks. All other packages stay only in `own`: one of a folder, and one without the file of
/// its origin, which NuGet did not finish. The packages folder has a folder for each name, with
/// a folder for each version in it. A copy appears under its name only when it is whole. A
/// package that fails does not stop the others, and the error names each one.
pub(crate) fn hand_over(own: &Path, shared: &Path) -> Result<()> {
    let mut failed = Vec::new();
    for name in folders(own) {
        for version in folders(&name) {
            let origin = std::fs::read_to_string(version.join(ORIGIN_FILE)).ok().and_then(|text| serde_json::from_str::<Origin>(&text).ok());
            let (Some(name), Some(number)) = (name.file_name(), version.file_name()) else { continue };
            let target = shared.join(name).join(number);
            if !origin.is_some_and(|origin| origin.is_shared()) || target.exists() {
                continue;
            }
            // Beside the packages and in the same file system, so that the last step is one rename.
            let coming = shared.join(format!(".coming-{}", scratchcrew_base::paths::random_hex(6)));
            let copied = std::fs::create_dir_all(shared.join(name)).and_then(|()| copy(&version, &coming)).and_then(|()| std::fs::rename(&coming, &target));
            if copied.is_err() {
                // What the failed copy left: its half, and the folder of the name if it is empty.
                #[expect(clippy::let_underscore_must_use, reason = "the copy that failed is the error to tell")]
                let _ = scratchcrew_base::shared_files::remove_tree(&coming).and_then(|()| std::fs::remove_dir(shared.join(name)));
            }
            // Another room can give the same package at the same moment. Then that one stays.
            if let Err(e) = copied
                && !target.is_dir()
            {
                failed.push(format!("{}: {e}", version.display()));
            }
        }
    }
    if !failed.is_empty() {
        bail!("no copy in {} for {}", shared.display(), failed.join(", "));
    }
    Ok(())
}

/// The hand-over for a command of a room that downloaded packages itself and names their files,
/// such as a provider of the code index. The folders are those of the variables that `variable`
/// gives. They count only if they are the two folders of one cache, as `variables` names them.
/// Elsewhere this does nothing: the folders are those of the user.
pub fn hand_over_of_command(variable: impl Fn(&str) -> Option<String>) -> Result<()> {
    let (Some(own), Some(shared)) = (variable("NUGET_PACKAGES").map(PathBuf::from), variable("NUGET_FALLBACK_PACKAGES").map(PathBuf::from)) else { return Ok(()) };
    let workers = shared.parent().filter(|_| shared.file_name().is_some_and(|name| name == SHARED));
    let owner = own.parent().filter(|_| own.file_name().is_some_and(|name| name == PACKAGES)).and_then(|tree| tree.file_name()?.to_str());
    match (workers, owner) {
        (Some(workers), Some(owner)) if self::own(workers, owner) == own => hand_over(&own, &shared),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    fn package(folder: &Path, name: &str, origin: Option<&str>) {
        let package = folder.join(name);
        std::fs::create_dir_all(package.join("lib")).unwrap();
        std::fs::write(package.join("lib/code.dll"), name).unwrap();
        if let Some(origin) = origin {
            std::fs::write(package.join(ORIGIN_FILE), origin).unwrap();
        }
    }

    fn from(source: &str) -> String {
        format!(r#"{{"version": 2, "contentHash": "x", "source": "{source}"}}"#)
    }

    fn held(shared: &Path) -> Vec<String> {
        let mut held: Vec<String> = folders(shared).iter().flat_map(|name| folders(name)).map(|v| v.strip_prefix(shared).unwrap().display().to_string()).collect();
        held.sort();
        held
    }

    #[test]
    fn only_a_package_of_a_site_is_the_same_for_each_worker() {
        let shared =
            ["https://api.nuget.org/v3/index.json", "HTTP://feed.example/v3/index.json", "https://user:word@feed.example/index.json", "http://192.168.1.20:5000/v3/index.json"];
        let own = [
            "/work/feed",
            "file:///work/feed",
            "../feed",
            "http://localhost:5000/v3/index.json",
            "http://LocalHost/index.json",
            "http://feed.localhost/index.json",
            "http://127.0.0.1:5000/index.json",
            "http://127.8.8.8/index.json",
            "http://[::1]:5000/index.json",
            "http://0.0.0.0:5000/index.json",
            "ftp://feed.example/index.json",
            "",
        ];
        for source in shared {
            assert!(Origin { source: source.into() }.is_shared(), "{source}");
        }
        for source in own {
            assert!(!Origin { source: source.into() }.is_shared(), "{source}");
        }
    }

    #[test]
    fn the_shared_folder_gets_a_copy_of_each_finished_package_of_a_site() {
        let root = Folder::new("scratchcrew-nuget");
        let workers = root.0.join("workers");
        let (own, shared) = (own(&workers, "tree.f00d"), shared(&workers));
        let site = from("https://api.nuget.org/v3/index.json");
        package(&own, "from.site/1.0.0", Some(&site));
        package(&own, "from.site/2.0.0", Some(&site));
        package(&own, "from.folder/1.0.0", Some(&from("/work/feed")));
        package(&own, "from.loopback/1.0.0", Some(&from("http://localhost:5000/index.json")));
        package(&own, "not.finished/1.0.0", None);
        package(&own, "no.source/1.0.0", Some(r#"{"version": 1, "contentHash": "x"}"#));
        package(&own, "broken/1.0.0", Some("{"));
        // The shared folder has this one already, from another worker.
        package(&own, "known/1.0.0", Some(&site));
        package(&shared, "known/1.0.0", Some(&site));
        std::fs::write(shared.join("known/1.0.0/lib/code.dll"), "first").unwrap();
        // A link in place of a package, a link in a package, and a file where a folder of versions should be.
        let outside = root.join("outside");
        package(&outside, "1.0.0", Some(&site));
        std::fs::create_dir_all(own.join("linked")).unwrap();
        std::os::unix::fs::symlink(outside.join("1.0.0"), own.join("linked/1.0.0")).unwrap();
        std::os::unix::fs::symlink(outside.join("1.0.0/lib/code.dll"), own.join("from.site/2.0.0/lib/link.dll")).unwrap();
        std::fs::write(own.join("a-file"), "").unwrap();

        hand_over(&own, &shared).unwrap();
        assert_eq!(held(&shared), ["from.site/1.0.0", "from.site/2.0.0", "known/1.0.0"]);
        assert_eq!(std::fs::read_to_string(shared.join("from.site/1.0.0/lib/code.dll")).unwrap(), "from.site/1.0.0");
        assert!(shared.join("from.site/1.0.0").join(ORIGIN_FILE).is_file() && !shared.join("from.site/2.0.0/lib/link.dll").exists());
        assert_eq!(std::fs::read_to_string(shared.join("known/1.0.0/lib/code.dll")).unwrap(), "first", "the package of the first worker stays");
        // The work tree keeps each package: the files of its restore name them there.
        assert!(own.join("from.site/1.0.0/lib/code.dll").is_file() && own.join("from.folder/1.0.0/lib/code.dll").is_file());
        // The copy is no link to the file of the work tree: a change there stays there.
        std::fs::write(own.join("from.site/1.0.0/lib/code.dll"), "changed").unwrap();
        assert_eq!(std::fs::read_to_string(shared.join("from.site/1.0.0/lib/code.dll")).unwrap(), "from.site/1.0.0");
        // A second call, and a work tree without packages, change nothing and leave nothing behind.
        hand_over(&own, &shared).unwrap();
        hand_over(&root.join("workers/nuget-trees/none/packages"), &shared).unwrap();
        assert_eq!(std::fs::read_dir(&shared).unwrap().count(), 2, "{:?}", std::fs::read_dir(&shared).unwrap().map(|e| e.unwrap().file_name()).collect::<Vec<_>>());
    }

    #[test]
    fn a_package_that_cannot_be_copied_does_not_stop_the_others() {
        use std::os::unix::fs::PermissionsExt;
        let root = Folder::new("scratchcrew-nuget");
        let workers = root.0.join("workers");
        let (own, shared) = (own(&workers, "tree.f00d"), shared(&workers));
        let site = from("https://api.nuget.org/v3/index.json");
        for name in ["a.first/1.0.0", "b.closed/1.0.0", "c.last/1.0.0"] {
            package(&own, name, Some(&site));
        }
        let closed = own.join("b.closed/1.0.0/lib");
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
        let answer = hand_over(&own, &shared);
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Root reads a closed folder, so the copy works there.
        if std::fs::read_dir(shared.join("b.closed")).is_err() {
            let problem = format!("{:#}", answer.unwrap_err());
            assert!(problem.contains("b.closed/1.0.0") && !problem.contains("a.first") && !problem.contains("c.last"), "{problem}");
        }
        assert!(held(&shared).contains(&"a.first/1.0.0".to_string()) && held(&shared).contains(&"c.last/1.0.0".to_string()), "{:?}", held(&shared));
        assert!(std::fs::read_dir(&shared).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().starts_with(".coming")), "a half copy stays");
    }

    #[test]
    fn the_folder_of_a_work_tree_goes_when_the_work_tree_is_gone() {
        let root = Folder::new("scratchcrew-nuget");
        let workers = root.0.join("workers");
        let (stays, goes) = (root.0.join("trees/stays"), root.0.join("trees/goes"));
        for work in [&stays, &goes] {
            std::fs::create_dir_all(work).unwrap();
        }
        prepare(&workers, "stays.1", &stays).unwrap();
        prepare(&workers, "goes.2", &goes).unwrap();
        package(&own(&workers, "goes.2"), "from.folder/1.0.0", None);
        // A folder that a room is making has no file of its work tree yet.
        std::fs::create_dir_all(own(&workers, "new.3")).unwrap();
        assert!(shared(&workers).is_dir() && own(&workers, "stays.1").is_dir());
        assert_eq!(std::fs::read_to_string(workers.join("nuget-trees/stays.1/tree")).unwrap(), stays.canonicalize().unwrap().to_str().unwrap());
        std::fs::remove_dir_all(&goes).unwrap();
        prepare(&workers, "stays.1", &stays).unwrap();
        let mut left: Vec<String> = folders(&workers.join(TREES)).iter().map(|f| f.file_name().unwrap().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["new.3", "stays.1"]);
    }

    #[test]
    fn a_command_hands_over_only_between_the_two_folders_of_one_cache() {
        let root = Folder::new("scratchcrew-nuget");
        let workers = root.0.join("workers");
        let site = from("https://api.nuget.org/v3/index.json");
        package(&own(&workers, "tree.f00d"), "from.site/1.0.0", Some(&site));
        std::fs::create_dir_all(shared(&workers)).unwrap();
        // The folders of a user, which only look alike: nothing is copied.
        let (user, fallback) = (root.0.join("home/.nuget/packages"), root.0.join("home/fallback"));
        package(&user, "from.site/1.0.0", Some(&site));
        std::fs::create_dir_all(&fallback).unwrap();
        let other = root.0.join("other/nuget-shared");
        std::fs::create_dir_all(&other).unwrap();
        let with = |own: &Path, shared: Option<&Path>| {
            let (own, shared) = (own.display().to_string(), shared.map(|s| s.display().to_string()));
            hand_over_of_command(|name| match name {
                "NUGET_PACKAGES" => Some(own.clone()),
                "NUGET_FALLBACK_PACKAGES" => shared.clone(),
                _ => None,
            })
            .unwrap();
        };
        with(&user, Some(&fallback));
        with(&user, Some(&shared(&workers)));
        with(&own(&workers, "tree.f00d"), Some(&other));
        with(&own(&workers, "tree.f00d"), None);
        assert!(held(&fallback).is_empty() && held(&shared(&workers)).is_empty() && held(&other).is_empty());
        with(&own(&workers, "tree.f00d"), Some(&shared(&workers)));
        assert_eq!(held(&shared(&workers)), ["from.site/1.0.0"]);
        let named = variables(&workers, "tree.f00d");
        assert_eq!(named[0], ("NUGET_PACKAGES".to_string(), own(&workers, "tree.f00d").display().to_string()));
        assert_eq!(named[1], ("NUGET_FALLBACK_PACKAGES".to_string(), shared(&workers).display().to_string()));
    }
}
