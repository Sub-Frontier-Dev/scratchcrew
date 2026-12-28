//! The gems of RubyGems and Bundler for the commands of workers. Each work tree has a gem folder of
//! its own (`GEM_HOME`), as an installed gem holds what its build compiled, and as Bundler takes a
//! gem from there by name and version alone. All rooms of a work tree have the same one, so a
//! check finds the gems that a worker installed.
//!
//! Workers share no gem file. Bundler keeps the gems of a mirror under the name of rubygems.org, and
//! nothing in a gem file says which server gave it.

use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::tree_folders::TreeFolders;

/// The folder in `workers` with one folder for each work tree.
const TREES: &str = "gem-trees";
/// The gem folder in the folder of a work tree.
const GEMS: &str = "gems";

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
    let mut variables = vec![("GEM_HOME".to_string(), own(workers, owner).display().to_string())];
    variables.extend(of_caller.map(|folder| ("GEM_PATH".to_string(), format!("{folder}:"))));
    variables
}

/// Makes the gem folder for a room of the work tree `work`.
pub(crate) fn prepare(workers: &Path, owner: &str, work: &Path) -> Result<()> {
    trees(workers).prepare(owner, GEMS, work)
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn the_rooms_of_a_work_tree_share_their_gems_and_other_work_trees_have_their_own() {
        let root = Folder::new("scratchcrew-rubygems");
        let (workers, work) = (root.join("workers"), root.join("work"));
        std::fs::create_dir_all(&work).unwrap();
        for owner in ["tree.1", "tree.1", "other.2"] {
            prepare(&workers, owner, &work).unwrap();
        }
        let gem_home = |owner: &str| variables(&workers, owner, |_| None).into_iter().find(|(name, _)| name == "GEM_HOME").unwrap().1;
        assert!(Path::new(&gem_home("tree.1")).is_dir() && gem_home("tree.1") != gem_home("other.2"));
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
}
