//! A work tree that takes over the graph and the list of libraries of the checkout of its
//! repository: what a start builds, what a lookup reads, and when the work tree gets its own graph.
//! With a made-up graph program. Needs python3 and git.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use scratchcrew_index::index::takeover::{Building, Origin, Start};
use scratchcrew_index::index::{Catalog, Indexer};
use scratchcrew_testing::Folder;
use serde_json::{Value, json};

/// The sentences of a catalog, as the project ships them.
fn texts() -> scratchcrew_base::prompts::Parts {
    scratchcrew_base::prompts::Parts::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../worker"), scratchcrew_index::index::Catalog::TEXTS).unwrap()
}

const GRAPH: &str = include_str!("data/graph.py");

fn git(folder: &Path, arguments: &[&str]) {
    let identity = ["-c", "user.name=test", "-c", "user.email=test@localhost"];
    let done = Command::new("git").arg("-C").arg(folder).args(identity).args(arguments).output().unwrap();
    assert!(done.status.success(), "git {arguments:?}: {}", String::from_utf8_lossy(&done.stderr));
}

/// A repository with one commit, a made-up graph program that names a project by its folder, a
/// provider with one library and one build file, and the cache of the index.
struct Bed {
    root: Folder,
    repo: PathBuf,
    graph: Folder,
    providers: Folder,
    cache: Folder,
}

impl Bed {
    fn new() -> Bed {
        // The tests use a made-up graph program and are not about its memory limit.
        // SAFETY: every test sets the same value, and no test reads it in another thread before.
        unsafe { std::env::set_var("SCRATCHCREW_INDEX_MEMORY_MB", "0") };
        let (root, graph, providers, cache) =
            (Folder::new("scratchcrew-takeover"), Folder::new("scratchcrew-takeover"), Folder::new("scratchcrew-takeover"), Folder::new("scratchcrew-takeover"));
        let repo = root.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "--quiet", "--initial-branch", "main"]);
        std::fs::write(repo.join(".gitignore"), "out/\n").unwrap();
        std::fs::write(repo.join("deps.x"), "one 1\n").unwrap();
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/a.x"), "// What a Config holds.\nclass Config {}\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "--quiet", "-m", "start"]);
        // Once, as an indexer of the same test can run it already.
        graph.program("graph", GRAPH);
        std::fs::write(graph.0.join("by-folder"), "").unwrap();
        let library = cache.0.join("shared/fixtures/one");
        std::fs::create_dir_all(&library).unwrap();
        std::fs::write(library.join("lib.x"), "fn one()").unwrap();
        // One library with sources, and one that has none on this computer.
        let line = format!(
            r#"{{"ecosystem":"x","name":"one","version":"1","direct":true,"source":"{}"}}{}"#,
            library.display(),
            "\n".to_string() + r#"{"ecosystem":"x","name":"two","version":"1","direct":true,"missing":"not downloaded"}"#
        );
        let log = providers.0.join("calls");
        providers.program("x", &format!("#!/bin/sh\necho \"$1\" >> {}\ncase \"$1\" in\nbuild-files) echo deps.x ;;\nlist) echo '{line}' ;;\nesac\n", log.display()));
        Bed { root, repo, graph, providers, cache }
    }

    fn indexer(&self, limit: Option<Duration>) -> Arc<Indexer> {
        Arc::new(Indexer {
            providers: scratchcrew_index::index::provider::Providers { built_in: Vec::new(), folders: vec![self.providers.0.clone()] },
            answer_within: limit,
            ..Indexer::plain(self.graph.0.join("graph"), self.cache.0.clone())
        })
    }

    /// A new work tree of the repository at `start`, as a worker gets it.
    fn tree(&self, name: &str, start: &str) -> PathBuf {
        let tree = self.root.0.join("trees").join(name);
        git(&self.repo, &["worktree", "add", "--quiet", "--detach", &tree.display().to_string(), start]);
        tree
    }

    fn calls(&self) -> Vec<Value> {
        std::fs::read_to_string(self.graph.0.join("calls")).unwrap_or_default().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    /// The folders whose graph the graph program built, in the order of the builds.
    fn built(&self) -> Vec<String> {
        let name = |call: &Value| Path::new(call["repo_path"].as_str().unwrap_or_default()).file_name().map(|n| n.to_string_lossy().into_owned());
        self.calls().iter().filter(|c| c["tool"] == "index_repository" && c["name"].is_null()).filter_map(name).collect()
    }

    fn provider_calls(&self, call: &str) -> usize {
        std::fs::read_to_string(self.providers.0.join("calls")).unwrap_or_default().lines().filter(|l| *l == call).count()
    }

    fn answer(&self, tool: &str, project: &str, text: &str) {
        std::fs::create_dir_all(self.graph.0.join("answers")).unwrap();
        std::fs::write(self.graph.0.join("answers").join(format!("{tool}-{project}")), text).unwrap();
    }

    fn home(&self) -> PathBuf {
        self.repo.join(".git")
    }
}

const BORROWED: Start = Start { graph: Origin::Borrowed, libraries: Origin::Borrowed };

fn found(project: &str, name: &str, file: &str) -> String {
    json!({"cols": ["name", "label", "lines", "in", "out"], "groups": [{"qn_prefix": format!("{project}.src"), "file": file, "rows": [[name, "Class", "2-2", 0, 0]]}], "total": 1})
        .to_string()
}

/// The start of a worker in a new work tree builds nothing: it reads the graph of the checkout and
/// takes its list of libraries. The lookups answer with the paths of the work tree.
#[tokio::test]
async fn a_new_work_tree_takes_over_the_graph_and_the_list_and_builds_nothing() {
    let bed = Bed::new();
    let indexer = bed.indexer(None);
    let checkout = indexer.build(&bed.repo, &[], None).await.unwrap();
    assert_eq!((checkout.project.as_str(), bed.built(), bed.provider_calls("list")), ("repo-repo", vec!["repo".to_string()], 1));

    let tree = bed.tree("coder-1", "HEAD");
    let (graph_calls, list_calls) = (bed.calls().len(), bed.provider_calls("list"));
    let (catalog, start) = indexer.start(&tree, None).await.unwrap();
    assert_eq!(start, BORROWED);
    assert_eq!((bed.calls().len(), bed.provider_calls("list")), (graph_calls, list_calls), "the start asked neither the graph program nor a provider for a list");
    assert_eq!((catalog.project.as_str(), catalog.root.as_path(), catalog.lender.as_deref()), ("repo-repo", tree.as_path(), Some(bed.repo.as_path())));
    let projects: Vec<&str> = catalog.libraries.iter().filter_map(|e| e.project.as_deref()).collect();
    assert_eq!(projects, ["lib-x-one-1"]);
    let text = catalog.text(&texts());
    assert!(text.contains("Not indexed: two 1 (not downloaded)"), "a library without sources stays named: {text}");
    assert!(text.contains(&format!("Folder of this repository: {}", tree.display())) && !text.contains(&format!("{}\n", bed.repo.display())), "{text}");

    // A search, and a snippet, whose file the graph program names in the checkout.
    bed.answer("search_graph", "repo-repo", &found("repo-repo", "Config", "src/a.x"));
    bed.answer(
        "get_code_snippet",
        "repo-repo",
        &json!({"name": "Config", "file_path": bed.repo.join("src/a.x"), "start_line": 2, "end_line": 2, "source": "class Config {}\n"}).to_string(),
    );
    let looked = indexer.lookup_in(Some(&tree), &bed.home(), "Config", &texts()).await.unwrap().text;
    assert!(looked.contains("src.Config (Class) in repo-repo: src/a.x"), "{looked}");
    let snippet = indexer.graph_text_in(Some(&tree), "get_code_snippet", json!({"project": "repo-repo", "qualified_name": "Config"})).await.unwrap();
    assert!(snippet.contains(&format!("{}/src/a.x", tree.display())) && !snippet.contains(&format!("{}/src", bed.repo.display())), "{snippet}");
    assert!(snippet.contains("What a Config holds"), "the comment above the definition, read in the work tree: {snippet}");
    let found = indexer.find(&tree, &["Config".to_string()]).await.unwrap();
    assert!(found.contains("\"Config\" is defined here"), "{found}");
    assert_eq!(bed.built(), ["repo"], "no lookup built a graph");

    // A second start in the same work tree, and a start in the checkout: all is there.
    assert_eq!(indexer.start(&tree, None).await.unwrap().1, Start { graph: Origin::Borrowed, libraries: Origin::Kept });
    assert_eq!(indexer.start(&bed.repo, None).await.unwrap().1, Start { graph: Origin::Kept, libraries: Origin::Kept });
    assert_eq!((bed.built(), bed.provider_calls("list")), (vec!["repo".to_string()], list_calls));
}

/// A work tree reads the graph of the checkout only while both hold the files of that graph. The
/// first lookup after a change of the work tree, or of the checkout, builds the graph of the work
/// tree. A name that the worker learned for the first project then reaches its own graph.
#[tokio::test]
async fn a_lookup_after_a_change_builds_the_graph_of_the_work_tree() {
    let bed = Bed::new();
    let indexer = bed.indexer(None);
    indexer.build(&bed.repo, &[], None).await.unwrap();
    let (changed, moved, lost) = (bed.tree("coder-1", "HEAD"), bed.tree("coder-2", "HEAD"), bed.tree("coder-3", "HEAD"));
    for tree in [&changed, &moved, &lost] {
        assert_eq!(indexer.start(tree, None).await.unwrap().1, BORROWED);
    }
    bed.answer("search_graph", "repo-repo", &found("repo-repo", "Old", "src/a.x"));
    bed.answer("search_graph", "repo-coder-1", &found("repo-coder-1", "Mine", "src/new.x"));

    // A snippet whose file the work tree does not have gets no path of the checkout: the own graph answers.
    bed.answer("get_code_snippet", "repo-repo", &json!({"file_path": bed.root.0.join("repo/out/built.x"), "start_line": 1}).to_string());
    let snippet = indexer.graph_text_in(Some(&lost), "get_code_snippet", json!({"project": "repo-repo", "qualified_name": "Built"})).await.unwrap();
    assert!(!snippet.contains("repo/out"), "{snippet}");
    assert_eq!(bed.built(), ["repo", "coder-3"]);

    // The worker writes a file. Its name is in no graph of the checkout.
    std::fs::write(changed.join("src/new.x"), "class Mine {}\n").unwrap();
    let looked = indexer.lookup_in(Some(&changed), &bed.home(), "Mine", &texts()).await.unwrap().text;
    assert!(looked.contains("src.Mine (Class) in repo-coder-1: src/new.x"), "{looked}");
    assert_eq!(bed.built(), ["repo", "coder-3", "coder-1"]);
    let own = indexer.catalog(&changed).unwrap();
    assert_eq!((own.project.as_str(), own.lender, own.first_project.as_deref(), own.libraries.len()), ("repo-coder-1", None, Some("repo-repo"), 2));
    indexer.graph_text_in(Some(&changed), "search_graph", json!({"project": "repo-repo", "name_pattern": "Mine", "qualified_name": "repo-repo.src.Mine"})).await.unwrap();
    let last = bed.calls().pop().unwrap();
    assert_eq!((last["project"].as_str(), last["qualified_name"].as_str()), (Some("repo-coder-1"), Some("repo-coder-1.src.Mine")), "the first project names the own graph now");
    assert_eq!(bed.built().len(), 3, "a lookup in the own graph builds nothing");

    // The checkout moves on, as after a merge. Its graph is no longer that of the other work tree.
    std::fs::write(bed.repo.join("src/a.x"), "class Config { int more; }\n").unwrap();
    git(&bed.repo, &["commit", "--quiet", "-am", "more"]);
    assert_eq!(bed.built().len(), 3);
    let found = indexer.find(&moved, &["Old".to_string()]).await.unwrap();
    assert!(found.contains("no project of the index defines a type \"Old\""), "the graph of the work tree, not the one of the checkout: {found}");
    assert_eq!(bed.built(), ["repo", "coder-3", "coder-1", "coder-2"]);
    assert_eq!(indexer.catalog(&moved).unwrap().lender, None);

    // A graph of the checkout that the graph program no longer has gives no empty result either.
    indexer.build(&bed.repo, &[], None).await.unwrap();
    let gone = bed.tree("coder-4", "HEAD");
    assert_eq!(indexer.start(&gone, None).await.unwrap().1, BORROWED);
    std::fs::write(bed.graph.0.join("gone"), "").unwrap();
    indexer.lookup_in(Some(&gone), &bed.home(), "Old", &texts()).await.unwrap();
    assert_eq!(bed.built().last().map(String::as_str), Some("coder-4"));
}

/// A start borrows only what holds exactly its files. Each other start builds as before.
#[tokio::test]
async fn a_start_that_is_not_at_the_files_of_the_checkout_builds_its_own_graph() {
    let bed = Bed::new();
    let indexer = bed.indexer(None);
    indexer.build(&bed.repo, &[], None).await.unwrap();
    let built = |start: Start| (start.graph, start.libraries);

    // A copy that holds a change as a commit, as a reviewer gets it: the list fits, the graph does not.
    let tree = bed.tree("coder-1", "HEAD");
    std::fs::write(tree.join("src/a.x"), "class Changed {}\n").unwrap();
    git(&tree, &["commit", "--quiet", "-am", "the change of a worker"]);
    git(&tree, &["tag", "change"]);
    let copy = bed.tree("reviewer-1", "change");
    assert_eq!(built(indexer.start(&copy, None).await.unwrap().1), (Origin::Built, Origin::Borrowed));

    // A given work tree with a change that is not committed, and one with a new build file.
    let given = bed.tree("coder-2", "HEAD");
    std::fs::write(given.join("src/more.x"), "class More {}\n").unwrap();
    assert_eq!(built(indexer.start(&given, None).await.unwrap().1), (Origin::Built, Origin::Borrowed));
    let lists = bed.provider_calls("list");
    let other_build = bed.tree("coder-3", "HEAD");
    std::fs::write(other_build.join("deps.x"), "one 1\ntwo 2\n").unwrap();
    assert_eq!(built(indexer.start(&other_build, None).await.unwrap().1), (Origin::Built, Origin::Built));
    assert_eq!(bed.provider_calls("list"), lists + 1);

    // A checkout with a file that is not committed lends no graph. A file that git ignores does not count.
    std::fs::create_dir_all(bed.repo.join("out")).unwrap();
    std::fs::write(bed.repo.join("out/built.x"), "x").unwrap();
    assert_eq!(indexer.start(&bed.tree("coder-4", "HEAD"), None).await.unwrap().1, BORROWED);
    std::fs::write(bed.repo.join("notes.x"), "x").unwrap();
    assert_eq!(built(indexer.start(&bed.tree("coder-5", "HEAD"), None).await.unwrap().1), (Origin::Built, Origin::Borrowed));
    assert_eq!(bed.built(), ["repo", "reviewer-1", "coder-2", "coder-3", "coder-5"]);

    // A provider that fails once can work the next time, so its list is not taken. After a second
    // build with the same failure, the next start takes the list with its problem.
    bed.providers.program("y", "#!/bin/sh\n[ \"$1\" = list ] || exit 0\necho 'no toolchain' >&2\nexit 1\n");
    std::fs::remove_file(bed.repo.join("notes.x")).unwrap();
    for (name, libraries) in [("coder-6", Origin::Built), ("coder-7", Origin::Built), ("coder-8", Origin::Borrowed)] {
        let (catalog, start) = indexer.start(&bed.tree(name, "HEAD"), None).await.unwrap();
        assert_eq!((start.graph, start.libraries), (Origin::Borrowed, libraries), "{name}");
        assert!(catalog.text(&texts()).contains("Problem: provider y:") && catalog.text(&texts()).contains("no toolchain"), "{name}: {}", catalog.text(&texts()));
    }
    std::fs::remove_file(bed.providers.0.join("y")).unwrap();

    // A start does not wait for a whole build of the index of the checkout: it builds its own graph.
    std::fs::write(bed.repo.join("src/c.x"), "class Late {}\n").unwrap();
    git(&bed.repo, &["add", "-A"]);
    let whole_build = scratchcrew_base::flock::Held::wait(scratchcrew_base::flock::open(&indexer.layout().build_lock(&bed.repo)).unwrap()).unwrap();
    assert_eq!(indexer.start(&bed.tree("coder-9", "HEAD"), None).await.unwrap().1.graph, Origin::Built, "the checkout has staged files that the work tree lacks");
    git(&bed.repo, &["commit", "--quiet", "-m", "late"]);
    assert_eq!(indexer.start(&bed.tree("coder-10", "HEAD"), None).await.unwrap().1.graph, Origin::Built, "a whole build of the checkout runs");
    drop(whole_build);
    assert_eq!(indexer.start(&bed.tree("coder-11", "HEAD"), None).await.unwrap().1.graph, Origin::Borrowed);

    // A work tree that is gone, and that read the graph of the checkout, takes no project with it.
    git(&bed.repo, &["worktree", "remove", "--force", &bed.root.0.join("trees/coder-4").display().to_string()]);
    indexer.build(&bed.repo, &[], None).await.unwrap();
    let deleted: Vec<String> = bed.calls().iter().filter(|c| c["tool"] == "delete_project").filter_map(|c| c["project"].as_str().map(String::from)).collect();
    assert!(deleted.is_empty(), "{deleted:?}");
    assert!(indexer.catalog(&bed.root.0.join("trees/coder-4")).is_none());
}

/// Starts at once in new work trees, while the graph of the checkout is older than its files: one
/// start builds the index of the checkout, and all take it over. No start builds a graph of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn starts_at_once_build_the_graph_of_the_checkout_once() {
    let bed = Bed::new();
    let indexer = bed.indexer(None);
    let trees: Vec<PathBuf> = (1..=5).map(|n| bed.tree(&format!("coder-{n}"), "HEAD")).collect();
    let starts: Vec<_> = trees
        .iter()
        .map(|tree| {
            let (indexer, tree) = (indexer.clone(), tree.clone());
            tokio::spawn(async move { indexer.start(&tree, None).await.map(|(_, start)| start) })
        })
        .collect();
    for start in starts {
        assert_eq!(start.await.unwrap().unwrap(), BORROWED);
    }
    assert_eq!((bed.built(), bed.provider_calls("list")), (vec!["repo".to_string()], 1), "the checkout had no index: one build of it, with one list");

    // The checkout gets a commit. The next starts build its graph again, once, and keep its list.
    std::fs::write(bed.repo.join("src/b.x"), "class Next {}\n").unwrap();
    git(&bed.repo, &["add", "-A"]);
    git(&bed.repo, &["commit", "--quiet", "-m", "next"]);
    let trees: Vec<PathBuf> = (6..=9).map(|n| bed.tree(&format!("coder-{n}"), "HEAD")).collect();
    let starts: Vec<_> = trees
        .iter()
        .map(|tree| {
            let (indexer, tree) = (indexer.clone(), tree.clone());
            tokio::spawn(async move { indexer.start(&tree, None).await.map(|(_, start)| start) })
        })
        .collect();
    for start in starts {
        assert_eq!(start.await.unwrap().unwrap(), BORROWED);
    }
    assert_eq!((bed.built(), bed.provider_calls("list")), (vec!["repo".to_string(), "repo".to_string()], 1));
}

/// A lookup that would wait longer for the graph of its work tree than it may says that the index
/// is still being built, which is another answer than an empty result. The build goes on, and a
/// later lookup answers from the graph of the work tree.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lookup_does_not_wait_longer_than_its_limit_for_the_graph_of_its_work_tree() {
    let bed = Bed::new();
    let patient = bed.indexer(None);
    patient.build(&bed.repo, &[], None).await.unwrap();
    let tree = bed.tree("coder-1", "HEAD");
    patient.start(&tree, None).await.unwrap();
    std::fs::write(tree.join("src/new.x"), "class Mine {}\n").unwrap();
    std::fs::write(bed.graph.0.join("slow"), "").unwrap();
    let short = bed.indexer(Some(Duration::from_millis(200)));
    let error = short.lookup_in(Some(&tree), &bed.home(), "Mine", &texts()).await.unwrap_err();
    let building = error.downcast_ref::<Building>().unwrap_or_else(|| panic!("{error:#}"));
    assert_eq!(building.folder, tree);
    let error = short.graph_text_in(Some(&tree), "search_graph", json!({"project": "repo-repo", "name_pattern": "Mine"})).await.unwrap_err();
    assert!(error.downcast_ref::<Building>().is_some(), "{error:#}");
    // The build went on beside the answers.
    let catalog: Catalog = patient.settled(&tree).await.unwrap().unwrap();
    assert_eq!((catalog.project.as_str(), catalog.lender), ("repo-coder-1", None));
    std::fs::remove_file(bed.graph.0.join("slow")).unwrap();
    let looked = patient.lookup_in(Some(&tree), &bed.home(), "Mine", &texts()).await.unwrap().text;
    assert!(looked.contains("no definition"), "an empty result of the own graph: {looked}");
    assert_eq!(bed.built(), ["repo", "coder-1"]);
}

/// The provider of PHP in place of the made-up one, and a project with the locked packages.
fn php(packages: &Value) -> Bed {
    let bed = Bed::new();
    std::fs::remove_file(bed.providers.0.join("x")).unwrap();
    let (nothing, program) = (bed.root.0.join("no-composer"), env!("CARGO_BIN_EXE_scratchcrew"));
    let answer = format!("COMPOSER_CACHE_DIR={0} SCRATCHCREW_PACKAGIST_URL=file://{0} exec {program} provider php \"$@\"", nothing.display());
    bed.providers.program("php", &format!("#!/bin/sh\nunset COMPOSER_VENDOR_DIR COMPOSER_HOME\n[ \"$1\" != build-files ] || exec echo composer.lock\n{answer}\n"));
    std::fs::write(bed.repo.join(".gitignore"), "vendor/\n").unwrap();
    std::fs::write(bed.repo.join("composer.json"), json!({"require": {"acme/direct": "*"}}).to_string()).unwrap();
    std::fs::write(bed.repo.join("composer.lock"), json!({"packages": packages}).to_string()).unwrap();
    git(&bed.repo, &["add", "-A"]);
    git(&bed.repo, &["commit", "--quiet", "-m", "packages"]);
    bed
}

/// Install the packages of the lock file of `tree`, each with a file that names `by`.
fn install(tree: &Path, by: &str) {
    let lock: Value = serde_json::from_str(&std::fs::read_to_string(tree.join("composer.lock")).unwrap()).unwrap();
    let mut packages = lock["packages"].as_array().unwrap().clone();
    for package in &mut packages {
        let name = package["name"].as_str().unwrap().to_string();
        let folder = tree.join("vendor").join(&name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("Lib.php"), format!("<?php class Made; // made by {by}\n")).unwrap();
        package["install-path"] = format!("../{name}").into();
    }
    std::fs::create_dir_all(tree.join("vendor/composer")).unwrap();
    std::fs::write(tree.join("vendor/composer/installed.json"), json!({"packages": packages}).to_string()).unwrap();
}

/// What the index of `tree` holds of a library, also of a related one: the text of its file.
fn held(bed: &Bed, indexer: &Indexer, tree: &Path, name: &str) -> Option<String> {
    held_file(bed, indexer, tree, name, "Lib.php")
}

fn held_file(bed: &Bed, indexer: &Indexer, tree: &Path, name: &str, file: &str) -> Option<String> {
    let catalog = indexer.catalog(tree).unwrap();
    let project = catalog.libraries.iter().chain(&catalog.related).filter(|e| e.name == name).find_map(|e| e.project.clone())?;
    let copies = indexer.copies_for(&[bed.home()]);
    let copy = copies.iter().find(|folder| folder.ends_with(&project)).unwrap_or_else(|| panic!("no copy of {project} in {copies:?}"));
    Some(std::fs::read_to_string(copy.join(file)).unwrap())
}

/// The places of a package that the lock file names without a checksum or a commit, and that are
/// another place or another content in each work tree.
fn local_places() -> [Value; 3] {
    [
        json!({"type": "path", "url": "../lib", "reference": "ab".repeat(20)}),
        json!({"type": "zip", "url": "dist/lib.zip"}),
        json!({"type": "zip", "url": "http://localhost:8000/lib.zip"}),
    ]
}

/// The build files are the same in both work trees, and the code of the package is not.
#[tokio::test]
async fn a_local_package_of_one_work_tree_does_not_reach_another_one() {
    for dist in local_places() {
        for installed in [false, true] {
            let case = format!("{dist}, installed before the start: {installed}");
            let bed = php(&json!([{"name": "acme/direct", "version": "1.0.0", "dist": dist}]));
            let indexer = bed.indexer(None);
            install(&bed.repo, "the checkout");
            indexer.build(&bed.repo, &[], None).await.unwrap();
            assert_eq!(held(&bed, &indexer, &bed.repo, "acme/direct").as_deref(), Some("<?php class Made; // made by the checkout\n"), "{case}");

            let tree = bed.tree("coder-1", "HEAD");
            if installed {
                install(&tree, "coder-1");
            }
            let (_, start) = indexer.start(&tree, None).await.unwrap();
            assert_eq!(held(&bed, &indexer, &tree, "acme/direct").as_deref(), installed.then_some("<?php class Made; // made by coder-1\n"), "{case}");
            assert_eq!(start, Start { graph: Origin::Borrowed, libraries: Origin::Built }, "{case}");
            assert_eq!(indexer.start(&tree, None).await.unwrap().1.libraries, Origin::Kept, "the own list counts: {case}");
            assert_eq!(held(&bed, &indexer, &bed.repo, "acme/direct").as_deref(), Some("<?php class Made; // made by the checkout\n"), "{case}");
        }
    }
}

/// The background job indexes an indirect package, and work trees share what it finds.
#[tokio::test]
async fn an_indirect_local_package_of_one_work_tree_does_not_reach_another_one() {
    for dist in local_places() {
        let direct = json!({"name": "acme/direct", "version": "1.0.0", "notification-url": "https://packagist.org/downloads/", "require": {"acme/lib": "*"},
            "dist": {"type": "zip", "url": "https://api.github.com/repos/acme/direct/zipball/1", "reference": "cd".repeat(20)}});
        let bed = php(&json!([direct, {"name": "acme/lib", "version": "1.0.0", "dist": dist}]));
        let indexer = bed.indexer(None);
        let tree = bed.tree("coder-1", "HEAD");
        for (folder, by) in [(&bed.repo, "the checkout"), (&tree, "coder-1")] {
            install(folder, by);
            indexer.start(folder, None).await.unwrap();
            if by == "coder-1" {
                assert_eq!(held(&bed, &indexer, folder, "acme/lib"), None, "before the job of this work tree: {dist}");
            }
            indexer.index_related(folder).await.unwrap();
            assert_eq!(held(&bed, &indexer, folder, "acme/lib"), Some(format!("<?php class Made; // made by {by}\n")), "{dist}");
        }
    }
}

/// The index has the code of such a package from the repository, so the list does not hold it.
#[tokio::test]
async fn a_package_from_a_folder_of_the_repository_is_in_no_list_and_a_list_without_a_local_package_is_taken_over() {
    let site = json!({"type": "zip", "url": "https://api.github.com/repos/acme/direct/zipball/1", "reference": "cd".repeat(20)});
    let bed = php(&json!([{"name": "acme/direct", "version": "1.0.0", "dist": site}, {"name": "acme/lib", "version": "1.0.0", "dist": {"type": "path", "url": "packages/lib"}}]));
    let indexer = bed.indexer(None);
    install(&bed.repo, "the checkout");
    indexer.build(&bed.repo, &[], None).await.unwrap();
    let tree = bed.tree("coder-1", "HEAD");
    assert_eq!(indexer.start(&tree, None).await.unwrap().1, BORROWED);
    for folder in [&bed.repo, &tree] {
        assert_eq!(held(&bed, &indexer, folder, "acme/direct").as_deref(), Some("<?php class Made; // made by the checkout\n"), "the commit names the content");
        assert!(indexer.catalog(folder).unwrap().libraries.iter().all(|e| e.name != "acme/lib"));
    }
}

/// A Lua project with two rocks, of which only `direct` stands in the rockspec, and with this lock file.
fn lua(lock: Option<&str>) -> Bed {
    let bed = Bed::new();
    std::fs::remove_file(bed.providers.0.join("x")).unwrap();
    let (home, program) = (bed.root.0.join("no-home"), env!("CARGO_BIN_EXE_scratchcrew"));
    let closed = r#"SCRATCHCREW_WEB_CLOSED='{"cause":{"kind":"refused"},"calls":3,"keys":3}'"#;
    bed.providers.program(
        "lua",
        &format!("#!/bin/sh\n[ \"$1\" != build-files ] || exec printf '*.rockspec\\nluarocks.lock\\n'\nHOME={} {closed} exec {program} provider lua \"$@\"\n", home.display()),
    );
    std::fs::write(bed.repo.join(".gitignore"), "lua_modules/\n").unwrap();
    std::fs::write(bed.repo.join("app-1.0-1.rockspec"), "package = 'app'\ndependencies = { 'lua == 5.4', 'direct' }\n").unwrap();
    if let Some(lock) = lock {
        std::fs::write(bed.repo.join("luarocks.lock"), lock).unwrap();
    }
    git(&bed.repo, &["add", "-A"]);
    git(&bed.repo, &["commit", "--quiet", "-m", "rocks"]);
    bed
}

/// Install both rocks as `luarocks make` does, each with a file that names `by`.
fn install_rocks(tree: &Path, by: &str) {
    let (rocks, modules) = (tree.join("lua_modules/lib/luarocks/rocks-5.4"), tree.join("lua_modules/share/lua/5.4"));
    std::fs::create_dir_all(&modules).unwrap();
    for name in ["direct", "other"] {
        let rock = rocks.join(name).join("1.0-1");
        std::fs::create_dir_all(&rock).unwrap();
        std::fs::write(rock.join("rock_manifest"), format!("rock_manifest = {{ lua = {{ [\"{name}.lua\"] = \"0\" }} }}")).unwrap();
        std::fs::write(modules.join(format!("{name}.lua")), format!("-- made by {by}\n")).unwrap();
    }
    let needs = "dependencies = { direct = { [\"1.0-1\"] = { { constraints = { }, name = \"other\" } } }, other = { [\"1.0-1\"] = { } } }";
    std::fs::write(rocks.join("manifest"), needs).unwrap();
}

/// The rockspec and the lock file are the same in both work trees, and the code of the rocks is not.
#[tokio::test]
async fn an_installed_rock_of_one_work_tree_does_not_reach_another_one() {
    for lock in [None, Some("return { dependencies = { direct = '1.0-1', lua = '5.4-1', other = '1.0-1' } }\n")] {
        let bed = lua(lock);
        let indexer = bed.indexer(None);
        install_rocks(&bed.repo, "the checkout");
        indexer.build(&bed.repo, &[], None).await.unwrap();
        for (name, installed) in [("coder-1", true), ("coder-2", true), ("coder-3", false)] {
            let tree = bed.tree(name, "HEAD");
            if installed {
                install_rocks(&tree, name);
            }
            let (_, start) = indexer.start(&tree, None).await.unwrap();
            assert_eq!(start.libraries, Origin::Built, "{name} {lock:?}");
            indexer.index_related(&tree).await.unwrap();
            for rock in ["direct", "other"] {
                let code = held_file(&bed, &indexer, &tree, rock, &format!("{rock}.lua"));
                assert_eq!(code, installed.then(|| format!("-- made by {name}\n")), "{rock} {lock:?}");
            }
        }
        for tree in [bed.repo.clone(), bed.root.0.join("trees/coder-1")] {
            let by = if tree == bed.repo { "the checkout" } else { "coder-1" };
            assert_eq!(held_file(&bed, &indexer, &tree, "direct", "direct.lua"), Some(format!("-- made by {by}\n")), "after the others: {lock:?}");
        }
    }
}

/// The provider of npm in place of the made-up one, and a project with two direct packages: a release
/// of the public registry, and `lib`, which `package.json` names by `address`.
fn npm(address: &str) -> Bed {
    let bed = Bed::new();
    std::fs::remove_file(bed.providers.0.join("x")).unwrap();
    let program = env!("CARGO_BIN_EXE_scratchcrew");
    bed.providers.program("node", &format!("#!/bin/sh\n[ \"$1\" != build-files ] || exec printf 'package.json\\npackage-lock.json\\n'\nexec {program} provider node \"$@\"\n"));
    std::fs::write(bed.repo.join(".gitignore"), "node_modules/\ndist/\n").unwrap();
    std::fs::write(bed.repo.join("package.json"), json!({"dependencies": {"lib": address, "release": "^1.0.0"}}).to_string()).unwrap();
    git(&bed.repo, &["add", "-A"]);
    git(&bed.repo, &["commit", "--quiet", "-m", "packages"]);
    bed
}

/// Install the packages of `package.json` as npm does it. The file of `lib` names `by`.
fn npm_install(tree: &Path, by: &str) {
    let mut packages = json!({"node_modules/release": {"version": "1.0.0", "resolved": "https://registry.npmjs.org/release/-/release-1.0.0.tgz"}});
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(tree.join("package.json")).unwrap()).unwrap();
    packages["node_modules/lib"] = json!({"version": "1.0.0", "resolved": manifest["dependencies"]["lib"], "integrity": format!("sha512-{by}")});
    for name in ["lib", "release"] {
        let folder = tree.join("node_modules").join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("package.json"), json!({"name": name, "version": "1.0.0"}).to_string()).unwrap();
        std::fs::write(folder.join("lib.js"), if name == "lib" { format!("// made by {by}\n") } else { "// a release\n".to_string() }).unwrap();
    }
    std::fs::write(tree.join("node_modules/.package-lock.json"), json!({"packages": packages}).to_string()).unwrap();
}

/// The build files are the same in both work trees, and the code of the package is not.
#[tokio::test]
async fn a_local_npm_package_of_one_work_tree_does_not_reach_another_one() {
    for address in ["file:dist/lib.tgz", "file:../lib", "http://localhost:8000/lib.tgz", "https://site.example/latest.tgz"] {
        for installed in [false, true] {
            let case = format!("{address}, installed before the start: {installed}");
            let bed = npm(address);
            let indexer = bed.indexer(None);
            npm_install(&bed.repo, "the checkout");
            indexer.build(&bed.repo, &[], None).await.unwrap();
            let tree = bed.tree("coder-1", "HEAD");
            if installed {
                npm_install(&tree, "coder-1");
            }
            indexer.start(&tree, None).await.unwrap();
            assert_eq!(held_file(&bed, &indexer, &tree, "lib", "lib.js").as_deref(), installed.then_some("// made by coder-1\n"), "{case}");
            assert_eq!(held_file(&bed, &indexer, &bed.repo, "lib", "lib.js").as_deref(), Some("// made by the checkout\n"), "{case}");
            assert_eq!(held_file(&bed, &indexer, &tree, "release", "lib.js").as_deref(), Some("// a release\n"), "the other packages stay without an install: {case}");
        }
    }
}

/// The graph program needs seconds for the names of all projects of a computer with many of them.
#[tokio::test]
async fn a_start_with_a_local_package_asks_the_graph_program_for_nothing_and_a_build_not_for_all_projects() {
    let bed = npm("file:dist/lib.tgz");
    let indexer = bed.indexer(None);
    npm_install(&bed.repo, "the checkout");
    indexer.build(&bed.repo, &[], None).await.unwrap();
    let tools = |from: usize| bed.calls().iter().skip(from).map(|call| call["tool"].as_str().unwrap_or_default().to_string()).collect::<Vec<_>>();
    let (tree, before) = (bed.tree("coder-1", "HEAD"), bed.calls().len());
    let (_, start) = indexer.start(&tree, None).await.unwrap();
    assert_eq!(start, Start { graph: Origin::Borrowed, libraries: Origin::Built });
    assert!(tools(before).is_empty(), "the start of a work tree: {:?}", tools(before));
    assert_eq!(held_file(&bed, &indexer, &tree, "release", "lib.js").as_deref(), Some("// a release\n"));

    let before = bed.calls().len();
    indexer.build(&bed.repo, &[], None).await.unwrap();
    let asked = tools(before);
    assert!(asked.contains(&"index_status".into()) && !asked.contains(&"list_projects".into()), "{asked:?}");
}

/// A person edits a release of the registry in `node_modules`, and no file of the project says it.
#[tokio::test]
async fn an_edited_package_of_one_work_tree_does_not_reach_another_one() {
    for edited_first in [false, true] {
        let bed = npm("file:dist/lib.tgz");
        let indexer = bed.indexer(None);
        let tree = bed.tree("coder-1", "HEAD");
        for folder in [&bed.repo, &tree] {
            npm_install(folder, "both");
            let installed = std::time::SystemTime::now() - Duration::from_secs(3600);
            let manifest = std::fs::File::options().write(true).open(folder.join("node_modules/release/package.json")).unwrap();
            manifest.set_modified(installed).unwrap();
            std::fs::File::options().write(true).open(folder.join("node_modules/release/lib.js")).unwrap().set_modified(installed).unwrap();
        }
        std::fs::write(tree.join("node_modules/release/lib.js"), "// edited\n").unwrap();
        let order = if edited_first { [&tree, &bed.repo] } else { [&bed.repo, &tree] };
        for folder in order {
            indexer.start(folder, None).await.unwrap();
        }
        for folder in order.into_iter().rev() {
            indexer.build(folder, &[], None).await.unwrap();
        }
        assert_eq!(held_file(&bed, &indexer, &tree, "release", "lib.js").as_deref(), Some("// edited\n"), "edited first: {edited_first}");
        assert_eq!(held_file(&bed, &indexer, &bed.repo, "release", "lib.js").as_deref(), Some("// a release\n"), "edited first: {edited_first}");
    }
}

/// The file with the list of libraries of a work tree.
fn list_of(indexer: &Indexer, tree: &Path) -> PathBuf {
    let files = std::fs::read_dir(indexer.layout().repos()).unwrap().map(|entry| entry.unwrap().path());
    let of = |file: &PathBuf| serde_json::from_str::<Value>(&std::fs::read_to_string(file).unwrap()).unwrap()["root"] == tree.to_str().unwrap();
    files.into_iter().find(of).unwrap()
}

/// Makes the list of `tree` one of an older scratchcrew, which names no rules and no library of one work tree.
/// `key` gives the key of its build files and providers from the key of now.
fn make_old(indexer: &Indexer, tree: &Path, key: fn(&str) -> Value) {
    let file = list_of(indexer, tree);
    let mut list: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    list.as_object_mut().unwrap().remove("rules");
    list["build_files"] = key(list["build_files"].as_str().unwrap());
    for library in list["libraries"].as_array_mut().unwrap() {
        library.as_object_mut().unwrap().remove("of_tree");
    }
    std::fs::write(&file, list.to_string()).unwrap();
}

/// A new work tree has no installed packages. So the first start builds the list of the checkout again and
/// takes over what the rules of now allow, also if it may run the build tool. An older scratchcrew has fewer
/// providers, so the key of its list differs although the build files are the same.
#[tokio::test]
async fn a_list_that_older_rules_made_is_built_again_and_not_taken_over() {
    let (local, release) = ("file:dist/lib.tgz", "https://registry.npmjs.org/lib/-/lib-1.0.0.tgz");
    let same: fn(&str) -> Value = |key| json!(key);
    let other_providers: fn(&str) -> Value = |key| json!(format!("{}-0123456789abcdef", key.split_once('-').unwrap().0));
    let other_files: fn(&str) -> Value = |key| json!(format!("0123456789abcdef-{}", key.split_once('-').unwrap().1));
    let no_key: fn(&str) -> Value = |_| Value::Null;
    for (address, with_build, key, libraries) in [
        (local, false, same, Origin::Built),
        (local, true, same, Origin::Built),
        (release, false, same, Origin::Borrowed),
        (release, true, same, Origin::Built),
        (local, false, other_providers, Origin::Built),
        (release, false, other_providers, Origin::Borrowed),
        (release, true, other_providers, Origin::Built),
        (release, false, other_files, Origin::Borrowed),
        (release, false, no_key, Origin::Borrowed),
    ] {
        let case = format!("{address}, with the build tool: {with_build}, key of the old list: {}", key("files-providers"));
        let bed = npm(address);
        let indexer = bed.indexer(None);
        npm_install(&bed.repo, "the checkout");
        indexer.build(&bed.repo, &[], None).await.unwrap();
        make_old(&indexer, &bed.repo, key);
        let is_local = address.starts_with("file:");
        for name in ["coder-1", "coder-2"] {
            let tree = bed.tree(name, "HEAD");
            let start = indexer.start(&tree, with_build.then_some(tree.as_path())).await.unwrap().1;
            // The second one takes over the list of the first one.
            assert_eq!(start.libraries, if name == "coder-1" { libraries } else { Origin::Borrowed }, "{case}, {name}");
            assert_eq!(held_file(&bed, &indexer, &tree, "release", "lib.js").as_deref(), Some("// a release\n"), "{case}, {name}");
            assert_eq!(held_file(&bed, &indexer, &tree, "lib", "lib.js").is_none(), is_local, "{case}, {name}");
        }
        assert_eq!(indexer.start(&bed.repo, None).await.unwrap().1.libraries, Origin::Kept, "{case}: the checkout has its new list");
        assert_eq!(held_file(&bed, &indexer, &bed.repo, "lib", "lib.js").as_deref(), Some("// made by the checkout\n"), "{case}");
    }
}

/// Many starts at the same time after an update of scratchcrew, with a list of the checkout that older rules
/// made. A start in the checkout itself and a build of its index hold the lock that the step for the old list
/// needs, so they can meet it in each order. Each start has an indexer of its own, as each worker is a process.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn starts_at_once_build_an_old_list_of_the_checkout_once_and_none_hangs() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Also {
        Nothing,
        StartInCheckout,
        BuildOfCheckout,
    }
    for also in [Also::Nothing, Also::StartInCheckout, Also::BuildOfCheckout].repeat(3) {
        let bed = Bed::new();
        let first = bed.indexer(None);
        first.build(&bed.repo, &[], None).await.unwrap();
        make_old(&first, &bed.repo, |key| json!(key));
        // The provider takes a while, so that all starts wait at the same place.
        let program = std::fs::read_to_string(bed.providers.0.join("x")).unwrap();
        bed.providers.program("x", &program.replace("list) echo", "list) sleep 0.3; echo"));
        let lists = bed.provider_calls("list");
        let mut starts = Vec::new();
        for tree in (1..=6).map(|n| bed.tree(&format!("coder-{n}"), "HEAD")).chain((also == Also::StartInCheckout).then(|| bed.repo.clone())) {
            let indexer = bed.indexer(None);
            starts.push(tokio::spawn(async move { indexer.start(&tree, None).await.map(|(catalog, start)| (catalog.libraries.len(), start.libraries)) }));
        }
        let build = (also == Also::BuildOfCheckout).then(|| {
            let (indexer, repo) = (bed.indexer(None), bed.repo.clone());
            tokio::spawn(async move { indexer.build(&repo, &[], None).await.map(drop) })
        });
        let all = async {
            let mut found = Vec::new();
            for start in starts {
                found.push(start.await.unwrap().unwrap());
            }
            if let Some(build) = build {
                build.await.unwrap().unwrap();
            }
            found
        };
        let found = tokio::time::timeout(Duration::from_secs(60), all).await.unwrap_or_else(|_| panic!("a start hangs, {also:?}"));
        assert!(found.iter().all(|(libraries, _)| *libraries == 2), "{also:?}: {found:?}");
        let made = bed.provider_calls("list") - lists;
        match also {
            Also::Nothing => assert_eq!((made, found.iter().filter(|(_, from)| *from == Origin::Borrowed).count()), (1, 6), "{found:?}"),
            Also::StartInCheckout => assert_eq!(made, 1, "{found:?}"),
            // The build that the user asked for makes a list in any case.
            Also::BuildOfCheckout => assert!((1..=2).contains(&made), "{made}: {found:?}"),
        }
        assert_eq!(first.start(&bed.repo, None).await.unwrap().1.libraries, Origin::Kept, "{also:?}: the checkout has a list of now: {found:?}");
    }
}

/// A provider whose list holds a library for each line `use NAME` of the code, and one that is made from
/// the file `fixes/a.patch` where it exists.
fn code_names() -> Bed {
    let bed = Bed::new();
    let library = bed.cache.0.join("shared/fixtures/one");
    let script = r#"#!/bin/sh
echo "$1" >> LOG
names() { sed -n 's/^use //p' "$2"/src/* | sort -u; }
case "$1" in
build-files) echo deps.x ;;
uses) [ -e "$2/no-uses" ] && exit 1; names "$@" ;;
list)
    for name in $(names "$@"); do echo "{\"ecosystem\":\"x\",\"name\":\"$name\",\"version\":\"1\",\"direct\":true,\"source\":\"LIB\"}"; done
    [ -e "$2/fixes/a.patch" ] || exit 0
    echo "{\"ecosystem\":\"x\",\"name\":\"patched\",\"version\":\"$(cat "$2/fixes/a.patch")\",\"direct\":true,\"source\":\"LIB\",\"inputs\":[\"fixes/a.patch\"]}" ;;
esac
"#;
    bed.providers.program("x", &script.replace("LOG", &bed.providers.0.join("calls").display().to_string()).replace("LIB", &library.display().to_string()));
    bed
}

fn projects(catalog: &Catalog) -> Vec<&str> {
    catalog.libraries.iter().filter_map(|entry| entry.project.as_deref()).collect()
}

/// The code of a work tree can use a library of the system that no build file names.
#[tokio::test]
async fn a_list_is_taken_over_only_by_code_that_uses_nothing_more() {
    let bed = code_names();
    let indexer = bed.indexer(None);
    std::fs::write(bed.repo.join("src/b.x"), "use bz\nuse zip\n").unwrap();
    assert_eq!(projects(&indexer.build(&bed.repo, &[], None).await.unwrap()), ["lib-x-bz-1", "lib-x-zip-1"]);
    for (name, code, libraries, expected) in [
        ("less", "use bz\n", Origin::Borrowed, &["lib-x-bz-1", "lib-x-zip-1"][..]),
        ("more", "use bz\nuse png\n", Origin::Built, &["lib-x-bz-1", "lib-x-png-1", "lib-x-zip-1"]),
        ("other", "use png\n", Origin::Borrowed, &["lib-x-bz-1", "lib-x-png-1", "lib-x-zip-1"]),
    ] {
        let tree = bed.tree(name, "HEAD");
        std::fs::write(tree.join("src/b.x"), code).unwrap();
        let (catalog, start) = indexer.start(&tree, None).await.unwrap();
        let mut found = projects(&catalog);
        found.sort_unstable();
        assert_eq!((start.libraries, found.as_slice()), (libraries, expected), "{name}");
        assert!(!indexer.is_outdated(&tree).await, "{name}");
    }
    let tree = bed.tree("unknown", "HEAD");
    std::fs::write(tree.join("no-uses"), "").unwrap();
    assert_eq!(indexer.start(&tree, None).await.unwrap().1.libraries, Origin::Built, "a provider that failed says nothing about the code");
    assert!(!indexer.is_outdated(&tree).await, "and does not make each command build the index");
}

/// A change of the code or of a patch changes the list, and neither is a build file.
#[tokio::test]
async fn a_change_that_is_in_no_build_file_builds_the_list_again() {
    let bed = code_names();
    let indexer = bed.indexer(None);
    let file = |path: &str, text: &str| {
        std::fs::create_dir_all(bed.repo.join(path).parent().unwrap()).unwrap();
        std::fs::write(bed.repo.join(path), text).unwrap();
    };
    file("src/b.x", "use bz\n");
    file("fixes/a.patch", "10");
    indexer.build(&bed.repo, &[], None).await.unwrap();
    let patterns = indexer.build_file_patterns(&bed.repo).await;
    for (path, text, expected) in [
        ("src/a.x", "class Config {}\n// more\n", None),
        ("fixes/other.patch", "3", None),
        ("fixes/a.patch", "200", Some(vec!["lib-x-bz-1", "lib-x-patched-200"])),
        ("src/a.x", "use png\n", Some(vec!["lib-x-bz-1", "lib-x-patched-200", "lib-x-png-1"])),
    ] {
        file(path, text);
        let built = indexer.after_change(&bed.repo, &patterns, &[path.into()]).await.map(Result::unwrap);
        assert_eq!(built.as_ref().map(projects), expected, "{path}: {text}");
    }
    // The list of a patch belongs to its work tree, and a start there does not keep an old one.
    git(&bed.repo, &["add", "-A"]);
    git(&bed.repo, &["commit", "--quiet", "-m", "patch"]);
    let tree = bed.tree("coder-1", "HEAD");
    assert_eq!(indexer.start(&tree, None).await.unwrap().1.libraries, Origin::Built);
    assert_eq!(indexer.start(&tree, None).await.unwrap().1.libraries, Origin::Kept);
    std::fs::write(tree.join("fixes/a.patch"), "3000").unwrap();
    let (catalog, start) = indexer.start(&tree, None).await.unwrap();
    assert!(start.libraries == Origin::Built && projects(&catalog).contains(&"lib-x-patched-3000"), "{:?}", projects(&catalog));
}
