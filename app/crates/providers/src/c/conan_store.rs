//! The packages of Conan for one work tree: a store of its own with links to the packages of the user. Conan
//! writes into its store also when it only answers a question, so it never gets that of the user. This module owns
//! which parts of a store Conan does not change once they are complete.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use scratchcrew_base::shared_files::{remove_mark, remove_tree};

use super::build::{add_links, remove};
use crate::files;

const DATABASE: &str = "cache.sqlite3";
/// What SQLite needs to undo a change that did not end.
const JOURNAL: &str = "cache.sqlite3-journal";
/// The folder of the packages that were built here. A downloaded one lies beside the recipes.
const BUILT: &str = "b";
/// The parts of a recipe and of a package: the recipe itself, the files that came with it, its sources, and what a
/// project uses of the package. The folder of a build can be large, and nothing reads it.
const PARTS: [&str; 4] = ["e", "es", "s", "p"];
/// The folder of the downloaded archives. Conan writes notes beside them.
const DOWNLOADS: &str = "d";
/// Conan has this mark beside a folder while it fills it.
const UNFINISHED: &str = ".dirty";

/// Makes `own` a store with all that the store `user` has. The file `mark` holds the state of the last time.
pub(super) fn follow(user: &Path, own: &Path, mark: &Path) -> Result<()> {
    if own.is_dir() && files::text(mark).is_ok_and(|text| text == state(user)) {
        // The user can remove sources without a change of the database.
        return parts(own).iter().filter(|part| part.is_symlink() && !part.exists()).try_for_each(remove_mark);
    }
    // Conan can change the store of the user in the same moment.
    for _ in 0..3 {
        remove_mark(mark)?;
        if own.symlink_metadata().is_ok() {
            remove_tree(own).with_context(|| format!("cannot remove {}", own.display()))?;
        }
        let before = state(user);
        link(user, own)?;
        if before == state(user) {
            return std::fs::write(mark, before).with_context(|| format!("cannot write {}", mark.display()));
        }
    }
    bail!("the packages in {} change all the time. Wait until Conan ends", user.display())
}

fn state(user: &Path) -> String {
    let about = |name: &str| user.join(name).metadata().ok().map(|about| (about.len(), about.modified().ok()));
    format!("{} {:?} {:?}", user.display(), about(DATABASE), about(JOURNAL))
}

fn folders(store: &Path) -> Vec<PathBuf> {
    let of = |folder: &Path| files::entries(folder, |name| name != BUILT).into_iter().filter(|path| path.is_dir());
    of(store).chain(of(&store.join(BUILT))).collect()
}

fn parts(own: &Path) -> Vec<PathBuf> {
    folders(own).iter().flat_map(|folder| PARTS.map(|name| folder.join(name))).collect()
}

fn link(user: &Path, own: &Path) -> Result<()> {
    std::fs::create_dir_all(own.join(BUILT)).with_context(|| format!("cannot make {}", own.display()))?;
    for name in [DATABASE, JOURNAL] {
        let from = user.join(name);
        if from.is_file() {
            std::fs::copy(&from, own.join(name)).with_context(|| format!("cannot copy {}", from.display()))?;
        }
    }
    for folder in folders(user) {
        let to = own.join(folder.strip_prefix(user)?);
        let downloads = to.join(DOWNLOADS);
        std::fs::create_dir_all(&downloads).with_context(|| format!("cannot make {}", downloads.display()))?;
        let is_whole = |path: &Path| !path.with_file_name(format!("{}{UNFINISHED}", files::name(path))).exists();
        add_links(&folder, &to, |path| PARTS.contains(&files::name(path).as_str()) && is_whole(path))?;
        add_links(&folder.join(DOWNLOADS), &downloads, |path| path.is_file() && is_whole(path) && !files::name(path).ends_with(UNFINISHED))?;
    }
    Ok(())
}

/// Copies `from`, a file or a folder, to the place `to`, which can hold an older copy.
pub(super) fn copy(from: &Path, to: &Path, wanted: &dyn Fn(&Path) -> bool) -> Result<()> {
    if to.symlink_metadata().is_ok() {
        remove(to)?;
    }
    if from.is_dir() {
        std::fs::create_dir_all(to).with_context(|| format!("cannot make {}", to.display()))?;
        return files::entries(from, |_| true).iter().filter(|path| wanted(path)).try_for_each(|path| copy(path, &to.join(files::name(path)), wanted));
    }
    if from.is_file() {
        std::fs::copy(from, to).with_context(|| format!("cannot copy {}", from.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_store_has_the_finished_packages_of_the_user_and_writes_none_there() {
        let root = scratchcrew_testing::Folder::new("conan-store");
        for name in [
            "cache.sqlite3",
            "fmt1/e/conanfile.py",
            "fmt1/s/fmt.h",
            "fmt1/d/a.tgz",
            "fmt1/d/metadata/log",
            "half2/e/conanfile.py",
            "half2/s/x.h",
            "half2/s.dirty",
            "b/fmt3/p/include/fmt.h",
            "b/fmt3/b/big.o",
            "load7/p/include/a.h",
            "b/half4/p/x.h",
            "b/half4/p.dirty",
        ] {
            root.file(&format!("user/{name}"), "of the user");
        }
        let (user, own, mark) = (root.0.join("user"), root.0.join("own"), root.0.join("mark"));
        let has = |name: &str| own.join(name).exists();
        follow(&user, &own, &mark).unwrap();
        assert!(
            ["cache.sqlite3", "fmt1/e/conanfile.py", "fmt1/s/fmt.h", "fmt1/d/a.tgz", "half2/e/conanfile.py", "b/fmt3/p/include/fmt.h", "load7/p/include/a.h"]
                .iter()
                .all(|name| has(name))
        );
        assert!(!["fmt1/d/metadata", "half2/s", "b/fmt3/b", "b/half4/p", "b/half4/p.dirty"].iter().any(|name| has(name)));
        // What Conan writes: the database, notes, sources, and a new package.
        for name in ["cache.sqlite3", "fmt1/d/metadata/log", "half2/s/x.h", "new5/e/conanfile.py"] {
            root.file(&format!("own/{name}"), "of the provider");
        }
        assert!(["cache.sqlite3", "fmt1/d/metadata/log", "half2/s/x.h"].iter().all(|name| files::text(&user.join(name)).unwrap() == "of the user"));
        assert!(!user.join("new5").exists());
        // The user removes sources, and what the provider has stays.
        std::fs::remove_dir_all(user.join("fmt1/s")).unwrap();
        follow(&user, &own, &mark).unwrap();
        assert!(!own.join("fmt1/s").is_symlink() && has("new5/e/conanfile.py") && has("fmt1/e/conanfile.py"));
        // Another package of the user.
        root.file("user/cache.sqlite3", "of the user, changed");
        root.file("user/json6/e/conanfile.py", "");
        follow(&user, &own, &mark).unwrap();
        assert!(has("json6/e/conanfile.py") && !has("new5") && files::text(&own.join("cache.sqlite3")).unwrap().ends_with("changed"));
        assert!(user.join("fmt1/e/conanfile.py").exists(), "the removal of the old store follows no link");
    }
}
