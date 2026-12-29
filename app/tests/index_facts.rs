//! The code index and the entries of a provider that are no library: files that decide the list, names that the list
//! lacks, and what a platform manages. With a made-up provider and graph program. Needs python3.

use std::sync::Arc;

use scratchcrew_index::index::provider::Providers;
use scratchcrew_index::index::{Catalog, Indexer};
use scratchcrew_testing::Folder;
use serde_json::{Value, json};

/// The list of a repository, and whether it is outdated after a change of each of the `files`.
async fn listed(entries: &[Value], files: &[&str]) -> (Catalog, Vec<bool>) {
    // SAFETY: every test sets the same value, and no test reads it in another thread before.
    unsafe { std::env::set_var("SCRATCHCREW_INDEX_MEMORY_MB", "0") };
    let (repo, home) = (Folder::new("scratchcrew-facts"), Folder::new("scratchcrew-facts"));
    std::fs::create_dir(repo.join(".git")).unwrap();
    for folder in ["providers", "graph"] {
        std::fs::create_dir_all(home.join(folder)).unwrap();
    }
    files.iter().for_each(|file| drop(repo.file(file, "one")));
    let list = home.file("list", &entries.iter().map(|entry| format!("{entry}\n")).collect::<String>());
    home.program("providers/x", &format!("#!/bin/sh\n[ \"$1\" != list ] || cat {}\n", list.display()));
    let graph = home.program("graph/program", include_str!("data/graph.py"));
    let providers = Providers { built_in: Vec::new(), folders: vec![home.join("providers")] };
    let indexer = Arc::new(Indexer { providers, ..Indexer::plain(graph, home.join("cache")) });
    let catalog = indexer.build(&repo.0, &[], None).await.unwrap();
    assert!(!indexer.is_outdated(&repo.0).await);
    let mut outdated = Vec::new();
    for file in files {
        repo.file(file, "two");
        outdated.push(indexer.is_outdated(&repo.0).await);
        repo.file(file, "one");
    }
    (catalog, outdated)
}

#[tokio::test]
async fn each_fact_of_a_provider_counts_whatever_entry_holds_it() {
    let fact = |field: &str, values: &[&str], public: bool| json!({"ecosystem": "x", field: values, "public": public});
    let library = |reads: &str, direct: bool| json!({"ecosystem": "x", "name": "core", "version": "1", "direct": direct, "missing": "no code", "reads": [reads], "unlisted": [format!("of-{reads}")]});
    let platforms = |managed: &str| json!({"ecosystem": "x", "name": "platforms", "version": "managed", "manages": [managed]});
    for (what, entries) in [
        ("names before files", vec![fact("unlisted", &["of-a"], true), fact("reads", &["a"], false), fact("unlisted", &["of-b"], false), fact("reads", &["b"], false)]),
        ("a library in two parts of the project", vec![library("a", true), library("b", false)]),
        ("a library and an entry without a name", vec![fact("reads", &["a"], false), library("b", true), fact("unlisted", &["of-a"], false)]),
        ("platforms", vec![fact("reads", &["a", "b"], false), platforms("m"), platforms("n"), fact("unlisted", &["of-a", "of-b"], false)]),
    ] {
        let (catalog, outdated) = listed(&entries, &["a", "b"]).await;
        assert_eq!(outdated, [true, true], "{what}");
        assert_eq!(catalog.names.keys().collect::<Vec<_>>(), ["of-a", "of-b"], "{what}");
        assert!(!catalog.names["of-b"], "{what}: the name is not known to be public");
        assert_eq!(catalog.managed.len(), if what == "platforms" { 2 } else { 0 }, "{what}");
        assert!(catalog.libraries.len() <= 1, "{what}: {:?}", catalog.libraries);
    }
}
