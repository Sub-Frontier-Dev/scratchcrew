//! The layout of the folder of a run: `PLAN.run` next to the plan. It names the files that more
//! than one process reads: `scratchcrew run` (mod.rs) writes them, `scratchcrew wait` (wait.rs) reads them, and
//! a call of `scratchcrew run --resume` hands its decisions to a run that runs (decide.rs). It also owns
//! the gate, the lock that orders the looks of these processes at the lock of the run. The files
//! of each task, such as its report and its review, are named in jobs.rs.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use scratchcrew_base::flock::{self, Held};

pub struct RunFolder(PathBuf);

impl RunFolder {
    pub fn of(plan: &Path) -> RunFolder {
        RunFolder(plan.with_extension("run"))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn lock(&self) -> PathBuf {
        self.0.join("lock")
    }

    pub fn state(&self) -> PathBuf {
        self.0.join("state.json")
    }

    pub fn summary(&self) -> PathBuf {
        self.0.join("summary.md")
    }

    pub fn log(&self) -> PathBuf {
        self.0.join("log.txt")
    }

    pub fn shown(&self) -> PathBuf {
        self.0.join("shown.json")
    }

    /// The lock around each look at the lock of the run. See `take_gate`.
    fn gate(&self) -> PathBuf {
        self.0.join("gate.lock")
    }

    /// Wait for the gate of the run, and hold it until it is dropped. The gate is a lock that each
    /// process holds while it looks at the lock of the run, and while it does a step that must not fall
    /// between two such looks: the start of `scratchcrew run`, the hand-over of decisions, the end of a run and
    /// the probe of `scratchcrew wait`. So a probe never makes a start see a run that does not run, and no
    /// decision comes after the last look of a run.
    pub(crate) fn take_gate(&self) -> Result<Held> {
        let path = self.gate();
        Held::wait(flock::open(&path)?).with_context(|| format!("cannot lock {}", path.display()))
    }

    fn decisions(&self) -> PathBuf {
        self.0.join("decisions")
    }

    /// A new file of decisions. Its name sorts by the time `micros`, and `id` keeps two calls
    /// apart. The second path is the one that it is written to first.
    pub fn new_decision(&self, micros: u64, id: &str) -> (PathBuf, PathBuf) {
        let file = self.decisions().join(format!("{micros:020}-{id}.{DECISION}"));
        (file.clone(), file.with_extension(format!("{DECISION}.tmp")))
    }

    /// The files of decisions that wait, oldest first. A file that is still being written does not
    /// count.
    pub fn pending_decisions(&self) -> Result<Vec<PathBuf>> {
        let dir = self.decisions();
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", dir.display())),
        };
        let mut files = Vec::new();
        for entry in entries {
            let path = entry.with_context(|| format!("cannot read {}", dir.display()))?.path();
            if path.extension().is_some_and(|e| e == DECISION) {
                files.push(path);
            }
        }
        files.sort();
        Ok(files)
    }
}

const DECISION: &str = "json";

/// Adds one line to the log of a run, with the time of day in front. Each writer of the log calls
/// this, so each line has the same form.
pub fn log_line(log: &Path, line: &str) {
    let time = scratchcrew_base::clock::utc_time(scratchcrew_base::clock::now_secs());
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
        #[expect(clippy::let_underscore_must_use, reason = "a lost line of the log costs only the log, and the run goes on")]
        let _ = writeln!(file, "{time}: {line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gate_is_held_by_one_side_at_a_time() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-gate-{}", scratchcrew_base::paths::random_hex(6)));
        let folder = RunFolder::of(&dir.join("plan.md"));
        std::fs::create_dir_all(folder.path()).unwrap();
        let gate = folder.take_gate().unwrap();
        assert!(Held::try_take(flock::open(&folder.gate()).unwrap()).unwrap().is_none(), "a second taker waits while the gate is taken");
        drop(gate);
        assert!(Held::try_take(flock::open(&folder.gate()).unwrap()).unwrap().is_some(), "the gate is free when it is dropped");
        assert!(folder.gate().exists(), "the lock file stays");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
