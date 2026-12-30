//! Lookups of a name in a library of the build that the index does not hold yet, with a made-up provider and
//! graph program. Needs python3.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use scratchcrew_index::index::provider::Providers;
use scratchcrew_index::index::{Catalog, Indexer};
use scratchcrew_testing::Folder;
use serde_json::{Value, json};

/// The sentences of a catalog, as the project ships them.
fn texts() -> scratchcrew_base::prompts::Parts {
    scratchcrew_base::prompts::Parts::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../worker"), Catalog::TEXTS).unwrap()
}

/// A repository with the indexed library `core`, which has the class `TestDeep` and the method `deep`, and with
/// libraries that only others use, so the first index leaves them out.
struct Bed {
    tree: Folder,
    home: Folder,
}

impl Bed {
    /// Each of `others` is an archive with the class `Deep`. The library `other` has no such file.
    fn new(others: &[&str]) -> Bed {
        // SAFETY: every test sets the same value, and no test reads it in another thread before.
        unsafe { std::env::set_var("SCRATCHCREW_INDEX_MEMORY_MB", "0") };
        let bed = Bed { tree: Folder::new("scratchcrew-lookup"), home: Folder::new("scratchcrew-lookup") };
        scratchcrew_testing::git(&bed.tree.0, &["init", "--quiet"]).unwrap();
        scratchcrew_testing::git(&bed.tree.0, &["commit", "--quiet", "--allow-empty", "-m", "first"]).unwrap();
        for folder in ["providers", "graph"] {
            std::fs::create_dir_all(bed.home.join(folder)).unwrap();
        }
        bed.home.program("graph/program", include_str!("data/graph.py"));
        let core = bed.home.file("cache/shared/fixtures/core/Core.x", "class Core").parent().unwrap().to_path_buf();
        let line = |name: &str, direct: bool, source: &Path| json!({"ecosystem": "x", "name": name, "version": "1", "direct": direct, "source": source});
        let mut list = vec![line("core", true, &core), line("other", false, &core)];
        list.extend(others.iter().map(|name| line(name, false, &bed.archive(name))));
        let list: Vec<String> = list.iter().map(Value::to_string).collect();
        bed.home.program("providers/x", &format!("#!/bin/sh\n[ $1 = list ] && cat <<'END'\n{}\nEND\nexit 0\n", list.join("\n")));
        let group = json!({"qn_prefix": "lib-x-core-1.a", "file": "a/TestDeep.x", "rows": [["TestDeep", "Class", "1-2", 0, 0], ["deep", "Method", "2-2", 0, 0]]});
        let found = json!({"cols": ["name", "label", "lines", "in", "out"], "groups": [group], "total": 2});
        bed.home.file("graph/answers/search_graph-lib-x-core-1", &found.to_string());
        bed
    }

    fn archive(&self, name: &str) -> PathBuf {
        let path = self.home.join("cache/shared/fixtures").join(format!("{name}.zip"));
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        zip.start_file("pkg/Deep.x", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"class Deep").unwrap();
        zip.finish().unwrap();
        path
    }

    fn indexer(&self, answer_within: Option<Duration>) -> Arc<Indexer> {
        let providers = Providers { built_in: Vec::new(), folders: vec![self.home.join("providers")] };
        Arc::new(Indexer { providers, answer_within, ..Indexer::plain(self.home.join("graph/program"), self.home.join("cache")) })
    }

    async fn lookup(&self, indexer: &Arc<Indexer>, name: &str) -> String {
        self.lookup_from(&self.tree.0, indexer, name).await
    }

    async fn lookup_from(&self, tree: &Path, indexer: &Arc<Indexer>, name: &str) -> String {
        let home = scratchcrew_index::index::git_home(&self.tree.0).unwrap();
        indexer.lookup_in(Some(tree), &home, name, &texts()).await.unwrap().text
    }

    /// A work tree of a worker, with the list of the checkout.
    async fn worker(&self, indexer: &Arc<Indexer>, name: &str) -> PathBuf {
        let tree = self.home.join("trees").join(name);
        scratchcrew_testing::git(&self.tree.0, &["worktree", "add", "--quiet", "--detach", &tree.display().to_string()]).unwrap();
        indexer.start(&tree, None).await.unwrap();
        tree
    }

    /// The libraries that the graph program was asked to index, one for each time.
    fn indexed(&self) -> Vec<String> {
        let calls = std::fs::read_to_string(self.home.join("graph/calls")).unwrap();
        let calls = calls.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
        calls.filter(|call| call["tool"] == "index_repository").filter_map(|call| call["name"].as_str()?.strip_prefix("lib-x-").map(String::from)).collect()
    }
}

/// Names that only contain the wanted one do not stand for it, and an exact one in another place can be the wrong one.
#[tokio::test]
async fn a_lookup_finds_a_name_in_a_library_that_is_not_indexed_behind_names_that_contain_it() {
    for (name, first, is_indexed) in [
        ("Deep", "pkg.Deep (Class) in lib-x-deep-1", true),
        ("@pkg.Deep", "pkg.Deep (Class) in lib-x-deep-1", true),
        ("Deep<T>", "pkg.Deep (Class) in lib-x-deep-1", true),
        // A part of a name is a good question, and no library has a file of this name.
        ("Dee", "a.TestDeep (Class) in lib-x-core-1", false),
        ("testdeep", "a.TestDeep (Class) in lib-x-core-1", false),
    ] {
        let bed = Bed::new(&["deep"]);
        let indexer = bed.indexer(None);
        indexer.build(&bed.tree.0, &[], None).await.unwrap();
        let said = bed.lookup(&indexer, name).await;
        assert!(said.lines().nth(1).unwrap().contains(first), "{name}: {said}");
        assert!(said.contains("TestDeep"), "{name}: the other names stay in the answer: {said}");
        let (wanted, left) = if is_indexed { (vec!["core-1", "deep-1"], 1) } else { (vec!["core-1"], 2) };
        assert_eq!(bed.indexed(), wanted, "{name}: only the library that has the name");
        assert!(said.lines().last().unwrap().starts_with(&format!("{left} libraries of the build are not in the index yet")), "{name}: {said}");
    }
}

#[tokio::test]
async fn a_name_in_many_libraries_indexes_only_two_of_them() {
    let bed = Bed::new(&["deep-a", "deep-b", "deep-c", "deep-d", "deep-e"]);
    let indexer = bed.indexer(None);
    indexer.build(&bed.tree.0, &[], None).await.unwrap();
    let said = bed.lookup(&indexer, "Deep").await;
    assert!(said.contains("indexed the library lib-x-deep-a-1, lib-x-deep-b-1 for this name"), "{said}");
    assert!(said.contains("4 libraries of the build are not in the index yet"), "{said}");
    // The name is found now, so the next lookup indexes no more.
    bed.lookup(&indexer, "Deep").await;
    assert_eq!(bed.indexed().len(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lookups_of_one_name_at_once_index_its_library_once() {
    let bed = Bed::new(&["deep"]);
    // Two servers, as two programs on this computer have them.
    let indexers = [bed.indexer(None), bed.indexer(None)];
    indexers[0].build(&bed.tree.0, &[], None).await.unwrap();
    let workers = [bed.worker(&indexers[0], "one").await, bed.worker(&indexers[0], "two").await];
    bed.home.file("graph/slow", "");
    let (one, two, three, four) = tokio::join!(
        bed.lookup(&indexers[0], "Deep"),
        bed.lookup(&indexers[1], "pkg.Deep"),
        bed.lookup_from(&workers[0], &indexers[0], "Deep"),
        bed.lookup_from(&workers[1], &indexers[1], "Deep")
    );
    for said in [one, two, three, four] {
        assert!(said.contains("pkg.Deep (Class) in lib-x-deep-1"), "{said}");
    }
    assert_eq!(bed.indexed(), ["core-1", "deep-1"]);
}

/// A tool call has a time limit, so the answer comes before the index of a large library is done.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lookup_that_waits_too_long_says_so_and_the_next_one_finds_the_name() {
    let bed = Bed::new(&["deep"]);
    bed.indexer(None).build(&bed.tree.0, &[], None).await.unwrap();
    // The index of the library waits for the test, and the limit leaves a slow computer the time to come to it.
    bed.home.file("graph/slow", "lib-x-deep-1");
    let indexer = bed.indexer(Some(Duration::from_secs(5)));
    let said = bed.lookup(&indexer, "Deep").await;
    assert!(said.contains("The library lib-x-deep-1 can have the name Deep and is being indexed now"), "{said}");
    assert!(said.contains("TestDeep"), "the names that are there stay in the answer: {said}");
    std::fs::remove_file(bed.home.join("graph/slow")).unwrap();
    let said = bed.lookup(&bed.indexer(None), "Deep").await;
    assert!(said.contains("pkg.Deep (Class) in lib-x-deep-1"), "{said}");
    assert_eq!(bed.indexed(), ["core-1", "deep-1"]);
}

/// The graph of a work tree and then the library: together they take longer than the limit, and each alone does not.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn all_waits_of_a_lookup_share_one_limit() {
    let bed = Bed::new(&["deep"]);
    let patient = bed.indexer(None);
    patient.build(&bed.tree.0, &[], None).await.unwrap();
    let worker = bed.worker(&patient, "one").await;
    std::fs::write(worker.join("New.x"), "class New").unwrap();
    // Each build takes at least 1.5 s now: one of the graph for the lookup, then one of the library.
    bed.home.file("graph/slow", "");
    let home = scratchcrew_index::index::git_home(&bed.tree.0).unwrap();
    let hasty = bed.indexer(Some(Duration::from_millis(2500)));
    // On a slow computer, the time is over before the lookup comes to the library, or even to its own graph.
    let said = match hasty.lookup_in(Some(&worker), &home, "Deep", &texts()).await {
        Ok(found) => found.text,
        Err(error) => format!("{error:#}"),
    };
    let is_late = ["is being indexed now", "The index still gets libraries", "is still being built"].iter().any(|text| said.contains(text));
    assert!(is_late, "{said}");
    assert!(!said.contains("pkg.Deep (Class)"), "the second wait got a limit of its own: {said}");
}

/// A header only declares a function, and the graph has no entry for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_that_only_other_names_contain_comes_with_the_files_that_hold_the_word() {
    let bed = Bed::new(&[]);
    let indexer = bed.indexer(None);
    bed.indexer(None).build(&bed.tree.0, &[], None).await.unwrap();
    bed.home.file("graph/answers/search_code-lib-x-core-1", r#"{"files":["a/core.h"]}"#);
    // Part of a name, and another name in capital letters.
    for name in ["Dee", "DEEP", "testDeep"] {
        let said = bed.lookup(&indexer, name).await;
        assert!(said.contains("a.TestDeep (Class) in lib-x-core-1"), "{said}");
        assert!(said.contains(&format!("No definition has exactly the name \"{name}\".")) && said.contains("  lib-x-core-1: a/core.h\n"), "{said}");
    }
    for name in ["TestDeep", "a.deep"] {
        let said = bed.lookup(&indexer, name).await;
        assert!(said.contains("(Class)") && !said.contains("core.h"), "{said}");
    }
}

/// The headers of a library declare functions that the graph does not have. A definition with the same name elsewhere,
/// such as a macro of the project, does not hide them.
#[tokio::test]
async fn a_library_that_only_declares_a_name_comes_beside_a_definition_elsewhere() {
    let bed = Bed::new(&[]);
    let headers = bed.home.file("cache/shared/fixtures/head/sys/deep.h", "/* deep */\nextern int deep (int one);\n").parent().unwrap().parent().unwrap().to_path_buf();
    bed.home.file("cache/shared/fixtures/head/use.h", "#define two deep(1)\n");
    let line = json!({"ecosystem": "x", "name": "head", "version": "1", "direct": true, "source": headers, "signatures": true}).to_string();
    let list = std::fs::read_to_string(bed.home.join("providers/x")).unwrap().replacen("\nEND\n", &format!("\n{line}\nEND\n"), 1);
    bed.home.program("providers/x", &list);
    let indexer = bed.indexer(None);
    indexer.build(&bed.tree.0, &[], None).await.unwrap();
    for (project, files) in [("lib-x-head-1", r#"{"files":["use.h","sys/deep.h"]}"#), ("lib-x-core-1", r#"{"files":["a/core.h"]}"#)] {
        bed.home.file(&format!("graph/answers/search_code-{project}"), files);
    }
    let said = bed.lookup(&indexer, "deep").await;
    assert!(said.contains("a.deep (Method) in lib-x-core-1") && said.contains("  lib-x-head-1: sys/deep.h:2: extern int deep (int one);\n"), "{said}");
    assert!(!said.contains("use.h") && !said.contains("core.h"), "only a declaration helps beside a definition: {said}");
    let said = bed.lookup(&indexer, "TestDeep").await;
    assert!(!said.contains("lib-x-head-1"), "{said}");
}
