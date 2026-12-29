//! Removing projects of the code index, which grows with each library version and source ref
//! that agents index. This module owns the rules of what may go.
//!
//! Only projects that `scratchcrew` made count: libraries under `cache/lib`, sources under `cache/src`,
//! and the graphs of repositories and work trees that a catalog names. Graphs that a person made
//! with the graph program are never touched.

use super::cache::{Copy, Layout};
use super::source::{self, Indexed};
use super::{Catalog, Indexer, project_name, read_json};
use anyhow::{Context, Result};
use scratchcrew_base::flock::{self, Held};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Project {
    pub name: String,
    pub root: PathBuf,
    pub bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    Library,
    Source,
    Repository,
    Other,
}

/// What to remove. Nothing set means: only list.
#[derive(Debug, Default, Clone)]
pub struct Wanted {
    /// Libraries that no repository lists, graphs of repositories whose folder is gone, and
    /// sources that only repositories that are gone recorded.
    pub unused: bool,
    /// Libraries by name, with or without a version: `group:artifact[:version]`,
    /// `name@version`, `name version` or `name`.
    pub libraries: Vec<String>,
    pub sources: Vec<String>,
    pub force: bool,
}

impl Wanted {
    fn removes(&self) -> bool {
        self.unused || !self.libraries.is_empty() || !self.sources.is_empty()
    }
}

#[derive(Debug, Default)]
pub(crate) struct Uses {
    /// Project to the roots of the existing repositories and work trees that list it.
    pub by: BTreeMap<String, BTreeSet<PathBuf>>,
    pub repositories: BTreeSet<String>,
    /// Sources as place and ref that an existing repository records.
    pub sources: BTreeSet<(String, Option<String>)>,
    /// Sources that any repository records, also one that is gone.
    pub recorded: BTreeSet<(String, Option<String>)>,
}

impl Uses {
    pub(crate) fn of(catalogs: &[Catalog]) -> Uses {
        let mut uses = Uses::default();
        for catalog in catalogs {
            uses.repositories.insert(catalog.project.clone());
            if !catalog.root.exists() {
                continue;
            }
            let listed = catalog.libraries.iter().chain(&catalog.related).filter_map(|e| e.project.clone());
            for project in listed.chain(std::iter::once(catalog.project.clone())) {
                uses.by.entry(project).or_default().insert(catalog.root.clone());
            }
        }
        uses
    }

    pub(crate) fn with_links(mut self, links: &[super::links::Links]) -> Uses {
        for record in links {
            for link in &record.sources {
                let key = (link.place.clone(), link.reference.clone());
                if record.home.exists() {
                    self.sources.insert(key.clone());
                }
                self.recorded.insert(key);
            }
        }
        self
    }
}

pub(crate) fn kind_of(project: &Project, cache: &Path, uses: &Uses) -> Kind {
    if project.root.starts_with(cache.join("lib")) {
        Kind::Library
    } else if project.root.starts_with(cache.join("src")) {
        Kind::Source
    } else if uses.repositories.contains(&project.name) {
        Kind::Repository
    } else {
        Kind::Other
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Verdict {
    Remove(String),
    Keep(String),
}

/// True if the library project `project` is the library `wanted`. Project names have the form
/// `lib-ECOSYSTEM-NAME-VERSION`, with `-signatures` for a library of signatures only.
pub(crate) fn library_matches(project: &str, wanted: &str) -> bool {
    let wanted = wanted.trim();
    let (name, version) = if let Some((name, version)) = wanted.split_once('@').or_else(|| wanted.split_once(' ')) {
        (name.trim().to_string(), Some(version.trim().to_string()))
    } else {
        let parts: Vec<&str> = wanted.split(':').collect();
        match parts.as_slice() {
            [group, artifact, version] => (format!("{group}:{artifact}"), Some(version.to_string())),
            _ => (wanted.to_string(), None),
        }
    };
    let name = project_name(&name.replace(':', "."));
    let Some(rest) = project.strip_prefix("lib-").and_then(|r| r.split_once('-')).map(|(_, r)| r) else { return false };
    let Some(after) = rest.strip_prefix(&format!("{name}-")) else { return false };
    let after = after.strip_suffix("-signatures").unwrap_or(after);
    match version {
        Some(version) => after == project_name(&version),
        // The rest must be a version alone, so that "quarkus" does not take "quarkus-core".
        None => after.starts_with(|c: char| c.is_ascii_digit()),
    }
}

pub(crate) fn source_matches(indexed: &Indexed, wanted: &str) -> bool {
    let Ok(wanted) = source::parse(wanted) else { return false };
    indexed.place == wanted.place && wanted.reference.as_ref().is_none_or(|r| indexed.reference.as_ref() == Some(r))
}

pub(crate) fn decide(project: &Project, kind: Kind, uses: &Uses, wanted: &Wanted, sources: &[Indexed]) -> Option<Verdict> {
    let users = uses.by.get(&project.name).filter(|u| !u.is_empty());
    let named_by = |list: &[PathBuf]| list.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ");
    match kind {
        Kind::Other => None,
        Kind::Library => {
            let named = wanted.libraries.iter().any(|w| library_matches(&project.name, w));
            match users {
                Some(users) if named && !wanted.force => {
                    Some(Verdict::Keep(format!("used by {}. Give --force to remove it anyway", named_by(&users.iter().cloned().collect::<Vec<_>>()))))
                }
                _ if named => Some(Verdict::Remove("named".into())),
                None if wanted.unused => Some(Verdict::Remove("no repository lists it".into())),
                _ => None,
            }
        }
        Kind::Source => {
            let record = sources.iter().find(|s| s.project == project.name)?;
            let key = (record.place.clone(), record.reference.clone());
            if wanted.sources.iter().any(|w| source_matches(record, w)) {
                if uses.sources.contains(&key) && !wanted.force {
                    return Some(Verdict::Keep("a repository records it as its source. Give --force to remove it anyway".into()));
                }
                Some(Verdict::Remove("named".into()))
            } else if wanted.unused && uses.recorded.contains(&key) && !uses.sources.contains(&key) {
                // A source that no repository recorded is shared, and stays.
                Some(Verdict::Remove("the repositories that used it are gone".into()))
            } else {
                None
            }
        }
        Kind::Repository => (wanted.unused && !project.root.exists()).then(|| Verdict::Remove("its folder is gone".into())),
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{} MB", bytes.div_ceil(1024 * 1024))
}

impl Indexer {
    async fn listed(&self) -> Result<Vec<Project>> {
        Ok(self.all_projects(true).await?.into_iter().map(|p| Project { name: p.name, root: p.root_path, bytes: p.size_bytes }).collect())
    }

    fn all_catalogs(&self) -> Vec<(PathBuf, Catalog)> {
        let entries = std::fs::read_dir(self.layout().repos()).into_iter().flatten().flatten();
        entries.filter_map(|e| read_json::<Catalog>(&e.path()).map(|c| (e.path(), self.with_related(c)))).collect()
    }

    pub async fn clean(self: &Arc<Self>, wanted: &Wanted, dry: bool) -> Result<String> {
        let projects = self.listed().await?;
        let catalogs = self.all_catalogs();
        let links = self.all_links();
        let uses = Uses::of(&catalogs.iter().map(|(_, c)| c.clone()).collect::<Vec<_>>()).with_links(&links.iter().map(|(_, l)| l.clone()).collect::<Vec<_>>());
        let sources = self.sources();
        if !wanted.removes() {
            return self.listing(&projects, &catalogs, &uses, &sources);
        }
        let mut out = String::new();
        let (mut freed, mut removed) = (0, 0);
        for project in &projects {
            let kind = kind_of(project, &self.cache, &uses);
            match decide(project, kind, &uses, wanted, &sources) {
                Some(Verdict::Keep(why)) => writeln!(out, "kept {}: {why}", project.name)?,
                Some(Verdict::Remove(why)) => {
                    let folder = if kind == Kind::Repository { 0 } else { super::copy::folder_bytes(&project.root) };
                    if !dry && !self.remove(project, kind, &catalogs, &sources).await? {
                        writeln!(out, "kept {}: an index job uses it now. Run scratchcrew clean again later", project.name)?;
                        continue;
                    }
                    freed += project.bytes + folder;
                    removed += 1;
                    writeln!(out, "{} {} ({why}, {})", if dry { "would remove" } else { "removed" }, project.name, megabytes(project.bytes + folder))?;
                }
                None => {}
            }
        }
        if wanted.unused {
            let known: Vec<Catalog> = catalogs.iter().map(|(_, c)| c.clone()).collect();
            for (line, bytes) in self.clean_beside_graphs(&projects, &known, dry)? {
                writeln!(out, "{line}")?;
                freed += bytes.unwrap_or_default();
                removed += usize::from(bytes.is_some());
            }
        }
        if wanted.unused && !dry {
            for (file, record) in &links {
                if !record.home.exists() {
                    #[expect(clippy::let_underscore_must_use, reason = "a link without a home that stays is found again by the next clean")]
                    let _ = std::fs::remove_file(file);
                }
            }
        }
        writeln!(out, "{} {removed} projects, {}.", if dry { "Would remove" } else { "Removed" }, megabytes(freed))?;
        if wanted.unused {
            out += "Sources that no repository recorded stay, because every repository can use them. Remove them with --source.\n";
        }
        Ok(out)
    }

    /// The projects of the index and the documentation on the disk, each with its size and its users.
    fn listing(self: &Arc<Self>, projects: &[Project], catalogs: &[(PathBuf, Catalog)], uses: &Uses, sources: &[Indexed]) -> Result<String> {
        let mut out = String::new();
        let mut rows: Vec<(Kind, &Project)> = projects.iter().map(|p| (kind_of(p, &self.cache, uses), p)).filter(|(k, _)| *k != Kind::Other).collect();
        rows.sort_by(|a, b| (a.0, &a.1.name).cmp(&(b.0, &b.1.name)));
        for (kind, project) in rows {
            let folder = if kind == Kind::Repository { 0 } else { super::copy::folder_bytes(&project.root) };
            let users = match sources.iter().find(|s| s.project == project.name).map(|s| (s.place.clone(), s.reference.clone())) {
                Some(key) if uses.sources.contains(&key) => "recorded by a repository".to_string(),
                Some(key) if uses.recorded.contains(&key) => "recorded only by repositories that are gone".to_string(),
                Some(_) => "shared".to_string(),
                None => format!("used by {} repositories", uses.by.get(&project.name).map_or(0, BTreeSet::len)),
            };
            writeln!(out, "{kind:?}\t{}\t{}\t{users}", project.name, megabytes(project.bytes + folder))?;
        }
        for doc in self.docs_on_disk(&catalogs.iter().map(|(_, c)| c.clone()).collect::<Vec<_>>()) {
            writeln!(out, "Documentation\t{}\t{}\t{}", doc.id, megabytes(doc.bytes), if doc.is_used { "used" } else { "unused" })?;
        }
        out += "Remove with --unused, --library NAME[@VERSION] or --source URL[@REF]. Add --dry-run to see what would go.\n";
        Ok(out)
    }

    /// Remove one project: its graph, its copy in the cache and its records. It holds the lock of
    /// the project, and of a clone that it removes, so that no index job uses them meanwhile. Lock
    /// files stay: see `cache`.
    /// Gives false if an index job holds the project, which then stays.
    async fn remove(&self, project: &Project, kind: Kind, catalogs: &[(PathBuf, Catalog)], sources: &[Indexed]) -> Result<bool> {
        let layout = self.layout();
        let copy = match kind {
            Kind::Library => Some(Copy::Library),
            Kind::Source => Some(Copy::Source),
            Kind::Repository | Kind::Other => None,
        };
        let _lock = match copy {
            Some(c) => match Held::try_take(flock::open(&layout.lock(c, &project.name))?)? {
                Some(held) => Some(held),
                None => return Ok(false),
            },
            None => None,
        };
        self.graph("delete_project", json!({"project": project.name})).await?;
        if let Some(copy) = copy {
            #[expect(clippy::let_underscore_must_use, reason = "a copy that stays costs only its space")]
            let _ = std::fs::remove_dir_all(layout.copy(copy, &project.name));
            scratchcrew_base::shared_files::remove_mark(layout.done(copy, &project.name))?;
        }
        if kind == Kind::Source
            && let Some(record) = sources.iter().find(|s| s.project == project.name)
            && !sources.iter().any(|s| s.base == record.base && s.project != project.name && layout.done(Copy::Source, &s.project).exists())
        {
            // No other folder of this source is left, so its clone is no use. A folder job that
            // runs now holds the lock of the clone, and then the clone stays.
            if let Some(_clone) = Held::try_take(flock::open(&layout.clone_lock(&record.base))?)? {
                #[expect(clippy::let_underscore_must_use, reason = "a clone that stays costs only its space, and the next download checks its id")]
                let _ = std::fs::remove_dir_all(layout.clone(&record.base));
                scratchcrew_base::shared_files::remove_mark(layout.clone_id(&record.base))?;
            }
        }
        if kind == Kind::Repository {
            for (file, catalog) in catalogs.iter().filter(|(_, c)| c.project == project.name) {
                scratchcrew_base::shared_files::remove_mark(file)?;
                scratchcrew_base::shared_files::remove_mark(self.related_file(catalog))?;
            }
        }
        Ok(true)
    }

    /// The documentations on this computer. None without the docs.
    fn docs_on_disk(self: &Arc<Self>, catalogs: &[Catalog]) -> Vec<super::OnDisk> {
        self.docs.as_ref().map(|docs| docs.on_disk(self, catalogs)).unwrap_or_default()
    }

    /// Remove a documentation. False if a job uses it now, and without the docs.
    fn remove_docs(self: &Arc<Self>, id: &str) -> Result<bool> {
        self.docs.as_ref().map_or(Ok(false), |docs| docs.remove(self, id))
    }

    /// Remove the documentation that no repository uses, the downloads of an earlier version, and what stopped jobs left. Gives a line for each,
    /// with its size unless it stays. With `dry`, nothing is removed.
    fn clean_beside_graphs(self: &Arc<Self>, projects: &[Project], catalogs: &[Catalog], dry: bool) -> Result<Vec<(String, Option<u64>)>> {
        let done = if dry { "would remove" } else { "removed" };
        let mut lines = Vec::new();
        for doc in self.docs_on_disk(catalogs).iter().filter(|d| !d.is_used) {
            lines.push(if dry || self.remove_docs(&doc.id)? {
                (format!("{done} the documentation {} (no repository uses it, {})", doc.id, megabytes(doc.bytes)), Some(doc.bytes))
            } else {
                (format!("kept {}: a job uses it now. Run scratchcrew clean again later", doc.id), None)
            });
        }
        for (name, bytes) in self.leftovers(projects, dry)? {
            lines.push((format!("{done} {name} (a job that stopped left it without a graph, {})", megabytes(bytes)), Some(bytes)));
        }
        for folder in self.layout().downloads_of_no_server() {
            let bytes = super::copy::folder_bytes(&folder);
            if !dry {
                std::fs::remove_dir_all(&folder).with_context(|| format!("cannot remove {}", folder.display()))?;
            }
            lines.push((format!("{done} the downloads in {} (an earlier version of scratchcrew left them, {})", folder.display(), megabytes(bytes)), Some(bytes)));
        }
        Ok(lines)
    }

    /// Copies of libraries without a graph project, which an index job that stopped leaves, with their
    /// sizes. Without `dry`, they are removed. The download of a library belongs to it, so the lock of the
    /// library guards both.
    fn leftovers(&self, projects: &[Project], dry: bool) -> Result<Vec<(String, u64)>> {
        let known: BTreeSet<&str> = projects.iter().map(|p| p.name.as_str()).collect();
        let layout = self.layout();
        let mut found = Vec::new();
        for entry in std::fs::read_dir(layout.lib()).into_iter().flatten().flatten() {
            let folder = entry.file_name().to_string_lossy().into_owned();
            let name = Layout::project_of_folder(&folder);
            if !entry.file_type().is_ok_and(|k| k.is_dir()) || (known.contains(name) && name == folder) {
                continue;
            }
            // A lock that cannot be opened or taken counts as held: the copy stays.
            let Ok(file) = flock::open(&layout.lock(Copy::Library, name)) else { continue };
            let Ok(Some(_lock)) = Held::try_take(file) else { continue };
            let bytes = super::copy::folder_bytes(&entry.path());
            if !dry {
                std::fs::remove_dir_all(entry.path()).with_context(|| format!("cannot remove {}", entry.path().display()))?;
                if name == folder {
                    scratchcrew_base::shared_files::remove_mark(layout.done(Copy::Library, name))?;
                }
            }
            found.push((folder, bytes));
        }
        found.sort();
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    fn project(name: &str, root: &Path) -> Project {
        Project { name: name.into(), root: root.to_path_buf(), bytes: 1 }
    }

    #[test]
    fn a_library_is_found_by_its_name_and_version_in_each_form() {
        let core = "lib-maven-io.quarkus.quarkus-core-3.38.0";
        for wanted in ["io.quarkus:quarkus-core:3.38.0", "io.quarkus:quarkus-core@3.38.0", "io.quarkus.quarkus-core 3.38.0", "io.quarkus:quarkus-core"] {
            assert!(library_matches(core, wanted), "{wanted}");
        }
        assert!(library_matches("lib-maven-io.quarkus.gradle-application-plugin-3.40.2-signatures", "io.quarkus:gradle-application-plugin:3.40.2"));
        assert!(library_matches("lib-cargo-serde-1.0.219", "serde@1.0.219"));
        assert!(!library_matches(core, "io.quarkus:quarkus-core:3.40.2"), "another version");
        assert!(!library_matches(core, "io.quarkus:quarkus"), "a shorter name is another library");
        assert!(!library_matches("lib-maven-io.quarkus.quarkus-core-deployment-3.38.0", "io.quarkus:quarkus-core"), "a longer name is another library");
        assert!(!library_matches("src-github.com-o-r-v1", "o"));
    }

    #[test]
    fn only_projects_of_scratchcrew_go_and_a_used_library_stays_unless_forced() {
        let cache = Folder::new("scratchcrew-clean");
        let repo = cache.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let used = project("lib-maven-a.b-1.0", &cache.join("lib/lib-maven-a.b-1.0"));
        let unused = project("lib-maven-a.b-0.9", &cache.join("lib/lib-maven-a.b-0.9"));
        let mine = project("my-own-graph", Path::new("/somewhere/else"));
        let gone = project("tree-gone", &cache.join("no-such-tree"));
        let live = project("repo-live", &repo);
        let mut uses = Uses::default();
        uses.by.entry(used.name.clone()).or_default().insert(repo.clone());
        uses.repositories.extend(["tree-gone".to_string(), "repo-live".to_string()]);
        let kinds: Vec<Kind> = [&used, &mine, &gone].iter().map(|p| kind_of(p, &cache, &uses)).collect();
        assert_eq!(kinds, [Kind::Library, Kind::Other, Kind::Repository]);

        let unused_only = Wanted { unused: true, ..Wanted::default() };
        let verdict = |p: &Project, w: &Wanted| decide(p, kind_of(p, &cache, &uses), &uses, w, &[]);
        assert_eq!(verdict(&unused, &unused_only), Some(Verdict::Remove("no repository lists it".into())));
        assert_eq!(verdict(&used, &unused_only), None);
        assert_eq!(verdict(&mine, &unused_only), None, "a graph that scratchcrew did not make stays");
        assert_eq!(verdict(&gone, &unused_only), Some(Verdict::Remove("its folder is gone".into())));
        assert_eq!(verdict(&live, &unused_only), None);

        let named = Wanted { libraries: vec!["a.b@1.0".into()], ..Wanted::default() };
        assert!(matches!(verdict(&used, &named), Some(Verdict::Keep(why)) if why.contains("--force")));
        assert_eq!(verdict(&used, &Wanted { force: true, ..named.clone() }), Some(Verdict::Remove("named".into())));
        assert_eq!(verdict(&unused, &named), None, "another version is not named");
    }

    #[test]
    fn unused_removes_a_source_only_when_all_repositories_that_recorded_it_are_gone() {
        let cache = Folder::new("scratchcrew-clean-src");
        let record = |name: &str, reference: &str| Indexed {
            project: name.into(),
            base: name.into(),
            path: None,
            place: "h/o/r".into(),
            url: "https://h/o/r".into(),
            reference: Some(reference.into()),
        };
        let sources = [record("src-h-o-r-1", "1"), record("src-h-o-r-2", "2"), record("src-h-o-r-3", "3")];
        let link = |reference: &str| super::super::links::Link { place: "h/o/r".into(), reference: Some(reference.into()), current: true };
        let links = [
            super::super::links::Links { home: cache.to_path_buf(), sources: vec![link("1")] },
            super::super::links::Links { home: cache.join("gone"), sources: vec![link("1"), link("2")] },
        ];
        let uses = Uses::default().with_links(&links);
        let unused = Wanted { unused: true, ..Wanted::default() };
        let verdict = |name: &str| decide(&project(name, &cache.join("src").join(name)), Kind::Source, &uses, &unused, &sources);
        assert_eq!(verdict("src-h-o-r-1"), None, "an existing repository records it");
        assert_eq!(verdict("src-h-o-r-2"), Some(Verdict::Remove("the repositories that used it are gone".into())));
        assert_eq!(verdict("src-h-o-r-3"), None, "nobody recorded it, so it is shared");
        // A named source that an existing repository records stays without --force.
        let place = "example.org/o/r";
        let recorded =
            [Indexed { project: "src-x-1".into(), base: "src-x-1".into(), path: None, place: place.into(), url: format!("https://{place}"), reference: Some("1".into()) }];
        let link = super::super::links::Link { place: place.into(), reference: Some("1".into()), current: true };
        let uses = Uses::default().with_links(&[super::super::links::Links { home: cache.to_path_buf(), sources: vec![link] }]);
        let named = Wanted { sources: vec![format!("https://{place}@1")], ..Wanted::default() };
        let decide_named = |w: &Wanted| decide(&project("src-x-1", &cache.join("src/src-x-1")), Kind::Source, &uses, w, &recorded);
        assert!(matches!(decide_named(&named), Some(Verdict::Keep(why)) if why.contains("--force")), "{:?}", decide_named(&named));
        assert_eq!(decide_named(&Wanted { force: true, ..named }), Some(Verdict::Remove("named".into())));
    }

    #[test]
    fn a_source_is_found_by_its_address_with_or_without_a_ref() {
        let record = |project: &str, reference: Option<&str>| Indexed {
            project: project.into(),
            base: project.into(),
            path: None,
            place: "github.com/jellyfin/jellyfin".into(),
            url: "https://github.com/jellyfin/jellyfin".into(),
            reference: reference.map(String::from),
        };
        let old = record("src-github.com-jellyfin-jellyfin-v10.11.11", Some("v10.11.11"));
        assert!(source_matches(&old, "https://github.com/jellyfin/jellyfin@v10.11.11"));
        assert!(source_matches(&old, "github.com/jellyfin/jellyfin"), "without a ref, every ref");
        assert!(!source_matches(&old, "https://github.com/jellyfin/jellyfin@v12.0.0"));
        assert!(!source_matches(&old, "https://github.com/jellyfin/jellyfin-web"));
    }
}
