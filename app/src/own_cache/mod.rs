//! The own cache of a build tool in the room of a worker that writes, filled from a shared snapshot
//! at its start and given back as the next snapshot at its end. The tools and their parts are data
//! in the list of caches of `room.rs`.
//!
//! Some build tools lock their cache for one process, and another process asks the owner to free
//! it over the loopback. Each worker has a loopback of its own, so in a cache that workers share, a
//! build waits for a lock that it can never get.
//!
//! The snapshot holds one part of one cache whose builds have ended: the downloaded files and the
//! index of the tool, which belong together. Two indexes cannot be merged, so a snapshot comes
//! whole from one cache. At its end, the cache of a worker becomes the next snapshot if it
//! downloaded files, unless another worker gave one since its start: then its cache lacks those
//! downloads, and the snapshot stays. A snapshot never changes once it is made. The downloaded
//! files never change either, so the cache and the snapshot share them by hard links, read only.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use scratchcrew_base::flock::{self, Held};

pub struct OwnCache {
    pub name: &'static str,
    pub variable: &'static str,
    /// The part of the cache that becomes the snapshot.
    pub snapshot: &'static str,
    /// The folder in that part whose files never change once written, which are linked.
    pub fixed: &'static str,
    /// The folders of the cache that all workers share, as links to the folders of the same name in
    /// the shared cache of the tool. The tool locks these by locks of files.
    pub shared: &'static [&'static str],
    /// Files that each cache gets, with their text, such as a setting of the tool.
    pub files: &'static [(&'static str, &'static str)],
}

impl OwnCache {
    pub fn home(&self, tmp: &Path) -> PathBuf {
        tmp.join(format!("{}-home", self.name))
    }

    /// The place of the cache in the commands of a worker: its /tmp is the folder tmp of its room.
    pub fn place_for_commands(&self) -> String {
        format!("/tmp/{}-home", self.name)
    }
}

pub struct Seeds<'a> {
    root: PathBuf,
    cache: &'a OwnCache,
}

impl Seeds<'_> {
    pub fn new<'a>(root: &Path, cache: &'a OwnCache) -> Seeds<'a> {
        Seeds { root: root.join(format!("{}-seeds", cache.name)), cache }
    }

    fn current_file(&self) -> PathBuf {
        self.root.join("current")
    }

    fn snapshot(&self, number: u64) -> PathBuf {
        self.root.join(number.to_string())
    }

    fn current(&self) -> Option<u64> {
        std::fs::read_to_string(self.current_file()).ok()?.trim().parse().ok()
    }

    fn lock(&self) -> Result<Held> {
        let file = flock::open(&self.root.join("lock"))?;
        Held::wait(file).with_context(|| format!("cannot take the lock of the {} snapshots", self.cache.name))
    }

    /// The lock of a fill, which only reads the snapshot. Fills of several workers run at the same
    /// time, and a new snapshot waits for them.
    fn read_lock(&self) -> Result<Held> {
        let file = flock::open(&self.root.join("lock"))?;
        Held::wait_shared(file).with_context(|| format!("cannot take the lock of the {} snapshots", self.cache.name))
    }

    /// Fills the cache `home` with the current snapshot, links each shared folder to the one in
    /// `shared`, and writes the files of the tool. Gives the number of the snapshot, or None without
    /// one.
    pub fn fill(&self, home: &Path, shared: &Path) -> Result<Option<u64>> {
        std::fs::create_dir_all(home).with_context(|| format!("cannot make {}", home.display()))?;
        for (name, text) in self.cache.files {
            let file = home.join(name);
            std::fs::create_dir_all(file.parent().unwrap_or(home)).with_context(|| format!("cannot make the folder of {}", file.display()))?;
            std::fs::write(&file, text).with_context(|| format!("cannot write {}", file.display()))?;
        }
        for name in self.cache.shared {
            let folder = shared.join(name);
            std::fs::create_dir_all(&folder).with_context(|| format!("cannot make {}", folder.display()))?;
            std::os::unix::fs::symlink(&folder, home.join(name)).with_context(|| format!("cannot link {name} of {}", home.display()))?;
        }
        let _held = self.read_lock()?;
        let Some(number) = self.current() else { return Ok(None) };
        copy(&self.snapshot(number), &home.join(self.cache.snapshot), self.cache.fixed)?;
        Ok(Some(number))
    }

    /// Makes the snapshot part of the cache `home` the next snapshot if the current one is still
    /// `taken`, the one that the cache started from, and the cache downloaded files that the
    /// snapshot lacks. Gives whether it did. A cache without the part gives nothing.
    pub fn give_back(&self, home: &Path, taken: Option<u64>) -> Result<bool> {
        let part = home.join(self.cache.snapshot);
        // The commands of the worker wrote the cache, so a link in place of a folder leads elsewhere.
        if !std::fs::symlink_metadata(&part).is_ok_and(|m| m.is_dir()) || std::fs::symlink_metadata(home).is_ok_and(|m| m.is_symlink()) {
            return Ok(false);
        }
        let _held = self.lock()?;
        let current = self.current();
        if current != taken {
            return Ok(false);
        }
        // Most rooms download nothing, and a copy of the same files is no new snapshot.
        if let Some(number) = current
            && files(&part.join(self.cache.fixed)) <= files(&self.snapshot(number).join(self.cache.fixed))
        {
            return Ok(false);
        }
        let number = current.map_or(1, |n| n + 1);
        let new = self.snapshot(number);
        #[expect(clippy::let_underscore_must_use, reason = "the folder is usually not there, and the copy below fails if it cannot be used")]
        let _ = std::fs::remove_dir_all(&new);
        copy(&part, &new, self.cache.fixed)?;
        let written = self.root.join("current.new");
        std::fs::write(&written, number.to_string()).with_context(|| format!("cannot write {}", written.display()))?;
        std::fs::rename(&written, self.current_file()).with_context(|| format!("cannot replace {}", self.current_file().display()))?;
        // No cache reads an older snapshot: a fill reads it only under the lock.
        if let Some(old) = current {
            #[expect(clippy::let_underscore_must_use, reason = "an old snapshot that stays costs only its space")]
            let _ = std::fs::remove_dir_all(self.snapshot(old));
        }
        Ok(true)
    }
}

fn files(folder: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(folder) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(kind) if kind.is_dir() => files(&e.path()),
            Ok(kind) if kind.is_file() => 1,
            _ => 0,
        })
        .sum()
}

/// Copies the folder `from` to `to`, which must not exist yet. The files below a folder named
/// `fixed` become hard links, read only, and all other files copies. A link is left out, and so is
/// any other kind of file: the cache holds none, and a command could have put one there.
fn copy(from: &Path, to: &Path, fixed: &str) -> Result<()> {
    walk(from, to, fixed, false)
}

fn walk(from: &Path, to: &Path, fixed: &str, linked: bool) -> Result<()> {
    std::fs::create_dir_all(to).with_context(|| format!("cannot make {}", to.display()))?;
    for entry in std::fs::read_dir(from).with_context(|| format!("cannot read {}", from.display()))? {
        let entry = entry?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_dir() {
            walk(&source, &target, fixed, linked || entry.file_name() == fixed)?;
        } else if kind.is_file() && linked {
            let mut read_only = std::fs::metadata(&source)?.permissions();
            read_only.set_readonly(true);
            std::fs::set_permissions(&source, read_only).with_context(|| format!("cannot protect {}", source.display()))?;
            std::fs::hard_link(&source, &target).with_context(|| format!("cannot link {}", source.display()))?;
        } else if kind.is_file() {
            std::fs::copy(&source, &target).with_context(|| format!("cannot copy {}", source.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
