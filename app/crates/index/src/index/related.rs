//! The job in the background. It indexes the libraries that count as direct ones and that the project does not
//! name itself (`super::brought`), and after them the related libraries: the other modules of each direct library, such as the `-deployment`
//! or `-spi` part of a framework extension, and the libraries that the direct ones use.
//! Workers often need their API, and read them by hand when they are not indexed. The
//! providers say what is related in their language. No build waits for the job. A lookup of a name in a library
//! that the job has not reached yet indexes that library itself (`super::awaited`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::brought::NoSources;
use super::known::Known;
use super::one_library::Turn;
use super::provider::{self, Library};
use super::{Catalog, Entry, Indexer, entry_of, git_home, hash, read_json, short, write_json};
use scratchcrew_base::flock::Held;

/// How many related libraries a repository gets at most. `SCRATCHCREW_INDEX_RELATED` sets
/// another number.
pub fn most() -> usize {
    std::env::var("SCRATCHCREW_INDEX_RELATED").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(40)
}

/// How long the libraries that failed wait for the next try.
const TRY_AGAIN: Duration = Duration::from_secs(15 * 60);

/// What the job found for a list of libraries. The job and each lookup change the file only with `Related::change`.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Related {
    pub complete: bool,
    /// The libraries that count as direct ones because one without code brings them.
    pub brought: Vec<Entry>,
    /// `brought` names all of them, and the job tried each one.
    pub brought_complete: bool,
    /// Those of `brought` that the index does not hold yet, with the place of their code.
    pub waiting: Vec<Library>,
    /// The job that wrote `waiting`.
    pub job: OfJob,
    /// The providers that could not say what a library brings.
    pub problems: Vec<String>,
    pub entries: Vec<Entry>,
    /// The related libraries above the limit `most`, which the job leaves out.
    pub over_limit: Vec<Entry>,
    /// Those of `entries` that the job has not reached yet, with the place of their code.
    pub planned: Vec<Library>,
    /// `waiting` and `planned` name each library that the job still indexes.
    pub listed: bool,
    /// The job failed, or a lookup started it again already. So only a build or a name without a hit starts it.
    pub gave_up: bool,
    /// The time of the last library that failed for a reason that can go away.
    pub failed: Option<SystemTime>,
    /// What the job could use: the build tool, and the web.
    pub build_tool: bool,
    pub web_closed: bool,
}

/// What a job ran for. A provider names a place in the package folders of the one that it runs for, and those of a user
/// are not those of the workers. So whoever takes a library out of `Related::waiting` goes on as this job did.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OfJob {
    pub(super) tree: PathBuf,
    for_workers: bool,
}

impl OfJob {
    pub(super) fn of(indexer: &Indexer, tree: &Path) -> OfJob {
        OfJob { tree: tree.to_path_buf(), for_workers: indexer.providers_for_workers }
    }

    /// Whoever goes on as this job did, with its work tree. A job that is not there any more leaves this to `own`.
    pub(super) fn place(&self, own: &Arc<Indexer>, tree: &Path) -> (Arc<Indexer>, PathBuf) {
        if self.tree.is_dir() { (self.indexer(own), self.tree.clone()) } else { (own.clone(), tree.to_path_buf()) }
    }

    /// The indexer that goes on as this job did, for a process that can run for others.
    pub(super) fn indexer(&self, own: &Arc<Indexer>) -> Arc<Indexer> {
        if self.for_workers == own.providers_for_workers {
            return own.clone();
        }
        Arc::new(Indexer { providers_for_workers: self.for_workers, caches: Default::default(), ..(**own).clone() })
    }
}

impl Related {
    /// Changes the file, one process after the other, and gives what it holds then.
    pub(super) fn change(file: &Path, change: impl FnOnce(&mut Related)) -> Result<Related> {
        let _alone = Held::wait(scratchcrew_base::flock::open(&file.with_extension("change"))?)?;
        let mut related: Related = read_json(file).unwrap_or_default();
        change(&mut related);
        write_json(file, &related)?;
        Ok(related)
    }

    /// True if a new job would find the same for this list.
    fn is_settled(&self, catalog: &Catalog) -> bool {
        let is_open = scratchcrew_web::reach::for_child().is_none();
        let rests = self.failed.is_none_or(|time| time.elapsed().is_ok_and(|passed| passed < TRY_AGAIN));
        self.complete && self.brought_complete && self.listed && rests && (self.build_tool || !catalog.build_tool) && !(self.web_closed && is_open)
    }

    /// Keeps what became of one library.
    pub(super) fn keep(&mut self, library: &Library, indexed: &Result<String>) {
        let entry = match self.brought.iter_mut().find(|entry| is_of(entry, library)) {
            Some(entry) => {
                self.waiting.retain(|other| other.project() != library.project());
                entry
            }
            None => {
                self.planned.retain(|other| other.project() != library.project());
                let at = self.entries.iter().position(|entry| is_of(entry, library)).unwrap_or(self.entries.len());
                if at == self.entries.len() {
                    self.entries.push(Entry { direct: false, ..entry_of(library) });
                }
                match self.entries.get_mut(at) {
                    Some(entry) => entry,
                    None => return,
                }
            }
        };
        if note_result(entry, indexed) {
            self.failed = Some(SystemTime::now());
        }
    }
}

pub(super) fn is_of(entry: &Entry, library: &Library) -> bool {
    (&entry.ecosystem, &entry.name, &entry.version) == (&library.ecosystem, &library.name, &library.version)
}

/// Writes into the entry what became of its library. True for a failure that can go away.
pub(super) fn note_result(entry: &mut Entry, indexed: &Result<String>) -> bool {
    match indexed {
        Ok(project) => (entry.project, entry.note) = (Some(project.clone()), None),
        Err(e) => {
            entry.note = Some(short(&format!("{e:#}")));
            entry.without_code |= e.is::<NoSources>();
        }
    }
    entry.project.is_none() && !entry.without_code
}

pub fn running(file: &Path) -> bool {
    match std::fs::File::open(file.with_extension("lock")) {
        // A lock that cannot be looked at counts as held: the job reads as pending, not as done.
        Ok(lock) => !matches!(scratchcrew_base::flock::held_elsewhere(&lock), Ok(false)),
        Err(_) => false,
    }
}

/// The name of what a background job finds for a catalog without the libraries that the job added. The same direct libraries in the same
/// repository share it, so a new work tree of a worker finds it ready. A library whose content
/// belongs to one work tree counts too, also an indirect one, which can have no project. So do the
/// rules of the providers, which also decide the versions of the related libraries.
pub fn key(catalog: &Catalog) -> String {
    let home = git_home(&catalog.root).unwrap_or_else(|_| catalog.root.clone());
    let named = |e: &Entry| format!("{} {} {}", e.ecosystem, e.name, e.version);
    let direct = catalog.libraries.iter().filter(|e| e.direct).map(|e| e.project.clone().unwrap_or_else(|| named(e)));
    let of_tree = catalog.libraries.iter().filter(|e| e.of_tree).map(named);
    let mut parts: Vec<String> = direct.chain(of_tree).collect();
    parts.sort_unstable();
    format!("{:016x}", hash(format!("{}\n{}\n{}", home.display(), *provider::RULES, parts.join("\n")).as_bytes()))
}

/// Take one library of each direct library in turn, so that a limit does not leave out
/// the last direct libraries.
pub(super) fn in_turn(found: Vec<Library>) -> Vec<Library> {
    let mut groups: Vec<(Option<String>, Vec<Library>)> = Vec::new();
    for library in found {
        match groups.iter_mut().find(|(near, _)| *near == library.near) {
            Some((_, list)) => list.push(library),
            None => groups.push((library.near.clone(), vec![library])),
        }
    }
    let mut lists: Vec<std::vec::IntoIter<Library>> = groups.into_iter().map(|(_, l)| l.into_iter()).collect();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    loop {
        let mut any = false;
        for list in &mut lists {
            if let Some(library) = list.next() {
                any = true;
                if seen.insert(library.project()) {
                    out.push(library);
                }
            }
        }
        if !any {
            return out;
        }
    }
}

pub(super) fn library_of(entry: &Entry) -> Library {
    Library { ecosystem: entry.ecosystem.clone(), name: entry.name.clone(), version: entry.version.clone(), ..Default::default() }
}

/// What a caller started for a job. It tells when the job ended.
pub(super) enum Started {
    Program(std::process::Child),
    Task(tokio::task::JoinHandle<Result<String>>),
}

impl Started {
    pub(super) fn has_ended(&mut self) -> bool {
        match self {
            // A process that cannot be asked counts as ended, so that no caller waits for it.
            Started::Program(child) => !matches!(child.try_wait(), Ok(None)),
            Started::Task(task) => task.is_finished(),
        }
    }
}

impl Indexer {
    /// The file of the related libraries of a catalog.
    pub fn related_file(&self, catalog: &Catalog) -> PathBuf {
        let of_key = || self.cache.join("related").join(format!("{}.json", key(catalog)));
        catalog.related_file.clone().unwrap_or_else(of_key)
    }

    /// The list with what the job found until now. It can have an earlier state of the job already.
    pub fn with_related(&self, mut catalog: Catalog) -> Catalog {
        let file = self.related_file(&catalog);
        let related: Related = read_json(&file).unwrap_or_default();
        catalog.related_pending = running(&file);
        catalog.brought_pending = !related.brought_complete && (catalog.related_pending || self.background.is_some());
        super::brought::add_to(&mut catalog, related.brought);
        catalog.over_limit = related.over_limit;
        (catalog.related, catalog.job_problems, catalog.related_file) = (related.entries, related.problems, Some(file));
        catalog
    }

    /// Starts the job again that stopped before it found all libraries of these catalogs, so that the answer can say
    /// that they are on their way. If it cannot start or gave up, they count as not indexed.
    pub fn go_on(&self, catalogs: &mut [Catalog]) {
        let mut started = HashMap::new();
        for catalog in catalogs.iter_mut().filter(|catalog| !catalog.related_pending) {
            let file = self.related_file(catalog);
            let related: Related = read_json(&file).unwrap_or_default();
            if related.complete && related.brought_complete {
                continue;
            }
            let start = |program: &PathBuf| self.start_job(program, &["--related"], &catalog.root, "related.log").is_some();
            // Work trees with the same libraries share one job.
            let is_started = started.entry(catalog.related_file.clone()).or_insert_with(|| {
                let can_start = !related.gave_up && catalog.root.is_dir() && self.background.is_some();
                can_start && Related::change(&file, |related| related.gave_up = true).is_ok() && self.background.as_ref().is_some_and(start)
            });
            catalog.related_pending = *is_started;
            catalog.brought_pending &= *is_started;
        }
    }

    /// Starts the jobs for a new list. The job for the documentation needs all libraries that count as direct ones,
    /// so the job for the libraries starts it.
    pub(super) fn start_jobs(self: &Arc<Self>, catalog: &Catalog) {
        let file = self.related_file(catalog);
        let is_settled = read_json::<Related>(&file).is_some_and(|related| related.is_settled(catalog) && related.brought.iter().all(|entry| self.in_cache(entry)));
        match &self.background {
            Some(program) if !is_settled && !running(&file) => {
                if let Err(e) = Related::change(&file, |related| related.gave_up = false) {
                    tracing::debug!("cannot write {}: {e:#}", file.display());
                }
                drop(self.start_job(program, &["--related"], &catalog.root, "related.log"));
            }
            Some(_) | None => self.start_docs(catalog),
        }
    }

    /// Starts the job for the libraries, for a caller that waits for it.
    pub(super) fn start_related(self: &Arc<Self>, tree: &Path) -> Option<Started> {
        match &self.background {
            Some(program) => self.start_job(program, &["--related"], tree, "related.log").map(Started::Program),
            None => {
                let (me, tree) = (self.clone(), tree.to_path_buf());
                Some(Started::Task(tokio::spawn(async move { me.index_related(&tree).await })))
            }
        }
    }

    /// Start the job for the documentation of a repository, if the docs say that it is not
    /// complete for these libraries. An indexer without the docs starts none.
    pub fn start_docs(self: &Arc<Self>, catalog: &Catalog) {
        let (Some(program), Some(docs)) = (self.background.as_ref().filter(|_| super::most_docs() > 0), self.docs.as_ref()) else { return };
        if !docs.needs_no_job(self, catalog) {
            self.start_job(program, &["--docs"], &catalog.root, "docs.log");
        }
    }

    /// Start the job that fetches the documentation of one library. None if it cannot start.
    pub fn start_asked(&self, tree: &Path, library: &str) -> Option<std::process::Child> {
        let program = self.background.as_ref().filter(|_| super::most_docs() > 0)?;
        // One argument, so that a name that starts with a hyphen is no option.
        self.start_job(program, &["--docs", &format!("--library={library}")], tree, "docs.log")
    }

    /// Start `scratchcrew index` with the arguments of a job, in the background. Its errors go to a log.
    /// Only a caller that waits for the job needs the answer.
    pub(crate) fn start_job(&self, program: &Path, job: &[&str], root: &Path, log: &str) -> Option<std::process::Child> {
        let log = self.layout().state().join(log);
        let errors = std::fs::create_dir_all(self.layout().state())
            .map_err(anyhow::Error::from)
            .and_then(|()| scratchcrew_base::shared_files::open(std::fs::OpenOptions::new().create(true).append(true), &log))
            .map_or_else(|_| Stdio::null(), Stdio::from);
        let mut command = std::process::Command::new(program);
        command
            .arg("index")
            .args(job)
            .args(self.providers_for_workers.then_some("--for-worker"))
            .arg(root)
            .env_remove("SCRATCHCREW_NO_GRAPH")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(errors);
        if let Some(closed) = scratchcrew_web::reach::for_child() {
            command.env(scratchcrew_web::reach::CLOSED_VAR, closed);
        }
        // The job outlives the worker that started it.
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        command.spawn().inspect_err(|e| tracing::debug!("cannot start scratchcrew index {}: {e}", job.join(" "))).ok()
    }

    /// What is related to the direct libraries, also to those that the project does not name itself, and the
    /// providers that failed.
    async fn ask_related(&self, tree: &Path, catalog: &Catalog) -> (Vec<Library>, Vec<String>) {
        let (mut found, mut problems) = (Vec::new(), Vec::new());
        for program in self.providers.find() {
            let call = self.call(&program, tree, None).await;
            let brought: Vec<Library> = catalog.libraries.iter().filter(|entry| entry.is_brought() && entry.provider == program.name()).map(library_of).collect();
            let brought: Vec<&Library> = brought.iter().collect();
            let mut answers = vec![provider::related(&program, tree, &call).await];
            if !brought.is_empty() {
                answers.push(provider::used_by(&program, tree, &brought, &call).await);
            }
            for answer in answers {
                match answer {
                    Ok(list) => found.extend(list),
                    Err(e) => problems.push(format!("provider {}: {}", program.name(), short(&format!("{e:#}")))),
                }
            }
        }
        (found, problems)
    }

    /// The job. The libraries that count as direct ones come first, several at once as in a build. The related ones
    /// come one at a time, and only one job on this computer indexes them. A large library also waits for the slot
    /// of large index jobs.
    pub async fn index_related(self: &Arc<Self>, tree: &Path) -> Result<String> {
        let list = self.recorded(tree).context("this repository has no index yet. Run: scratchcrew index")?;
        let file = self.related_file(&list);
        std::fs::create_dir_all(self.cache.join("related"))?;
        let Some(_lock) = Held::try_take(scratchcrew_base::flock::open(&file.with_extension("lock"))?)? else {
            return Ok("Another job indexes these libraries now.\n".into());
        };
        let done = self.index_all_related(tree, list, &file).await;
        if done.is_err() {
            Related::change(&file, |related| related.gave_up = true)?;
        }
        done
    }

    /// For a caller that holds the lock of the job.
    async fn index_all_related(self: &Arc<Self>, tree: &Path, list: Catalog, file: &Path) -> Result<String> {
        self.index_brought(tree, &list, file).await?;
        self.start_docs(&self.with_related(list.clone()));
        let catalog = self.with_related(list);
        let (mut found, problems) = if most() > 0 { self.ask_related(tree, &catalog).await } else { Default::default() };
        // The build tried each direct library already, so one without a project has nothing to index.
        let taken: HashSet<String> = catalog.libraries.iter().filter_map(|e| e.project.clone().or_else(|| e.direct.then(|| library_of(e).project()))).collect();
        found.retain(|l| l.is_library() && !taken.contains(&l.project()));
        let mut found = in_turn(found);
        let over_limit: Vec<Entry> = found.split_off(found.len().min(most())).iter().map(|library| Entry { direct: false, ..entry_of(library) }).collect();
        Related::change(file, |related| {
            // A lookup can have added a library that is not related.
            let is_new = |library: &&Library| !related.entries.iter().any(|entry| entry.project.is_some() && is_of(entry, library));
            let new: Vec<Entry> = found.iter().filter(is_new).map(|library| Entry { direct: false, ..entry_of(library) }).collect();
            related.entries.retain(|entry| entry.project.is_some());
            related.entries.extend(new);
            related.over_limit = over_limit;
            related.planned = found.iter().filter(|library| entry_of(library).note.is_none()).cloned().collect();
            related.listed = true;
        })?;
        // Lookups need the list, so it is there before this job waits for that of another repository.
        std::fs::create_dir_all(self.layout().state())?;
        let all = scratchcrew_base::flock::open(&self.layout().state().join("related.lock"))?;
        let _all = tokio::task::spawn_blocking(move || Held::wait(all)).await??;
        let known = Known::default();
        let reach = self.reach_for(tree).await?;
        for library in found.iter().filter(|library| entry_of(library).note.is_none()) {
            let indexed = self.index_library(tree, library, &known, false, &reach, &mut Turn::free()).await;
            Related::change(file, |related| related.keep(library, &indexed))?;
        }
        let related = Related::change(file, |related| (related.complete, related.gave_up) = (true, false))?;
        Ok(report(&related, &problems))
    }
}

/// What the job tells.
fn report(related: &Related, problems: &[String]) -> String {
    let mut out = String::new();
    for (what, entries) in [("Library projects that others bring", &related.brought), ("Related library projects", &related.entries)] {
        let ready: Vec<&str> = entries.iter().filter_map(|e| e.project.as_deref()).collect();
        out += &format!("{what}: {}\n", if ready.is_empty() { "none".to_string() } else { ready.join(", ") });
        let mut skipped: BTreeMap<&str, usize> = BTreeMap::new();
        for entry in entries.iter().filter(|e| e.project.is_none()) {
            *skipped.entry(entry.note.as_deref().unwrap_or("unknown reason")).or_default() += 1;
        }
        for (why, count) in skipped {
            out += &format!("Not indexed: {count} libraries ({why})\n");
        }
    }
    for problem in related.problems.iter().chain(problems) {
        out += &format!("Problem: {problem}\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn each_direct_library_gets_its_turn() {
        let library = |name: &str, near: &str| Library { ecosystem: "x".into(), name: name.into(), version: "1".into(), near: Some(near.into()), ..Default::default() };
        let found = vec![library("a1", "a"), library("a2", "a"), library("a3", "a"), library("b1", "b"), library("a1", "b")];
        let names: Vec<String> = in_turn(found).into_iter().map(|l| l.name).collect();
        assert_eq!(names, ["a1", "b1", "a2", "a3"]);
    }

    #[test]
    fn work_trees_share_a_key_only_if_each_library_is_the_same_in_both() {
        let direct = Entry { ecosystem: "x".into(), name: "a".into(), version: "1".into(), direct: true, project: Some("lib-x-a-1".into()), ..Default::default() };
        let indirect = |version: &str, of_tree: bool| Entry { ecosystem: "x".into(), name: "b".into(), version: version.into(), of_tree, ..Default::default() };
        let key_of = |library: Entry| key(&Catalog { root: "/no/repository".into(), libraries: vec![direct.clone(), library], ..Default::default() });
        assert_eq!(key_of(indirect("1", false)), key_of(indirect("2", false)), "an indirect library that the build files name");
        assert_ne!(key_of(indirect("1#one", true)), key_of(indirect("1#two", true)), "a library of one work tree");
        assert_eq!(key_of(indirect("1#one", true)), key_of(indirect("1#one", true)));
    }

    #[test]
    fn a_job_runs_while_it_holds_its_lock_and_not_after() {
        let dir = Folder::new("scratchcrew-related");
        let file = dir.join("repo.json");
        assert!(!running(&file), "no lock file: no job");
        let job = Held::try_take(scratchcrew_base::flock::open(&file.with_extension("lock")).unwrap()).unwrap().unwrap();
        assert!(running(&file));
        assert!(running(&file), "a look leaves the lock with the job");
        let forked = job.forked_copy().unwrap();
        drop(job);
        assert!(!running(&file), "the job ended, also while a copy of its handle lives");
        assert!(Held::try_take(scratchcrew_base::flock::open(&file.with_extension("lock")).unwrap()).unwrap().is_some(), "after a look, the next job takes the lock at once");
        drop(forked);
    }
}
