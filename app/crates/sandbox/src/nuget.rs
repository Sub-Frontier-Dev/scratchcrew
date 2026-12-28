//! The packages of NuGet for the commands of a worker. NuGet takes a package from its packages
//! folder by name and version alone, and asks no source again. So a package that a build of one
//! worker made and restored from a folder would be the package of that name for all workers. Each
//! room has a packages folder of its own, and NuGet reads the folder that all workers share as a
//! fallback folder, which it never writes. This module owns the two folders, their variables, and
//! the rule which packages of a room go to the shared folder (`give_back`). The room uses it.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;

/// The file that NuGet writes last into the folder of a package.
const ORIGIN_FILE: &str = ".nupkg.metadata";

/// The packages folder of the room with the folder `tmp`. A file that NuGet writes for a project
/// names this folder, so its path is the one outside the sandbox, which a command sees too.
pub(crate) fn own(tmp: &Path) -> PathBuf {
    tmp.join("nuget-packages")
}

/// The folder in `workers` with the packages that workers downloaded.
pub(crate) fn shared(workers: &Path) -> PathBuf {
    workers.join("nuget")
}

/// The variables of NuGet for the commands of the room with the folder `tmp`.
pub(crate) fn variables(tmp: &Path, workers: &Path) -> [(String, String); 2] {
    [("NUGET_PACKAGES".to_string(), own(tmp).display().to_string()), ("NUGET_FALLBACK_PACKAGES".to_string(), shared(workers).display().to_string())]
}

/// Where a package came from, as NuGet wrote it down.
#[derive(Deserialize)]
struct Origin {
    source: String,
}

impl Origin {
    /// True for a package of a site, which is the same for each worker. A package of a folder
    /// can be a build of the work tree.
    fn is_download(&self) -> bool {
        let source = self.source.to_ascii_lowercase();
        source.starts_with("https://") || source.starts_with("http://")
    }
}

/// The folders in `folder`. A link is none, as a command can put it there.
fn folders(folder: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir())).map(|entry| entry.path()).collect()
}

/// Moves the packages that the commands of a room downloaded from `own` to `shared`, where the
/// next workers find them. All other packages stay and go with the room: one of a folder, and one
/// without the file of its origin, which NuGet did not finish. The packages folder has a folder
/// for each name, with a folder for each version in it.
pub(crate) fn give_back(own: &Path, shared: &Path) -> Result<()> {
    for name in folders(own) {
        for version in folders(&name) {
            let origin = std::fs::read_to_string(version.join(ORIGIN_FILE)).ok().and_then(|text| serde_json::from_str::<Origin>(&text).ok());
            let (Some(name), Some(number)) = (name.file_name(), version.file_name()) else { continue };
            let target = shared.join(name).join(number);
            if !origin.is_some_and(|origin| origin.is_download()) || target.exists() {
                continue;
            }
            let above = shared.join(name);
            std::fs::create_dir_all(&above).with_context(|| format!("cannot make {}", above.display()))?;
            // Another room can give the same package at the same moment. Then that one stays.
            if let Err(e) = std::fs::rename(&version, &target)
                && !target.is_dir()
            {
                return Err(e).with_context(|| format!("cannot move {} to {}", version.display(), target.display()));
            }
        }
    }
    Ok(())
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

    #[test]
    fn only_a_finished_package_of_a_site_goes_to_the_shared_folder() {
        let root = Folder::new("scratchcrew-nuget");
        let (own, shared) = (own(&root.join("room/tmp")), shared(&root.join("workers")));
        let site = r#"{"version": 2, "contentHash": "x", "source": "https://api.nuget.org/v3/index.json"}"#;
        package(&own, "from.site/1.0.0", Some(site));
        package(&own, "from.site/2.0.0", Some(r#"{"version": 2, "source": "HTTP://feed.example/v3/index.json"}"#));
        package(&own, "from.folder/1.0.0", Some(r#"{"version": 2, "contentHash": "x", "source": "/work/feed"}"#));
        package(&own, "from.share/1.0.0", Some(r#"{"version": 2, "source": "file:///work/feed"}"#));
        package(&own, "not.finished/1.0.0", None);
        package(&own, "no.source/1.0.0", Some(r#"{"version": 1, "contentHash": "x"}"#));
        package(&own, "broken/1.0.0", Some("{"));
        // The shared folder has this one already, from another worker.
        package(&own, "known/1.0.0", Some(site));
        package(&shared, "known/1.0.0", Some(site));
        std::fs::write(shared.join("known/1.0.0/lib/code.dll"), "first").unwrap();
        // A link in place of a package, and a file where a folder of versions should be.
        let outside = root.join("outside");
        package(&outside, "1.0.0", Some(site));
        std::fs::create_dir_all(own.join("linked")).unwrap();
        std::os::unix::fs::symlink(outside.join("1.0.0"), own.join("linked/1.0.0")).unwrap();
        std::fs::write(own.join("a-file"), "").unwrap();

        give_back(&own, &shared).unwrap();
        let mut given: Vec<String> = folders(&shared).iter().flat_map(|name| folders(name)).map(|v| v.strip_prefix(&shared).unwrap().display().to_string()).collect();
        given.sort();
        assert_eq!(given, ["from.site/1.0.0", "from.site/2.0.0", "known/1.0.0"]);
        assert_eq!(std::fs::read_to_string(shared.join("from.site/1.0.0/lib/code.dll")).unwrap(), "from.site/1.0.0");
        assert_eq!(std::fs::read_to_string(shared.join("known/1.0.0/lib/code.dll")).unwrap(), "first", "the package of the first worker stays");
        assert!(!own.join("from.site/1.0.0").exists() && own.join("from.folder/1.0.0/lib/code.dll").is_file() && outside.join("1.0.0/lib/code.dll").is_file());
        // A room without packages, and a second call, change nothing.
        give_back(&own, &shared).unwrap();
        give_back(&root.join("no-room/tmp/nuget-packages"), &shared).unwrap();
        assert_eq!(folders(&shared).len(), 2);
    }

    #[test]
    fn the_commands_get_their_own_folder_and_the_shared_one_to_read() {
        let variables = variables(Path::new("/cache/rooms/a room.f00d/tmp"), Path::new("/cache/workers"));
        assert_eq!(variables[0], ("NUGET_PACKAGES".to_string(), "/cache/rooms/a room.f00d/tmp/nuget-packages".to_string()));
        assert_eq!(variables[1], ("NUGET_FALLBACK_PACKAGES".to_string(), "/cache/workers/nuget".to_string()));
    }
}
