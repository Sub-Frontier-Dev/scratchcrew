//! Lookups of a name in a library that the job in the background has not indexed yet, with a made-up provider and
//! graph program. The graph program finds the class `Deep` in each project whose name has the word `deep`. Needs
//! python3.

#[path = "data/brought.rs"]
mod data;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use data::{Bed, texts};
use scratchcrew_base::flock::{self, Held};
use scratchcrew_index::index::Indexer;
use serde_json::{Value, json};

type Job = tokio::task::JoinHandle<anyhow::Result<String>>;

impl Bed {
    /// A project with the library `meta` without code that brings these ones. Only `deep` has the text `Deep`.
    async fn with(brought: &[&str]) -> Bed {
        let bed = Bed::new();
        bed.answer("list", &[bed.library("core", "fn core()", json!({"direct": true})), Bed::meta()]);
        let of = |name: &&str| bed.library(name, if *name == "deep" { "class Deep" } else { "fn other()" }, json!({"near": "meta"}));
        bed.answer("used-meta", &brought.iter().map(of).collect::<Vec<_>>());
        bed.indexer.build(&bed.repo.0, &[], None).await.unwrap();
        bed
    }

    fn meta() -> Value {
        json!({"ecosystem": "x", "name": "meta", "version": "1", "direct": true, "without_code": true, "missing": "it has no files"})
    }

    /// The graph program waits with the index of these libraries.
    fn hold(&self, names: &[&str]) {
        self.home.file("graph/slow", &names.iter().map(|name| format!("lib-x-{name}-1\n")).collect::<String>());
    }

    fn release(&self) {
        std::fs::remove_file(self.home.join("graph/slow")).unwrap();
    }

    /// The job of the background, which waits at the libraries that `hold` names.
    async fn job(&self, held: &[&str]) -> Job {
        self.hold(held);
        let (indexer, tree) = (self.indexer.clone(), self.repo.0.clone());
        let job = tokio::spawn(async move { indexer.index_related(&tree).await });
        self.until(|| held.iter().all(|name| self.indexed().iter().any(|project| project == name))).await;
        job
    }

    async fn until(&self, is_so: impl Fn() -> bool) {
        for _ in 0..200 {
            if is_so() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the job did not come so far: {:?}", self.indexed());
    }

    /// The libraries that the graph program was asked to index, one for each time.
    fn indexed(&self) -> Vec<String> {
        let calls = std::fs::read_to_string(self.home.join("graph/calls")).unwrap_or_default();
        let calls = calls.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok());
        let names = calls.filter(|call| call["tool"] == "index_repository").filter_map(|call| Some(call["name"].as_str()?.strip_prefix("lib-x-")?.strip_suffix("-1")?.to_string()));
        names.collect()
    }

    fn times(&self, name: &str) -> usize {
        self.indexed().iter().filter(|project| *project == name).count()
    }

    /// An indexer as another program has it, whose lookups end after this time.
    fn other(&self, answer_within: Option<Duration>) -> Arc<Indexer> {
        Arc::new(Indexer { providers: self.indexer.providers.clone(), answer_within, ..Indexer::plain(self.home.join("graph/program"), self.home.join("cache")) })
    }

    async fn lookup(&self, indexer: &Arc<Indexer>, name: &str) -> String {
        look(indexer, &self.repo.0, name).await
    }
}

async fn look(indexer: &Arc<Indexer>, tree: &Path, name: &str) -> String {
    indexer.lookup_in(Some(tree), &tree.join(".git"), name, &texts()).await.unwrap().text
}

const FOUND: &str = "pkg.Deep (Class) in lib-x-deep-1";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_library_in_the_queue_of_the_job_does_not_wait_for_its_turn() {
    let bed = Bed::with(&["one", "two", "three", "deep"]).await;
    let job = bed.job(&["one", "two", "three"]).await;
    let text = bed.indexer.catalog(&bed.repo.0).unwrap().text(&texts());
    assert!(text.contains("On their way into the index: deep, one, three, two. A lookup of a name in one") && !text.contains("Not indexed: deep"), "{text}");
    let said = bed.lookup(&bed.other(None), "Deep").await;
    assert!(said.contains(FOUND) && said.contains("indexed the library lib-x-deep-1 for this name"), "{said}");
    assert!(!job.is_finished(), "the job still waits at the other libraries");
    // The name is found, but another library can have a better one.
    assert!(said.ends_with("on their way into the index: one, three, two. Look the name up again in a minute to search them too.\n"), "{said}");
    bed.release();
    job.await.unwrap().unwrap();
    assert_eq!(bed.times("deep"), 1);
    let said = bed.lookup(&bed.other(None), "Deep").await;
    assert!(said.contains(FOUND) && !said.contains("on their way"), "{said}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_library_that_the_job_indexes_now_is_not_indexed_twice() {
    let bed = Bed::with(&["one", "deep"]).await;
    let job = bed.job(&["deep"]).await;
    let (indexer, tree) = (bed.other(None), bed.repo.0.clone());
    let lookup = tokio::spawn(async move { look(&indexer, &tree, "Deep").await });
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!lookup.is_finished(), "the lookup waits for the job");
    bed.release();
    let said = lookup.await.unwrap();
    assert!(said.contains(FOUND), "{said}");
    job.await.unwrap().unwrap();
    assert_eq!(bed.times("deep"), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lookup_needs_no_job_that_ran_and_the_next_build_goes_on() {
    // Nothing ran after the build, and then a job that stopped in the middle.
    for stops in [false, true] {
        let bed = Bed::with(&["one", "deep"]).await;
        if stops {
            let job = bed.job(&["one", "deep"]).await;
            job.abort();
            assert!(job.await.unwrap_err().is_cancelled());
            bed.release();
        }
        let said = bed.lookup(&bed.other(None), "Deep").await;
        assert!(said.contains(FOUND), "after a job: {stops}: {said}");
        // The lookup can have started the job again, and then this one ends at once.
        bed.indexer.index_related(&bed.repo.0).await.unwrap();
        bed.until(|| !bed.indexer.catalog(&bed.repo.0).unwrap().brought_pending).await;
        let catalog = bed.indexer.catalog(&bed.repo.0).unwrap();
        assert!(catalog.libraries.iter().filter(|entry| entry.is_brought()).all(|entry| entry.project.is_some()));
    }
}

/// A lock file names the libraries before anything downloads them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lookup_gets_sources_that_are_not_downloaded_and_says_if_it_cannot() {
    let absent = |name: &str| json!({"ecosystem": "x", "name": name, "version": "1", "missing": "not installed", "near": "meta"});
    for can_download in [true, false] {
        let bed = Bed::with(&["deep"]).await;
        bed.answer("list", &[Bed::meta(), absent("deep")]);
        if !can_download {
            bed.answer("used-meta", &[absent("deep")]);
        }
        bed.indexer.build(&bed.repo.0, &[], None).await.unwrap();
        let said = bed.lookup(&bed.other(None), "Deep").await;
        assert_eq!(said.contains(FOUND), can_download, "{said}");
        assert_eq!(said.contains("1 libraries of the build are not in the index yet, so this answer does not cover them"), !can_download, "{said}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lookup_out_of_time_never_says_that_the_name_is_wrong() {
    // The job waits for the test, and the limit leaves a slow computer the time to come to its library.
    let within = Some(Duration::from_secs(5));
    let bed = Bed::with(&["deep"]).await;
    let job = bed.job(&["deep"]).await;
    let said = bed.lookup(&bed.other(within), "Deep").await;
    assert!(said.contains("The library lib-x-deep-1 can have the name Deep and is being indexed now"), "{said}");
    assert!(!said.contains("The name is wrong"), "{said}");
    let found = bed.other(within).find(&bed.repo.0, &["Deep".into()]).await.unwrap();
    assert!(found.contains("is being indexed now") && !found.contains("The name is wrong"), "{found}");
    bed.release();
    job.await.unwrap().unwrap();
    assert!(bed.lookup(&bed.other(None), "Deep").await.contains(FOUND));

    // The provider still says what `meta` brings.
    let bed = Bed::with(&["deep"]).await;
    bed.home.file("answers/slow", "");
    let said = bed.lookup(&bed.other(within), "Deep").await;
    assert!(said.contains("The index still gets libraries that this project uses") && !said.contains("The name is wrong"), "{said}");
    std::fs::remove_file(bed.home.join("answers/slow")).unwrap();
}

/// A library that fails has only a note, so the lookup must not call it indexed.
#[tokio::test]
async fn a_library_that_fails_is_tried_once() {
    let bed = Bed::with(&[]).await;
    let odd = bed.home.join("cache/shared/fixtures/odd.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&odd).unwrap());
    zip.start_file("pkg/Deep.x", zip::write::SimpleFileOptions::default()).unwrap();
    std::io::Write::write_all(&mut zip, b"\0\0 no text").unwrap();
    zip.finish().unwrap();
    bed.answer("list", &[json!({"ecosystem": "x", "name": "odd", "version": "1", "source": odd})]);
    let builds = |bed: &Bed| std::fs::read_to_string(bed.home.join("graph/calls")).unwrap().lines().filter(|line| line.contains("index_repository")).count();
    let before = builds(&bed);
    let said = bed.lookup(&bed.indexer, "Deep").await;
    assert!(said.contains("the library lib-x-odd-1 can have the name Deep, but its index failed: no source files") && !said.contains("indexed the library"), "{said}");
    let said = bed.lookup(&bed.indexer, "Deep").await;
    assert!(!said.contains("lib-x-odd-1"), "{said}");
    assert_eq!(builds(&bed), before, "no lookup builds the graph of the repository again");
}

/// Another process can index the same library, and a large one waits for its slot.
#[tokio::test(flavor = "multi_thread")]
async fn a_library_that_only_waits_leaves_its_place_to_the_next_one() {
    let bed = Bed::new();
    let names = ["a", "b", "c", "d", "e"];
    bed.answer("list", &names.map(|name| bed.library(name, "fn run()", json!({"direct": true}))));
    let at = |name: &str, end: &str| bed.home.join("cache/lib").join(format!("lib-x-{name}-1.{end}"));
    std::fs::create_dir_all(bed.home.join("cache/lib")).unwrap();
    let held: Vec<_> = ["a", "b", "c", "d"].map(|name| Held::try_take(flock::open(&at(name, "lock")).unwrap()).unwrap().unwrap()).into();
    let (indexer, repo) = (bed.indexer.clone(), bed.repo.0.clone());
    let build = tokio::spawn(async move { indexer.build(&repo, &[], None).await.unwrap() });
    bed.until(|| at("e", "done").exists()).await;
    assert!(!build.is_finished() && !at("a", "done").exists());
    drop(held);
    assert_eq!(build.await.unwrap().libraries.iter().filter(|entry| entry.project.is_some()).count(), names.len());
}

/// The build tool can need minutes for its downloads.
#[tokio::test(flavor = "multi_thread")]
async fn the_standard_library_is_indexed_while_the_build_tool_runs() {
    let bed = Bed::new();
    let guessed = bed.library("maybe", "fn print()", json!({"standard": true, "guessed": true}));
    bed.answer("list", &[bed.library("std", "fn print()", json!({"standard": true})), guessed, bed.library("web", "fn serve()", json!({"direct": true}))]);
    let building = bed.home.file("answers/building", "");
    let done = |name: &str| bed.home.join("cache/lib").join(format!("lib-x-{name}-1.done")).exists();
    let (indexer, repo) = (bed.indexer.clone(), bed.repo.0.clone());
    let build = tokio::spawn(async move { indexer.build(&repo, &[], Some(&repo)).await.unwrap() });
    bed.until(|| done("std")).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!build.is_finished() && !done("web") && !done("maybe"), "only the list of the build names the libraries");
    std::fs::remove_file(building).unwrap();
    let projects: Vec<_> = build.await.unwrap().libraries.into_iter().filter_map(|entry| entry.project).collect();
    assert_eq!(projects, ["lib-x-maybe-1", "lib-x-std-1", "lib-x-web-1"]);
}

/// The server asks the providers for workers. The list of a job by hand names files of the user, which such a call does
/// not find, and which no link of a worker may lead to.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_server_gets_a_library_that_only_the_user_has() {
    for of in ["source", "fetch"] {
        let bed = Bed::with(&[]).await;
        let file = bed.home.file("user/deep/code.x", "class Deep");
        let place = if of == "source" { file.parent().unwrap() } else { &file };
        let deep = json!({"ecosystem": "x", "name": "deep", "version": "1", "near": "meta", of: place});
        // As many as run at once, so that the job does not reach `deep`.
        let held = ["one", "two", "three"];
        bed.answer("used-meta", &held.iter().map(|name| bed.library(name, "fn other()", json!({"near": "meta"}))).chain([deep]).collect::<Vec<_>>());
        let job = bed.job(&held).await;
        let server = Arc::new(Indexer { providers_for_workers: true, ..(*bed.other(None)).clone() });
        let said = bed.lookup(&server, "Deep").await;
        let left = std::fs::read_to_string(server.related_file(&server.catalog(&bed.repo.0).unwrap())).unwrap();
        assert!(said.contains(FOUND), "{of}: {said} {left}");
        assert!(!left.contains("leads to"), "{of}: {left}");
        bed.release();
        job.await.unwrap().unwrap();
        assert_eq!(bed.times("deep"), 1, "{of}");
    }
}

/// After the libraries that others bring, the job indexes related ones, such as those that the direct ones use.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_related_library_that_the_job_has_not_reached_is_indexed_for_the_lookup() {
    for for_workers in [false, true] {
        let bed = Bed::with(&[]).await;
        let of = |name: &str, code: &str| bed.library(name, code, json!({"near": "core"}));
        bed.answer("related", &[of("first", "fn other()"), of("user", "new Deep()"), of("deep", "class Deep"), of("last", "fn other()")]);
        let job = bed.job(&["first"]).await;
        let server = Arc::new(Indexer { providers_for_workers: for_workers, ..(*bed.other(None)).clone() });
        let said = bed.lookup(&server, "Deep").await;
        assert!(said.contains(FOUND) && said.contains("indexed the library lib-x-deep-1 for this name"), "{for_workers}: {said}");
        assert_eq!((bed.times("user"), bed.times("last"), job.is_finished()), (0, 0, false), "only the library that declares the name");
        bed.release();
        job.await.unwrap().unwrap();
        assert_eq!((bed.times("deep"), bed.times("user"), bed.times("last")), (1, 1, 1), "the job goes on with the others");
    }
}

/// The key of a library that is not downloaded says nothing about its code, and only its provider can read it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_related_library_that_the_search_cannot_look_into_is_indexed_or_named_as_open() {
    let bed = Bed::with(&[]).await;
    let far = |name: &str, code: &str| {
        let file = bed.home.file(&format!("far/{name}/code.x"), code);
        json!({"ecosystem": "x", "name": name, "version": "1", "near": "core", "fetch": json!({"archive": file}).to_string()})
    };
    let first = bed.library("first", "fn other()", json!({"near": "core"}));
    bed.answer("related", &[first, far("deep", "class Deep"), far("more", "fn other()"), far("last", "fn other()")]);
    let job = bed.job(&["first"]).await;
    bed.answer("list", &[bed.library("core", "fn core()", json!({"direct": true})), far("apart", "fn other()")]);
    let said = bed.lookup(&bed.other(None), "Gone").await;
    assert_eq!(["deep", "more", "last", "apart"].iter().filter(|name| bed.times(name) > 0).count(), 2, "{said}");
    assert!(said.contains("1 libraries that this project uses are not searched for Gone yet"), "{said}");
    assert!(said.contains("1 more libraries can have the name Gone, and the index still gets them.") && !said.contains("name is wrong"), "{said}");
    let said = bed.lookup(&bed.other(None), "Deep").await;
    assert!(said.contains(FOUND) && !job.is_finished(), "{said}");
    bed.release();
    job.await.unwrap().unwrap();
}

/// The list for workers can lack a library that the user downloaded, or give a place that is not theirs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_server_finds_a_library_of_the_user_that_no_job_indexes() {
    for of in ["source", "fetch"] {
        let bed = Bed::with(&[]).await;
        let file = bed.home.file("user/deep/code.x", "class Deep");
        let place = if of == "source" { file.parent().unwrap() } else { &file };
        let deep = json!({"ecosystem": "x", "name": "deep", "version": "1", of: place});
        bed.answer("list", &[bed.library("core", "fn core()", json!({"direct": true})), deep]);
        bed.job(&[]).await.await.unwrap().unwrap();
        assert_eq!(bed.times("deep"), 0, "{of}");
        let server = Arc::new(Indexer { providers_for_workers: true, ..(*bed.other(None)).clone() });
        let said = bed.lookup(&server, "Deep").await;
        assert!(said.contains(FOUND), "{of}: {said}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_common_name_does_not_index_all_related_libraries() {
    let bed = Bed::with(&["deep"]).await;
    let names = ["a", "b", "c", "d", "e"];
    let related: Vec<Value> = names.iter().map(|name| bed.library(name, "class Config\nclass Deep", json!({"near": "core"}))).collect();
    bed.answer("related", &[vec![bed.library("first", "fn other()", json!({"near": "core"}))], related].concat());
    let job = bed.job(&["first"]).await;
    let indexed = || names.iter().filter(|name| bed.times(name) > 0).count();
    assert!(bed.lookup(&bed.other(None), "Deep").await.contains(FOUND));
    assert_eq!(indexed(), 0, "the index has the name, so no library is searched");
    // The graph program knows no `Config`, as with a line that only looks like a declaration.
    let said = bed.lookup(&bed.other(None), "Config").await;
    assert_eq!(indexed(), 2, "{said}");
    assert!(said.contains("3 more libraries can have the name Config, and the index still gets them.") && !said.contains("name is wrong"), "{said}");
    bed.release();
    job.await.unwrap().unwrap();
}

/// The answer promises the libraries on their way only if a job gets them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lookup_with_a_hit_starts_a_job_that_stopped_or_promises_nothing() {
    let bed = Bed::with(&["one", "deep"]).await;
    let job = bed.job(&["one"]).await;
    assert!(bed.lookup(&bed.other(None), "Deep").await.contains(FOUND));
    job.abort();
    assert!(job.await.is_err());
    bed.release();
    let program = bed.home.program("job/scratchcrew", "#!/bin/sh\necho \"$*\" >> \"$(dirname \"$0\")/calls\"\n");
    for (background, can_start) in [(program, true), (bed.home.join("job/gone"), false)] {
        let indexer = Arc::new(Indexer { background: Some(background), ..(*bed.other(None)).clone() });
        let said = bed.lookup(&indexer, "Deep").await;
        assert!(said.contains(FOUND), "{said}");
        assert_eq!((said.contains("Look the name up again in a minute"), said.contains("not in the index yet")), (can_start, !can_start), "{said}");
    }
    // The job of that lookup did not get the libraries, and the next one would not either.
    let again = Arc::new(Indexer { background: Some(bed.home.join("job/scratchcrew")), ..(*bed.other(None)).clone() });
    let said = bed.lookup(&again, "Deep").await;
    assert!(said.contains("1 libraries of the build are not in the index yet, so this answer does not cover them: one.") && !said.contains("in a minute"), "{said}");
    let calls = || std::fs::read_to_string(bed.home.join("job/calls")).unwrap_or_default();
    bed.until(|| !calls().is_empty()).await;
    assert_eq!((calls().lines().count(), calls().starts_with("index --related")), (1, true), "{}", calls());
}

/// Each kind of library counts: a direct one and a related one, one without sources and one whose index failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_names_each_library_that_the_index_cannot_have() {
    let bed = Bed::with(&[]).await;
    let of = |name: &str, key: &str, value: &str| json!({"ecosystem": "x", "name": name, "version": "1", "near": "core", key: value});
    bed.answer("related", &[of("absent", "missing", "not installed"), of("broken", "fetch", "/no/such/file"), bed.library("fine", "fn fine()", json!({"near": "core"}))]);
    bed.job(&[]).await.await.unwrap().unwrap();
    for name in ["Gone", "fine"] {
        let said = bed.lookup(&bed.other(None), name).await;
        assert!(said.contains("2 libraries of the build are not in the index yet, so this answer does not cover them: absent, broken."), "{said}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lookup_with_a_hit_does_not_start_a_job_that_failed() {
    let bed = Bed::with(&["deep"]).await;
    bed.answer("related", &[bed.library("one", "fn one()", json!({"near": "core"}))]);
    // The job cannot open its lock.
    std::fs::create_dir_all(bed.home.join("cache/state/related.lock")).unwrap();
    assert!(bed.job(&[]).await.await.unwrap().is_err());
    let program = bed.home.program("job/scratchcrew", "#!/bin/sh\ntouch \"$(dirname \"$0\")/called\"\n");
    let indexer = Arc::new(Indexer { background: Some(program), ..(*bed.other(None)).clone() });
    let said = bed.lookup(&indexer, "Deep").await;
    assert!(said.contains(FOUND) && said.contains("does not cover them: one.") && !said.contains("in a minute"), "{said}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!bed.home.join("job/called").exists());
}

/// Libraries that only use the name, or that the search cannot look into, take no place from one that declares it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_library_that_declares_the_name_always_gets_a_place() {
    let bed = Bed::new();
    let far = |name: &str| {
        let file = bed.home.file(&format!("far/{name}/code.x"), "fn other()");
        json!({"ecosystem": "x", "name": name, "version": "1", "near": "meta", "fetch": json!({"archive": file}).to_string()})
    };
    let near = |name: &str, code: &str| bed.library(name, code, json!({"near": "meta"}));
    bed.answer("list", &[Bed::meta()]);
    // The job indexes three libraries at the same time, so only the lookup takes the others.
    let held = ["held-1", "held-2", "held-3"];
    let [one, two, three] = held.map(|name| near(name, "fn other()"));
    bed.answer("used-meta", &[one, two, three, near("user", "new Deep()"), near("other-user", "new Deep()"), far("one"), far("two")]);
    bed.answer("related", &[near("first", "fn other()"), near("deep", "class Deep")]);
    bed.indexer.build(&bed.repo.0, &[], None).await.unwrap();
    let job = bed.job(&held).await;
    let (indexer, tree) = (bed.other(None), bed.repo.0.clone());
    let lookup = tokio::spawn(async move { look(&indexer, &tree, "Deep").await });
    bed.until(|| bed.times("user") + bed.times("other-user") == 2).await;
    assert_eq!(bed.times("one") + bed.times("two"), 0, "no place is left for them");
    // The job lists the related libraries only after those that others bring, and then waits at the first one.
    bed.hold(&["first"]);
    let said = lookup.await.unwrap();
    assert!(said.contains(FOUND) && !job.is_finished(), "{said}");
    bed.release();
    job.await.unwrap().unwrap();
}
