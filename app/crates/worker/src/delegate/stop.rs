//! What a worker, or a check command, leaves on this computer while it runs: its run folder, its
//! room and the copy of a reviewer. They go at its end, also when a signal stops it. Then its
//! processes are stopped first.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::signal::unix::{Signal, SignalKind, signal};

use scratchcrew_base::procs;

/// The time that the processes of a stopped worker get to end by themselves.
pub(super) const GRACE: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Left {
    run: Option<PathBuf>,
    room: Option<PathBuf>,
    copy: Option<(PathBuf, PathBuf)>,
}

#[derive(Default)]
pub(super) struct Leftovers {
    left: Mutex<Left>,
    stopping: AtomicBool,
}

/// Removes the leftovers when the worker ends.
pub(super) struct Guard(pub Arc<Leftovers>);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.remove();
    }
}

impl Leftovers {
    /// The leftovers of this process, which a signal that stops it removes too.
    pub(crate) fn watch() -> Arc<Leftovers> {
        let left = Arc::new(Leftovers::default());
        let signals = [(SignalKind::terminate(), 15), (SignalKind::interrupt(), 2), (SignalKind::hangup(), 1)];
        for (kind, number) in signals {
            // Without a handler, the signal ends scratchcrew at once, and only the leftovers stay.
            let Ok(signal) = signal(kind) else { continue };
            tokio::spawn(end_at(signal, number, left.clone()));
        }
        left
    }

    pub(crate) fn run(&self, folder: &Path) {
        self.lock().run = Some(folder.to_path_buf());
    }

    pub(crate) fn room(&self, tmp: &Path) {
        self.lock().room = Some(tmp.to_path_buf());
    }

    pub(crate) fn copy(&self, repo: &Path, work: &Path) {
        self.lock().copy = Some((repo.to_path_buf(), work.to_path_buf()));
    }

    /// Waits for the end of scratchcrew if a signal stops it. A step that comes after the end of a child
    /// calls this first, so that a worker that is being stopped starts nothing new.
    pub(crate) fn hold(&self) {
        while self.stopping.load(Ordering::SeqCst) {
            std::thread::park();
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Left> {
        self.left.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Each leftover is removed once. A second caller waits until the first one is done.
    fn remove(&self) {
        let mut left = self.lock();
        if let Some(run) = left.run.take()
            && let Err(error) = std::fs::remove_dir_all(&run)
        {
            eprintln!("scratchcrew: cannot remove {}: {error}", run.display());
        }
        if let Some(tmp) = left.room.take()
            && let Err(error) =
                scratchcrew_base::paths::cache_dir().and_then(|cache| scratchcrew_sandbox::room::Room::remove(&scratchcrew_sandbox::room::Folders::new(&cache), &tmp))
        {
            eprintln!("scratchcrew: {error:#}");
        }
        if let Some((repo, work)) = left.copy.take() {
            scratchcrew_base::git::remove_worktree(&repo, &work);
        }
    }
}

async fn end_at(mut signal: Signal, number: i32, left: Arc<Leftovers>) {
    signal.recv().await;
    left.stopping.store(true, Ordering::SeqCst);
    let ended = tokio::task::spawn_blocking(move || {
        stop_below();
        left.remove();
    });
    #[expect(clippy::let_underscore_must_use, reason = "the process ends either way, with the status of the signal")]
    let _ = ended.await;
    std::process::exit(128 + number);
}

/// Stops each process below this one, and waits until they are gone.
fn stop_below() {
    let me = std::process::id();
    let below = || {
        let mut all = procs::tree(me, &procs::children());
        all.retain(|pid| *pid != me && procs::start_ticks(*pid).is_some());
        all
    };
    procs::signal(&below(), "TERM");
    let deadline = Instant::now() + GRACE;
    while !below().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    procs::signal(&below(), "KILL");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_leftovers_go_once_and_a_room_that_is_none_stays() {
        let root = std::env::temp_dir().join(format!("scratchcrew-left-{}", scratchcrew_base::paths::random_hex(6)));
        let (run, other) = (root.join("run"), root.join("other/tmp"));
        std::fs::create_dir_all(run.join("a")).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let left = Arc::new(Leftovers::default());
        left.run(&run);
        left.room(&other);
        drop(Guard(left.clone()));
        assert!(!run.exists() && other.exists(), "a folder outside the rooms of scratchcrew is not removed");
        std::fs::create_dir_all(&run).unwrap();
        left.remove();
        assert!(run.exists(), "a second removal has nothing to do");
        std::fs::remove_dir_all(root).unwrap();
    }
}
