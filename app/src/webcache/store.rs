//! The answers of the web cache on disk. Each answer is two files: `ID.body` with the body
//! as the server sent it, and `ID.json` with the status, the headers and the key.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use hudsucker::hyper::header::HeaderMap;
use serde::{Deserialize, Serialize};

use super::rules;

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Seconds that an answer stays valid.
    pub max_age: u64,
    /// Bytes of the largest body that is stored.
    pub max_entry: u64,
    /// Bytes of all bodies together.
    pub max_total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Meta {
    pub key: String,
    pub vary: Vec<(String, String)>,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    /// Seconds since 1970.
    pub stored: u64,
    pub size: u64,
}

#[derive(Default)]
struct Index {
    entries: HashMap<String, Meta>,
    by_key: HashMap<String, Vec<String>>,
    total: u64,
}

impl Index {
    fn insert(&mut self, id: String, meta: Meta) {
        self.total += meta.size;
        self.by_key.entry(meta.key.clone()).or_default().push(id.clone());
        self.entries.insert(id, meta);
    }

    fn remove(&mut self, id: &str) -> bool {
        let Some(meta) = self.entries.remove(id) else { return false };
        self.total -= meta.size;
        if let Some(ids) = self.by_key.get_mut(&meta.key) {
            ids.retain(|other| other != id);
            if ids.is_empty() {
                self.by_key.remove(&meta.key);
            }
        }
        true
    }
}

pub struct Store {
    dir: PathBuf,
    limits: Limits,
    index: Mutex<Index>,
}

impl Store {
    /// Open the store in `dir`. Answers that are too old or broken are deleted.
    pub fn open(dir: &Path, limits: Limits, now: u64) -> Result<Store> {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
        let store = Store { dir: dir.to_path_buf(), limits, index: Mutex::new(Index::default()) };
        let mut found = Vec::new();
        for entry in std::fs::read_dir(dir)?.flatten() {
            let path = entry.path();
            let (Some(id), Some(kind)) = (path.file_stem().and_then(|s| s.to_str()), path.extension().and_then(|s| s.to_str())) else {
                continue;
            };
            match kind {
                "json" => {
                    let meta = std::fs::read(&path).ok().and_then(|bytes| serde_json::from_slice::<Meta>(&bytes).ok());
                    let size = std::fs::metadata(store.body(id)).map(|m| m.len()).ok();
                    match meta {
                        Some(meta) if size == Some(meta.size) && !store.expired(&meta, now) => found.push((id.to_string(), meta)),
                        _ => store.delete_files(id),
                    }
                }
                // A body without a description, or one that was still written when scratchcrew stopped.
                "body" | "part" if !dir.join(format!("{id}.json")).exists() => {
                    #[expect(clippy::let_underscore_must_use, reason = "a file that stays is removed when the store opens next")]
                    let _ = std::fs::remove_file(&path);
                }
                _ => {}
            }
        }
        let gone = {
            let mut index = store.lock();
            for (id, meta) in found {
                index.insert(id, meta);
            }
            store.evict(&mut index, now)
        };
        gone.iter().for_each(|id| store.delete_files(id));
        Ok(store)
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Index> {
        self.index.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn body(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.body"))
    }

    fn expired(&self, meta: &Meta, now: u64) -> bool {
        now.saturating_sub(meta.stored) >= self.limits.max_age
    }

    fn delete_files(&self, id: &str) {
        #[expect(clippy::let_underscore_must_use, reason = "the entry is gone from the table, and a file that stays costs only its space")]
        let _ = std::fs::remove_file(self.dir.join(format!("{id}.json")));
        #[expect(clippy::let_underscore_must_use, reason = "the entry is gone from the table, and a file that stays costs only its space")]
        let _ = std::fs::remove_file(self.body(id));
    }

    pub fn find(&self, key: &str, request: &HeaderMap, now: u64) -> Option<(PathBuf, Meta)> {
        let (hit, old) = {
            let mut index = self.lock();
            let ids = index.by_key.get(key).cloned().unwrap_or_default();
            let mut old = Vec::new();
            let mut hit = None;
            for id in ids {
                let Some(meta) = index.entries.get(&id) else { continue };
                if self.expired(meta, now) {
                    old.push(id);
                } else if hit.is_none() && rules::vary_matches(&meta.vary, request) {
                    hit = Some((self.body(&id), meta.clone()));
                }
            }
            for id in &old {
                index.remove(id);
            }
            (hit, old)
        };
        old.iter().for_each(|id| self.delete_files(id));
        hit
    }

    pub fn begin(&self) -> (String, PathBuf) {
        let id = scratchcrew_base::paths::random_hex(16);
        let part = self.dir.join(format!("{id}.part"));
        (id, part)
    }

    /// Keep a body that was written to the path of `begin`. It replaces an older answer for
    /// the same request, and the oldest answers go when the store is too large.
    pub fn commit(&self, id: &str, meta: Meta, now: u64) -> Result<()> {
        let part = self.dir.join(format!("{id}.part"));
        if meta.size > self.limits.max_entry {
            #[expect(clippy::let_underscore_must_use, reason = "a part that stays is removed when the store opens next")]
            let _ = std::fs::remove_file(&part);
            return Ok(());
        }
        std::fs::rename(&part, self.body(id)).context("cannot keep the body")?;
        let json = self.dir.join(format!("{id}.json"));
        let temp = self.dir.join(format!("{id}.json.part"));
        std::fs::write(&temp, serde_json::to_vec(&meta)?).and_then(|()| std::fs::rename(&temp, &json)).inspect_err(|_| {
            #[expect(clippy::let_underscore_must_use, reason = "the error of the write is the answer")]
            let _ = std::fs::remove_file(&temp);
            self.delete_files(id);
        })?;
        let gone = {
            let mut index = self.lock();
            let same: Vec<String> =
                index.by_key.get(&meta.key).into_iter().flatten().filter(|other| index.entries.get(*other).is_some_and(|entry| entry.vary == meta.vary)).cloned().collect();
            for other in &same {
                index.remove(other);
            }
            index.insert(id.to_string(), meta);
            let mut gone = self.evict(&mut index, now);
            gone.extend(same);
            gone
        };
        gone.iter().for_each(|other| self.delete_files(other));
        Ok(())
    }

    /// Remove old answers, then the oldest ones until all fit. Returns the ids to delete.
    fn evict(&self, index: &mut Index, now: u64) -> Vec<String> {
        let mut by_age: Vec<(u64, String)> = index.entries.iter().map(|(id, m)| (m.stored, id.clone())).collect();
        by_age.sort();
        let mut gone = Vec::new();
        for (stored, id) in by_age {
            let old = now.saturating_sub(stored) >= self.limits.max_age;
            if !old && index.total <= self.limits.max_total {
                break;
            }
            index.remove(&id);
            gone.push(id);
        }
        gone
    }

    pub fn usage(&self) -> (usize, u64) {
        let index = self.lock();
        (index.entries.len(), index.total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hudsucker::hyper::header::{HeaderName, HeaderValue};

    const LIMITS: Limits = Limits { max_age: 100, max_entry: 10, max_total: 25 };

    fn folder() -> PathBuf {
        std::env::temp_dir().join(format!("scratchcrew-webcache-{}", scratchcrew_base::paths::random_hex(6)))
    }

    fn meta(key: &str, vary: &[(&str, &str)], stored: u64, size: u64) -> Meta {
        Meta {
            key: key.into(),
            vary: vary.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect(),
            status: 200,
            headers: vec![("content-type".into(), "text/plain".into())],
            stored,
            size,
        }
    }

    fn put(store: &Store, meta: Meta, now: u64) -> String {
        let (id, part) = store.begin();
        std::fs::write(&part, vec![b'x'; usize::try_from(meta.size).unwrap()]).unwrap();
        store.commit(&id, meta, now).unwrap();
        id
    }

    fn request(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (n, v) in pairs {
            map.insert(HeaderName::try_from(*n).unwrap(), HeaderValue::from_str(v).unwrap());
        }
        map
    }

    #[test]
    fn finds_an_answer_by_key_and_vary() {
        let dir = folder();
        let store = Store::open(&dir, LIMITS, 0).unwrap();
        put(&store, meta("GET https://a/x", &[("accept-encoding", "gzip")], 0, 5), 0);
        let (body, found) = store.find("GET https://a/x", &request(&[("accept-encoding", "gzip")]), 10).unwrap();
        assert_eq!(std::fs::read(body).unwrap().len(), 5);
        assert_eq!(found.status, 200);
        assert!(store.find("GET https://a/x", &request(&[("accept-encoding", "br")]), 10).is_none());
        assert!(store.find("GET https://a/y", &request(&[("accept-encoding", "gzip")]), 10).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_old_answer_is_gone() {
        let dir = folder();
        let store = Store::open(&dir, LIMITS, 0).unwrap();
        let id = put(&store, meta("GET https://a/x", &[], 0, 5), 0);
        assert!(store.find("GET https://a/x", &HeaderMap::new(), 99).is_some());
        assert!(store.find("GET https://a/x", &HeaderMap::new(), 100).is_none());
        assert!(!store.body(&id).exists());
        assert_eq!(store.usage(), (0, 0));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn size_caps_hold() {
        let dir = folder();
        let store = Store::open(&dir, LIMITS, 0).unwrap();
        // Larger than one entry may be: not kept.
        let big = put(&store, meta("GET https://a/big", &[], 0, 11), 0);
        assert!(!store.body(&big).exists());
        assert_eq!(store.usage(), (0, 0));
        // Three answers of 10 bytes do not fit into 25. The oldest goes first.
        let first = put(&store, meta("GET https://a/1", &[], 1, 10), 1);
        put(&store, meta("GET https://a/2", &[], 2, 10), 2);
        put(&store, meta("GET https://a/3", &[], 3, 10), 3);
        assert_eq!(store.usage(), (2, 20));
        assert!(store.find("GET https://a/1", &HeaderMap::new(), 3).is_none());
        assert!(!store.body(&first).exists());
        assert!(store.find("GET https://a/3", &HeaderMap::new(), 3).is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_new_answer_replaces_the_old_one() {
        let dir = folder();
        let store = Store::open(&dir, LIMITS, 0).unwrap();
        let old = put(&store, meta("GET https://a/x", &[], 0, 4), 0);
        put(&store, meta("GET https://a/x", &[], 5, 6), 5);
        assert_eq!(store.usage(), (1, 6));
        assert!(!store.body(&old).exists());
        assert_eq!(store.find("GET https://a/x", &HeaderMap::new(), 6).unwrap().1.size, 6);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_store_survives_a_restart() {
        let dir = folder();
        let store = Store::open(&dir, LIMITS, 0).unwrap();
        put(&store, meta("GET https://a/x", &[], 0, 4), 0);
        put(&store, meta("GET https://a/old", &[], 0, 4), 0);
        std::fs::write(dir.join("left.part"), b"half").unwrap();
        drop(store);
        let again = Store::open(&dir, Limits { max_age: 100, ..LIMITS }, 50).unwrap();
        assert_eq!(again.usage(), (2, 8));
        assert!(!dir.join("left.part").exists());
        let later = Store::open(&dir, LIMITS, 100).unwrap();
        assert_eq!(later.usage(), (0, 0));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
