//! File locks between processes. It owns two rules. A lock file is opened without truncation, and
//! never deleted. A lock is freed by an unlock, not by the close of its handle: a flock belongs to
//! the open file, and a child that another thread forks holds a copy of each handle until it
//! starts its program, so a close alone leaves the lock with that copy for a moment. A taker that
//! tries the lock in that moment would see a job that no longer runs.

use std::fs::{File, OpenOptions};
use std::path::Path;

use anyhow::{Context, Result};

/// Open the lock file at `path`, and make it and its folder if they are missing.
pub fn open(path: &Path) -> Result<File> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).with_context(|| format!("cannot make {}", folder.display()))?;
    }
    crate::shared_files::open(OpenOptions::new().create(true).truncate(false).write(true), path).with_context(|| format!("cannot open the lock {}", path.display()))
}

/// The tries to take a lock that only looks or readers hold, and the time between them. Readers that stay count as a
/// job after that.
const TRIES: u32 = 100;
const BETWEEN_TRIES: std::time::Duration = std::time::Duration::from_millis(2);

#[derive(Debug)]
pub struct Held {
    file: File,
}

impl Held {
    /// Wait until the lock of `file` is free, and take it alone. It blocks, so async code calls
    /// it in `spawn_blocking`.
    pub fn wait(file: File) -> std::io::Result<Held> {
        file.lock()?;
        Ok(Held { file })
    }

    /// Wait until no handle holds the lock of `file` alone, and take it together with other
    /// readers. It blocks like [`Held::wait`].
    pub fn wait_shared(file: File) -> std::io::Result<Held> {
        file.lock_shared()?;
        Ok(Held { file })
    }

    /// Take the lock alone, or give None if a job holds it. A look of [`held_elsewhere`] holds it too, but only for
    /// a moment and together with others, so the try after it counts.
    pub fn try_take(file: File) -> std::io::Result<Option<Held>> {
        for _ in 0..TRIES {
            match file.try_lock() {
                Ok(()) => return Ok(Some(Held { file })),
                Err(std::fs::TryLockError::WouldBlock) if held_elsewhere(&file)? => return Ok(None),
                Err(std::fs::TryLockError::WouldBlock) => std::thread::sleep(BETWEEN_TRIES),
                Err(std::fs::TryLockError::Error(e)) => return Err(e),
            }
        }
        Ok(None)
    }

    /// A copy of the handle, as a child that another thread forks holds it until it starts. Only
    /// tests call it, also those of other crates, so it is no test item of this crate alone.
    pub fn forked_copy(&self) -> std::io::Result<File> {
        self.file.try_clone()
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // The close after this frees the lock too, so a failed unlock only lets a forked copy of
        // the handle hold it until that child starts its program.
        #[expect(clippy::let_underscore_must_use, reason = "the close after this frees the lock too")]
        let _ = self.file.unlock();
    }
}

/// True if another handle holds the lock of `file`. A look that gets the lock frees it at once.
pub fn held_elsewhere(file: &File) -> std::io::Result<bool> {
    match file.try_lock_shared() {
        Ok(()) => file.unlock().map(|()| false),
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    fn folder() -> Folder {
        Folder::new("scratchcrew-flock")
    }

    #[test]
    fn a_lock_is_free_when_it_is_dropped_while_a_copy_of_its_handle_lives() {
        let dir = folder();
        let path = dir.join("deep/a.lock");
        let waited = Held::wait(open(&path).unwrap()).unwrap();
        assert!(Held::try_take(open(&path).unwrap()).unwrap().is_none(), "a second taker does not get it while it is held");
        let forked = waited.forked_copy().unwrap();
        drop(waited);
        let taken = Held::try_take(open(&path).unwrap()).unwrap().expect("a second taker gets the lock at once");
        let forked_too = taken.forked_copy().unwrap();
        drop(taken);
        assert!(Held::wait(open(&path).unwrap()).is_ok(), "a lock from try_take is free when it is dropped too");
        drop((forked, forked_too));
        assert!(path.exists(), "the lock file stays");
    }

    #[test]
    fn a_look_sees_a_holder_and_leaves_the_lock_free() {
        let dir = folder();
        let path = dir.join("b.lock");
        let look = open(&path).unwrap();
        let forked = look.try_clone().unwrap();
        assert!(!held_elsewhere(&look).unwrap(), "nobody holds it");
        let taken = Held::try_take(open(&path).unwrap()).unwrap();
        assert!(taken.is_some(), "a taker gets it after a look, while a copy of the look's handle lives");
        assert!(held_elsewhere(&look).unwrap(), "a look sees the holder");
        drop((taken, forked));
        std::fs::write(&path, "kept").unwrap();
        drop(open(&path).unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "kept", "open does not truncate");
    }

    #[test]
    fn readers_hold_a_lock_together_and_a_writer_waits_for_all_of_them() {
        let path = folder().join("lock");
        let (one, two) = (Held::wait_shared(open(&path).unwrap()).unwrap(), Held::wait_shared(open(&path).unwrap()).unwrap());
        assert!(Held::try_take(open(&path).unwrap()).unwrap().is_none(), "a writer does not get in beside readers");
        drop(one);
        assert!(Held::try_take(open(&path).unwrap()).unwrap().is_none(), "one reader is still there");
        drop(two);
        let writer = Held::try_take(open(&path).unwrap()).unwrap().expect("the lock is free after the last reader");
        assert!(open(&path).unwrap().try_lock_shared().is_err(), "no reader gets in beside a writer");
        drop(writer);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_look_at_a_lock_never_makes_a_taker_believe_that_a_job_holds_it() {
        let dir = Folder::new("scratchcrew-flock");
        let path = dir.join("busy.lock");
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|threads| {
            for _ in 0..3 {
                threads.spawn(|| {
                    let file = open(&path).unwrap();
                    while !done.load(std::sync::atomic::Ordering::Relaxed) {
                        held_elsewhere(&file).unwrap();
                        std::thread::yield_now();
                    }
                });
            }
            let missed = (0..300).filter(|_| Held::try_take(open(&path).unwrap()).unwrap().is_none()).count();
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            assert_eq!(missed, 0);
        });
    }
}
