//! The gems of RubyGems and Bundler for the commands of workers. Each work tree has a gem folder of
//! its own (`GEM_HOME`), as an installed gem holds what its build compiled, and as Bundler takes a
//! gem from there by name and version alone. All rooms of a work tree have the same one, so a
//! check finds the gems that a worker installed.
//!
//! All workers share the downloaded gem files of rubygems.org, and no others. The shared cache of
//! Bundler names a gem of another source by the address of the source, and two workers can have
//! other gems under one address of the loopback. So that cache stays in the home folder of a room.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};

use crate::tree_folders::TreeFolders;

/// The folder in `workers` with one folder for each work tree.
const TREES: &str = "gem-trees";
/// The gem folder in the folder of a work tree.
const GEMS: &str = "gems";
/// The folder in `workers` with the gem files of rubygems.org.
const SHARED: &str = "bundler/rubygems.org";
/// The folder that Bundler uses for the gem files of <https://rubygems.org/>, from the home folder.
/// Its name is the host, the port and the MD5 of the address, the same in all versions of Bundler.
const FOLDER_OF_BUNDLER: &str = ".bundle/cache/gems/rubygems.org.443.29b0360b937aa4d161703e6160654e47";
/// A gem is a tar file, which ends with two empty blocks.
const END_OF_TAR: [u8; 1024] = [0; 1024];
/// Bundler writes a gem in one go, so a file of this age that is not whole stays so.
const WRITTEN_BY_THEN: Duration = Duration::from_secs(60);

fn trees(workers: &Path) -> TreeFolders<'_> {
    TreeFolders { workers, name: TREES }
}

fn own(workers: &Path, owner: &str) -> PathBuf {
    trees(workers).of(owner).join(GEMS)
}

/// The variables of RubyGems and Bundler for the commands of a room of the work tree with this
/// `owner`. The gem folder of the caller stays in the search path. The colon at its end keeps the
/// folders of the installed Ruby in that path too.
pub(crate) fn variables(workers: &Path, owner: &str, inherited: impl Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    let set = |name: &str| inherited(name).filter(|value| !value.is_empty());
    let of_caller = set("GEM_HOME").filter(|folder| set("GEM_PATH").is_none() && !Path::new(folder).starts_with(workers));
    let mut variables = vec![("GEM_HOME".to_string(), own(workers, owner).display().to_string()), ("BUNDLE_GLOBAL_GEM_CACHE".to_string(), "true".to_string())];
    variables.extend(of_caller.map(|folder| ("GEM_PATH".to_string(), format!("{folder}:"))));
    variables
}

/// Makes the gem folder for a room of the work tree `work`, and shows the shared gem files at the
/// place in the `home` folder of the room where Bundler looks for them.
pub(crate) fn prepare(workers: &Path, owner: &str, work: &Path, home: &Path) -> Result<()> {
    trees(workers).prepare(owner, GEMS, work)?;
    let (shared, place) = (workers.join(SHARED), home.join(FOLDER_OF_BUNDLER));
    for folder in [Some(shared.as_path()), place.parent()].into_iter().flatten() {
        std::fs::create_dir_all(folder).with_context(|| format!("cannot make {}", folder.display()))?;
    }
    remove_cut(&shared, WRITTEN_BY_THEN);
    std::os::unix::fs::symlink(&shared, &place).with_context(|| format!("cannot make {}", place.display()))
}

/// Removes each gem file that is not whole and no longer written. Bundler writes a gem under its
/// final name, so a command that ends in that moment leaves a part of it. Old versions of Bundler
/// then fail for each worker, as they never load a gem again that the cache has.
fn remove_cut(shared: &Path, written_by_then: Duration) {
    for entry in std::fs::read_dir(shared).into_iter().flatten().flatten() {
        let Ok(about) = entry.metadata() else { continue };
        let old = about.modified().is_ok_and(|at| at.elapsed().is_ok_and(|age| age >= written_by_then));
        if about.is_file()
            && old
            && !is_whole(&entry.path())
            && let Err(e) = std::fs::remove_file(entry.path())
            && entry.path().exists()
        {
            eprintln!("scratchcrew: cannot remove {}: {e}", entry.path().display());
        }
    }
}

fn is_whole(gem: &Path) -> bool {
    let end = || -> std::io::Result<[u8; END_OF_TAR.len()]> {
        let mut file = std::fs::File::open(gem)?;
        let mut end = [1; END_OF_TAR.len()];
        file.seek(SeekFrom::End(-1024))?;
        file.read_exact(&mut end)?;
        Ok(end)
    };
    end().is_ok_and(|end| end == END_OF_TAR)
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn the_rooms_of_a_work_tree_share_their_gems_and_other_work_trees_only_the_files_of_the_public_site() {
        let root = Folder::new("scratchcrew-rubygems");
        let (workers, work) = (root.join("workers"), root.join("work"));
        std::fs::create_dir_all(&work).unwrap();
        let homes = ["first", "second", "other"].map(|name| root.join(name));
        for (owner, home) in ["tree.1", "tree.1", "other.2"].into_iter().zip(&homes) {
            prepare(&workers, owner, &work, home).unwrap();
        }
        let gem_home = |owner: &str| variables(&workers, owner, |_| None).into_iter().find(|(name, _)| name == "GEM_HOME").unwrap().1;
        assert!(Path::new(&gem_home("tree.1")).is_dir() && gem_home("tree.1") == gem_home("tree.1") && gem_home("tree.1") != gem_home("other.2"));
        // A gem file of rubygems.org reaches the other work tree. One of a feed on this computer, a
        // clone and a compiled extension do not.
        std::fs::write(homes[0].join(FOLDER_OF_BUNDLER).join("rack-3.1.8.gem"), "gem").unwrap();
        assert!(homes[2].join(FOLDER_OF_BUNDLER).join("rack-3.1.8.gem").is_file());
        for private in ["gems/localhost.9292.f00d/own-1.0.gem", "git/own-f00d/HEAD", "extensions/x86_64-linux/3.4.0/own-1.0/own.so"] {
            let file = homes[0].join(".bundle/cache").join(private);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "").unwrap();
            assert!(homes[1..].iter().all(|home| !home.join(".bundle/cache").join(private).exists()), "{private}");
        }
    }

    #[test]
    fn the_gem_folder_of_the_caller_stays_in_the_search_path() {
        let workers = Path::new("/cache/workers");
        let path = |home: &str, path: &str| {
            let inherited = |name: &str| Some(if name == "GEM_HOME" { home } else { path }.to_string());
            variables(workers, "tree.1", inherited).into_iter().find(|(name, _)| name == "GEM_PATH").map(|(_, value)| value)
        };
        assert_eq!(path("/home/u/.gem/ruby/3.4.0", ""), Some("/home/u/.gem/ruby/3.4.0:".to_string()));
        // The commands keep a search path that the caller has already.
        assert_eq!(path("/home/u/.gem/ruby/3.4.0", "/home/u/.gem/ruby/3.4.0:/opt/gems"), None);
        assert_eq!(path("", ""), None);
        assert_eq!(path("/cache/workers/gem-trees/other.2/gems", ""), None, "the gems of another work tree");
    }

    #[test]
    fn a_shared_gem_file_that_is_not_whole_goes_away() {
        let root = Folder::new("scratchcrew-rubygems");
        let whole = [b"gem".as_slice(), &END_OF_TAR].concat();
        for (name, content) in [("whole.gem", whole.as_slice()), ("cut.gem", b"gem".as_slice()), ("cut-late.gem", &whole[..1000]), ("empty.gem", b"")] {
            std::fs::write(root.join(name), content).unwrap();
        }
        let held = || {
            let mut names: Vec<String> = std::fs::read_dir(&root.0).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
            names.sort();
            names
        };
        remove_cut(&root.0, WRITTEN_BY_THEN);
        assert_eq!(held().len(), 4, "another worker can be writing them");
        remove_cut(&root.0, Duration::ZERO);
        assert_eq!(held(), ["whole.gem"]);
        remove_cut(&root.join("missing"), Duration::ZERO);
    }
}
