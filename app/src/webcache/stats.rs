//! Counts of the web cache, in total and for each worker, kept in a small JSON file that
//! `scratchcrew dash` reads.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

pub const FILE: &str = "web-cache.json";
/// A worker that the proxy did not see for this long leaves the file.
const KEEP_WORKER: u64 = 14 * 86400;

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Counts {
    pub hits: u64,
    /// Requests that the store could answer later, fetched from the site.
    pub misses: u64,
    /// Requests that the cache left alone, such as a POST or a request with a login.
    pub passed: u64,
    pub stored: u64,
    pub hit_bytes: u64,
    pub miss_bytes: u64,
    pub refused: u64,
}

impl Counts {
    fn add(&mut self, other: &Counts) {
        self.hits += other.hits;
        self.misses += other.misses;
        self.passed += other.passed;
        self.stored += other.stored;
        self.hit_bytes += other.hit_bytes;
        self.miss_bytes += other.miss_bytes;
        self.refused += other.refused;
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Worker {
    #[serde(flatten)]
    pub counts: Counts,
    /// Seconds since 1970.
    pub last: u64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    pub updated: u64,
    pub total: Counts,
    pub workers: BTreeMap<String, Worker>,
    pub entries: u64,
    pub bytes: u64,
}

pub struct Stats {
    file: PathBuf,
    state: Mutex<(Snapshot, bool)>,
}

impl Stats {
    pub fn open(file: &Path) -> Stats {
        let snapshot = read(file).unwrap_or_default();
        Stats { file: file.to_path_buf(), state: Mutex::new((snapshot, false)) }
    }

    pub fn add(&self, worker: Option<&str>, change: Counts) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let (snapshot, dirty) = &mut *state;
        snapshot.total.add(&change);
        if let Some(id) = worker {
            let entry = snapshot.workers.entry(id.to_string()).or_default();
            entry.counts.add(&change);
            entry.last = super::now();
        }
        *dirty = true;
    }

    pub fn flush(&self, usage: (usize, u64)) {
        let snapshot = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let (snapshot, dirty) = &mut *state;
            let usage = (usage.0 as u64, usage.1);
            if !*dirty && (snapshot.entries, snapshot.bytes) == usage {
                return;
            }
            let now = super::now();
            snapshot.workers.retain(|_, w| now.saturating_sub(w.last) < KEEP_WORKER);
            (snapshot.entries, snapshot.bytes) = usage;
            snapshot.updated = now;
            *dirty = false;
            snapshot.clone()
        };
        let temp = self.file.with_extension("json.part");
        let written = serde_json::to_vec(&snapshot).map_err(std::io::Error::other).and_then(|bytes| std::fs::write(&temp, bytes)).and_then(|()| std::fs::rename(&temp, &self.file));
        if let Err(e) = written {
            tracing::warn!("web cache: cannot write {}: {e}", self.file.display());
        }
    }
}

pub fn read(file: &Path) -> Option<Snapshot> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// A worker id from the user name of the proxy address, as `worker_env` sets it.
pub fn worker_id(text: &str) -> Option<String> {
    let ok = !text.is_empty() && text.len() <= 64 && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    ok.then(|| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_go_to_the_total_and_the_worker() {
        let file = std::env::temp_dir().join(format!("scratchcrew-stats-{}.json", scratchcrew_base::paths::random_hex(6)));
        let stats = Stats::open(&file);
        stats.add(Some("w-1-2"), Counts { hits: 1, hit_bytes: 10, ..Counts::default() });
        stats.add(None, Counts { misses: 1, miss_bytes: 5, ..Counts::default() });
        stats.flush((3, 15));
        let read = read(&file).unwrap();
        assert_eq!((read.total.hits, read.total.misses, read.total.hit_bytes), (1, 1, 10));
        assert_eq!(read.workers["w-1-2"].counts.hits, 1);
        assert_eq!((read.entries, read.bytes), (3, 15));
        let again = Stats::open(&file);
        again.add(Some("w-1-2"), Counts { hits: 1, ..Counts::default() });
        again.flush((3, 15));
        assert_eq!(super::read(&file).unwrap().workers["w-1-2"].counts.hits, 2);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn only_plain_worker_ids_count() {
        assert_eq!(worker_id("w-1796676331-4242").as_deref(), Some("w-1796676331-4242"));
        assert_eq!(worker_id(""), None);
        assert_eq!(worker_id("a b"), None);
        assert_eq!(worker_id(&"x".repeat(65)), None);
    }
}
