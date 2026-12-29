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

use crate::tree_folders::{TreeFolders, copy};

/// The file that NuGet writes last into the folder of a package.
const ORIGIN_FILE: &str = ".nupkg.metadata";
/// The folder in `workers` with one folder for each work tree.
const TREES: &str = "nuget-trees";
/// The folder in `workers` with the packages that all workers read.
const SHARED: &str = "nuget-shared";
/// The packages folder in the folder of a work tree.
const PACKAGES: &str = "packages";

fn trees(workers: &Path) -> TreeFolders<'_> {
    TreeFolders { workers, name: TREES }
}

/// The packages folder of the work tree with this `owner`.
pub(crate) fn own(workers: &Path, owner: &str) -> PathBuf {
    trees(workers).of(owner).join(PACKAGES)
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
    let shared = shared(workers);
    std::fs::create_dir_all(&shared).with_context(|| format!("cannot make {}", shared.display()))?;
    trees(workers).prepare(owner, PACKAGES, work)
}

/// True for a path in the packages folder of a work tree, which goes away with that work tree.
pub fn is_of_work_tree(path: &Path) -> bool {
    let parts: Vec<_> = path.components().map(|part| part.as_os_str()).collect();
    parts.windows(3).any(|at| matches!(at, [trees, _, packages] if *trees == TREES && *packages == PACKAGES))
}

/// Where a package came from and a mark of its content, as NuGet wrote them down.
#[derive(Default, Deserialize)]
pub struct Origin {
    pub source: String,
    /// Empty if NuGet wrote none.
    #[serde(rename = "contentHash", default)]
    pub content: String,
}

impl Origin {
    /// The origin of the package in this folder (`name/version` in a packages folder).
    pub fn of(package: &Path) -> Option<Origin> {
        serde_json::from_str(&std::fs::read_to_string(package.join(ORIGIN_FILE)).ok()?).ok()
    }

    /// True for a package of nuget.org, the public registry.
    pub fn is_release(&self) -> bool {
        is_registry_of(&["api.nuget.org", "www.nuget.org", "nuget.org"], &self.source)
    }
}

impl Origin {
    /// True for a package of a public site, which is the same for each worker. A package that
    /// stays with its work tree costs a download for each work tree, and the code index reads it
    /// again for each of them.
    pub fn is_shared(&self) -> bool {
        is_public_site(&self.source)
    }
}

/// True for the address of a public registry with one of these hosts. An address with a login is none, because a
/// login can open more than everyone sees. Another port can be another server.
pub fn is_registry_of(hosts: &[&str], address: &str) -> bool {
    url::Url::parse(address).is_ok_and(|url| {
        let is_open = url.username().is_empty() && url.password().is_none();
        matches!(url.scheme(), "http" | "https") && is_open && url.port().is_none() && url.host_str().is_some_and(|host| hosts.contains(&host))
    })
}

/// True for the address of a public site, whose files are the same for each worker. A folder can
/// hold a build of the work tree. So can a server on this computer or in a container, because each
/// worker has a loopback and containers of its own. A name or an address that is not public counts
/// as such a server, and so does an address that does not parse.
pub fn is_public_site(address: &str) -> bool {
    let Ok(address) = url::Url::parse(address) else { return false };
    let public = match address.host() {
        Some(url::Host::Domain(name)) => is_public_name(name),
        Some(url::Host::Ipv4(ip)) => is_public(ip),
        Some(url::Host::Ipv6(ip)) => match ip.to_ipv4_mapped() {
            Some(mapped) => is_public(mapped),
            None => !(ip.is_loopback() || ip.is_unspecified() || ip.is_unique_local() || ip.is_unicast_link_local()),
        },
        None => false,
    };
    matches!(address.scheme(), "http" | "https") && public
}

fn is_public(ip: std::net::Ipv4Addr) -> bool {
    !(ip.is_loopback() || ip.is_unspecified() || ip.is_private() || ip.is_link_local())
}

/// True for a name of the public web: more than one part, and no end that names a private
/// network or this computer.
fn is_public_name(name: &str) -> bool {
    const PRIVATE: [&str; 9] = ["localhost", "localdomain", "local", "internal", "lan", "home", "arpa", "test", "invalid"];
    let name = name.trim_end_matches('.').to_ascii_lowercase();
    name.rsplit_once('.').is_some_and(|(_, end)| !PRIVATE.contains(&end))
}

/// True if the package in this folder (`name/version` in a packages folder) came from a public
/// site, so that the shared folder gets a copy of it.
pub fn is_shared(package: &Path) -> bool {
    Origin::of(package).is_some_and(|origin| origin.is_shared())
}

/// True if the package folder `copy` holds the same package as `package`, which came from a
/// public site. Two sites can serve two packages under one name and version.
pub fn is_copy_of(copy: &Path, package: &Path) -> bool {
    let (Some(own), Some(other)) = (Origin::of(package), Origin::of(copy)) else { return false };
    own.is_shared() && !own.content.is_empty() && own.content == other.content
}

/// The folders in `folder`. A link is none, as a command can put it there.
fn folders(folder: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir())).map(|entry| entry.path()).collect()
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
            let (Some(name), Some(number)) = (name.file_name(), version.file_name()) else { continue };
            let target = shared.join(name).join(number);
            if !is_shared(&version) || target.exists() {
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
    let trees = own.parent().filter(|_| own.file_name().is_some_and(|name| name == PACKAGES)).and_then(Path::parent);
    match (workers, trees) {
        (Some(workers), Some(trees)) if trees == workers.join(TREES) => hand_over(&own, &shared),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn an_address_with_a_login_or_another_port_is_no_public_registry() {
        let hosts = ["packages.example", "www.packages.example"];
        for (address, is_public) in [
            ("https://packages.example/a", true),
            ("http://www.packages.example", true),
            ("https://packages.example:443/a", true),
            ("https://packages.example:8443/a", false),
            ("https://reader:pass-word@packages.example/a", false),
            ("https://token@packages.example/a", false),
            ("https://packages.example.org/a", false),
            ("file:///packages.example/a", false),
            ("packages.example", false),
        ] {
            assert_eq!(is_registry_of(&hosts, address), is_public, "{address}");
        }
    }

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
    fn only_a_package_of_a_public_site_is_the_same_for_each_worker() {
        let shared = [
            "https://api.nuget.org/v3/index.json",
            "HTTP://feed.example/v3/index.json",
            "https://user:word@feed.example.org./index.json",
            "https://pkgs.dev.azure.com/org/_packaging/feed/nuget/v3/index.json",
            "http://8.8.8.8:5000/v3/index.json",
            "http://[2606:4700::1111]/index.json",
        ];
        let own = [
            "/work/feed",
            "file:///work/feed",
            "../feed",
            "http://localhost:5000/v3/index.json",
            "http://LocalHost/index.json",
            "http://localhost./index.json",
            "http://feed.localhost/index.json",
            "http://localhost.localdomain/index.json",
            "http://ip6-localhost/index.json",
            "http://feed/index.json",
            "http://host.docker.internal:5000/index.json",
            "http://host.containers.internal/index.json",
            "http://nas.local/index.json",
            "http://127.0.0.1:5000/index.json",
            "http://127.8.8.8/index.json",
            "http://0.0.0.0:5000/index.json",
            "http://192.168.1.20:5000/v3/index.json",
            "http://172.17.0.2/index.json",
            "http://10.0.0.5/index.json",
            "http://169.254.1.1/index.json",
            "http://[::1]:5000/index.json",
            "http://[::ffff:127.0.0.1]/index.json",
            "http://[fd00::1]/index.json",
            "http://[fe80::1]/index.json",
            "ftp://feed.example/index.json",
            "",
        ];
        for source in shared {
            assert!(Origin { source: source.into(), content: String::new() }.is_shared(), "{source}");
        }
        for source in own {
            assert!(!Origin { source: source.into(), content: String::new() }.is_shared(), "{source}");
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
        hand_over(&super::own(&workers, "none"), &shared).unwrap();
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
    fn a_shared_package_is_a_copy_only_with_the_same_content_from_a_public_site() {
        let root = Folder::new("scratchcrew-nuget");
        let workers = root.0.join("workers");
        let (own, shared) = (own(&workers, "tree.f00d"), shared(&workers));
        let site = "https://api.nuget.org/v3/index.json";
        let with = |hash: &str, source: &str| format!(r#"{{"version": 2, "contentHash": "{hash}", "source": "{source}"}}"#);
        for (name, of_tree, of_all) in [
            ("same/1.0.0", Some(with("h1", site)), Some(with("h1", "https://feed.example.org/index.json"))),
            ("other.content/1.0.0", Some(with("h1", site)), Some(with("h2", site))),
            ("from.folder/1.0.0", Some(with("h1", "/work/feed")), Some(with("h1", site))),
            (
                "no.hash/1.0.0",
                Some(r#"{"version": 2, "source": "https://api.nuget.org/v3/index.json"}"#.to_string()),
                Some(r#"{"version": 2, "source": "https://api.nuget.org/v3/index.json"}"#.to_string()),
            ),
            ("not.shared/1.0.0", Some(with("h1", site)), None),
        ] {
            package(&own, name, of_tree.as_deref());
            if of_all.is_some() {
                package(&shared, name, of_all.as_deref());
            }
            assert_eq!(is_copy_of(&shared.join(name), &own.join(name)), name == "same/1.0.0", "{name}");
        }
        assert!(is_shared(&own.join("same/1.0.0")) && !is_shared(&own.join("from.folder/1.0.0")) && !is_shared(&own.join("none/1.0.0")));
        // A path in the packages folder of a work tree, and paths that only look alike.
        assert!(is_of_work_tree(&own.join("a/1.0.0/lib/a.dll")));
        for other in [
            shared.join("a/1.0.0/lib/a.dll"),
            PathBuf::from("/home/u/.nuget/packages/a/1.0.0/lib/a.dll"),
            workers.join("nuget-trees/packages"),
            PathBuf::from("packages/nuget-trees/x"),
        ] {
            assert!(!is_of_work_tree(&other), "{}", other.display());
        }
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
