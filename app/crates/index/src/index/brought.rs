//! The libraries that another library brings, such as the parts of a starter or of a metapackage. This module owns
//! the rule: a library brings those whose names it gives out as its own, and all that it uses if it has no code of
//! its own. The project uses their code through the library that it names, so they count as direct ones too. The
//! provider says what a library passes on, and the provider or the index sees that it holds no code. The
//! job in the background (`super::related`) indexes them, and the list of a work tree gets them from its file.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use serde::Deserialize;
use serde_json::json;

use super::known::Known;
use super::one_library::{self, Job};
use super::provider::{self, Library, Program};
use super::related::{OfJob, Related, in_turn, is_of, library_of, note_result};
use super::{AT_ONCE, Catalog, Entry, Indexer, entry_of, short};

/// How many libraries come into the index of a project by itself because of this rule.
const MOST: usize = 120;
/// The note of a library that is one too many. It waits for a lookup of a name in it.
const BEYOND: &str = "a lookup of a name in it adds it to the index";

/// The kinds of the graph program that are no code of a library that a project could use. A kind that is not in
/// this list counts as code.
const NO_CODE: [&str; 11] = ["Project", "Branch", "Folder", "File", "Package", "Module", "Namespace", "Section", "Variable", "Constant", "Import"];

/// The answer of the graph program about the kinds of names in a project.
#[derive(Deserialize)]
struct Schema {
    node_labels: Vec<Kind>,
}

#[derive(Deserialize)]
struct Kind {
    label: String,
    count: u64,
}

impl Schema {
    fn has_code(&self) -> bool {
        self.node_labels.is_empty() || self.node_labels.iter().any(|kind| kind.count > 0 && !NO_CODE.contains(&kind.label.as_str()))
    }
}

/// True for a library that the index takes only if a lookup needs it.
pub(super) fn is_beyond(entry: &Entry) -> bool {
    entry.note.as_deref() == Some(BEYOND)
}

/// A library had no file that the index takes.
#[derive(Debug)]
pub(super) struct NoSources;

impl std::fmt::Display for NoSources {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no source files")
    }
}

impl std::error::Error for NoSources {}

/// The libraries of a work tree, each with its entry.
struct Listed {
    libraries: Vec<Library>,
    entries: Vec<Entry>,
    /// The places of those that the job added.
    added: BTreeSet<usize>,
}

impl Listed {
    /// Adds the libraries that others use as direct ones, and gives the places of those that are new.
    fn add(&mut self, found: Vec<Library>, left: &mut usize) -> Vec<usize> {
        let mut new = Vec::new();
        for library in in_turn(found) {
            let mut entry = Entry { direct: true, ..entry_of(&library) };
            // Those that nobody can index take no place.
            if entry.note.is_none() {
                match left.checked_sub(1) {
                    Some(less) => *left = less,
                    None => entry.note = Some(BEYOND.into()),
                }
            }
            let at = match self.entries.iter().position(|known| is_of(known, &library)) {
                Some(at) if self.entries.get(at).is_none_or(|known| known.direct) => {
                    *left += usize::from(entry.note.is_none());
                    continue;
                }
                Some(at) => at,
                None => self.entries.len(),
            };
            new.push(at);
            self.added.insert(at);
            match (self.entries.get_mut(at), self.libraries.get_mut(at)) {
                // The provider can have got the sources after it gave the list.
                (Some(known), Some(of_known)) => (*known, *of_known) = (entry, library),
                _ => {
                    self.entries.push(entry);
                    self.libraries.push(library);
                }
            }
        }
        new
    }

    /// False for a library that its owner only uses for its own code.
    fn brings(&self, used: &Library) -> bool {
        let owner = self.entries.iter().zip(&self.libraries).find(|(entry, _)| entry.direct && entry.ecosystem == used.ecosystem && used.near.as_ref() == Some(&entry.name));
        let Some((entry, owner)) = owner else { return true };
        entry.without_code || owner.passes_on.as_ref().is_none_or(|names| names.contains(&used.name))
    }

    fn library(&self, at: usize) -> Option<&Library> {
        self.libraries.get(at)
    }

    fn brought(&self) -> impl Iterator<Item = (&Entry, &Library)> {
        self.added.iter().filter_map(|at| Some((self.entries.get(*at)?, self.libraries.get(*at)?)))
    }

    /// Writes the libraries that count as direct ones now. What an earlier job indexed stays until this one is done.
    fn write(&self, file: &Path, job: &OfJob, problems: &[String], is_complete: bool) -> Result<()> {
        Related::change(file, |related| {
            let done = |entry: &Entry| related.brought.iter().find(|old| is_same(old, entry)).and_then(|old| old.project.clone());
            let now: Vec<Entry> = self.brought().map(|(entry, _)| Entry { project: entry.project.clone().or_else(|| done(entry)), ..entry.clone() }).collect();
            let is_named = |entry: &Entry| self.brought().any(|(_, library)| is_of(entry, library));
            let earlier: Vec<Entry> = related.brought.drain(..).filter(|entry| !is_complete && entry.project.is_some() && !is_named(entry)).collect();
            related.brought = now.into_iter().chain(earlier).collect();
            let waits = |entry: &Entry| entry.project.is_none() && (entry.note.is_none() || is_beyond(entry));
            related.waiting = self.brought().filter(|(entry, _)| waits(entry)).map(|(_, library)| library.clone()).collect();
            related.job = job.clone();
            related.problems = problems.to_vec();
            related.brought_complete = is_complete;
        })?;
        Ok(())
    }
}

impl Indexer {
    /// Index what the direct libraries of `list` without code bring, over several levels, and keep it in `file`.
    pub(super) async fn index_brought(self: &Arc<Self>, tree: &Path, list: &Catalog, file: &Path) -> Result<()> {
        // The job may run the build tool if the list was made with it.
        let build_in = list.build_tool.then_some(tree).filter(|folder| super::build_allowed() && self.may_build_in(folder));
        let mut listed = self.with_code_of(tree, list).await;
        let (mut looked, mut left, mut problems) = (HashSet::new(), MOST, Vec::new());
        Related::change(file, |related| {
            (related.build_tool, related.web_closed) = (build_in.is_some(), scratchcrew_web::reach::for_child().is_some());
            (related.complete, related.brought_complete, related.listed, related.failed) = (false, false, false, None);
        })?;
        loop {
            let is_owner = |entry: &Entry| entry.direct && !entry.standard && !entry.resolved;
            let new: Vec<usize> = (0..listed.entries.len()).filter(|at| listed.entries.get(*at).is_some_and(is_owner) && looked.insert(*at)).collect();
            let owners = self.owners(&listed, new).await?;
            if owners.is_empty() {
                break;
            }
            let found = self.used_by(tree, build_in, &listed, &owners, &mut problems).await;
            let new = listed.add(found, &mut left);
            listed.write(file, &OfJob::of(self, tree), &problems, false)?;
            self.index_new(tree, &mut listed, new, file).await?;
        }
        listed.write(file, &OfJob::of(self, tree), &problems, true)
    }

    /// The list of a work tree with what the providers know about each library. Another work tree can have lent one
    /// that the providers do not list here.
    async fn with_code_of(&self, tree: &Path, list: &Catalog) -> Listed {
        let (known, _) = self.libraries(tree, None).await;
        let programs = self.providers.find();
        let of = |entry: &Entry| {
            let provider = programs.iter().find(|program| program.name() == entry.provider).cloned();
            known.iter().find(|library| is_of(entry, library)).cloned().unwrap_or_else(|| Library { provider, ..library_of(entry) })
        };
        Listed { libraries: list.libraries.iter().map(of).collect(), entries: list.libraries.clone(), added: BTreeSet::new() }
    }

    /// Index the libraries at these places, several at once.
    async fn index_new(self: &Arc<Self>, tree: &Path, listed: &mut Listed, new: Vec<usize>, file: &Path) -> Result<()> {
        let is_open = |at: &usize| listed.entries.get(*at).is_some_and(|entry| entry.note.is_none());
        let jobs = new.into_iter().filter(is_open).filter_map(|at| Some(Job { at, library: listed.library(at)?.clone(), again: false })).collect();
        let keep = |library: &Library, indexed: &Result<String>| Related::change(file, |related| related.keep(library, indexed)).map(drop);
        for (at, indexed) in self.index_each(tree, jobs, Known::default(), &one_library::turns(), keep).await? {
            if let Some(entry) = listed.entries.get_mut(at) {
                note_result(entry, &indexed);
            }
        }
        Ok(())
    }

    /// Those of the libraries `at` that bring others.
    async fn owners(self: &Arc<Self>, listed: &Listed, at: Vec<usize>) -> Result<Vec<usize>> {
        let limit = Arc::new(tokio::sync::Semaphore::new(AT_ONCE));
        let mut running = tokio::task::JoinSet::new();
        for at in at {
            let entry = listed.entries.get(at);
            let is_told = entry.is_some_and(|entry| entry.without_code);
            let project = entry.and_then(|entry| entry.project.clone());
            let passes_on = listed.library(at).and_then(|library| library.passes_on.clone());
            let (me, limit) = (self.clone(), limit.clone());
            running.spawn(async move {
                let _turn = limit.acquire().await;
                let brings = match (project, passes_on) {
                    (_, Some(names)) if !names.is_empty() => true,
                    (Some(_), Some(_)) => false,
                    (Some(project), None) => me.has_no_code(&project).await,
                    (None, _) => is_told,
                };
                brings.then_some(at)
            });
        }
        let mut found = Vec::new();
        while let Some(finished) = running.join_next().await {
            found.extend(finished?);
        }
        found.sort_unstable();
        Ok(found)
    }

    /// A graph that cannot be read counts as one with code, so that a fault brings nothing into the index.
    async fn has_no_code(&self, project: &str) -> bool {
        let answer = self.graph("get_graph_schema", json!({ "project": project })).await;
        answer.ok().and_then(|answer| Schema::deserialize(answer).ok()).is_some_and(|schema| !schema.has_code())
    }

    async fn used_by(&self, tree: &Path, build_in: Option<&Path>, listed: &Listed, owners: &[usize], problems: &mut Vec<String>) -> Vec<Library> {
        let mut of_provider: BTreeMap<String, (&Program, Vec<&Library>)> = BTreeMap::new();
        for library in owners.iter().filter_map(|at| listed.library(*at)) {
            let Some(program) = &library.provider else { continue };
            of_provider.entry(program.name()).or_insert_with(|| (program, Vec::new())).1.push(library);
        }
        let mut found = Vec::new();
        for (name, (program, owners)) in of_provider {
            match provider::used_by(program, tree, &owners, &self.call(program, tree, build_in).await).await {
                Ok(used) => found.extend(used.into_iter().filter(|library| library.is_library() && listed.brings(library))),
                Err(e) => problems.push(format!("provider {name}: {e:#}")),
            }
        }
        found
    }
}

fn is_same(one: &Entry, other: &Entry) -> bool {
    (&one.ecosystem, &one.name, &one.version) == (&other.ecosystem, &other.name, &other.version)
}

/// Adds the brought libraries to a list. The note of a library without code names those that it brings, as an agent
/// can ask for one by its name.
pub(super) fn add_to(catalog: &mut Catalog, brought: Vec<Entry>) {
    for owner in catalog.libraries.iter_mut().filter(|entry| entry.direct && entry.without_code && entry.project.is_none()) {
        let mut used: Vec<&Entry> = brought.iter().filter(|entry| entry.near.as_ref() == Some(&owner.name)).collect();
        // The note is short, so the ones with code come first.
        used.sort_by_key(|entry| entry.without_code);
        let used: Vec<&str> = used.into_iter().map(|entry| entry.name.as_str()).collect();
        if !used.is_empty() {
            owner.note = Some(short(&format!("it has no code for the index and brings other libraries, such as {}", used.join(", "))));
        }
    }
    for entry in brought {
        match catalog.libraries.iter().position(|known| is_same(known, &entry)) {
            Some(at) => match catalog.libraries.get_mut(at) {
                Some(known) if !known.direct || known.is_brought() => *known = Entry { project: entry.project.clone().or(known.project.take()), ..entry },
                Some(_) | None => {}
            },
            None => catalog.libraries.push(entry),
        }
    }
}
