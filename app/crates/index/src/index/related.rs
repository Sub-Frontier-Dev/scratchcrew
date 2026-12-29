//! Related libraries: the other modules of each direct library, such as the `-deployment`
//! or `-spi` part of a framework extension, and the libraries that the direct ones use.
//! Workers often need their API, and read them by hand when they are not indexed. The
//! providers say what is related in their language. A job in the background indexes these
//! libraries one at a time, so that a worker does not wait for them.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::known::Known;
use super::provider::{self, Library};
use super::{Catalog, Entry, Indexer, git_home, hash, read_json, short, write_json};
use scratchcrew_base::flock::Held;

/// How many related libraries a repository gets at most. `SCRATCHCREW_INDEX_RELATED` sets
/// another number, and 0 switches the job off.
pub fn most() -> usize {
    std::env::var("SCRATCHCREW_INDEX_RELATED").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(40)
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Related {
    pub complete: bool,
    pub entries: Vec<Entry>,
}

pub fn running(file: &Path) -> bool {
    match std::fs::File::open(file.with_extension("lock")) {
        // A lock that cannot be looked at counts as held: the job reads as pending, not as done.
        Ok(lock) => !matches!(scratchcrew_base::flock::held_elsewhere(&lock), Ok(false)),
        Err(_) => false,
    }
}

/// The name of what a background job finds for a catalog. The same direct libraries in the same
/// repository share it, so a new work tree of a worker finds it ready. A library whose content
/// belongs to one work tree counts too, also an indirect one, which can have no project. So do the
/// rules of the providers, which also decide the versions of the related libraries.
pub fn key(catalog: &Catalog) -> String {
    let home = git_home(&catalog.root).unwrap_or_else(|_| catalog.root.clone());
    let direct = catalog.libraries.iter().filter(|e| e.direct).filter_map(|e| e.project.clone());
    let of_tree = catalog.libraries.iter().filter(|e| e.of_tree).map(|e| format!("{} {} {}", e.ecosystem, e.name, e.version));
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

fn library_of(entry: &Entry) -> Library {
    Library { ecosystem: entry.ecosystem.clone(), name: entry.name.clone(), version: entry.version.clone(), ..Default::default() }
}

impl Indexer {
    /// The file of the related libraries of a catalog.
    pub fn related_file(&self, catalog: &Catalog) -> PathBuf {
        self.cache.join("related").join(format!("{}.json", key(catalog)))
    }

    pub fn with_related(&self, mut catalog: Catalog) -> Catalog {
        let file = self.related_file(&catalog);
        if let Some(related) = read_json::<Related>(&file) {
            catalog.related = related.entries;
        }
        catalog.related_pending = running(&file);
        catalog
    }

    pub fn start_related(&self, catalog: &Catalog) {
        let Some(program) = self.background.as_ref().filter(|_| most() > 0) else { return };
        let file = self.related_file(catalog);
        if read_json::<Related>(&file).is_some_and(|r| r.complete) || running(&file) {
            return;
        }
        self.start_job(program, &["--related"], &catalog.root, "related.log");
    }

    /// Start `scratchcrew index` with the arguments of a job, in the background. Its errors go to a log.
    /// Only a caller that waits for the job needs the answer.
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

    /// The job: ask the providers for the related libraries and index them one at a time.
    /// Only one job runs on this computer at a time, and a large library also waits for the
    /// slot of large index jobs.
    pub async fn index_related(self: &Arc<Self>, tree: &Path) -> Result<String> {
        let catalog = self.catalog(tree).context("this repository has no index yet. Run: scratchcrew index")?;
        let file = self.related_file(&catalog);
        std::fs::create_dir_all(self.cache.join("related"))?;
        let Some(_lock) = Held::try_take(scratchcrew_base::flock::open(&file.with_extension("lock"))?)? else {
            return Ok("Another job indexes these related libraries now.\n".into());
        };
        std::fs::create_dir_all(self.layout().state())?;
        let all = scratchcrew_base::flock::open(&self.layout().state().join("related.lock"))?;
        let _all = tokio::task::spawn_blocking(move || Held::wait(all)).await??;
        let (mut found, problems) = self.ask_related(tree, &catalog).await;
        // The build tried each direct library already, so one without a project has nothing to index.
        let taken: HashSet<String> = catalog.libraries.iter().filter_map(|e| e.project.clone().or_else(|| e.direct.then(|| library_of(e).project()))).collect();
        found.retain(|l| l.is_library() && !taken.contains(&l.project()));
        let mut found = in_turn(found);
        found.truncate(most());
        let known = Known::default();
        let mut related = Related { complete: false, entries: found.iter().map(super::entry_of).collect() };
        for entry in &mut related.entries {
            entry.direct = false;
        }
        write_json(&file, &related)?;
        let reach = self.reach_for(tree).await?;
        for (at, library) in found.iter().enumerate() {
            if related.entries.get(at).is_none_or(|entry| entry.note.is_some()) {
                continue;
            }
            let indexed = self.index_library(tree, library, &known, false, &reach).await;
            let Some(entry) = related.entries.get_mut(at) else { continue };
            match indexed {
                Ok(project) => entry.project = Some(project),
                Err(e) => entry.note = Some(short(&format!("{e:#}"))),
            }
            write_json(&file, &related)?;
        }
        related.complete = true;
        write_json(&file, &related)?;
        let ready: Vec<&str> = related.entries.iter().filter_map(|e| e.project.as_deref()).collect();
        let mut out = format!("Related library projects: {}\n", if ready.is_empty() { "none".to_string() } else { ready.join(", ") });
        let mut skipped: BTreeMap<&str, usize> = BTreeMap::new();
        for entry in related.entries.iter().filter(|e| e.project.is_none()) {
            *skipped.entry(entry.note.as_deref().unwrap_or("unknown reason")).or_default() += 1;
        }
        for (why, count) in skipped {
            out += &format!("Not indexed: {count} related libraries ({why})\n");
        }
        for problem in problems {
            out += &format!("Problem: {problem}\n");
        }
        Ok(out)
    }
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
