//! The documentation of the languages and libraries of a repository, for questions that the code of a
//! library does not answer, such as how its parts are meant to be used. A job in the background
//! downloads the documentation of each direct library once for each version, from the first source of
//! `choice` that has it. A search then works without the network.
//!
//! This crate owns the store of documentation: its layout, its search index and its sources. Its
//! type `Docs` holds the code index whose cache and catalogs it works on. The code index below it
//! knows nothing of it but the trait `index::DocStore`, which `ForIndex` implements. The commands
//! `scratchcrew docs` and `scratchcrew index --docs` and the MCP server use this crate, and
//! `setup::index` gives it to the index of the settings.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]

mod asked;
mod choice;
mod context7;
mod devdocs;
mod includes;
mod layout;
mod repository;
mod sections;
mod store;
mod website;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use futures_util::stream::{FuturesUnordered, StreamExt};
use serde::{Deserialize, Serialize};

use self::asked::{Asked, Waited};
use self::choice::{Listed, Pick};
use self::devdocs::{Doc, Fit};
use self::layout::Layout;
use self::repository::State;
use self::store::{Hit, Page, SectionId, Store};
use self::website::Web;
use scratchcrew_base::clock::now_secs;
use scratchcrew_base::flock::Held;
use scratchcrew_config::config::Context7;
use scratchcrew_index::index::provider::{self, Origin};
use scratchcrew_index::index::source::{self, Source};
use scratchcrew_index::index::{self, Catalog, Indexer};
use scratchcrew_index::index::{OnDisk, Online};

/// Fewer pages are an example, a template or the way to a documentation.
const LEAST_PAGES: usize = 3;
/// Fewer sections on these few pages only say what a library is for.
const LEAST_SECTIONS: usize = 10;

/// True for a text that is too short for a documentation. One page can also hold a whole book.
fn is_thin(pages: &[Page]) -> bool {
    pages.len() < LEAST_PAGES && pages.iter().map(|p| p.sections.len()).sum::<usize>() < LEAST_SECTIONS
}

/// Downloads at the same time. Most of the time is spent waiting for servers.
const AT_ONCE: usize = 4;

/// How long the pages of a website without versions count, in seconds.
const SITE_KEPT: u64 = 30 * 24 * 3600;

/// What the pages of a documentation are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    #[default]
    Pages,
    /// Only the text at the top of a repository.
    Readme,
    /// The pages of a website, which rarely names the version that it describes.
    Website,
}

/// What is known about one indexed documentation.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct About {
    /// A name for people, such as `python 3.14.8`.
    title: String,
    /// The version that the pages describe. Empty for the newest state of a repository without a tag
    /// for the version.
    version: String,
    /// The documentation in all its versions, which share an index.
    family: String,
    /// The address for people before the path of a page.
    base: String,
    /// The checksums of its sections in the index.
    sections: BTreeSet<SectionId>,
    #[serde(default)]
    kind: Kind,
    /// When it was read, in seconds since 1970. Only a website without versions is read again.
    #[serde(default)]
    at: u64,
}

/// The documentation of some libraries of a repository.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Used {
    id: String,
    /// The libraries that it describes, each as `name version`.
    libraries: Vec<String>,
}

/// The documentations of a repository.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Record {
    complete: bool,
    /// [`SOURCES`] when the job ran.
    #[serde(default)]
    sources: u32,
    /// What the job could ask context7.
    #[serde(default)]
    context7: Context7,
    docs: Vec<Used>,
    /// Libraries without documentation, with the reason.
    missing: Vec<String>,
}

/// The number of kinds of sources that the job knows. With a new kind, a repository without some
/// documentation is looked at again.
const SOURCES: u32 = 4;

impl Record {
    /// True if a new job would find the same.
    fn is_settled(&self, online: &Online) -> bool {
        self.complete && self.sources == SOURCES && self.context7 >= online.context7.min(Context7::Sites)
    }
}

/// Libraries that share their documentation, such as the modules of one framework.
struct Group {
    picks: Vec<Pick>,
    libraries: Vec<Origin>,
}

/// The libraries by the documentation that they would take first. Languages and listed libraries come
/// first, then what DevDocs has, as these are the well-known ones, then the groups with the most
/// libraries. So a limit leaves out the least important.
///
/// A library without any source is a group of its own.
fn groups(libraries: Vec<Origin>, lists: &[Listed], docs: &[Doc]) -> Vec<Group> {
    let mut found: Vec<(bool, Group)> = Vec::new();
    let id = |picks: &[Pick], library: &Origin| picks.first().map_or_else(|| format!("{}:{}", library.ecosystem, library.name), |first| layout::id(first, &library.version));
    for library in libraries {
        let entry = choice::listed(lists, &library);
        if entry.is_some_and(Listed::has_none) {
            continue;
        }
        let picks = choice::picks(&library, entry, docs);
        let own = id(&picks, &library);
        match found.iter_mut().find(|(_, group)| group.libraries.first().is_some_and(|first| id(&group.picks, first) == own)) {
            Some((_, group)) => group.libraries.push(library),
            None => found.push((entry.is_some(), Group { picks, libraries: vec![library] })),
        }
    }
    let is_known = |group: &Group| group.picks.iter().any(|p| matches!(p, Pick::DevDocs { .. }));
    found.sort_by_key(|(listed, group)| (!listed, !is_known(group), std::cmp::Reverse(group.libraries.len())));
    found.into_iter().map(|(_, group)| group).collect()
}

/// The documentation of the libraries of a repository: what is fetched, where it lies, and the
/// search in it. It works on the cache and the catalogs of one code index, which it holds.
#[derive(Clone)]
pub struct Docs {
    index: Arc<Indexer>,
}

/// What the code index asks of the docs, as `index::DocStore`: the index holds it and knows no
/// more of the docs than these three questions.
#[derive(Debug)]
pub struct ForIndex;

impl index::DocStore for ForIndex {
    fn needs_no_job(&self, index: &Arc<Indexer>, catalog: &Catalog) -> bool {
        Docs::of(index.clone()).settled(catalog)
    }

    fn on_disk(&self, index: &Arc<Indexer>, catalogs: &[Catalog]) -> Vec<OnDisk> {
        Docs::of(index.clone()).on_disk(catalogs)
    }

    fn remove(&self, index: &Arc<Indexer>, id: &str) -> Result<bool> {
        Docs::of(index.clone()).remove(id)
    }
}

impl Docs {
    pub fn of(index: Arc<Indexer>) -> Docs {
        Docs { index }
    }

    /// True if the documentation of a repository needs no job now: it is complete for these
    /// libraries, or a job fetches it.
    fn settled(&self, catalog: &Catalog) -> bool {
        let file = self.docs().record(catalog);
        index::read_json::<Record>(&file).is_some_and(|r| r.is_settled(&self.index.online)) || index::related::running(&file)
    }

    /// The documentations on this computer, with their size and whether one of `catalogs` uses them.
    fn on_disk(&self, catalogs: &[Catalog]) -> Vec<OnDisk> {
        let layout = self.docs();
        let records = catalogs.iter().filter(|c| c.root.exists()).filter_map(|c| index::read_json::<Record>(&layout.record(c)));
        let asked = layout.all_asked().into_iter().filter_map(|f| index::read_json::<Asked>(&f)).filter(|a| a.home.exists()).flat_map(|a| a.requests).flat_map(|r| r.docs);
        let used: BTreeSet<String> = records.flat_map(|r| r.docs).chain(asked).map(|d| d.id).collect();
        let all: Vec<(String, About)> = layout.ids().into_iter().filter_map(|id| Some((id.clone(), self.about(&id)?))).collect();
        let of = |(id, about): &(String, About)| {
            // What goes with a version are the sections that no other version has.
            let others: HashSet<SectionId> = all.iter().filter(|(other, a)| other != id && a.family == about.family).flat_map(|(_, a)| a.sections.iter().copied()).collect();
            let every = others.len() + about.sections.iter().filter(|p| !others.contains(p)).count();
            let own = about.sections.iter().filter(|p| !others.contains(p)).count();
            let bytes = index::copy::folder_bytes(&layout.folder(&about.family)) * own as u64 / every.max(1) as u64;
            OnDisk { id: id.clone(), bytes, is_used: used.contains(id) }
        };
        all.iter().map(of).collect()
    }

    /// Remove a documentation, and the sections that no other version of it has. False if a job uses it now.
    fn remove(&self, id: &str) -> Result<bool> {
        let layout = self.docs();
        let about = self.about(id).with_context(|| format!("there is no documentation {id}"))?;
        let Some(_lock) = Held::try_take(scratchcrew_base::flock::open(&layout.lock(&about.family))?)? else { return Ok(false) };
        // Without this file there is no documentation, so no search looks for sections that go now.
        std::fs::remove_file(layout.about(id)).with_context(|| format!("cannot remove {}", layout.about(id).display()))?;
        let (folder, others) = (layout.folder(&about.family), self.abouts(&about.family));
        if others.is_empty() {
            std::fs::remove_dir_all(&folder).with_context(|| format!("cannot remove {}", folder.display()))?;
        } else {
            let kept: BTreeSet<SectionId> = others.into_iter().flat_map(|a| a.sections).collect();
            store::remove(&folder, &about.sections.difference(&kept).copied().collect())?;
        }
        Ok(true)
    }

    fn docs(&self) -> Layout {
        Layout::new(&self.index.cache)
    }

    /// The job: download and index the documentation of the languages and direct libraries.
    pub async fn index_docs(&self, tree: &Path) -> Result<String> {
        let catalog = self.index.catalog(tree).context("this repository has no index yet. Run: scratchcrew index")?;
        let layout = self.docs();
        let file = layout.record(&catalog);
        layout.make()?;
        let Some(_lock) = Held::try_take(scratchcrew_base::flock::open(&file.with_extension("lock"))?)? else {
            return Ok("Another job indexes this documentation now.\n".into());
        };
        let mut problems = Vec::new();
        let (lists, docs) = self.doc_lists(&mut problems).await?;
        let libraries = self.documented(tree, &catalog, &lists, &mut problems).await;
        let groups = groups(libraries, &lists, &docs);
        let mut record = Record { sources: SOURCES, context7: self.index.online.context7, ..Record::default() };
        index::write_json(&file, &record)?;
        let (mut groups, mut running) = (groups.into_iter(), FuturesUnordered::new());
        loop {
            // Two groups can end in the same documentation, so the limit counts what came out.
            while running.len() < AT_ONCE && record.docs.len() + running.len() < index::most_docs() {
                let Some(group) = groups.next() else { break };
                running.push(async move { (group.names(), self.first_of(tree, &group).await) });
            }
            let Some((names, found)) = running.next().await else { break };
            match found {
                Ok(id) => match record.docs.iter_mut().find(|d| d.id == id) {
                    Some(used) => used.libraries.extend(names),
                    None => record.docs.push(Used { id, libraries: names }),
                },
                Err(e) => record.missing.push(format!("{} ({})", names.join(", "), index::short(&format!("{e:#}")))),
            }
            index::write_json(&file, &record)?;
        }
        record.missing.extend(groups.map(|g| format!("{} (the limit of {} documentations is reached)", g.names().join(", "), index::most_docs())));
        // The downloads end in any order, and an answer names the first version that has a section.
        record.docs.sort_by(|a, b| a.id.cmp(&b.id));
        record.complete = true;
        index::write_json(&file, &record)?;
        let titles: Vec<String> = record.docs.iter().filter_map(|d| self.about(&d.id)).map(|a| format!("{} ({} sections)", a.title, a.sections.len())).collect();
        let mut out = format!("Documentation: {}\n", if titles.is_empty() { "none".into() } else { titles.join(", ") });
        out.extend(record.missing.iter().map(|m| format!("No documentation: {m}\n")));
        out.extend(problems.iter().map(|p| format!("Problem: {p}\n")));
        Ok(out)
    }

    /// The direct libraries and those that they bring with their origins, and the indirect ones that the list names.
    async fn documented(&self, tree: &Path, catalog: &Catalog, lists: &[Listed], problems: &mut Vec<String>) -> Vec<Origin> {
        let mut found: Vec<Origin> = Vec::new();
        for program in self.index.providers.find() {
            match provider::origins(&program, tree, &self.index.call(&program, tree, None).await).await {
                Ok(list) => found.extend(list),
                Err(e) => problems.push(format!("provider {}: {}", program.name(), index::short(&format!("{e:#}")))),
            }
            for entry in catalog.libraries.iter().filter(|entry| entry.is_brought() && entry.provider == program.name()) {
                match provider::origin(&program, tree, &entry.name, Some(&entry.version), &self.index.call(&program, tree, None).await).await {
                    Ok(list) => found.extend(list),
                    Err(e) => problems.push(format!("{}: {}", entry.name, index::short(&format!("{e:#}")))),
                }
            }
        }
        for entry in &catalog.libraries {
            let library =
                Origin { ecosystem: entry.ecosystem.clone(), name: entry.name.clone(), version: entry.version.trim_end_matches("-signatures").into(), ..Default::default() };
            let is_known = found.iter().any(|o| (&o.ecosystem, &o.name, &o.version) == (&library.ecosystem, &library.name, &library.version));
            if !is_known && choice::listed(lists, &library).is_some() {
                found.push(library);
            }
        }
        // A library that is not installed has a word in place of its version.
        found.retain(|library| library.version.contains(|c: char| c.is_ascii_digit()));
        found
    }

    /// Index the first documentation of a group that can be read, and give its id. A text at the top of a
    /// repository counts only if nothing else is found.
    async fn first_of(&self, tree: &Path, group: &Group) -> Result<String> {
        let (mut readme, mut problem) = (None, None);
        for pick in &group.picks {
            match self.documentation(pick, group, &[]).await {
                Ok((id, Kind::Readme)) => readme = readme.or(Some(id)),
                Ok((id, Kind::Pages | Kind::Website)) => return Ok(id),
                Err(e) => problem = problem.or(Some(e)),
            }
        }
        match self.places_of_context7(tree, group).await {
            Ok(places) => {
                let proof = group.libraries.first().map(context7::proof).unwrap_or_default();
                // Without a text that proves it, the pages can be about another library of this name.
                for pick in places.into_iter().filter(|_| !proof.is_empty()) {
                    match self.documentation(&pick, group, &proof).await {
                        Ok((id, Kind::Pages | Kind::Website)) => return Ok(id),
                        Ok((_, Kind::Readme)) => {}
                        Err(e) => problem = problem.or(Some(e)),
                    }
                }
            }
            Err(e) => problem = problem.or(Some(e)),
        }
        readme.ok_or_else(|| problem.unwrap_or_else(|| anyhow::anyhow!("its package names no repository and no website")))
    }

    /// Index one documentation, once for all repositories. Gives its id. With `proof`, its pages must
    /// hold one of these texts.
    async fn documentation(&self, pick: &Pick, group: &Group, proof: &[String]) -> Result<(String, Kind)> {
        pick.check(group.libraries.first())?;
        let version = group.libraries.first().map(|l| l.version.as_str()).unwrap_or_default();
        // In a repository with several libraries, the tag can carry the last part of the name of one.
        let names: Vec<&str> = group.libraries.iter().flat_map(|l| [l.name.as_str(), l.name.rsplit(['.', '/']).next().unwrap_or_default()]).collect();
        let names = names.as_slice();
        let (layout, mut id, family) = (self.docs(), layout::id(pick, version), layout::family(pick));
        let lock = scratchcrew_base::flock::open(&layout.lock(&family))?;
        let _lock = tokio::task::spawn_blocking(move || Held::wait(lock)).await??;
        // A website without versions is the same for each version of each library.
        let shared = layout::id(pick, layout::NEWEST);
        let old = self.about(&shared).filter(|_| matches!(pick, Pick::Website(_)));
        if old.as_ref().is_some_and(|old| now_secs().saturating_sub(old.at) < SITE_KEPT) {
            return Ok((shared, Kind::Website));
        }
        if let Some(about) = self.about(&id) {
            return Ok((id, about.kind));
        }
        let part = layout.part(&id);
        let _clean = layout::Cleared(part.clone());
        std::fs::create_dir_all(&part).with_context(|| format!("cannot make the folder {}", part.display()))?;
        let state = match pick {
            Pick::Repository { url, .. } => Some(state_of(url, version, names, &part).await?),
            Pick::DevDocs { .. } | Pick::Archive(_) | Pick::Website(_) => None,
        };
        // Without a tag, all versions have the same pages: those of the newest commit.
        if let Some((_, state)) = state.as_ref().filter(|(_, s)| s.tag.is_none()) {
            id = layout::id(pick, &state.newest);
            if let Some(about) = self.about(&id) {
                return Ok((id, about.kind));
            }
        }
        let Pages { pages, title, version, base, kind, links, has_versions } = match self.read(pick, version, names, state, &part).await {
            Ok(pages) => pages,
            // A website can be away, and what it said before is better than nothing.
            Err(_) if old.is_some() => return Ok((shared, Kind::Website)),
            Err(e) => return Err(e),
        };
        if kind == Kind::Website && !has_versions {
            id = shared;
        }
        let has_proof = |text: &str| proof.iter().any(|p| text.to_lowercase().contains(p));
        if !proof.is_empty() && !links.iter().any(|l| has_proof(l)) && !pages.iter().flat_map(|p| &p.sections).any(|s| has_proof(&s.text)) {
            bail!("{title} does not name the library");
        }
        if pages.iter().all(|p| p.sections.is_empty()) {
            bail!("{title} has no text");
        }
        let about = About { title, version, family, base, sections: BTreeSet::new(), kind, at: now_secs() };
        self.keep(&id, about, pages).await?;
        Ok((id, kind))
    }

    /// Put the pages of a documentation into the index of its family, whose lock the caller holds.
    async fn keep(&self, id: &str, mut about: About, pages: Vec<Page>) -> Result<()> {
        let layout = self.docs();
        let (folder, others) = (layout.folder(&about.family), self.abouts(&about.family));
        let mut gone = self.about(id).map(|old| old.sections).unwrap_or_default();
        about.sections = tokio::task::spawn_blocking(move || -> Result<BTreeSet<SectionId>> {
            if folder.exists() && (others.is_empty() || !store::is_usable(&folder)) {
                // Of a job that stopped, or of an older scratchcrew with another form of the index.
                std::fs::remove_dir_all(&folder).with_context(|| format!("cannot remove {}", folder.display()))?;
            }
            std::fs::create_dir_all(&folder).with_context(|| format!("cannot make the folder {}", folder.display()))?;
            store::add(&folder, &pages)
        })
        .await??;
        let folder = layout.folder(&about.family);
        index::write_json(&layout.about(id), &about)?;
        // After a new reading, the sections that changed belong to nothing.
        gone.retain(|section| !self.abouts(&about.family).iter().any(|other| other.sections.contains(section)));
        if !gone.is_empty() {
            tokio::task::spawn_blocking(move || store::remove(&folder, &gone)).await??;
        }
        Ok(())
    }

    fn about(&self, id: &str) -> Option<About> {
        index::read_json::<About>(&self.docs().about(id)).filter(|a| self.docs().folder(&a.family).is_dir())
    }

    /// All versions of a documentation that are here.
    fn abouts(&self, family: &str) -> Vec<About> {
        self.docs().ids().iter().filter_map(|id| self.about(id)).filter(|a| a.family == family).collect()
    }

    /// The documentations of the records of a repository that are on this computer.
    fn known<'a>(&self, docs: impl Iterator<Item = &'a Used>) -> Vec<(Used, About)> {
        let mut known: Vec<(Used, About)> = Vec::new();
        for doc in docs {
            if !known.iter().any(|(u, _)| u.id == doc.id)
                && let Some(about) = self.about(&doc.id)
            {
                known.push((doc.clone(), about));
            }
        }
        known
    }

    /// Answer a question from the documentation of the repository with the shared git folder `home`.
    /// `library` limits it to one library or language. If that one is not here yet, the answer waits for it.
    /// `shown` is how many sections come with their text. If the index has nothing about the library, and
    /// the settings let scratchcrew ask context7, its answer follows.
    pub async fn search_docs(&self, catalogs: &[Catalog], home: &Path, question: &str, library: Option<&str>, shown: usize) -> Result<String> {
        let begun = tokio::time::Instant::now();
        let library = library.map(str::trim).filter(|l| !l.is_empty());
        let found = self.search_own(catalogs, home, question, library, shown).await?;
        let Some(library) = library.filter(|_| !found.is_enough && self.index.online.context7 == Context7::Full) else { return Ok(found.text) };
        let tree = asked::tree_of(catalogs, home);
        let asking = self.answer_of_context7(&tree, library, question, shown);
        let other = match tokio::time::timeout(asked::longest_wait().saturating_sub(begun.elapsed()), asking).await {
            Ok(Ok(Some(text))) => text,
            Ok(Ok(None)) => return Ok(found.text),
            Ok(Err(e)) => format!("Nothing from context7 either: {}.\n", index::short(&format!("{e:#}"))),
            Err(_) => "context7 did not answer in time.\n".into(),
        };
        Ok(format!("{}\n{other}", found.text))
    }

    /// The answer of the own index.
    async fn search_own(&self, catalogs: &[Catalog], home: &Path, question: &str, library: Option<&str>, shown: usize) -> Result<Found> {
        let files: BTreeSet<_> = catalogs.iter().map(|c| self.docs().record(c)).collect();
        let records: Vec<Record> = files.iter().filter_map(|f| index::read_json(f)).collect();
        let pending = files.iter().any(|f| index::related::running(f));
        let mut asked = self.asked(home);
        let all = |asked: &Asked| self.known(records.iter().flat_map(|r| &r.docs).chain(asked.requests.iter().flat_map(|r| &r.docs)));
        let mut used = all(&asked);
        if let Some(library) = library {
            let is_settled = asked.requests.iter().any(|r| r.library == asked::plain(library) && r.is_settled());
            if !is_settled && !used.iter().any(|(used, about)| is_about(library, used, about)) {
                if self.wait_for_asked(&asked::tree_of(catalogs, home), home, library).await == Waited::StillRunning {
                    return Ok(Found::enough(format!("The documentation of {library} is being downloaded now, and this takes longer than usual. Ask again in a minute.\n")));
                }
                asked = self.asked(home);
                used = all(&asked);
            }
        }
        let titles = used.iter().map(|(_, a)| a.title.clone()).collect::<Vec<_>>().join(", ");
        let wait = if pending { " More documentation is being downloaded now. Ask again in a few minutes." } else { "" };
        if let Some(library) = library {
            let request = asked.requests.iter().find(|r| r.library == asked::plain(library));
            used.retain(|(used, about)| is_about(library, used, about) || request.is_some_and(|r| r.docs.iter().any(|d| d.id == used.id)));
            if used.is_empty() {
                let missing = records.iter().flat_map(|r| &r.missing).find(|m| m.to_lowercase().contains(&library.to_lowercase()));
                let problem = request.and_then(|r| r.problem.as_ref());
                let why = problem.or(missing).map_or(String::new(), |m| format!(" Reason: {}.", m.trim_end_matches('.')));
                let why = if problem.is_some() { format!("{why} {OTHER_NAMES}") } else { why };
                let others = if titles.is_empty() { String::new() } else { format!(" There is documentation of: {titles}.") };
                return Ok(Found::nothing(format!("There is no documentation of {library} here.{why}{others}{wait}\n")));
            }
        }
        if used.is_empty() {
            return Ok(Found::nothing(format!("No documentation is indexed for this repository.{wait}\n")));
        }
        // Versions of one documentation share an index, so a section that both have is found once.
        let mut sections: BTreeMap<String, HashSet<SectionId>> = BTreeMap::new();
        for (_, about) in &used {
            sections.entry(about.family.clone()).or_default().extend(&about.sections);
        }
        let (layout, words) = (self.docs(), question.to_string());
        let hits = tokio::task::spawn_blocking(move || -> Result<Vec<Hit>> {
            let stores = sections.into_iter().map(|(family, sections)| Store::open(&layout.folder(&family), sections)).collect::<Result<Vec<_>>>()?;
            store::search(&stores, &words, FOUND)
        })
        .await??;
        if hits.is_empty() {
            let searched = used.iter().map(|(_, a)| a.title.as_str()).collect::<Vec<_>>().join(", ");
            return Ok(Found::nothing(format!("No section has a word of this question. Searched: {searched}.{wait}\n")));
        }
        let text = answer(&hits, &used, question, shown) + wait.trim_start() + if wait.is_empty() { "" } else { "\n" };
        // The text at the top of a repository mostly only says what a library is for.
        Ok(Found { text, is_enough: used.iter().any(|(_, about)| about.kind != Kind::Readme) })
    }

    /// One whole section, by the id that an answer of [`Self::search_docs`] names.
    pub async fn docs_section(&self, id: &str) -> Result<String> {
        let parsed = id.trim().rsplit_once('#').and_then(|(doc, section)| Some((doc, SectionId::from_str_radix(section, 16).ok()?)));
        let (doc, section) = parsed.context("a section has the form name#id, as an earlier answer gives it")?;
        // The id comes from an agent and becomes a path.
        let about = self.about(doc).filter(|_| index::project_name(doc) == doc).with_context(|| {
            format!("there is no documentation {doc}. Copy the id of a section from an answer of a search, with its part before and after the #, and do not build one from a title")
        })?;
        let folder = self.docs().folder(&about.family);
        let hit = tokio::task::spawn_blocking(move || Store::open(&folder, about.sections.iter().copied().collect())?.section(section)).await??;
        Ok(format!("{}\n{}{}\n\n{}\n", hit.trail, about.base, hit.path, hit.text))
    }
}

/// An answer of the own index, and whether it has what there is to know.
struct Found {
    text: String,
    is_enough: bool,
}

impl Found {
    fn enough(text: String) -> Found {
        Found { text, is_enough: true }
    }

    fn nothing(text: String) -> Found {
        Found { text, is_enough: false }
    }
}

impl Group {
    fn names(&self) -> Vec<String> {
        self.libraries.iter().map(|l| format!("{} {}", l.name, l.version)).collect()
    }
}

/// A repository with the state of it that describes a version best.
async fn state_of(url: &str, version: &str, names: &[&str], home: &Path) -> Result<(Source, State)> {
    let mut source = source::parse(url)?;
    source::check(&mut source).await?;
    let state = repository::state(&source, version, names, home).await?;
    Ok((source, state))
}

/// The pages of a documentation, with what is known about it.
struct Pages {
    pages: Vec<Page>,
    title: String,
    version: String,
    base: String,
    kind: Kind,
    /// The links of its start page.
    links: Vec<String>,
    /// False if the same pages are for all versions.
    has_versions: bool,
}

impl Docs {
    /// Download the pages of one source. `part` is a folder for the work.
    async fn read(&self, pick: &Pick, version: &str, names: &[&str], state: Option<(Source, State)>, part: &Path) -> Result<Pages> {
        Ok(match pick {
            Pick::DevDocs { doc, skip } => {
                let (wanted, skip) = (doc.clone(), skip.clone());
                let pages = tokio::task::spawn_blocking(move || devdocs::read(&wanted, &skip)).await??;
                Pages {
                    pages,
                    title: format!("{} {}", doc.name(), doc.describes()),
                    version: doc.describes().into(),
                    base: format!("https://devdocs.io/{}/", doc.slug),
                    kind: Kind::Pages,
                    links: Vec::new(),
                    has_versions: true,
                }
            }
            Pick::Repository { url, folders } => {
                let (source, state) = state.with_context(|| format!("the state of {url} is not known"))?;
                let work = part.join("work");
                std::fs::create_dir_all(&work).with_context(|| format!("cannot make the folder {}", work.display()))?;
                let found = repository::fetch(&source, &state, folders, &work).await?;
                let name = repository::title(&source.place);
                let shown = state.tag.clone().unwrap_or_else(|| format!("newest state, commit {}", state.newest));
                let version = if state.tag.is_some() { version.to_string() } else { String::new() };
                let kind = if found.only_readme { Kind::Readme } else { Kind::Pages };
                Pages { pages: found.pages, title: format!("{name} {shown}"), version, base: found.base, kind, links: Vec::new(), has_versions: true }
            }
            Pick::Archive(path) => {
                let path = path.clone();
                let pages = tokio::task::spawn_blocking(move || devdocs::read_archive(&path)).await??;
                Pages {
                    pages,
                    title: format!("{} {version}", names.first().copied().unwrap_or_default()),
                    version: version.into(),
                    base: "the Javadoc archive, ".into(),
                    kind: Kind::Pages,
                    links: Vec::new(),
                    has_versions: true,
                }
            }
            Pick::Website(url) => {
                let site = Web::new(&self.index.online.allow_hosts)?.read(url, version).await?;
                let version = site.version.unwrap_or_default();
                let title = if version.is_empty() { format!("{} (website)", site.place) } else { format!("{} {version}", site.place) };
                Pages { pages: site.pages, title, version, base: site.base, kind: Kind::Website, links: site.links, has_versions: site.has_versions }
            }
        })
    }
}

/// What can help if a request found nothing.
const OTHER_NAMES: &str = "Use the name in its package registry, or the address of its repository, such as https://github.com/owner/repository@v1.2.3.";

/// The sections of an answer. The first ones come with their text, the others with only their title.
const FOUND: usize = 12;
/// The sections with their text, for a person or a role that plans, researches or reviews.
pub const SHOWN: usize = 5;
/// The same for a role with an exact task, which keeps more of its context for the code.
pub const SHOWN_FOR_A_TASK: usize = 3;
/// The text of one section in an answer, in bytes.
const MOST_TEXT: usize = 1600;

/// True for the names of C# and its platform.
fn is_dotnet(name: &str) -> bool {
    ["c#", "csharp", ".net", "dotnet"].contains(&name.to_lowercase().as_str())
}

/// True if a documentation is about a library, which an agent names as `name`, `name 1.2` or `name@1.2`.
/// With a version, only the documentation for that version counts.
fn is_about(library: &str, used: &Used, about: &About) -> bool {
    let wanted = library.trim().to_lowercase();
    if wanted != "dotnet" && is_dotnet(&wanted) {
        return is_about("dotnet", used, about);
    }
    let is_version = |text: &str| text.trim_start_matches('v').starts_with(|c: char| c.is_ascii_digit());
    if let Some((name, version)) = wanted.rsplit_once([' ', '@', ':']).filter(|(name, version)| !name.is_empty() && is_version(version)) {
        let version = version.trim_start_matches('v');
        let begins = |have: &str| have.trim_start_matches('v').strip_prefix(version).is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_digit()));
        let is_it = begins(&about.version) || used.libraries.iter().filter_map(|l| l.rsplit(' ').next()).any(begins);
        return is_it && is_about(name, used, about);
    }
    let name = |text: &str| text.split(' ').next().unwrap_or_default().to_lowercase();
    let (plain, is_long) = (|text: &str| text.replace([':', '_'], "."), wanted.len() >= 4);
    // The last part of a path or of a name with a scope. Go adds the major version, such as /v2.
    let last = |text: &str| text.split(['/', ':']).rfind(|part| !is_version(part)).unwrap_or_default().to_string();
    name(&about.title).replace('_', "-") == wanted.replace('_', "-")
        || used.libraries.iter().map(|l| name(l)).any(|l| plain(&l) == plain(&wanted) || last(&l) == wanted || is_long && l.contains(&wanted))
        || is_long && used.id.to_lowercase().contains(&wanted)
}

/// A note if the pages describe another version than the one that the project uses.
fn version_note(used: &Used, about: &About) -> Option<String> {
    let library = used.libraries.first()?;
    let version = library.rsplit(' ').next().filter(|v| v.contains(|c: char| c.is_ascii_digit()))?;
    match devdocs::fit(&about.version, version) {
        _ if about.version.is_empty() && about.kind == Kind::Website => Some(format!("this website does not say whether it describes {library}")),
        _ if about.version.is_empty() => Some(format!("there are no pages for {library}, and these are the newest ones")),
        Fit::Minor => None,
        // An agent can ask for "react 18".
        Fit::Major if about.version.starts_with(&format!("{version}.")) => None,
        Fit::Major | Fit::Other => Some(format!("there are no pages for {library}, and these describe {}", about.version)),
    }
}

fn answer(hits: &[Hit], used: &[(Used, About)], question: &str, shown: usize) -> String {
    let (mut out, mut noted) = (String::new(), BTreeSet::new());
    for (at, hit) in hits.iter().enumerate() {
        // The first version that has the section gives its address. The others are named with it.
        let mut versions = used.iter().filter(|(_, about)| about.sections.contains(&hit.id));
        let Some((doc, about)) = versions.next() else { continue };
        let others: String = versions.map(|(_, about)| format!(" and {}", about.title)).collect();
        let section = format!("{}#{:x}", doc.id, hit.id);
        if at >= shown {
            if at == shown {
                out += "More sections. To read one, call this tool with section set to its id:\n";
            }
            out += &format!("- {} ({section})\n", hit.trail);
            continue;
        }
        out += &format!("## {}\nFrom {}{others}, {}{}", hit.trail, about.title, about.base, hit.path);
        // One note is enough for all sections of a documentation.
        if let Some(note) = version_note(doc, about).filter(|_| noted.insert(&doc.id)) {
            out += &format!(". Note: {note}");
        }
        let (text, is_whole) = excerpt(&hit.text, question, MOST_TEXT);
        out += &format!("\n{text}\n");
        if !is_whole {
            out += &format!("[A part of the section. All of it: section {section}]\n");
        }
        out.push('\n');
    }
    out
}

/// The lines of a long text with the most words of a question, and whether this is the whole text.
fn excerpt(text: &str, question: &str, most: usize) -> (String, bool) {
    if text.len() <= most {
        return (text.to_string(), true);
    }
    // The first letters of a word find its other forms too.
    let words: Vec<String> = question.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 3).map(|w| w.to_lowercase().chars().take(6).collect()).collect();
    let lines: Vec<(&str, String)> = text.lines().map(|l| (l, l.to_lowercase())).collect();
    let end = |start: usize| {
        let mut size = 0;
        lines
            .iter()
            .skip(start)
            .take_while(|(l, _)| {
                size += l.len() + 1;
                size <= most
            })
            .count()
            + start
    };
    let value = |start: usize| words.iter().filter(|w| lines.get(start..end(start)).unwrap_or_default().iter().any(|(_, l)| l.contains(w.as_str()))).count();
    let best = (0..lines.len()).max_by_key(|start| (value(*start), std::cmp::Reverse(*start))).unwrap_or(0);
    let chosen = lines.get(best..end(best)).unwrap_or_default().iter().map(|(l, _)| *l).collect::<Vec<_>>().join("\n");
    if chosen.trim().is_empty() { (text.chars().take(most).collect(), false) } else { (chosen, false) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn about(title: &str) -> About {
        About { title: title.into(), version: String::new(), family: String::new(), base: String::new(), sections: BTreeSet::new(), kind: Kind::Pages, at: 0 }
    }

    fn library(name: &str, version: &str, repository: Option<&str>) -> Origin {
        Origin { ecosystem: "npm".into(), name: name.into(), version: version.into(), repository: repository.map(String::from), ..Default::default() }
    }

    #[test]
    fn the_modules_of_a_framework_share_one_documentation() {
        let shop = Some("https://github.com/shop/shop");
        let libraries = vec![
            library("one", "1.0", Some("https://github.com/one/one")),
            library("shop-core", "2.1", shop),
            library("shop-pay", "2.1", shop),
            library("bare", "1.0", None),
            library("std", "5.4", None),
        ];
        let docs: Vec<Doc> = serde_json::from_str(r#"[{"slug":"typescript","release":"5.4"}]"#).unwrap();
        let groups = groups(libraries, &choice::lists(None).unwrap(), &docs);
        let names: Vec<Vec<&str>> = groups.iter().map(|g| g.libraries.iter().map(|l| l.name.as_str()).collect()).collect();
        assert_eq!(names, [vec!["std"], vec!["shop-core", "shop-pay"], vec!["one"], vec!["bare"]]);
        assert!(groups[3].picks.is_empty());
    }

    #[test]
    fn two_versions_of_a_library_have_two_documentations() {
        let spring = |version: &str| Origin { ecosystem: "maven".into(), name: "org.springframework.spring-core".into(), version: version.into(), ..Default::default() };
        let groups = groups(vec![spring("4.0.1.RELEASE"), spring("7.0.0")], &choice::lists(None).unwrap(), &[]);
        let ids: Vec<String> = groups.iter().map(|g| layout::id(&g.picks[0], &g.libraries[0].version)).collect();
        assert_eq!(ids, ["github.com-spring-projects-spring-framework-4.0.1.RELEASE", "github.com-spring-projects-spring-framework-7.0.0"]);
    }

    #[test]
    fn an_excerpt_shows_the_place_that_answers() {
        let filler = "Nothing of use stands in this line of the page.\n".repeat(60);
        let text = format!("{filler}Set the timeout of a payment with pay.timeout.\n{filler}");
        let (part, is_whole) = excerpt(&text, "how to set the payment timeouts", 500);
        assert!(part.contains("pay.timeout") && part.len() <= 500 && !is_whole);
        assert_eq!(excerpt("short", "x", 500), ("short".into(), true));
    }

    #[test]
    fn the_last_part_of_a_path_is_a_usual_name() {
        let used = Used { id: "github.com-shop-website-0a1b".into(), libraries: vec!["github.com/shop/pay/v2 v2.1.0".into()] };
        for (name, fits) in [("pay", true), ("pay v2.1", true), ("github.com/shop/pay/v2", true), ("v2", false), ("ay", false)] {
            assert_eq!(is_about(name, &used, &about("shop/website newest state")), fits, "{name}");
        }
        let csharp = Used { id: "github.com-dotnet-docs-0a1b".into(), libraries: vec!["std 10.0.1".into()] };
        assert!(["C#", "csharp", ".NET", "dotnet"].iter().all(|name| is_about(name, &csharp, &about("dotnet/docs newest state"))));
    }

    #[test]
    fn a_library_is_meant_by_its_usual_names() {
        let used = Used { id: "github.com-shop-shop-2.1".into(), libraries: vec!["io.shop.shop-core 2.1".into()] };
        let about = About { version: "2.1".into(), ..about("shop v2.1") };
        for (name, fits) in [
            ("shop 2.1", true),
            ("shop@2", true),
            ("shop v2.1", true),
            ("io.shop:shop-core:2.1", true),
            ("shop 2.10", false),
            ("shop 1", false),
            ("shop", true),
            ("shop-core", true),
            ("io.shop:shop-core", true),
            ("io.shop.shop-core", true),
            ("ship", false),
            ("co", false),
        ] {
            assert_eq!(is_about(name, &used, &about), fits, "{name}");
        }
    }

    #[test]
    fn pages_of_another_version_carry_a_note() {
        let used = Used { id: String::new(), libraries: vec!["shop 2.1.4".into()] };
        let of = |version: &str| version_note(&used, &About { version: version.into(), ..about("") });
        assert_eq!(of("2.1.0"), None);
        assert_eq!(of("2.9.0").unwrap(), "there are no pages for shop 2.1.4, and these describe 2.9.0");
        assert!(of("").unwrap().contains("newest"));
        let part = Used { id: String::new(), libraries: vec!["shop 2".into()] };
        assert_eq!(version_note(&part, &About { version: "2.9.0".into(), ..about("") }), None);
    }
}
