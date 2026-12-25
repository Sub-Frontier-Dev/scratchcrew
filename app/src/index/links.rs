//! Which source repositories a repository uses, and at which ref. This module owns the rule of
//! which sources the lookup of a repository searches: for each source at most one ref, so that an
//! answer never comes from a version that the repository does not use.
//!
//! The record is a file for each repository, keyed by its shared git folder, so that all its work
//! trees share it. A source that no repository records stays shared: every repository can search it
//! while it is the only indexed ref of its source and no library of the repository has another
//! version of it.

use super::source::Indexed;
use super::{Entry, Indexer, hash, read_json, write_json};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub place: String,
    /// The ref as the agent gave it. None is the default branch.
    pub reference: Option<String>,
    /// The ref that the lookup of the repository searches. One for each place.
    pub current: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Links {
    pub home: PathBuf,
    pub sources: Vec<Link>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Recorded {
    /// The ref is the one that the lookup searches, maybe in place of this earlier ref.
    Current { before: Option<Option<String>> },
    /// The repository keeps an earlier ref for its lookup. The new ref is only indexed.
    Extra { current: Option<String> },
}

impl Links {
    /// Record a ref of a source. The first ref of a place is the one that the lookup searches.
    /// A later ref replaces it only on `upgrade`, because an agent also indexes another release
    /// only to read it.
    pub fn record(&mut self, place: &str, reference: Option<&str>, upgrade: bool) -> Recorded {
        let reference = reference.map(String::from);
        let current = self.sources.iter().find(|l| l.place == place && l.current).map(|l| l.reference.clone());
        if !self.sources.iter().any(|l| l.place == place && l.reference == reference) {
            self.sources.push(Link { place: place.into(), reference: reference.clone(), current: false });
        }
        match current {
            Some(now) if now == reference => Recorded::Current { before: None },
            Some(now) if !upgrade => Recorded::Extra { current: now },
            before => {
                for link in self.sources.iter_mut().filter(|l| l.place == place) {
                    link.current = link.reference == reference;
                }
                Recorded::Current { before }
            }
        }
    }
}

fn shown(reference: Option<&str>) -> String {
    reference.map_or_else(|| "the default branch".to_string(), |r| format!("ref {r}"))
}

/// The versions of libraries of the repository that are another version of the source at
/// `reference`, such as `io.quarkus:quarkus-core` 3.40.2 against the source quarkus at 3.38.0.
/// Empty if the ref is no version, or if a library of that name has this version.
fn other_versions(place: &str, reference: Option<&str>, libraries: &[Entry]) -> Vec<String> {
    let Some(version) = reference.map(|r| r.trim_start_matches(['v', 'V'])).filter(|v| v.starts_with(|c: char| c.is_ascii_digit()) && v.contains('.')) else {
        return Vec::new();
    };
    let name = place.rsplit('/').next().unwrap_or_default().to_lowercase();
    let same: Vec<&Entry> = libraries.iter().filter(|e| e.name.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == name)).collect();
    if same.iter().any(|e| e.version == version) {
        return Vec::new();
    }
    let mut versions: Vec<String> = same.iter().map(|e| e.version.clone()).collect();
    versions.sort();
    versions.dedup();
    versions
}

/// The indexed sources that the lookup of a repository searches, and notes on the sources that
/// it leaves out. `links` are the sources of the repository, `elsewhere` the places that the records
/// of other repositories hold, and `libraries` the libraries of its catalogs.
pub fn searched(all: &[Indexed], links: Option<&Links>, elsewhere: &BTreeSet<&str>, libraries: &[Entry]) -> (Vec<Indexed>, Vec<String>) {
    let mut by_place: BTreeMap<&str, Vec<&Indexed>> = BTreeMap::new();
    for indexed in all {
        by_place.entry(indexed.place.as_str()).or_default().push(indexed);
    }
    let (mut found, mut notes) = (Vec::new(), Vec::new());
    for (place, projects) in by_place {
        let mut refs: Vec<Option<&str>> = projects.iter().map(|p| p.reference.as_deref()).collect();
        refs.dedup();
        let current = links.and_then(|l| l.sources.iter().find(|s| s.place == place && s.current));
        // A source of another repository is no source of this one, and a note on it would only be noise.
        if current.is_none() && elsewhere.contains(place) {
            continue;
        }
        let chosen = match current {
            Some(link) => {
                if !refs.contains(&link.reference.as_deref()) {
                    notes.push(format!("{place}: this repository uses {}, which is not indexed now. Index it again with code_index.", shown(link.reference.as_deref())));
                }
                Some(link.reference.as_deref())
            }
            None if refs.len() > 1 => {
                let list: Vec<String> = refs.iter().map(|r| shown(*r)).collect();
                notes.push(format!(
                    "{place} is indexed at {}. Not searched: index the ref that this repository uses with code_index, then code_lookup searches it.",
                    list.join(", ")
                ));
                None
            }
            None => {
                let only = refs.first().copied().flatten();
                let versions = other_versions(place, only, libraries);
                if versions.is_empty() {
                    Some(only)
                } else {
                    notes.push(format!(
                        "{place} at {} is not searched, because the libraries of this repository have version {}. Index the source at the version of the repository to read it.",
                        shown(only),
                        versions.join(", ")
                    ));
                    None
                }
            }
        };
        if let Some(reference) = chosen {
            found.extend(projects.iter().filter(|p| p.reference.as_deref() == reference).map(|p| (*p).clone()));
            let others = refs.iter().filter(|r| **r != reference).count();
            if current.is_some() && others > 0 {
                notes.push(format!("{place}: {others} more refs are indexed and not searched. Read them with their project names."));
            }
        }
    }
    (found, notes)
}

impl Indexer {
    fn links_file(&self, home: &Path) -> PathBuf {
        self.layout().repos().join(format!("sources-{:016x}.json", hash(home.as_os_str().as_encoded_bytes())))
    }

    pub fn links_of(&self, home: &Path) -> Option<Links> {
        read_json(&self.links_file(home))
    }

    pub fn all_links(&self) -> Vec<(PathBuf, Links)> {
        let entries = std::fs::read_dir(self.layout().repos()).into_iter().flatten().flatten();
        entries.filter(|e| e.file_name().to_string_lossy().starts_with("sources-")).filter_map(|e| read_json(&e.path()).map(|l| (e.path(), l))).collect()
    }

    /// Index a source repository, and record it as a source of the repository `home`, if one is given,
    /// so that its lookup searches one ref.
    pub async fn index_source_for(&self, home: Option<&Path>, source: &str, folder: Option<&str>, upgrade: bool) -> Result<String> {
        let mut text = self.source(source, folder).await?;
        if let Some(home) = home {
            let parsed = super::source::parse(source)?;
            text += &self.record_source(home, &parsed.place, parsed.reference.as_deref(), upgrade)?;
        }
        Ok(text)
    }

    pub fn record_source(&self, home: &Path, place: &str, reference: Option<&str>, upgrade: bool) -> Result<String> {
        let file = self.links_file(home);
        std::fs::create_dir_all(self.layout().repos())?;
        let _lock = scratchcrew_base::flock::Held::wait(scratchcrew_base::flock::open(&file.with_extension("lock"))?)?;
        let mut links = read_json::<Links>(&file).unwrap_or_else(|| Links { home: home.to_path_buf(), sources: Vec::new() });
        let recorded = links.record(place, reference, upgrade);
        write_json(&file, &links)?;
        Ok(match recorded {
            Recorded::Current { before: Some(before) } => {
                format!("code_lookup of this repository now searches {place} at {} in place of {}.\n", shown(reference), shown(before.as_deref()))
            }
            Recorded::Current { before: None } => format!("code_lookup of this repository searches {place} at {}.\n", shown(reference)),
            Recorded::Extra { current } => format!(
                "This repository uses {place} at {}, so code_lookup keeps searching that. Read this ref with the project name above. If the repository moves to this ref for good, call code_index again with upgrade: true.\n",
                shown(current.as_deref())
            ),
        })
    }

    pub fn sources_for(&self, home: Option<&Path>, libraries: &[Entry]) -> (Vec<Indexed>, Vec<String>) {
        // Without a repository, no record is that of another one.
        let others: Vec<Links> = match home.map(|h| self.links_file(h)) {
            Some(own) => self.all_links().into_iter().filter(|(file, _)| *file != own).map(|(_, links)| links).collect(),
            None => Vec::new(),
        };
        let elsewhere: BTreeSet<&str> = others.iter().flat_map(|links| links.sources.iter().map(|link| link.place.as_str())).collect();
        searched(&self.sources(), home.and_then(|h| self.links_of(h)).as_ref(), &elsewhere, libraries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn indexed(place: &str, reference: Option<&str>, path: Option<&str>) -> Indexed {
        let base = format!("src-{place}-{}", reference.unwrap_or("main")).replace('/', "-");
        let project = path.map_or(base.clone(), |p| format!("{base}-{p}"));
        Indexed { project, base, path: path.map(String::from), place: place.into(), url: format!("https://{place}"), reference: reference.map(String::from) }
    }

    fn library(name: &str, version: &str) -> Entry {
        serde_json::from_value(serde_json::json!({"ecosystem": "maven", "name": name, "version": version, "direct": true, "standard": false, "project": null, "note": null}))
            .unwrap()
    }

    fn names(found: &[Indexed]) -> Vec<&str> {
        found.iter().map(|i| i.project.as_str()).collect()
    }

    #[test]
    fn the_first_ref_is_searched_and_a_later_one_only_on_upgrade() {
        let mut links = Links::default();
        assert_eq!(links.record("h/jellyfin", Some("v10.11.11"), false), Recorded::Current { before: None });
        assert_eq!(links.record("h/jellyfin", Some("v12.0.0"), false), Recorded::Extra { current: Some("v10.11.11".into()) });
        assert_eq!(links.record("h/jellyfin", Some("v10.11.11"), false), Recorded::Current { before: None }, "the same ref again changes nothing");
        assert_eq!(links.record("h/jellyfin", Some("v12.0.0"), true), Recorded::Current { before: Some(Some("v10.11.11".into())) });
        assert_eq!(links.sources.iter().filter(|l| l.current).map(|l| l.reference.as_deref()).collect::<Vec<_>>(), [Some("v12.0.0")]);
        assert_eq!(links.sources.len(), 2, "the older ref stays recorded");
        assert_eq!(links.record("h/other", None, false), Recorded::Current { before: None }, "each source has its own current ref");
    }

    #[test]
    fn a_lookup_searches_one_ref_of_each_source() {
        let all = vec![
            indexed("h/jellyfin", Some("v10.11.11"), None),
            indexed("h/jellyfin", Some("v12.0.0"), None),
            indexed("h/quarkus", Some("3.40.2"), Some("core")),
            indexed("h/quarkus", Some("3.40.2"), Some("extensions")),
            indexed("h/postgres", None, None),
        ];
        // No record: a source with one ref is shared, a source with two refs is not searched.
        let (found, notes) = searched(&all, None, &BTreeSet::new(), &[]);
        assert_eq!(names(&found), ["src-h-postgres-main", "src-h-quarkus-3.40.2-core", "src-h-quarkus-3.40.2-extensions"]);
        assert!(notes.iter().any(|n| n.contains("h/jellyfin is indexed at ref v10.11.11, ref v12.0.0. Not searched")), "{notes:?}");
        // The record of the repository picks the ref, and the other ref gets a note.
        let mut links = Links::default();
        links.record("h/jellyfin", Some("v12.0.0"), false);
        let (found, notes) = searched(&all, Some(&links), &BTreeSet::new(), &[]);
        assert!(names(&found).contains(&"src-h-jellyfin-v12.0.0") && !names(&found).contains(&"src-h-jellyfin-v10.11.11"));
        assert!(notes.iter().any(|n| n.contains("1 more refs are indexed and not searched")), "{notes:?}");
        // A recorded ref that is not indexed any more.
        links.record("h/postgres", Some("17"), false);
        let (found, notes) = searched(&all, Some(&links), &BTreeSet::new(), &[]);
        assert!(!names(&found).contains(&"src-h-postgres-main"), "the shared default branch is another ref than the one of the repository");
        assert!(notes.iter().any(|n| n.contains("uses ref 17, which is not indexed now")), "{notes:?}");
    }

    #[test]
    fn a_source_that_another_repository_records_stays_out_of_the_lookup_of_this_one() {
        let all = vec![
            indexed("github.com/team/java-http", Some("v4.1.0"), None),
            indexed("github.com/team/java-json", None, Some("core")),
            indexed("h/jellyfin", Some("v10.11.11"), None),
            indexed("h/jellyfin", Some("v12.0.0"), None),
            indexed("h/postgres", None, None),
        ];
        let elsewhere = BTreeSet::from(["github.com/team/java-http", "github.com/team/java-json", "h/jellyfin"]);
        let (found, notes) = searched(&all, None, &elsewhere, &[]);
        assert_eq!(names(&found), ["src-h-postgres-main"], "only the source that no repository records is shared");
        assert!(notes.is_empty(), "no note on the refs of a source of another repository: {notes:?}");
        // A source that this repository records too is searched at its own ref.
        let mut links = Links::default();
        links.record("h/jellyfin", Some("v10.11.11"), false);
        let (found, _) = searched(&all, Some(&links), &elsewhere, &[]);
        assert_eq!(names(&found), ["src-h-jellyfin-v10.11.11", "src-h-postgres-main"]);
    }

    #[test]
    fn a_shared_source_of_another_version_than_the_libraries_is_not_searched() {
        let all = vec![indexed("github.com/quarkusio/quarkus", Some("3.38.0"), None)];
        let older = [library("io.quarkus:quarkus-core", "3.40.2"), library("io.quarkiverse.jdbc:quarkus-jdbc-sqlite", "3.0.11")];
        let (found, notes) = searched(&all, None, &BTreeSet::new(), &older);
        assert!(found.is_empty(), "{found:?}");
        assert!(notes[0].contains("libraries of this repository have version 3.0.11, 3.40.2"), "{notes:?}");
        let same = [library("io.quarkus:quarkus-core", "3.38.0"), library("io.quarkiverse.jdbc:quarkus-jdbc-sqlite", "3.0.11")];
        assert_eq!(searched(&all, None, &BTreeSet::new(), &same).0.len(), 1, "one library of that name at the version of the ref is enough");
        let unrelated = [library("org.jellyfin:sdk", "1.0")];
        assert_eq!(searched(&all, None, &BTreeSet::new(), &unrelated).0.len(), 1);
        let branch = vec![indexed("github.com/quarkusio/quarkus", None, None)];
        assert_eq!(searched(&branch, None, &BTreeSet::new(), &older).0.len(), 1, "a branch is no version");
    }
}
