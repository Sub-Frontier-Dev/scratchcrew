//! Which libraries outside of the index can hold a name. This module owns the order of the search and its limits. A name
//! that is wrong is common, so the search of the libraries that no job indexes ends after a short time, and the names
//! that a library does not have are kept for the next lookup.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::provider::Library;
use super::types_in::{Look, look};
use super::{hash, names, read_json, write_json};
use scratchcrew_base::flock::{self, Held};

/// How many libraries a lookup indexes that declare the name, and how many that only can have it.
pub(super) const MOST: usize = 2;
/// How long a lookup searches the libraries that no job indexes.
const LONGEST: Duration = Duration::from_secs(3);
/// How many names the file of the absent ones keeps.
const MOST_NAMES: usize = 100;
/// Another number makes the answers of older programs invalid. It goes up when `look` finds other names.
const FORMAT: u32 = 2;

/// The names that lookups did not find, each with the hashes of the libraries that do not have it.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Absent {
    format: u32,
    names: Vec<Missing>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Missing {
    name: String,
    /// The libraries whose files do not have the name at all.
    without_place: BTreeSet<u64>,
    without_declaration: BTreeSet<u64>,
}

/// How well a library fits the name, the best one first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    Declares(Reverse<usize>),
    Uses(Reverse<usize>),
    /// The search cannot look into it, so only the index can tell.
    Unknown,
}

/// How many libraries the lookup may still index. Those that declare the name have places of their own, because the
/// lookup can learn of them after the others.
#[derive(Clone, Copy)]
struct Room {
    declaring: usize,
    others: usize,
}

/// The search for one name.
#[derive(Clone)]
pub(super) struct Search {
    name: String,
    /// The parts in front of the name, such as the module, in small letters.
    owners: Vec<String>,
    file: PathBuf,
    missing: Missing,
    room: Room,
    /// What this lookup saw in the libraries that wait for the job, because it looks at them again and again.
    looked: BTreeMap<u64, Look>,
}

/// The libraries that a search found, the best ones first.
#[derive(Default)]
pub(super) struct Holders {
    pub libraries: Vec<Library>,
    /// How many libraries the search did not look into, or found and left out.
    pub left: usize,
}

impl Search {
    /// `file` keeps the names that no library has. `wanted` is the name as the caller gave it, which can have
    /// its module in front.
    pub(super) fn new(file: PathBuf, name: &str, wanted: &str) -> Search {
        let missing = kept(&file).names.into_iter().find(|missing| missing.name == name);
        let mut owners: Vec<String> = names::parts(wanted).iter().map(|part| part.to_lowercase()).collect();
        owners.pop();
        Search {
            room: Room { declaring: MOST, others: MOST },
            looked: BTreeMap::new(),
            name: name.into(),
            owners,
            file,
            missing: missing.unwrap_or_else(|| Missing { name: name.into(), ..Missing::default() }),
        }
    }

    /// The parts in front of the name that the name of the library has too.
    fn named(&self, library: &Library) -> usize {
        let of_library = library.name.to_lowercase();
        let of_library: Vec<&str> = of_library.split(|c: char| !c.is_alphanumeric()).collect();
        self.owners.iter().filter(|owner| of_library.contains(&owner.as_str())).count()
    }

    /// The libraries that a job indexes later and that can have the name, with those first that declare it.
    pub(super) fn waiting(&mut self, libraries: Vec<Library>, tree: &Path) -> Holders {
        let mut found = Vec::new();
        for library in libraries {
            let known = hash(library.project().as_bytes());
            if self.missing.without_place.contains(&known) {
                continue;
            }
            let seen = *self.looked.entry(known).or_insert_with(|| look(&library, tree, &self.name, true));
            let rank = match seen {
                Look::Holds { is_declared: true, places } => Rank::Declares(Reverse(places)),
                Look::Holds { is_declared: false, places } => Rank::Uses(Reverse(places)),
                Look::Unknown => Rank::Unknown,
                Look::Lacks => {
                    if !library.of_tree {
                        self.missing.without_place.insert(known);
                    }
                    continue;
                }
            };
            found.push(((Reverse(self.named(&library)), rank), library));
        }
        // A library that only uses the name does not help if another one declares it.
        if found.iter().any(|((_, rank), _)| matches!(rank, Rank::Declares(_))) {
            found.retain(|((_, rank), _)| !matches!(rank, Rank::Uses(_)));
        }
        found.sort_by_key(|(order, _)| *order);
        let (declaring, others): (Vec<_>, Vec<_>) = found.into_iter().partition(|((_, rank), _)| matches!(rank, Rank::Declares(_)));
        let count = declaring.len() + others.len();
        // The others get their turn once no library that declares the name can come in.
        let (room, best) = if declaring.is_empty() || self.room.declaring == 0 { (&mut self.room.others, others) } else { (&mut self.room.declaring, declaring) };
        let libraries: Vec<Library> = best.into_iter().take(*room).map(|(_, library)| library).collect();
        *room -= libraries.len();
        Holders { left: count - libraries.len(), libraries }
    }

    /// The first libraries that declare the name, of those that no job indexes. The one that the name mentions comes first, then
    /// the direct ones and those near them.
    pub(super) fn others(&mut self, mut libraries: Vec<Library>, tree: &Path) -> Holders {
        self.others_until(&mut libraries, tree, Instant::now() + LONGEST)
    }

    fn others_until(&mut self, libraries: &mut Vec<Library>, tree: &Path, end: Instant) -> Holders {
        libraries.retain(|library| {
            let known = hash(library.project().as_bytes());
            !self.missing.without_place.contains(&known) && !self.missing.without_declaration.contains(&known)
        });
        libraries.sort_by_key(|library| (Reverse(self.named(library)), !library.direct, library.near.is_none()));
        let mut holders = Holders { left: libraries.len(), ..Holders::default() };
        let mut unknown = Vec::new();
        for library in libraries.drain(..) {
            // Without room, the look still tells which libraries lack the name.
            if self.room.declaring > 0 && holders.libraries.len() == self.room.declaring || Instant::now() >= end {
                break;
            }
            holders.left -= 1;
            match look(&library, tree, &self.name, false) {
                Look::Holds { is_declared: true, .. } if self.room.declaring == 0 => holders.left += 1,
                Look::Holds { is_declared: true, .. } => holders.libraries.push(library),
                Look::Unknown => unknown.push(library),
                Look::Holds { .. } | Look::Lacks if library.of_tree => {}
                Look::Holds { .. } | Look::Lacks => {
                    self.missing.without_declaration.insert(hash(library.project().as_bytes()));
                }
            }
        }
        // Only the index can tell what these hold.
        self.room.declaring -= holders.libraries.len();
        let room = if holders.libraries.is_empty() { self.room.others.min(unknown.len()) } else { 0 };
        self.room.others -= room;
        holders.left += unknown.len() - room;
        holders.libraries.extend(unknown.into_iter().take(room));
        holders
    }

    /// Keeps what this search did not find.
    pub(super) fn keep(&self) {
        if self.missing.without_place.is_empty() && self.missing.without_declaration.is_empty() {
            return;
        }
        if let Err(e) = self.write() {
            tracing::debug!("cannot keep the names that no library has: {e:#}");
        }
    }

    fn write(&self) -> Result<()> {
        std::fs::create_dir_all(self.file.parent().context("the file has no folder")?)?;
        // Another lookup can write at the same time.
        let _alone = Held::wait(flock::open(&self.file.with_extension("lock"))?)?;
        let mut names = kept(&self.file).names;
        names.retain(|missing| missing.name != self.name);
        names.push(self.missing.clone());
        let names = names.split_off(names.len().saturating_sub(MOST_NAMES));
        write_json(&self.file, &Absent { format: FORMAT, names })
    }
}

fn kept(file: &Path) -> Absent {
    read_json(file).filter(|absent: &Absent| absent.format == FORMAT).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    fn library(dir: &Folder, name: &str, code: &str) -> Library {
        dir.file(&format!("{name}/a.x"), code);
        Library { ecosystem: "x".into(), name: name.into(), version: "1".into(), source: Some(dir.join(name)), include: vec![".x".into()], ..Library::default() }
    }

    fn names(holders: &Holders) -> Vec<&str> {
        holders.libraries.iter().map(|library| library.name.as_str()).collect()
    }

    #[test]
    fn the_library_that_the_name_mentions_comes_first_and_then_the_near_ones() {
        let dir = Folder::new("scratchcrew-search");
        let mut all: Vec<Library> = ["far", "near", "own", "example.org/x/codec"].map(|name| library(&dir, name, "class Config")).to_vec();
        for library in &mut all {
            (library.direct, library.near) = (library.name == "own", (library.name == "near").then(|| "own".into()));
        }
        let found = |wanted: &str| Search::new(dir.join("absent/list.json"), "Config", wanted).others(all.clone(), &dir.0);
        assert_eq!((names(&found("Config")), found("Config").left), (vec!["own", "near"], 2));
        for wanted in ["codec.Config", "codec::Config", "example.org/x/codec.Config", "Codec#Config()"] {
            assert_eq!(names(&found(wanted)), ["example.org/x/codec", "own"], "{wanted}");
        }
        let waiting = Search::new(dir.join("absent/list.json"), "Config", "codec.Config").waiting(all.clone(), &dir.0);
        assert_eq!((waiting.libraries.first().map(|library| library.name.as_str()), waiting.left), (Some("example.org/x/codec"), 2));
    }

    #[test]
    fn a_library_without_the_name_is_searched_once() {
        let dir = Folder::new("scratchcrew-search");
        let file = || dir.join("absent/list.json");
        let (fixed, of_tree) = (library(&dir, "fixed", "x"), Library { of_tree: true, ..library(&dir, "changes", "x") });
        for wrong in ["Gone", "Other"] {
            let mut search = Search::new(file(), wrong, wrong);
            assert!(search.others(vec![fixed.clone(), of_tree.clone()], &dir.0).libraries.is_empty());
            search.keep();
        }
        // The content of a library with a fixed version does not change, so only a new look sees this.
        for name in ["fixed", "changes"] {
            dir.file(&format!("{name}/a.x"), "class Gone");
        }
        assert_eq!(names(&Search::new(file(), "Gone", "Gone").others(vec![fixed.clone(), of_tree], &dir.0)), ["changes"]);
        assert_eq!(names(&Search::new(file(), "Gone", "Gone").waiting(vec![fixed], &dir.0)), ["fixed"], "a name without a declaration can have places");
    }

    #[test]
    fn a_search_out_of_time_says_how_many_libraries_it_left() {
        let dir = Folder::new("scratchcrew-search");
        let mut all = vec![library(&dir, "one", "class Name"), library(&dir, "two", "x")];
        let mut search = Search::new(dir.join("absent/list.json"), "Name", "Name");
        let found = search.others_until(&mut all, &dir.0, Instant::now());
        assert_eq!((found.libraries.len(), found.left), (0, 2));
        search.keep();
        assert!(!dir.join("absent/list.json").exists(), "nothing is known about a library that nobody searched");
    }

    #[test]
    fn a_library_that_the_search_cannot_look_into_is_never_left_out_unseen() {
        let dir = Folder::new("scratchcrew-search");
        let far = |name: &str| Library { ecosystem: "x".into(), name: name.into(), version: "1".into(), fetch: Some(r#"{"archive":"a.zip"}"#.into()), ..Library::default() };
        let all = || vec![library(&dir, "lacks", "x"), far("one"), far("two"), far("three")];
        let search = || Search::new(dir.join("absent/list.json"), "Name", "Name");
        for found in [search().waiting(all(), &dir.0), search().others(all(), &dir.0)] {
            assert_eq!((names(&found), found.left), (vec!["one", "two"], 1));
        }
        let with = || [all(), vec![library(&dir, "declares", "class Name")]].concat();
        let found = search().waiting(with(), &dir.0);
        assert_eq!((names(&found), found.left), (vec!["declares"], 3));
        let found = search().others(with(), &dir.0);
        assert_eq!((names(&found), found.left), (vec!["declares"], 3));
        let mut one = search();
        assert_eq!(one.waiting(all(), &dir.0).libraries.len(), MOST);
        let (again, others) = (one.waiting(vec![far("three")], &dir.0), one.others(with(), &dir.0));
        assert_eq!((names(&again), again.left, names(&others), others.left), (vec![], 1, vec!["declares"], 3), "the limit counts for the whole lookup");
        assert_eq!(names(&one.waiting(vec![library(&dir, "late", "class Name")], &dir.0)), ["late"], "one that declares the name has a place of its own");
    }
}
