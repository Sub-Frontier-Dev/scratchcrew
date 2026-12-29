//! A work tree takes over the code graph and the list of libraries that exist for its files, so
//! that the start of a worker builds nothing. This module owns the rule "borrow or build": a work
//! tree reads the graph of the checkout of its repository only while both hold the files that the
//! graph was built from, and each answer of that graph passes `mapped`. The start of a worker, the
//! lookups and the server use it.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::lookup::Found;
use super::made_from::Uses;
use super::one_library::Turn;
use super::provider::RULES;
use super::{Catalog, Entry, Extra, Indexer, build_files, cache, read_json, write_json};
use scratchcrew_base::git;
use scratchcrew_base::prompts::Parts;

/// How the start of a worker got a part of its index. The start event carries it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// Built for this work tree.
    Built,
    /// Taken over from another folder of the repository.
    Borrowed,
    /// The index of this work tree was there for its files.
    Kept,
}

/// What the start of a worker did for its index: the graph of the folder and the list of libraries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Start {
    pub graph: Origin,
    pub libraries: Origin,
}

/// The graph of a work tree is not there yet: its build takes longer than a lookup may wait.
#[derive(Debug)]
pub struct Building {
    pub folder: PathBuf,
}

impl std::fmt::Display for Building {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the code index of the folder {} is still being built. Ask again in a few minutes", self.folder.display())
    }
}

impl std::error::Error for Building {}

/// The graph that a catalog names: its project, the files that it was built from, and the folder
/// that it belongs to if that is not the work tree.
pub(super) struct Graph {
    pub(super) project: String,
    pub(super) files: Option<String>,
    pub(super) lender: Option<PathBuf>,
}

/// What a build of the index of a work tree got already.
pub(super) struct Taken {
    pub(super) graph: Graph,
    /// The lists of other work trees for the same build files, for the libraries that the own list has no
    /// sources of.
    pub(super) lent: Vec<Vec<Entry>>,
}

/// What the choice of a graph reads. Each id is the git tree of the files of a folder
/// (`git::files_tree`), and None where the files are not those of a tree.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Facts {
    /// The files of the work tree now.
    pub(crate) files: Option<String>,
    /// The work tree has a graph of its own. It then reads no other graph: an agent that goes on
    /// in the work tree knows the project of that graph.
    pub(crate) own_graph: bool,
    /// The files that the own graph was built from.
    pub(crate) own: Option<String>,
    /// The checkout of the repository, if the work tree is another folder.
    pub(crate) lender: Option<Lender>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Lender {
    /// The files of the checkout now.
    pub(crate) files: Option<String>,
    /// The files that its own graph was built from.
    pub(crate) graph: Option<String>,
    /// A build of its index runs now.
    pub(crate) building: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GraphPlan {
    /// The own graph of the work tree holds its files.
    Keep,
    /// The graph of the checkout holds the files of the work tree.
    Borrow,
    /// The checkout holds the files of the work tree, and its graph is older or in work.
    Refresh,
    Build,
}

/// Which graph a work tree reads. Any doubt gives a build of its own graph.
pub(crate) fn graph_plan(facts: &Facts) -> GraphPlan {
    let Some(files) = &facts.files else { return GraphPlan::Build };
    if facts.own_graph {
        return if facts.own.as_ref() == Some(files) { GraphPlan::Keep } else { GraphPlan::Build };
    }
    match &facts.lender {
        Some(lender) if lender.files.as_ref() == Some(files) => {
            if lender.graph.as_ref() == Some(files) && !lender.building {
                GraphPlan::Borrow
            } else {
                GraphPlan::Refresh
            }
        }
        Some(_) | None => GraphPlan::Build,
    }
}

/// What a catalog of the repository offers as a list of libraries.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Offer {
    pub(crate) build_files: Option<String>,
    pub(crate) build_tool: bool,
    /// The list was made while the way to the web was closed, so a provider could download nothing.
    pub(crate) web_closed: bool,
    /// Each project of the list is still in the cache.
    pub(crate) in_cache: bool,
    /// The list is of another work tree and holds a library whose content belongs to that one alone.
    pub(crate) of_other_tree: bool,
    /// What the list was made from besides the build files is not what the work tree has now.
    pub(crate) outdated: bool,
    /// The providers that failed for the list, with their causes.
    pub(crate) problems: Vec<String>,
}

/// What a start asks of a list of libraries: its build files, whether it may run the build tool,
/// and whether the way to the web is closed now.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(crate) struct Wanted<'a> {
    pub(crate) build_files: Option<&'a str>,
    pub(crate) build_tool: bool,
    pub(crate) web_closed: bool,
}

/// The offer whose list a start takes over, by its place: the first list for the same build
/// files that a build of now could not make better. Such a list was made with the build tool, or
/// this start may not run it either, and it was made with the way to the web open, or that way is
/// closed now too. Its libraries are also those of this work tree. A library without sources stays
/// in such a list: a new list would lack it too. A list for which a provider failed counts only if a
/// second list for the same build files has the same failures: then the fault does not pass, and a
/// build of now would fail the same way.
pub(crate) fn list_plan(wanted: Wanted, offers: &[Offer]) -> Option<usize> {
    let build_files = wanted.build_files?;
    offers.iter().enumerate().position(|(at, offer)| {
        let lasting = || offers.iter().enumerate().any(|(other_at, other)| other_at != at && other.build_files == offer.build_files && other.problems == offer.problems);
        let fits = offer.in_cache
            && !offer.of_other_tree
            && !offer.outdated
            && offer.build_files.as_deref() == Some(build_files)
            && (offer.build_tool || !wanted.build_tool)
            && (!offer.web_closed || wanted.web_closed);
        fits && (offer.problems.is_empty() || lasting())
    })
}

/// The own list of a work tree, with the libraries of `lent` for each name that it has no sources of,
/// as in a new work tree before its packages are installed. A library of the other work tree stays out.
pub(super) fn completed(own: Vec<Entry>, lent: Vec<Entry>) -> Vec<Entry> {
    let key = |entry: &Entry| (entry.ecosystem.clone(), entry.name.clone());
    let have: HashSet<_> = own.iter().filter(|entry| entry.project.is_some()).map(key).collect();
    let named: HashSet<_> = own.iter().map(key).collect();
    let known: HashSet<_> = lent.iter().map(key).collect();
    let not_lent: HashSet<_> = lent.iter().filter(|entry| entry.of_tree).map(key).filter(|key| !have.contains(key)).collect();
    // A library without sources says more than nothing: a request can then name its version.
    let is_new = |entry: &Entry| if entry.project.is_some() { !have.contains(&key(entry)) } else { !named.contains(&key(entry)) };
    let lent: Vec<Entry> = lent.into_iter().filter(|entry| !entry.of_tree && !entry.resolved && is_new(entry)).collect();
    let found: HashSet<_> = lent.iter().filter(|entry| entry.project.is_some()).map(key).filter(|key| !not_lent.contains(key)).collect();
    // The other list has the same build files. So a name that it does not know is no library, but the note
    // of a provider that nothing is installed. The note stays while a library of this language is missing.
    let is_answered = |entry: &Entry| {
        let of_language = |(ecosystem, _): &(String, String)| *ecosystem == entry.ecosystem;
        entry.project.is_none() && entry.note.is_some() && !known.contains(&key(entry)) && found.iter().any(of_language) && !not_lent.iter().any(of_language)
    };
    let own: Vec<Entry> = own.into_iter().filter(|entry| !found.contains(&key(entry)) && !is_answered(entry)).collect();
    own.into_iter().chain(lent).collect()
}

/// The text of an answer of the graph of the checkout `lender`, for a worker in the work tree
/// `tree`: a path below the checkout names the same file of the work tree. An error if such a
/// file is not in the work tree, with links resolved, or if a path cannot be told from other text.
pub(crate) fn mapped(answer: &str, lender: &Path, tree: &Path) -> Result<String> {
    let from = lender.to_str().context("the folder of the checkout is no text")?;
    let real_tree = tree.canonicalize().with_context(|| format!("no folder {}", tree.display()))?;
    let mut out = String::new();
    let mut rest = answer;
    while let Some((before, after)) = rest.split_once(from) {
        out += before;
        if before.chars().next_back().is_some_and(|last| last.is_alphanumeric() || "/-_.".contains(last)) {
            bail!("the answer names the checkout inside another path");
        }
        let end = after.find(['"', '\n']).unwrap_or(after.len());
        let (below, tail) = after.split_at_checked(end).context("a path ends inside a character")?;
        match below.chars().next() {
            None | Some('/') => {
                let below = below.trim_start_matches('/');
                let path = if below.is_empty() { tree.to_path_buf() } else { tree.join(below) };
                let real = path.canonicalize().with_context(|| format!("the work tree has no file {}", path.display()))?;
                if !real.starts_with(&real_tree) {
                    bail!("{} leads out of the work tree", path.display());
                }
                out += &path.to_string_lossy();
            }
            // Another folder, whose name starts with the name of the checkout.
            Some(next) if next.is_alphanumeric() || "-_.".contains(next) => {
                out += from;
                out += below;
            }
            Some(_) => bail!("the answer names the checkout in a text"),
        }
        rest = tail;
    }
    Ok(out + rest)
}

/// The input of a graph tool for the own graph of a work tree that first read the project
/// `first`: the project, and each qualified name that starts with it, name the project `own`.
pub(crate) fn own_names(input: Value, first: &str, own: &str) -> Value {
    let prefix = format!("{first}.");
    let named = |key: &str, text: &str| {
        if key == "project" { (text == first).then(|| own.to_string()) } else { text.strip_prefix(&prefix).map(|rest| format!("{own}.{rest}")) }
    };
    match input {
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(key, value)| {
                    let new = value.as_str().and_then(|text| named(&key, text));
                    (key, new.map_or(value, Value::String))
                })
                .collect(),
        ),
        other @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_)) => other,
    }
}

/// The project that a work tree read first, kept when it gets a graph of its own.
pub(super) fn first_project(old: Option<&Catalog>, graph: &Graph) -> Option<String> {
    if graph.lender.is_some() {
        return None;
    }
    let old = old?;
    let first = old.first_project.clone().or_else(|| old.lender.as_ref().map(|_| old.project.clone()));
    first.filter(|first| *first != graph.project)
}

/// A work tree and the checkout of its repository, as the repository names them. The file `.git`
/// of a work tree counts only with the entry of the repository that names it back, because a
/// command of a worker can change that file.
struct Place {
    tree: git::Tree,
    /// The checkout, if the work tree is another folder.
    lender: Option<git::Tree>,
}

fn place(tree: &Path) -> Result<Place> {
    let tree = tree.canonicalize().with_context(|| format!("no folder {}", tree.display()))?;
    let home = home_of(&tree).with_context(|| format!("no repository names the work tree {}", tree.display()))?;
    let main = git::main_checkout(&home)?;
    let lender = if main == tree { None } else { Some(git::Tree::of(&main, &main)?) };
    Ok(Place { tree: git::Tree::of(&main, &tree)?, lender })
}

/// The git folder that the work trees of the repository of `folder` share.
fn home_of(folder: &Path) -> Option<PathBuf> {
    let dot = folder.join(".git");
    if std::fs::symlink_metadata(&dot).is_ok_and(|meta| meta.is_dir()) {
        // A folder that cannot be resolved names no repository.
        return dot.canonicalize().ok();
    }
    git::shared_folder_of(folder)
}

/// The git tree of the files of a work tree, or None if they are not those of a tree. A work tree
/// that git cannot answer for counts as changed. `byproducts` is that of `git::files_tree`: a
/// folder whose graph is read or lent has no file that its git tree does not name. A work tree
/// that reads a graph can hold byproducts of tools, which are no source of the project.
fn known_files(tree: &git::Tree, byproducts: bool) -> Option<String> {
    let known = || {
        // The git tree names a submodule and not its files, and a new work tree does not hold them.
        if tree.work.join(".gitmodules").exists() && git::submodules(tree)?.iter().any(|folder| std::fs::read_dir(folder).is_ok_and(|mut files| files.next().is_some())) {
            return Ok(None);
        }
        git::files_tree(tree, byproducts)
    };
    match known() {
        Ok(files) => files,
        Err(e) => {
            tracing::debug!("{e:#}");
            None
        }
    }
}

impl Indexer {
    pub(super) fn recorded(&self, tree: &Path) -> Option<Catalog> {
        read_json(&self.list_file(tree))
    }

    /// True if a build of the index of the folder runs now. A lock that cannot be looked at counts
    /// as held.
    fn builds(&self, tree: &Path) -> bool {
        match scratchcrew_base::flock::open(&self.layout().build_lock(tree)) {
            Ok(lock) => !matches!(scratchcrew_base::flock::held_elsewhere(&lock), Ok(false)),
            Err(_) => true,
        }
    }

    /// `holds_lender` says that this caller holds the build lock of the checkout, so no build of it runs.
    fn facts(&self, place: &Place, holds_lender: bool) -> Facts {
        let own_graph = |folder: &Path| self.recorded(folder).filter(|catalog| catalog.lender.is_none());
        let lender = place.lender.as_ref().map(|lender| Lender {
            files: known_files(lender, true),
            graph: own_graph(&lender.work).and_then(|catalog| catalog.files),
            building: !holds_lender && self.builds(&lender.work),
        });
        let own = own_graph(&place.tree.work);
        Facts { files: known_files(&place.tree, false), own_graph: own.is_some(), own: own.and_then(|catalog| catalog.files), lender }
    }

    /// Build the graph of a work tree, and note the files that it holds if they did not change meanwhile.
    pub(super) async fn build_graph(&self, tree: &Path) -> Result<Graph> {
        // A folder that no repository names has no known files, and its graph is built all the same.
        let at = place(tree).ok();
        let before = at.as_ref().and_then(|place| known_files(&place.tree, true));
        let project = self.index_folder(tree, None, &mut Turn::free()).await?;
        let files = before.filter(|before| at.as_ref().and_then(|place| known_files(&place.tree, true)).as_ref() == Some(before));
        Ok(Graph { project, files, lender: None })
    }

    /// The index of a work tree at the start of a worker. It takes over the graph and the list of
    /// libraries that exist for the files of the work tree, and builds only the rest.
    pub async fn start(self: &Arc<Self>, tree: &Path, build_in: Option<&Path>) -> Result<(Catalog, Start)> {
        let _alone = self.hold_tree(tree).await?;
        let (graph, from) = self.graph_at_start(tree).await?;
        let build_in = build_in.filter(|folder| self.may_build_in(folder));
        let digest = self.list_key(tree).await;
        let uses = self.uses(tree).await;
        let wanted = Wanted { build_files: digest.as_deref(), build_tool: build_in.is_some(), web_closed: scratchcrew_web::reach::for_child().is_some() };
        if let Some(list) = self.list_for(tree, wanted, &uses) {
            return self.with_list(tree, graph, list, from);
        }
        // One start at a time makes the list of a repository. The others wait and take it over.
        let turn = self.list_turn(tree).await;
        if let Err(e) = self.renew_checkout(tree, digest.as_deref()).await {
            eprintln!("note: the list of libraries of the checkout is of an older version, and it is not built again: {e:#}");
        }
        if let Some(list) = self.list_for(tree, wanted, &uses) {
            return self.with_list(tree, graph, list, from);
        }
        let lent = self.lent(tree, digest.as_deref());
        let catalog = self.finish(tree, Taken { graph, lent }, Extra::default(), build_in).await?;
        drop(turn);
        Ok((catalog, Start { graph: from, libraries: Origin::Built }))
    }

    /// What the list of libraries of a work tree is made from: its build files, and the providers
    /// that read them. None if the build files are unknown.
    pub(super) async fn list_key(&self, tree: &Path) -> Option<String> {
        let files = build_files::build_digest(tree, &self.build_file_patterns(tree).await)?;
        let providers: Vec<String> = self.providers.find().iter().map(super::provider::Program::name).collect();
        Some(format!("{files}-{:016x}", super::hash(providers.join("\n").as_bytes())))
    }

    /// Builds the list of the checkout again if older rules of the providers made it, and the checkout has the
    /// build files of `tree` now. No work tree takes over such a list, and a new work tree has no installed
    /// packages from which it could make a full one. The key of the old list does not count: it names the
    /// providers of then.
    async fn renew_checkout(self: &Arc<Self>, tree: &Path, build_files: Option<&str>) -> Result<()> {
        let Some(checkout) = place(tree).ok().and_then(|place| place.lender).map(|lender| lender.work) else { return Ok(()) };
        let outdated = |list: &Catalog| list.rules != *RULES;
        if !self.recorded(&checkout).is_some_and(|list| outdated(&list)) || build_files.is_none() || self.list_key(&checkout).await.as_deref() != build_files {
            return Ok(());
        }
        // A build of the checkout that runs now makes the new list itself.
        let Some(_alone) = scratchcrew_base::flock::Held::try_take(scratchcrew_base::flock::open(&self.layout().build_lock(&checkout))?)? else { return Ok(()) };
        let Some(list) = self.recorded(&checkout).filter(outdated) else { return Ok(()) };
        let graph = Graph { project: list.project, files: list.files, lender: list.lender };
        self.finish(&checkout, Taken { graph, lent: Vec::new() }, Extra::default(), None).await.map(|_| ())
    }

    async fn graph_at_start(self: &Arc<Self>, tree: &Path) -> Result<(Graph, Origin)> {
        let taken = match place(tree) {
            Ok(place) => {
                let mut plan = graph_plan(&self.facts(&place, false));
                if plan == GraphPlan::Refresh {
                    plan = self.refreshed(&place).await;
                }
                self.chosen(&place, plan)
            }
            Err(e) => {
                tracing::debug!("{e:#}");
                None
            }
        };
        match taken {
            Some(taken) => Ok(taken),
            None => Ok((self.build_graph(tree).await?, Origin::Built)),
        }
    }

    /// The plan after the graph of the checkout was built for the files that it holds now. Each
    /// start that needs it takes the graph lock of the checkout in turn: the first builds, and the
    /// others find the graph there. A whole build of the index of the checkout can take long, as
    /// it asks the providers, so a start does not wait for one: it builds its own graph.
    async fn refreshed(self: &Arc<Self>, place: &Place) -> GraphPlan {
        let Some(lender) = &place.lender else { return GraphPlan::Build };
        let layout = self.layout();
        let Ok(turn) = scratchcrew_base::flock::open(&layout.graph_lock(&lender.work)) else { return GraphPlan::Build };
        let Ok(Ok(_turn)) = tokio::task::spawn_blocking(move || scratchcrew_base::flock::Held::wait(turn)).await else { return GraphPlan::Build };
        let Ok(Ok(Some(_alone))) = scratchcrew_base::flock::open(&layout.build_lock(&lender.work)).map(scratchcrew_base::flock::Held::try_take) else { return GraphPlan::Build };
        let plan = graph_plan(&self.facts(place, true));
        if plan != GraphPlan::Refresh {
            return plan;
        }
        let built = match self.recorded(&lender.work) {
            Some(catalog) => self.regraph(&lender.work, catalog).await,
            None => self.build_held(&lender.work, Extra::default(), None).await,
        };
        if let Err(e) = built {
            eprintln!("note: the code index of {} is not built, so this start builds its own: {e:#}", lender.work.display());
            return GraphPlan::Build;
        }
        graph_plan(&self.facts(place, true))
    }

    fn chosen(&self, place: &Place, plan: GraphPlan) -> Option<(Graph, Origin)> {
        match plan {
            GraphPlan::Keep => self.recorded(&place.tree.work).map(|own| (Graph { project: own.project, files: own.files, lender: None }, Origin::Kept)),
            GraphPlan::Borrow => {
                let lender = place.lender.as_ref()?;
                let lent = self.recorded(&lender.work)?;
                Some((Graph { project: lent.project, files: lent.files, lender: Some(lender.work.clone()) }, Origin::Borrowed))
            }
            GraphPlan::Refresh | GraphPlan::Build => None,
        }
    }

    /// The lock of the start that makes the list of libraries of the repository of `tree`. Without
    /// it the start builds its list beside the others, as before.
    async fn list_turn(&self, tree: &Path) -> Option<scratchcrew_base::flock::Held> {
        let home = home_of(tree)?;
        let lock = scratchcrew_base::flock::open(&self.layout().list_lock(&home)).ok()?;
        tokio::task::spawn_blocking(move || scratchcrew_base::flock::Held::wait(lock)).await.ok()?.ok()
    }

    /// The catalogs of the repository of `tree` whose list of libraries the rules of now made: its own
    /// first, then the newest, so that a new build of an index replaces the lists of before.
    fn lists(&self, tree: &Path) -> Vec<Catalog> {
        let Some(home) = home_of(tree) else { return Vec::new() };
        let mut catalogs = Vec::new();
        for entry in std::fs::read_dir(self.layout().repos()).into_iter().flatten().flatten() {
            let Some(catalog) = read_json::<Catalog>(&entry.path()) else { continue };
            // A catalog without a time of its last change counts as the oldest.
            let written = entry.metadata().and_then(|meta| meta.modified()).unwrap_or(std::time::UNIX_EPOCH);
            if catalog.rules == *RULES && home_of(&catalog.root).is_some_and(|other| other == home) {
                catalogs.push((written, catalog));
            }
        }
        catalogs.sort_by_key(|(written, catalog)| (catalog.root != tree, std::cmp::Reverse(*written)));
        catalogs.into_iter().map(|(_, catalog)| catalog).collect()
    }

    /// The first catalog of [`Self::lists`] whose list `tree` takes over whole.
    fn list_for(&self, tree: &Path, wanted: Wanted, uses: &Uses) -> Option<Catalog> {
        let lists = self.lists(tree);
        let offers: Vec<Offer> = lists.iter().map(|catalog| self.offer(tree, catalog, uses)).collect();
        let at = list_plan(wanted, &offers)?;
        lists.into_iter().nth(at)
    }

    /// What the other work trees have for the same build files. A list that `tree` cannot take over whole,
    /// because the build tool did not run for it or because it has a library of its work tree, still has
    /// libraries that `tree` lacks.
    fn lent(&self, tree: &Path, build_files: Option<&str>) -> Vec<Vec<Entry>> {
        let others = self.lists(tree).into_iter().filter(|list| list.root != tree && build_files.is_some() && list.build_files.as_deref() == build_files);
        others.filter(|list| list.made_from.reads_fit(tree)).map(|list| list.libraries.into_iter().filter(|entry| self.in_cache(entry)).collect()).collect()
    }

    pub(super) fn in_cache(&self, entry: &Entry) -> bool {
        entry.project.as_ref().is_none_or(|project| self.layout().done(cache::Copy::Library, project).exists())
    }

    fn offer(&self, tree: &Path, catalog: &Catalog, uses: &Uses) -> Offer {
        Offer {
            build_files: catalog.build_files.clone(),
            build_tool: catalog.build_tool,
            web_closed: catalog.web_closed,
            in_cache: catalog.libraries.iter().filter(|entry| !entry.resolved).all(|entry| self.in_cache(entry)),
            of_other_tree: catalog.root != tree && catalog.libraries.iter().any(|entry| entry.of_tree),
            outdated: !(catalog.made_from.covers(uses) && if catalog.root == tree { catalog.made_from.is_current(tree) } else { catalog.made_from.reads_fit(tree) }),
            problems: catalog.problems.clone(),
        }
    }

    /// Write the catalog of `tree` with the list of libraries of `list`. A library that an agent
    /// asked for from a registry belongs to the work tree that asked.
    fn with_list(self: &Arc<Self>, tree: &Path, graph: Graph, list: Catalog, from: Origin) -> Result<(Catalog, Start)> {
        let own = list.root == tree;
        let old = self.recorded(tree);
        let libraries: Vec<Entry> = list.libraries.into_iter().filter(|entry| own || !entry.resolved).collect();
        let fresh = self.fresh(tree, old.as_ref().map(|old| old.libraries.as_slice()), &libraries);
        let catalog = Catalog {
            root: tree.to_path_buf(),
            first_project: first_project(old.as_ref(), &graph),
            project: graph.project,
            files: graph.files,
            lender: graph.lender,
            libraries,
            problems: list.problems,
            managed: list.managed,
            names: list.names,
            build_files: list.build_files,
            made_from: list.made_from.taken_by(tree),
            rules: list.rules,
            build_tool: list.build_tool,
            web_closed: list.web_closed,
            fresh,
            ..Default::default()
        };
        write_json(&self.list_file(tree), &catalog)?;
        let catalog = self.with_related(catalog);
        self.start_jobs(&catalog);
        Ok((catalog, Start { graph: from, libraries: if own { Origin::Kept } else { Origin::Borrowed } }))
    }

    /// True while the work tree of a catalog that names the graph of the checkout may read it: both
    /// folders hold the files that the graph was built from, and no build of the checkout runs.
    pub(super) fn borrows(&self, catalog: &Catalog) -> bool {
        let Some(lender) = &catalog.lender else { return false };
        let Ok(place) = place(&catalog.root) else { return false };
        let same = place.lender.as_ref().is_some_and(|checkout| checkout.work == *lender);
        let lent = self.recorded(lender).is_some_and(|lent| lent.lender.is_none() && lent.project == catalog.project);
        same && lent && graph_plan(&self.facts(&place, false)) == GraphPlan::Borrow
    }

    /// True if the work tree of the catalog may read the graph of the checkout now, and the graph
    /// program has that graph. A search in a graph that is gone would look like an empty result.
    pub(super) async fn reads_lender(&self, catalog: &Catalog) -> bool {
        self.borrows(catalog) && self.graph("index_status", serde_json::json!({"project": catalog.project})).await.is_ok()
    }

    /// The catalog of a work tree for a lookup, with a graph of the files that the work tree holds:
    /// its own graph, or the one of the checkout while that holds the same files. Else the graph of
    /// the work tree is built first.
    pub async fn settled(self: &Arc<Self>, tree: &Path) -> Result<Option<Catalog>> {
        let Some(catalog) = self.catalog(tree) else { return Ok(None) };
        if catalog.lender.is_none() || self.reads_lender(&catalog).await {
            return Ok(Some(catalog));
        }
        self.own_graph_in_time(tree).await.map(Some)
    }

    /// As `own_graph`, within the time that a lookup may wait. The build goes on after that.
    pub(super) async fn own_graph_in_time(self: &Arc<Self>, tree: &Path) -> Result<Catalog> {
        let (me, at) = (self.clone(), tree.to_path_buf());
        let job = tokio::spawn(async move { me.own_graph(&at, false).await });
        match self.time_left() {
            Some(limit) => match tokio::time::timeout(limit, job).await {
                Ok(done) => done?,
                Err(_elapsed) => Err(Building { folder: tree.to_path_buf() }.into()),
            },
            None => job.await?,
        }
    }

    /// The catalog of a work tree with a graph of its own. A work tree that read the graph of the
    /// checkout gets its graph built. With `again`, an own graph is built again for the files of now.
    pub(super) async fn own_graph(self: &Arc<Self>, tree: &Path, again: bool) -> Result<Catalog> {
        let _alone = self.hold_tree(tree).await?;
        let catalog = self.recorded(tree).context("this repository has no index yet. Run: scratchcrew index")?;
        if catalog.lender.is_none() && !again {
            return Ok(self.with_related(catalog));
        }
        self.regraph(tree, catalog).await
    }

    /// For a caller that holds the build lock of `tree`: build its graph, and write it into its catalog.
    async fn regraph(&self, tree: &Path, mut catalog: Catalog) -> Result<Catalog> {
        let graph = self.build_graph(tree).await?;
        catalog.first_project = first_project(Some(&catalog), &graph);
        (catalog.project, catalog.files, catalog.lender) = (graph.project, graph.files, None);
        write_json(&self.list_file(tree), &catalog)?;
        Ok(self.with_related(catalog))
    }

    /// The answer of a graph tool for a caller in the work tree `tree`. A call that names the
    /// graph of the checkout is answered from it while the work tree may read it, with the paths
    /// of the work tree, and else from the own graph of the work tree.
    pub async fn graph_text_in(self: &Arc<Self>, tree: Option<&Path>, name: &str, input: Value) -> Result<String> {
        let Some(mut catalog) = tree.and_then(|tree| self.recorded(tree)) else { return self.graph_text(name, input).await };
        let project = input.get("project").and_then(Value::as_str).unwrap_or_default();
        if let Some(lender) = catalog.lender.clone().filter(|_| project == catalog.project) {
            if self.reads_lender(&catalog).await {
                let text = self.run(name, input.clone()).await?.text().to_string();
                // The check after the answer covers a change of either folder during the call.
                if let (true, Ok(text)) = (self.borrows(&catalog), mapped(&text, &lender, &catalog.root)) {
                    return Self::shown(name, text).await;
                }
            }
            catalog = self.own_graph_in_time(&catalog.root).await?;
        }
        let input = match &catalog.first_project {
            Some(first) if catalog.lender.is_none() => own_names(input, first, &catalog.project),
            Some(_) | None => input,
        };
        self.graph_text(name, input).await
    }

    /// `lookup` for a caller in the work tree `tree`, by the same rule as `graph_text_in`. The answer says how
    /// many libraries it does not cover.
    pub async fn lookup_in(self: &Arc<Self>, tree: Option<&Path>, home: &Path, raw: &str, texts: &Parts) -> Result<Found> {
        let mut found = self.for_one_answer().lookup_from(tree, home, raw).await?;
        let mut catalogs = self.lookup_catalogs(tree, home);
        self.go_on(&mut catalogs);
        let other = Catalog::other_builds_in(&catalogs, &found.text, texts);
        found.text += &(other + &Catalog::not_searched(&catalogs, texts).unwrap_or_default());
        Ok(found)
    }

    async fn lookup_from(self: &Arc<Self>, tree: Option<&Path>, home: &Path, raw: &str) -> Result<Found> {
        let Some(tree) = tree else { return self.lookup(&self.lookup_catalogs(None, home), Some(home), raw).await };
        let Some(catalog) = self.settled(tree).await? else { return self.lookup(&self.lookup_catalogs(None, home), Some(home), raw).await };
        let found = self.lookup(std::slice::from_ref(&catalog), Some(home), raw).await?;
        let Some(lender) = &catalog.lender else { return Ok(found) };
        match (self.borrows(&catalog), mapped(&found.text, lender, tree)) {
            (true, Ok(text)) => Ok(Found { text, ..found }),
            (false, _) | (true, Err(_)) => {
                let own = self.own_graph_in_time(tree).await?;
                self.lookup(&[own], Some(home), raw).await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn id(text: &str) -> Option<String> {
        Some(text.to_string())
    }

    #[test]
    fn a_work_tree_borrows_only_a_graph_of_exactly_its_files() {
        let lender = |files: Option<String>, graph: Option<String>, building: bool| Some(Lender { files, graph, building });
        let new_tree = |files: Option<String>, lender: Option<Lender>| Facts { files, own_graph: false, own: None, lender };
        let with_own = |files: Option<String>, own: Option<String>, lender: Option<Lender>| Facts { files, own_graph: true, own, lender };
        for (why, facts, plan) in [
            ("a new work tree of the files of the checkout", new_tree(id("a"), lender(id("a"), id("a"), false)), GraphPlan::Borrow),
            ("the graph of the checkout is older", new_tree(id("b"), lender(id("b"), id("a"), false)), GraphPlan::Refresh),
            ("the checkout has no graph yet", new_tree(id("a"), lender(id("a"), None, false)), GraphPlan::Refresh),
            ("a build of the checkout runs", new_tree(id("a"), lender(id("a"), id("a"), true)), GraphPlan::Refresh),
            ("the work tree changed", new_tree(None, lender(id("a"), id("a"), false)), GraphPlan::Build),
            ("the work tree changed, and so did the checkout", new_tree(None, lender(None, None, false)), GraphPlan::Build),
            ("the checkout has other files, as after a merge", new_tree(id("a"), lender(id("b"), id("a"), false)), GraphPlan::Build),
            ("the checkout holds a change that is not staged", new_tree(id("a"), lender(None, id("a"), false)), GraphPlan::Build),
            ("a copy that holds a change as a commit", new_tree(id("c"), lender(id("a"), id("a"), false)), GraphPlan::Build),
            ("the own graph is of these files", with_own(id("a"), id("a"), lender(id("b"), id("b"), false)), GraphPlan::Keep),
            ("the own graph is of other files: it is built again, and no other graph is read", with_own(id("b"), id("a"), lender(id("b"), id("b"), false)), GraphPlan::Build),
            ("the own graph is of unknown files", with_own(id("b"), None, lender(id("b"), id("b"), false)), GraphPlan::Build),
            ("the checkout itself, with its graph", with_own(id("a"), id("a"), None), GraphPlan::Keep),
            ("the checkout itself, with an older graph", with_own(id("b"), id("a"), None), GraphPlan::Build),
            ("the checkout itself, changed", with_own(None, id("a"), None), GraphPlan::Build),
            ("the checkout itself, without an index", new_tree(id("a"), None), GraphPlan::Build),
            ("nothing is known", Facts::default(), GraphPlan::Build),
        ] {
            assert_eq!(graph_plan(&facts), plan, "{why}");
        }
    }

    #[test]
    fn a_start_takes_a_list_of_the_same_build_files_that_a_build_of_now_could_not_better() {
        let offer =
            |build_files: &str, build_tool: bool, web_closed: bool, in_cache: bool| Offer { build_files: id(build_files), build_tool, web_closed, in_cache, ..Offer::default() };
        let failed = |build_files: &str, problem: &str| Offer { problems: vec![problem.to_string()], ..offer(build_files, true, false, true) };
        let wanted = |build_files: Option<&'static str>, build_tool: bool, web_closed: bool| Wanted { build_files, build_tool, web_closed };
        let offers = [offer("x", true, false, true), offer("d", false, false, true), offer("d", true, false, false), offer("d", true, true, true), offer("d", true, false, true)];
        for (why, wanted, taken) in [
            ("the build tool is allowed: a list that was made with it and with the web", wanted(Some("d"), true, false), Some(4)),
            ("the way to the web is closed now: also a list that was made without the web", wanted(Some("d"), true, true), Some(3)),
            ("the build tool is not allowed: the first list", wanted(Some("d"), false, false), Some(1)),
            ("other build files", wanted(Some("e"), true, false), None),
            ("build files that could not be read", wanted(None, false, false), None),
        ] {
            assert_eq!(list_plan(wanted, &offers), taken, "{why}");
        }
        let weaker = [offer("d", false, false, true), offer("d", true, false, false), offer("d", true, true, true)];
        assert_eq!(list_plan(wanted(Some("d"), true, false), &weaker), None, "a list without the build tool, a list with a project that is gone, and a list without the web");
        let old = [Offer { build_files: None, build_tool: true, web_closed: false, in_cache: true, ..Offer::default() }];
        assert_eq!(list_plan(wanted(Some("d"), true, false), &old), None, "a catalog of an older version");
        // A library that is another one in each work tree.
        let other = Offer { of_other_tree: true, ..offer("d", true, false, true) };
        assert_eq!(list_plan(wanted(Some("d"), true, false), std::slice::from_ref(&other)), None, "the libraries of another work tree");
        assert_eq!(list_plan(wanted(Some("d"), true, false), &[other, offer("d", true, false, true)]), Some(1), "the own list after it");
        let outdated = Offer { outdated: true, ..offer("d", true, false, true) };
        assert_eq!(list_plan(wanted(Some("d"), true, false), &[outdated, offer("d", true, false, true)]), Some(1), "a list for a patch or for code of before");
        // A failure of a provider: once it can pass, twice in the same way it lasts.
        let now = wanted(Some("d"), true, false);
        assert_eq!(list_plan(now, &[failed("d", "no go")]), None, "one build failed");
        assert_eq!(list_plan(now, &[failed("d", "no go"), failed("d", "no go")]), Some(0), "two builds failed in the same way");
        assert_eq!(list_plan(now, &[failed("d", "no go"), failed("d", "a timeout")]), None, "two builds failed in two ways");
        assert_eq!(list_plan(now, &[failed("d", "no go"), failed("e", "no go")]), None, "the second failure was for other build files");
        assert_eq!(list_plan(now, &[failed("d", "a timeout"), offer("d", true, false, true)]), Some(1), "a later build without the failure");
    }

    #[test]
    fn a_list_gets_the_libraries_that_it_lacks_but_none_of_another_work_tree() {
        let entry = |name: &str, version: &str, project: bool, of_tree: bool| Entry {
            ecosystem: "x".into(),
            name: name.into(),
            version: version.into(),
            project: project.then(|| format!("{name}-{version}")),
            of_tree,
            ..Default::default()
        };
        let named = |list: Vec<Entry>| list.iter().map(|e| format!("{} {}{}", e.name, e.version, if e.project.is_some() { "" } else { " missing" })).collect::<Vec<_>>();
        let lent = || {
            vec![
                entry("a", "1", true, false),
                entry("a", "2", true, false),
                entry("b", "1#t", true, true),
                entry("c", "1", false, false),
                entry("d", "1", true, false),
                entry("d", "1#t", true, true),
            ]
        };
        let missing = |name: &str| Entry { note: Some("nothing is installed".into()), ..entry(name, "?", false, false) };
        assert_eq!(named(completed(vec![missing("a"), missing("b"), missing("c"), missing("d")], lent())), ["b ? missing", "c ? missing", "d ? missing", "a 1", "a 2", "d 1"]);
        assert_eq!(named(completed(vec![entry("a", "1#own", true, true)], lent())), ["a 1#own", "c 1 missing", "d 1"], "the own library counts");
        assert_eq!(named(completed(vec![missing("a")], Vec::new())), ["a ? missing"]);
        // A provider that finds nothing installed can give one note in place of all names.
        let note = || vec![missing("dependencies")];
        assert_eq!(named(completed(note(), vec![entry("a", "1", true, false), entry("c", "1", false, false)])), ["a 1", "c 1 missing"], "the other list answers the note");
        assert_eq!(named(completed(note(), lent())), ["dependencies ? missing", "a 1", "a 2", "c 1 missing", "d 1"], "a library is still missing");
        assert_eq!(named(completed(note(), vec![entry("c", "1", false, false)])), ["dependencies ? missing", "c 1 missing"], "the other list has no sources either");
        assert_eq!(named(completed(note(), vec![Entry { ecosystem: "y".into(), ..entry("a", "1", true, false) }])), ["dependencies ? missing", "a 1"], "another language");
        // An indirect library has no project either, but its sources are there.
        assert_eq!(named(completed(vec![entry("e", "1", false, false)], vec![entry("a", "1", true, false)])), ["e 1 missing", "a 1"], "an indirect library is no note");
        let asked = Entry { resolved: true, ..entry("e", "1", true, false) };
        assert!(completed(Vec::new(), vec![asked]).is_empty(), "a library that an agent asked for belongs to the work tree that asked");
    }

    #[test]
    fn a_path_of_the_checkout_becomes_the_same_file_of_the_work_tree_or_the_answer_is_refused() {
        let root = scratchcrew_testing::Folder::new("scratchcrew-mapped");
        let (lender, tree, twin) = (root.0.join("repo"), root.0.join("trees/coder-1"), root.0.join("repo-old"));
        for folder in [&lender, &tree, &twin] {
            std::fs::create_dir_all(folder.join("src")).unwrap();
            std::fs::write(folder.join("src/a.x"), "fn a()").unwrap();
        }
        std::fs::write(lender.join("only-here.x"), "").unwrap();
        std::os::unix::fs::symlink(&lender, tree.join("link")).unwrap();
        let (from, to) = (lender.display().to_string(), tree.display().to_string());
        let ok = |answer: String| mapped(&answer, &lender, &tree).unwrap();
        // A snippet in JSON and in text, the root alone, a relative path, and a folder with a longer name.
        assert_eq!(ok(format!(r#"{{"file_path":"{from}/src/a.x","start_line":1}}"#)), format!(r#"{{"file_path":"{to}/src/a.x","start_line":1}}"#));
        assert_eq!(ok(format!("file_path: {from}/src/a.x\nstart_line: 1\n")), format!("file_path: {to}/src/a.x\nstart_line: 1\n"));
        assert_eq!(ok(format!(r#"{{"root_path":"{from}"}}"#)), format!(r#"{{"root_path":"{to}"}}"#));
        assert_eq!(ok(r#"{"file":"src/a.x"}"#.to_string()), r#"{"file":"src/a.x"}"#);
        assert_eq!(ok(format!("file_path: {from}-old/src/a.x\n")), format!("file_path: {from}-old/src/a.x\n"));
        assert_eq!(ok(format!("{from}/src/a.x\n{from}/src\n")), format!("{to}/src/a.x\n{to}/src\n"), "each path of an answer");
        for (why, answer) in [
            ("a file that the work tree does not have", format!(r#"{{"file_path":"{from}/only-here.x"}}"#)),
            ("a link of the work tree that leads out of it", format!(r#"{{"file_path":"{from}/link/src/a.x"}}"#)),
            ("a path that climbs out of the work tree", format!(r#"{{"file_path":"{from}/../../repo/src/a.x"}}"#)),
            ("the checkout in a sentence", format!("index {from} again\n")),
            ("the checkout below another folder", format!(r#"{{"file_path":"/backup{from}/src/a.x"}}"#)),
        ] {
            let refused = mapped(&answer, &lender, &tree);
            assert!(refused.is_err(), "{why}: {refused:?}");
        }
    }

    #[test]
    fn a_name_of_the_first_project_reaches_the_own_graph() {
        let input = json!({"project": "home-repo", "qualified_name": "home-repo.src.app.Config", "name_pattern": "home-repo", "function_name": "load", "limit": 3});
        let own = own_names(input, "home-repo", "trees-coder-1");
        assert_eq!(own, json!({"project": "trees-coder-1", "qualified_name": "trees-coder-1.src.app.Config", "name_pattern": "home-repo", "function_name": "load", "limit": 3}));
        let other = json!({"project": "lib-x-1", "qualified_name": "lib-x-1.home-repo.Config"});
        assert_eq!(own_names(other.clone(), "home-repo", "trees-coder-1"), other, "a call for another project stays as it is");
        assert_eq!(own_names(json!("home-repo"), "home-repo", "own"), json!("home-repo"), "an input that is no object");
    }

    #[test]
    fn the_first_project_of_a_work_tree_stays_known_after_it_got_its_own_graph() {
        let graph = |project: &str, lender: Option<&str>| Graph { project: project.into(), files: None, lender: lender.map(PathBuf::from) };
        let borrowed = Catalog { project: "repo".into(), lender: Some("/repo".into()), ..Default::default() };
        let own = Catalog { project: "tree".into(), first_project: id("repo"), ..Default::default() };
        let never = Catalog { project: "tree".into(), ..Default::default() };
        for (why, old, graph, first) in [
            ("the switch to the own graph", Some(&borrowed), graph("tree", None), id("repo")),
            ("a later build of the own graph", Some(&own), graph("tree", None), id("repo")),
            ("a work tree that never borrowed", Some(&never), graph("tree", None), None),
            ("a work tree that borrows now", Some(&own), graph("repo", Some("/repo")), None),
            ("the first index", None, graph("tree", None), None),
            ("the own project has the first name", Some(&borrowed), graph("repo", None), None),
        ] {
            assert_eq!(first_project(old, &graph), first, "{why}");
        }
    }
}
