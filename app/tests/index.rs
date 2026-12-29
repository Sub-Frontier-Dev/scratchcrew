//! The code index: the core with a made-up provider and graph tool, and each real
//! provider on small made-up projects. Needs python3.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use scratchcrew_base::paths::random_hex;
use scratchcrew_index::index::Indexer;
use scratchcrew_index::index::source::Source;
use scratchcrew_testing::Folder;
use serde_json::{Value, json};

/// The sentences of a catalog, as the project ships them.
fn texts() -> scratchcrew_base::prompts::Parts {
    scratchcrew_base::prompts::Parts::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../worker"), scratchcrew_index::index::Catalog::TEXTS).unwrap()
}

/// The folders of an index test.
trait IndexFolders {
    /// A new folder of an index test.
    fn empty() -> Folder;
    /// The folders of an index test: a repository, a library in the cache, the graph program, the
    /// providers and the cache.
    fn with_library() -> (Folder, Folder, Folder, Folder, Folder);
    /// A folder in the shared folder of the cache `cache`, where a provider for workers keeps
    /// what it downloads. A copy takes a library from there, not from the /tmp of the computer,
    /// which no worker sees.
    fn within(cache: &Folder) -> Folder;
}

impl IndexFolders for Folder {
    fn empty() -> Folder {
        // These tests use a fake graph program and are not about its memory limit. With a limit,
        // scratchcrew would look for the daemon of the real program and refuse a job beside it.
        // SAFETY: every test sets the same value, and no test reads it in another thread before.
        unsafe { std::env::set_var("SCRATCHCREW_INDEX_MEMORY_MB", "0") };
        Folder::new("scratchcrew-index")
    }

    fn with_library() -> (Folder, Folder, Folder, Folder, Folder) {
        let (repo, graph, providers, cache) = (Folder::empty(), Folder::empty(), Folder::empty(), Folder::empty());
        let library = Folder::within(&cache);
        (repo, library, graph, providers, cache)
    }

    fn within(cache: &Folder) -> Folder {
        let path = cache.0.join("shared/fixtures").join(random_hex(8));
        std::fs::create_dir_all(&path).unwrap();
        Folder(path)
    }
}

/// A stand-in for codebase-memory-mcp that remembers what it was asked. Like version 0.13.0, a
/// tool that reads a graph answers in JSON only when it is asked to, and else in text for people.
const GRAPH: &str = include_str!("data/graph.py");

fn calls(graph: &Folder) -> Vec<Value> {
    std::fs::read_to_string(graph.0.join("calls")).unwrap_or_default().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn indexed(graph: &Folder) -> Vec<String> {
    calls(graph).iter().filter(|c| c["tool"] == "index_repository").filter_map(|c| c["name"].as_str().map(String::from)).collect()
}

/// Builds of one work tree at the same time each add their library to its list. None drops what
/// another added: neither a library that the build names but takes only on request, nor one from
/// a package registry.
/// The indexer of a test: the graph program of the test, its cache, and the providers of one
/// folder or none. A test names only what it needs more.
fn indexer_of(graph: &Folder, cache: &Folder, providers: Option<&Folder>) -> Indexer {
    Indexer {
        providers: providers.map(|folder| scratchcrew_index::index::provider::Providers { built_in: Vec::new(), folders: vec![folder.0.clone()] }).unwrap_or_default(),
        ..Indexer::plain(graph.program("graph", GRAPH), cache.0.clone())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn builds_of_one_work_tree_at_once_keep_the_libraries_of_each_other() {
    let (repo, library, graph, providers, cache) = Folder::with_library();
    std::fs::create_dir(repo.0.join(".git")).unwrap();
    library.file("a.x", "fn a()");
    let source = library.0.display();
    let named = ["one", "two"].map(|n| format!(r#"{{"ecosystem":"x","name":"{n}","version":"1","direct":false,"source":"{source}"}}"#));
    // Each call of the provider waits a little, so that the builds overlap.
    providers.program(
        "x",
        &format!(
            "#!/bin/sh\nsleep 0.3\nif [ \"$1\" = resolve ]; then\necho '{{\"ecosystem\":\"x\",\"name\":\"'\"$3\"'\",\"version\":\"1\",\"source\":\"{source}\"}}'\nexit 0\nfi\ncat <<'END'\n{}\nEND\n",
            named.join("\n")
        ),
    );
    let indexer = Arc::new(indexer_of(&graph, &cache, Some(&providers)));
    let wanted = ["one", "two", "far", "near", "other"];
    let builds = wanted.map(|name| {
        let (indexer, tree) = (indexer.clone(), repo.0.clone());
        tokio::spawn(async move { indexer.build(&tree, &[name.to_string()], None).await.map(|_| ()) })
    });
    for build in builds {
        build.await.unwrap().unwrap();
    }
    let catalog = indexer.catalog(&repo.0).unwrap();
    let projects: Vec<&str> = catalog.libraries.iter().filter_map(|e| e.project.as_deref()).collect();
    for name in wanted {
        assert!(projects.contains(&format!("lib-x-{name}-1").as_str()), "{name} is missing: {projects:?}");
    }
}

/// A name that several registries know, such as "qc", comes only from the provider that the
/// caller names, also in a repository that names no library yet, where all providers answer.
#[tokio::test]
async fn a_named_provider_alone_answers_for_a_library_from_its_registry() {
    let (repo, library, graph, providers, cache) = Folder::with_library();
    std::fs::create_dir(repo.0.join(".git")).unwrap();
    library.file("a.x", "fn a()");
    for name in ["x", "y"] {
        let answer = format!(r#"{{"ecosystem":"{name}","name":"'"$3"'","version":"1","source":"{}"}}"#, library.0.display());
        providers.program(name, &format!("#!/bin/sh\nif [ \"$1\" = resolve ]; then echo '{answer}'; fi\nexit 0\n"));
    }
    let indexer = Arc::new(indexer_of(&graph, &cache, Some(&providers)));
    let projects = |catalog: &scratchcrew_index::index::Catalog| catalog.libraries.iter().filter_map(|e| e.project.clone()).collect::<Vec<_>>();
    let one = indexer.build_from(&repo.0, &["qc".to_string()], Some("x"), None).await.unwrap();
    assert_eq!(projects(&one), ["lib-x-qc-1"]);
    let error = indexer.build_from(&repo.0, &["qc".to_string()], Some("z"), None).await.unwrap_err();
    assert!(format!("{error:#}").contains("no provider is named z"), "{error:#}");
    let mut all = projects(&indexer.build(&repo.0, &["qa".to_string()], None).await.unwrap());
    all.sort();
    assert_eq!(all, ["lib-x-qa-1", "lib-x-qc-1", "lib-y-qa-1"], "without a name every provider answers here");
}

/// The list of a build names a library with the version that its registry has too, but this computer
/// has no sources of it.
#[tokio::test]
async fn a_library_of_the_build_without_sources_comes_from_its_registry_in_the_same_version() {
    let (repo, library, graph, providers, cache) = Folder::with_library();
    std::fs::create_dir(repo.0.join(".git")).unwrap();
    library.file("a.x", "fn a()");
    let list = [r#""name":"named","direct":true,"missing":"not installed""#, r#""name":"used","direct":false,"missing":"not installed""#, r#""name":"silent","direct":true"#]
        .map(|fields| format!(r#"{{"ecosystem":"x","version":"1",{fields}}}"#));
    let answer = format!(r#"{{"ecosystem":"x","name":"'"$3"'","version":"1","source":"{}"}}"#, library.0.display());
    providers.program("x", &format!("#!/bin/sh\nif [ \"$1\" = resolve ]; then echo '{answer}'; exit 0; fi\ncat <<'END'\n{}\nEND\n", list.join("\n")));
    let indexer = Arc::new(indexer_of(&graph, &cache, Some(&providers)));
    for name in ["named", "used", "silent"] {
        let text = indexer.build(&repo.0, &[name.into()], None).await.unwrap().text(&texts());
        assert!(text.contains(&format!("Library \"{name}\": lib-x-{name}-1 (from its package registry)")), "{text}");
        assert!(indexed(&graph).contains(&format!("lib-x-{name}-1")));
        assert!(!text.contains(&format!("Not indexed: {name}")), "{text}");
    }
    let later = indexer.build(&repo.0, &[], None).await.unwrap().text(&texts());
    assert!(later.contains("lib-x-named-1") && !later.contains("Not indexed") && !later.contains("not indexed yet"), "{later}");
}

#[tokio::test]
async fn libraries_of_any_provider_are_copied_and_indexed() {
    let (repo, library, graph, providers, cache) = Folder::with_library();
    std::fs::create_dir(repo.0.join(".git")).unwrap();
    // A folder that the graph tool would leave out, a binary file and a link to the outside.
    library.file("src/env/mod.x", "fn read()");
    library.file("src/blob.x", "ab\0cd");
    library.file("src/notes.other", "not wanted");
    library.file("tests/t.x", "excluded");
    let secret = repo.file("secret.x", "private");
    std::os::unix::fs::symlink(&secret, library.0.join("src/link.x")).unwrap();
    let archive = library.0.join("packed.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
    zip.start_file("pkg/Thing.x", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(b"class Thing").unwrap();
    zip.finish().unwrap();
    let lines = [
        format!(r#"{{"ecosystem":"x","name":"folder","version":"1.0","direct":true,"source":"{}","include":[".x"],"exclude":["tests"]}}"#, library.0.display()),
        format!(r#"{{"ecosystem":"x","name":"org.packed","version":"2","direct":true,"source":"{}"}}"#, archive.display()),
        r#"{"ecosystem":"x","name":"made","version":"3","direct":true,"fetch":"key-7"}"#.to_string(),
        r#"{"ecosystem":"x","name":"later","version":"4","direct":false,"fetch":"key-8"}"#.to_string(),
        r#"{"ecosystem":"x","name":"std","version":"9","standard":true,"missing":"install it"}"#.to_string(),
        r#"{"ecosystem":"x","name":"org.sig","version":"6-signatures","fetch":"key-9","signatures":true}"#.to_string(),
    ];
    // The registry of this provider has "extra" and the sources of "org.sig".
    let registry = [
        format!(r#"extra) echo '{{"ecosystem":"x","name":"extra","version":"5","source":"{}","include":[".x"]}}' ;;"#, library.0.display()),
        format!(r#"org:sig) echo '{{"ecosystem":"x","name":"org.sig","version":"6","source":"{}"}}' ;;"#, archive.display()),
        "*) echo \"no $3 in the registry\" >&2; exit 1 ;;".to_string(),
    ];
    providers.program(
        "x",
        &format!(
            "#!/bin/sh\nif [ \"$1\" = fetch ]; then echo \"fn made from $2\" > \"$3/made.x\"; exit 0; fi\nif [ \"$1\" = resolve ]; then\necho \"$*\" >> {0}/resolved\ncase \"$3\" in\n{1}\nesac\nexit 0\nfi\necho \"build=${{SCRATCHCREW_BUILD_IN:-no}}\" >> {0}/env\ncat <<'END'\n{2}\nEND\n",
            graph.0.display(),
            registry.join("\n"),
            lines.join("\n")
        ),
    );
    providers.program("broken", "#!/bin/sh\necho 'it is broken' >&2\nexit 3\n");
    let indexer = Arc::new(indexer_of(&graph, &cache, Some(&providers)));

    let catalog = indexer.build(&repo.0, &[], None).await.unwrap();
    let mut names = indexed(&graph);
    names.sort();
    assert_eq!(names, ["lib-x-folder-1.0", "lib-x-made-3", "lib-x-org.packed-2"]);
    let copy = cache.0.join("lib/lib-x-folder-1.0");
    assert!(copy.join("src/env/mod.x").is_file());
    for left_out in ["src/blob.x", "src/notes.other", "tests/t.x", "src/link.x"] {
        assert!(!copy.join(left_out).exists(), "{left_out}");
    }
    let keep = std::fs::read_to_string(copy.join(".cbmignore")).unwrap();
    assert!(keep.contains("!env/\n") && keep.contains("!src/\n"), "{keep}");
    assert_eq!(std::fs::read_to_string(cache.0.join("lib/lib-x-org.packed-2/pkg/Thing.x")).unwrap(), "class Thing");
    assert_eq!(std::fs::read_to_string(cache.0.join("lib/lib-x-made-3/made.x")).unwrap(), "fn made from key-7\n");
    let text = catalog.text(&texts());
    assert!(text.contains("lib-x-folder-1.0") && text.contains("Not indexed: std 9 (install it)"), "{text}");
    assert!(text.contains("2 libraries that other libraries use") && text.contains("it is broken"), "{text}");

    // Nothing is built twice, and one more library can be asked for by name.
    indexer.build(&repo.0, &[], None).await.unwrap();
    assert_eq!(indexed(&graph).len(), 3);
    let catalog = indexer.build(&repo.0, &["later".into()], Some(&repo.0)).await.unwrap();
    assert_eq!(indexed(&graph).last().unwrap(), "lib-x-later-4");
    assert!(catalog.libraries.iter().any(|e| e.project.as_deref() == Some("lib-x-later-4")));
    // The last part of a long name is enough, and an unknown name is an error.
    indexer.build(&repo.0, &["packed".into()], None).await.unwrap();
    assert_eq!(indexed(&graph).last().unwrap(), "lib-x-org.packed-2");
    let error = indexer.build(&repo.0, &["nothing".into()], None).await.unwrap_err();
    assert!(
        format!("{error:#}").starts_with("no package registry gives the library \"nothing\": provider x: no nothing in the registry"),
        "the answer of the registry first: {error:#}"
    );
    // A library that the build does not use comes from the registry of its provider, and
    // stays in the list.
    let catalog = indexer.build(&repo.0, &["extra 5".into()], None).await.unwrap();
    assert_eq!(indexed(&graph).last().unwrap(), "lib-x-extra-5");
    assert!(catalog.text(&texts()).contains("Library \"extra 5\": lib-x-extra-5 (from its package registry)"), "{}", catalog.text(&texts()));
    let asked = std::fs::read_to_string(graph.0.join("resolved")).unwrap();
    assert_eq!(asked.lines().last().unwrap(), format!("resolve {} extra 5", repo.0.display()));
    let catalog = indexer.build(&repo.0, &[], None).await.unwrap();
    assert!(catalog.libraries.iter().any(|e| e.project.as_deref() == Some("lib-x-extra-5") && e.resolved));
    // A library with only signatures gets its sources from the registry.
    let catalog = indexer.build(&repo.0, &["org:sig".into()], None).await.unwrap();
    assert!(catalog.text(&texts()).contains("Library \"org:sig\": lib-x-org.sig-6 (from its package registry)\n"), "{}", catalog.text(&texts()));
    // A provider may run a build tool only when the caller names a folder for it.
    let seen = std::fs::read_to_string(graph.0.join("env")).unwrap();
    assert_eq!(seen.lines().filter(|l| *l != "build=no").collect::<Vec<_>>(), [format!("build={}", repo.0.display())]);
    // In the sandbox of a worker only the providers run, and no graph is made.
    let graphs = indexed(&graph).len();
    let said = indexer.resolve(&repo.0, Some(&repo.0)).await;
    assert!(said.contains("call the code_index tool"), "{said}");
    assert_eq!(indexed(&graph).len(), graphs);
}

/// Nothing in the build files names the content of a library of one work tree, so its version stays when its
/// files change.
#[tokio::test]
async fn a_library_of_one_work_tree_is_indexed_again_when_one_of_its_files_changes() {
    let (repo, library, graph, providers, cache) = Folder::with_library();
    std::fs::create_dir(repo.0.join(".git")).unwrap();
    let file = library.file("src/deep/a.x", "one");
    let line = |name: &str, more: &str| format!(r#"{{"ecosystem":"x","name":"{name}","version":"1#ab","direct":true,"source":"{}","include":[".x"]{more}}}"#, library.0.display());
    let lines = [line("own", r#","of_tree":true"#), line("part", r#","of_tree":true,"parts":["src"]"#), line("same", "")];
    providers.program("x", &format!("#!/bin/sh\n[ \"$1\" = list ] && cat <<'END'\n{}\nEND\nexit 0\n", lines.join("\n")));
    let indexer = Arc::new(indexer_of(&graph, &cache, Some(&providers)));
    let build = async || {
        let before = indexed(&graph).len();
        indexer.build(&repo.0, &[], None).await.unwrap();
        let mut names = indexed(&graph).split_off(before);
        names.sort();
        names
    };
    assert_eq!(build().await.len(), 3);
    assert_eq!(build().await, [""; 0], "nothing changed");
    let written = std::fs::metadata(&file).unwrap().modified().unwrap();
    let changes: [(&str, &dyn Fn()); 5] = [
        ("other content", &|| std::fs::write(&file, "other").unwrap()),
        ("the same size and time", &|| {
            std::fs::write(&file, "OTHER").unwrap();
            std::fs::File::options().write(true).open(&file).unwrap().set_modified(written).unwrap();
        }),
        ("a new file", &|| drop(library.file("src/deep/b.x", "two"))),
        ("a file less", &|| std::fs::remove_file(library.0.join("src/deep/b.x")).unwrap()),
        ("another name", &|| std::fs::rename(&file, library.0.join("src/deep/c.x")).unwrap()),
    ];
    for (why, change) in changes {
        change();
        let names = build().await;
        assert!(names.len() == 2 && names[0].starts_with("lib-x-own") && names[1].starts_with("lib-x-part"), "{why}: {names:?}");
    }
    let copy = cache.0.join("lib").join(indexed(&graph).iter().find(|name| name.starts_with("lib-x-own")).unwrap());
    assert_eq!(std::fs::read_to_string(copy.join("src/deep/c.x")).unwrap(), "OTHER");
    library.file("src/deep/notes.other", "not wanted");
    assert_eq!(build().await, [""; 0], "a file that the index does not hold");
}

#[tokio::test]
async fn a_name_of_a_library_that_is_not_indexed_brings_that_library_into_the_index() {
    let (repo, library, graph, providers, cache) = Folder::with_library();
    std::fs::create_dir(repo.0.join(".git")).unwrap();
    let archive = library.0.join("deep.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
    zip.start_file("pkg/Deep.x", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(b"class Deep").unwrap();
    zip.finish().unwrap();
    let line = format!(r#"{{"ecosystem":"x","name":"deep","version":"1","direct":false,"source":"{}"}}"#, archive.display());
    providers.program("x", &format!("#!/bin/sh\ncat <<'END'\n{line}\nEND\n"));
    let indexer = Arc::new(indexer_of(&graph, &cache, Some(&providers)));
    indexer.build(&repo.0, &[], None).await.unwrap();
    assert!(indexed(&graph).iter().all(|name| name != "lib-x-deep-1"));

    let said = indexer.find(&repo.0, &["Deep".into(), "Absent".into()]).await.unwrap();
    assert!(said.contains("\"Deep\" is defined here") && said.contains("pkg.Deep (Class) in lib-x-deep-1: pkg/Deep.x"), "{said}");
    assert!(said.contains("no project of the index defines a type \"Absent\""), "{said}");
    assert!(indexed(&graph).iter().any(|name| name == "lib-x-deep-1"));
}

#[tokio::test]
async fn a_lookup_of_a_name_in_a_library_that_is_not_indexed_indexes_that_library_first() {
    let (repo, library, graph, providers, cache) = Folder::with_library();
    std::fs::create_dir(repo.0.join(".git")).unwrap();
    let archive = library.0.join("deep.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
    zip.start_file("pkg/Deep.x", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(b"class Deep").unwrap();
    zip.finish().unwrap();
    // A library that other libraries use, so the first index leaves it out.
    let line = format!(r#"{{"ecosystem":"x","name":"deep","version":"1","direct":false,"source":"{}"}}"#, archive.display());
    providers.program("x", &format!("#!/bin/sh\ncat <<'END'\n{line}\nEND\n"));
    let indexer = Arc::new(indexer_of(&graph, &cache, Some(&providers)));
    let catalog = indexer.build(&repo.0, &[], None).await.unwrap();
    assert!(indexed(&graph).iter().all(|name| name != "lib-x-deep-1"));

    let said = indexer.lookup(std::slice::from_ref(&catalog), None, "Deep").await.unwrap();
    assert!(said.contains("pkg.Deep") && said.contains("indexed the library lib-x-deep-1 for this name"), "{said}");
    assert!(indexed(&graph).iter().any(|name| name == "lib-x-deep-1"));
    // A name that no library of the build holds indexes nothing more.
    let said = indexer.lookup(std::slice::from_ref(&catalog), None, "Absent").await.unwrap();
    assert!(said.contains("no definition"), "{said}");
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
        let (repo, library, graph, providers, cache) = Folder::with_library();
        std::fs::create_dir(repo.0.join(".git")).unwrap();
        library.file("core/Core.x", "class Core");
        let archive = library.0.join("deep.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        zip.start_file("pkg/Deep.x", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"class Deep").unwrap();
        zip.finish().unwrap();
        let line = |name: &str, direct: bool, source: &Path| json!({"ecosystem": "x", "name": name, "version": "1", "direct": direct, "source": source});
        let list = [line("core", true, &library.0.join("core")), line("deep", false, &archive), line("other", false, &library.0.join("core"))];
        providers.program("x", &format!("#!/bin/sh\n[ $1 = list ] && cat <<'END'\n{}\nEND\nexit 0\n", list.map(|line| line.to_string()).join("\n")));
        let group = json!({"qn_prefix": "lib-x-core-1.a", "file": "a/TestDeep.x", "rows": [["TestDeep", "Class", "1-2", 0, 0], ["deep", "Method", "2-2", 0, 0]]});
        graph.file("answers/search_graph-lib-x-core-1", &json!({"cols": ["name", "label", "lines", "in", "out"], "groups": [group], "total": 1}).to_string());
        let indexer = Arc::new(indexer_of(&graph, &cache, Some(&providers)));
        indexer.build(&repo.0, &[], None).await.unwrap();

        let home = scratchcrew_index::index::git_home(&repo.0).unwrap();
        let said = indexer.lookup_in(Some(&repo.0), &home, name, &texts()).await.unwrap();
        assert!(said.lines().nth(1).unwrap().contains(first), "{name}: {said}");
        assert!(said.contains("TestDeep"), "{name}: the other names stay in the answer: {said}");
        assert_eq!(indexed(&graph).contains(&"lib-x-deep-1".to_string()), is_indexed, "{name}");
        assert!(!indexed(&graph).contains(&"lib-x-other-1".to_string()), "{name}: only the library that has the name");
        let left = if is_indexed { 1 } else { 2 };
        assert!(said.lines().last().unwrap().starts_with(&format!("{left} libraries of the build are not in the index yet")), "{name}: {said}");
    }
}

#[tokio::test]
async fn related_libraries_new_libraries_and_one_lookup_for_all_projects() {
    let ((repo, library, graph, providers, cache), linked) = (Folder::with_library(), Folder::empty());
    repo.file("build.x", "uses core");
    git(&repo.0, &["init", "--quiet", "--initial-branch", "main"]);
    git(&repo.0, &["add", "--all"]);
    git(&repo.0, &["commit", "--quiet", "-m", "one"]);
    library.file("a/Core.x", "class Core");
    let line = |name: &str, near: &str| {
        format!(
            r#"{{"ecosystem":"x","name":"{name}","version":"1","direct":{},"source":"{}","import":"import {{folder}}.{{name}};","near":"{near}"}}"#,
            near.is_empty(),
            library.0.display()
        )
    };
    let (list, related) = (providers.0.join("list.txt"), providers.0.join("related.txt"));
    std::fs::write(&list, line("core", "") + "\n").unwrap();
    std::fs::write(&related, [line("core-deployment", "core"), line("core-spi", "core"), line("core", "core")].join("\n")).unwrap();
    providers.program(
        "x",
        &format!("#!/bin/sh\ncase \"$1\" in\nlist) cat {};;\nrelated) cat {};;\nbuild-files) printf 'build.x\\n*.lock\\nbad/path\\n';;\nesac\n", list.display(), related.display()),
    );
    let indexer = Arc::new(indexer_of(&graph, &cache, Some(&providers)));
    let catalog = indexer.build(&repo.0, &[], None).await.unwrap();
    assert!(catalog.fresh.is_empty(), "the first index has no new libraries: {:?}", catalog.fresh);
    assert!(catalog.related.is_empty() && !catalog.text(&texts()).contains("related libraries"));

    // The job indexes the related libraries that are not in the list yet.
    let said = indexer.index_related(&repo.0).await.unwrap();
    assert_eq!(said, "Related library projects: lib-x-core-deployment-1, lib-x-core-spi-1\n");
    let catalog = indexer.catalog(&repo.0).unwrap();
    let text = catalog.text(&texts());
    assert!(text.contains("Projects of related libraries (other modules of your libraries, and the libraries that they use): lib-x-core-deployment-1, lib-x-core-spi-1"), "{text}");
    assert!(text.contains("call code_lookup with the name"), "{text}");
    let home = scratchcrew_index::index::git_home(&repo.0).unwrap();
    assert!(indexer.projects_of(&home).contains("lib-x-core-spi-1"), "a worker may read the related projects");

    // One lookup searches all projects, in any case, and gives the import line.
    let answers = graph.0.join("answers");
    std::fs::create_dir_all(&answers).unwrap();
    let group = json!({"qn_prefix": "lib-x-core-deployment-1.a.deploy", "file": "a/deploy/CoreProcessor.x", "rows": [["CoreProcessor", "Class", "1-2", 0, 0], ["coreProcessorHelper", "Method", "3-4", 0, 0]]});
    let found = json!({"cols": ["name", "label", "lines", "in", "out"], "groups": [group], "total": 2});
    std::fs::write(answers.join("search_graph-lib-x-core-deployment-1"), found.to_string()).unwrap();
    std::fs::write(answers.join("search_code-lib-x-core-1"), r#"{"files":["a/Core.x"]}"#).unwrap();
    let catalogs = indexer.lookup_catalogs(Some(&repo.0), &home);
    let found = indexer.lookup(&catalogs, Some(&home), "@a.deploy.coreprocessor").await.unwrap();
    assert!(found.contains("a.deploy.CoreProcessor (Class) in lib-x-core-deployment-1: a/deploy/CoreProcessor.x\n    import a.deploy.CoreProcessor;"), "{found}");
    assert!(found.find("CoreProcessor (Class)") < found.find("coreProcessorHelper"), "the same name first: {found}");
    let asked = calls(&graph).into_iter().rfind(|c| c["tool"] == "search_graph").unwrap();
    assert_eq!(asked["name_pattern"], "[cC][oO][rR][eE][pP][rR][oO][cC][eE][sS][sS][oO][rR]");
    let found = indexer.lookup(&catalogs, Some(&home), "Absent").await.unwrap();
    assert!(found.contains("These files hold the text") && found.contains("lib-x-core-1: a/Core.x"), "{found}");

    // A library that the build gets later is new, in this work tree and in a new one.
    std::fs::write(&list, line("core", "") + "\n" + &line("extra", "") + "\n").unwrap();
    let catalog = indexer.build(&repo.0, &[], None).await.unwrap();
    assert_eq!(catalog.fresh, ["lib-x-extra-1"]);
    assert!(
        catalog.text(&texts()).contains("New library projects since the last index: lib-x-extra-1. Look up their API there before you use them."),
        "{}",
        catalog.text(&texts())
    );
    assert!(indexer.build(&repo.0, &[], None).await.unwrap().fresh.is_empty(), "only once in the same work tree");
    std::fs::remove_dir(&linked.0).unwrap();
    git(&repo.0, &["worktree", "add", "--quiet", "--detach", &linked.0.to_string_lossy()]);
    let catalog = indexer.build(&linked.0, &[], None).await.unwrap();
    assert_eq!(catalog.fresh, ["lib-x-extra-1"], "the next worker learns of it too");

    // Only a change of a build file builds the index again.
    let patterns = indexer.build_file_patterns(&repo.0).await;
    assert_eq!(patterns, ["*.lock", "build.x"].map(scratchcrew_index::index::provider::BuildFiles::named));
    assert!(indexer.after_change(&repo.0, &patterns, &["src/main.x".into()]).await.is_none());
    assert!(matches!(indexer.after_change(&repo.0, &patterns, &["sub/Cargo.lock".into()]).await, Some(Ok(_))));
}

#[tokio::test]
async fn a_lookup_indexes_the_folder_of_a_partly_indexed_source_that_holds_the_name() {
    let (work, remote, graph, cache) = (Folder::empty(), Folder::empty(), Folder::empty(), Folder::empty());
    work.file("core/Main.cs", "class Main {}");
    work.file("extra/tools/Helper.cs", "class Helper {}");
    work.file("extra/tools/Use.cs", "class Use { Helper h; }");
    git(&work.0, &["init", "--quiet", "--initial-branch", "main"]);
    git(&work.0, &["add", "--all"]);
    git(&work.0, &["commit", "--quiet", "-m", "one"]);
    git(&work.0, &["tag", "-a", "v1", "-m", "first"]);
    git(&remote.0, &["clone", "--quiet", "--bare", &work.0.to_string_lossy(), "r.git"]);
    let url = format!("file://{}", remote.0.join("r.git").display());
    let indexer = Arc::new(indexer_of(&graph, &cache, None));
    let whole = Source { url, place: "example.org/team/tool".into(), reference: Some("v1".into()), pins: Vec::new(), path: None };
    let core = scratchcrew_index::index::source::with_path(whole, Some("core")).unwrap();
    indexer.index_source(&core).await.unwrap();
    assert!(cache.0.join("src/src-example.org-team-tool-v1.clone/extra/tools/Helper.cs").is_file(), "the clone stays");

    let (note, project) = indexer.fill("Helper", &indexer.sources()).await.expect("a folder to index").expect("indexed");
    assert_eq!(project, "src-example.org-team-tool-v1-extra");
    assert!(note.contains("folder extra") && note.contains("extra/tools/Helper.cs"), "{note}");
    assert_eq!(indexed(&graph), ["src-example.org-team-tool-v1-core", "src-example.org-team-tool-v1-extra"]);
    let projects: Vec<String> = indexer.sources().into_iter().map(|s| s.project).collect();
    assert_eq!(projects, ["src-example.org-team-tool-v1-core", "src-example.org-team-tool-v1-extra"]);
    // A name that the indexed folders hold, or that no file holds, indexes nothing more.
    assert!(indexer.fill("Helper", &indexer.sources()).await.is_none());
    assert!(indexer.fill("Nowhere", &indexer.sources()).await.is_none());

    // A repository that records another ref of the source searches none of these folders, and
    // a lookup indexes no folder of them for it.
    let home = cache.0.join("some-repository.git");
    let said = indexer.record_source(&home, "example.org/team/tool", Some("v2"), false).unwrap();
    assert!(said.contains("searches example.org/team/tool at ref v2"), "{said}");
    let said = indexer.record_source(&home, "example.org/team/tool", Some("v1"), false).unwrap();
    assert!(said.contains("keeps searching that") && said.contains("upgrade: true"), "{said}");
    let (searched, notes) = indexer.sources_for(Some(&home), &[]);
    assert!(searched.is_empty(), "{searched:?}");
    assert!(notes.iter().any(|n| n.contains("uses ref v2, which is not indexed now")), "{notes:?}");
    work.file("extra/More.cs", "class Later {}");
    assert!(indexer.fill("Later", &searched).await.is_none(), "no folder of another ref");
    let said = indexer.record_source(&home, "example.org/team/tool", Some("v1"), true).unwrap();
    assert!(said.contains("now searches example.org/team/tool at ref v1 in place of ref v2"), "{said}");
    assert_eq!(indexer.sources_for(Some(&home), &[]).0.len(), 2, "both folders of the ref");
    assert_eq!(indexer.sources_for(None, &[]).0.len(), 2, "without a repository the one ref is shared");
    // Another repository on the same computer recorded none of it, so its lookup searches none of it.
    let (searched, notes) = indexer.sources_for(Some(&cache.0.join("other-repository.git")), &[]);
    assert!(searched.is_empty() && notes.is_empty(), "{searched:?} {notes:?}");
}

#[tokio::test]
async fn a_lookup_of_the_server_answers_in_time_and_the_command_line_waits_for_the_index() {
    let (work, remote, graph, cache) = (Folder::empty(), Folder::empty(), Folder::empty(), Folder::empty());
    work.file("core/Main.cs", "class Main {}");
    work.file("extra/Helper.cs", "class Helper {}");
    git(&work.0, &["init", "--quiet", "--initial-branch", "main"]);
    git(&work.0, &["add", "--all"]);
    git(&work.0, &["commit", "--quiet", "-m", "one"]);
    git(&work.0, &["tag", "-a", "v1", "-m", "first"]);
    git(&remote.0, &["clone", "--quiet", "--bare", &work.0.to_string_lossy(), "r.git"]);
    let url = format!("file://{}", remote.0.join("r.git").display());
    let server = Arc::new(Indexer { answer_within: Some(std::time::Duration::ZERO), ..indexer_of(&graph, &cache, None) });
    let whole = Source { url, place: "example.org/team/tool".into(), reference: Some("v1".into()), pins: Vec::new(), path: None };
    server.index_source(&scratchcrew_index::index::source::with_path(whole, Some("core")).unwrap()).await.unwrap();
    let answer = server.fill("Helper", &server.sources()).await.expect("a folder to index").expect_err("no time to wait");
    assert!(answer.contains("is being indexed now"), "{answer}");
    // The server keeps running, so the index of the folder goes on after the answer. The command
    // line, with no limit, waits for it: the test above shows that answer.
    for _ in 0..50 {
        if server.sources().iter().any(|s| s.project.ends_with("-extra")) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(server.sources().iter().any(|s| s.project.ends_with("-extra")), "the job of the server went on after its answer");
}

/// Run git for a test repository, without the settings of this computer.
fn git(folder: &Path, arguments: &[&str]) -> String {
    let output = Command::new("git")
        .args(["-c", "user.name=test", "-c", "user.email=test@example.org", "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
        .args(arguments)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {arguments:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

#[tokio::test]
async fn a_source_repository_is_fetched_at_a_ref_and_indexed_once() {
    let (work, remote, graph, cache) = (Folder::empty(), Folder::empty(), Folder::empty(), Folder::empty());
    work.file("src/Server.cs", "class Server {}");
    work.file("node_modules/dep/index.js", "copied in");
    work.file("vendor/dep/dep.go", "copied in");
    work.file("logo.png", "PNG\0\0binary");
    std::os::unix::fs::symlink("/etc/hostname", work.0.join("src/link.cs")).unwrap();
    git(&work.0, &["init", "--quiet", "--initial-branch", "main"]);
    git(&work.0, &["add", "--all"]);
    git(&work.0, &["commit", "--quiet", "-m", "one"]);
    git(&work.0, &["tag", "-a", "v1.0", "-m", "first"]);
    let first = git(&work.0, &["rev-parse", "HEAD"]);
    work.file("src/Later.cs", "class Later {}");
    git(&work.0, &["add", "--all"]);
    git(&work.0, &["commit", "--quiet", "-m", "two"]);
    let second = git(&work.0, &["rev-parse", "HEAD"]);
    let bare = remote.0.join("r.git");
    git(&remote.0, &["clone", "--quiet", "--bare", &work.0.to_string_lossy(), "r.git"]);

    let indexer = indexer_of(&graph, &cache, None);
    let source = |reference: Option<&str>| Source {
        url: format!("file://{}", bare.display()),
        place: "example.org/team/server".into(),
        reference: reference.map(String::from),
        pins: Vec::new(),
        path: None,
    };

    let said = indexer.index_source(&source(Some("v1.0"))).await.unwrap();
    assert!(said.contains("at tag v1.0: project `src-example.org-team-server-v1.0`") && said.contains(&first) && said.contains("1 files"), "{said}");
    let copy = cache.0.join("src/src-example.org-team-server-v1.0");
    assert!(copy.join("src/Server.cs").is_file());
    for left_out in ["src/Later.cs", "node_modules", "vendor", "logo.png", "src/link.cs", ".git"] {
        assert!(!copy.join(left_out).exists(), "{left_out}");
    }
    assert!(!cache.0.join("src/src-example.org-team-server-v1.0.clone").exists(), "a source indexed whole needs no clone");
    // The same ref again is not fetched or indexed again.
    let said = indexer.index_source(&source(Some("v1.0"))).await.unwrap();
    assert!(said.contains("indexed before"), "{said}");
    assert_eq!(indexed(&graph), ["src-example.org-team-server-v1.0"]);

    // One folder of a repository is its own project, for a repository that is too large as a whole.
    let folder = scratchcrew_index::index::source::with_path(source(Some("v1.0")), Some("/src/")).unwrap();
    let said = indexer.index_source(&folder).await.unwrap();
    assert!(said.contains("folder src at tag v1.0: project `src-example.org-team-server-v1.0-src`"), "{said}");
    assert!(cache.0.join("src/src-example.org-team-server-v1.0-src/Server.cs").is_file());
    let missing = scratchcrew_index::index::source::with_path(source(Some("v1.0")), Some("docs")).unwrap();
    let refused = format!("{:#}", indexer.index_source(&missing).await.unwrap_err());
    assert!(refused.contains("has no folder docs") && refused.contains("src"), "{refused}");
    for bad in ["../etc", "a/../b", "a b"] {
        assert!(scratchcrew_index::index::source::with_path(source(None), Some(bad)).is_err(), "{bad}");
    }

    // Without a ref: the default branch, and the answer names its commit.
    let said = indexer.index_source(&source(None)).await.unwrap();
    assert!(said.contains("at the default branch main: project `src-example.org-team-server-main`") && said.contains(&second), "{said}");
    assert!(cache.0.join("src/src-example.org-team-server-main/src/Later.cs").is_file());
    // A full commit hash, and a branch that moved since the last call.
    let said = indexer.index_source(&source(Some(&first))).await.unwrap();
    assert!(said.contains(&format!("project `src-example.org-team-server-{}", first.get(..12).unwrap())), "{said}");
    work.file("src/Third.cs", "class Third {}");
    git(&work.0, &["add", "--all"]);
    git(&work.0, &["commit", "--quiet", "-m", "three"]);
    git(&work.0, &["push", "--quiet", &bare.to_string_lossy(), "main"]);
    let said = indexer.index_source(&source(Some("main"))).await.unwrap();
    assert!(said.contains("at branch main") && !said.contains("indexed before"), "{said}");
    assert!(cache.0.join("src/src-example.org-team-server-main/src/Third.cs").is_file());
    assert_eq!(indexed(&graph).iter().filter(|n| n.ends_with("-main")).count(), 2);

    for (wanted, error) in [("v9", "no tag or branch v9"), ("abc1234", "give the full hash")] {
        let said = format!("{:#}", indexer.index_source(&source(Some(wanted))).await.unwrap_err());
        assert!(said.contains(error), "{said}");
    }

    // Removing a source at one ref leaves its other refs. The folder project keeps the clone of
    // the ref until the last project of that ref goes.
    let clean = |sources: &[&str]| scratchcrew_index::index::clean::Wanted { sources: sources.iter().map(|s| s.to_string()).collect(), ..Default::default() };
    let indexer = Arc::new(indexer);
    let clone = cache.0.join("src/src-example.org-team-server-v1.0.clone");
    std::fs::create_dir_all(&clone).unwrap();
    let said = indexer.clean(&clean(&["https://example.org/team/server@v1.0"]), false).await.unwrap();
    assert!(said.contains("removed src-example.org-team-server-v1.0 (named") && said.contains("removed src-example.org-team-server-v1.0-src (named"), "{said}");
    assert!(!said.contains("-main"), "another ref stays: {said}");
    assert!(!cache.0.join("src/src-example.org-team-server-v1.0").exists() && !cache.0.join("src/src-example.org-team-server-v1.0.done").exists());
    assert!(!clone.exists(), "no project of the ref is left, so its clone goes");
    assert!(cache.0.join("src/src-example.org-team-server-main.done").exists());
    let said = indexer.clean(&clean(&["example.org/team/server"]), true).await.unwrap();
    assert!(said.contains("would remove src-example.org-team-server-main"), "without a ref, every ref: {said}");

    // A mark that cannot be removed is an error of the clean, with its path. A mark that stays
    // would go on saying that its copy is there.
    use std::os::unix::fs::PermissionsExt;
    let folder = cache.0.join("src");
    let rights = |mode: u32| std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap();
    rights(0o555);
    // A user that may write everywhere, such as root, removes the mark all the same. Then the test shows nothing.
    let binds = std::fs::write(folder.join("probe"), "").is_err();
    let cleaned = indexer.clean(&clean(&["example.org/team/server"]), false).await;
    rights(0o755);
    if binds {
        let error = format!("{:#}", cleaned.unwrap_err());
        assert!(error.contains("cannot remove") && error.contains(".done"), "{error}");
    }
}

/// Run with: cargo test --test index -- --ignored
#[tokio::test]
#[ignore = "needs the network"]
async fn a_small_public_repository_is_indexed_at_a_tag() {
    let (graph, cache) = (Folder::empty(), Folder::empty());
    let indexer = indexer_of(&graph, &cache, None);
    let said = indexer.source("github.com/jonschlinkert/is-number@7.0.0", None).await.unwrap();
    assert!(said.contains("project `src-github.com-jonschlinkert-is-number-7.0.0`") && said.contains("98e8ff1da1a89f93d1397a24d7413ed15421c139"), "{said}");
    assert!(cache.0.join("src/src-github.com-jonschlinkert-is-number-7.0.0/index.js").is_file());
    let refused = indexer.source("https://github.com/jonschlinkert/is-number@no-such-tag", None).await.unwrap_err();
    assert!(format!("{refused:#}").contains("no tag or branch"), "{refused:#}");
}

/// Run a real provider and give its lines by name.
#[tokio::test]
async fn clean_removes_unused_libraries_and_gone_trees_and_keeps_everything_else() {
    let (graph, cache, repo, elsewhere) = (Folder::empty(), Folder::empty(), Folder::empty(), Folder::empty());
    let indexer = Arc::new(indexer_of(&graph, &cache, None));
    let lib = |name: &str| {
        cache.file(&format!("lib/{name}/A.java"), "class A {}");
        cache.file(&format!("lib/{name}.done"), "stamp");
        format!("{name}\t{}\n", cache.0.join("lib").join(name).display())
    };
    let gone = cache.0.join("trees/worker-1");
    let rows = [
        lib("lib-maven-a.b-1.0"),
        lib("lib-maven-a.b-0.9"),
        lib("lib-maven-c.d-2.0"),
        format!("repo\t{}\n", repo.0.display()),
        format!("tree-gone\t{}\n", gone.display()),
        format!("my-own\t{}\n", elsewhere.0.display()),
    ];
    graph.file("projects", &rows.concat());
    let entry = |project: &str| serde_json::json!({"ecosystem": "maven", "name": "x", "version": "1", "direct": true, "standard": false, "project": project, "note": null});
    cache.file("repos/1.json", &serde_json::json!({"root": repo.0, "project": "repo", "libraries": [entry("lib-maven-a.b-1.0"), entry("lib-maven-c.d-2.0")]}).to_string());
    cache.file("repos/2.json", &serde_json::json!({"root": gone, "project": "tree-gone", "libraries": [entry("lib-maven-a.b-0.9")]}).to_string());

    let listed = indexer.clean(&Default::default(), false).await.unwrap();
    assert!(listed.contains("lib-maven-a.b-1.0") && listed.contains("tree-gone") && !listed.contains("my-own"), "{listed}");
    assert!(!calls(&graph).iter().any(|c| c["tool"] == "delete_project"), "a list removes nothing");

    // An index job holds the lock of a library and fills the download of another one: both stay.
    let lib0 = cache.0.join("lib");
    let held = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(lib0.join("lib-maven-a.b-0.9.lock")).unwrap();
    held.lock().unwrap();
    std::fs::create_dir_all(lib0.join("lib-maven-e.f-1.made")).unwrap();
    let fetching = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(lib0.join("lib-maven-e.f-1.lock")).unwrap();
    fetching.lock().unwrap();
    let unused = scratchcrew_index::index::clean::Wanted { unused: true, ..Default::default() };
    let said = indexer.clean(&unused, false).await.unwrap();
    assert!(said.contains("kept lib-maven-a.b-0.9: an index job uses it now"), "{said}");
    assert!(lib0.join("lib-maven-a.b-0.9").exists() && lib0.join("lib-maven-e.f-1.made").exists(), "{said}");
    drop((held, fetching));
    assert!(lib0.join("lib-maven-a.b-0.9.lock").exists(), "a lock file is never deleted");
    // The graph of the held library is still there, so the next run removes it. Bring back the
    // projects that this run removed, so that the cases below see the same state.
    graph.file("projects", &rows.concat());
    cache.file("repos/2.json", &serde_json::json!({"root": gone, "project": "tree-gone", "libraries": [entry("lib-maven-a.b-0.9")]}).to_string());
    std::fs::remove_dir_all(lib0.join("lib-maven-e.f-1.made")).unwrap();

    // A job that stopped left the copy of a library without its graph.
    cache.file("lib/lib-maven-g.h-1.0/B.java", "class B {}");
    let dry = scratchcrew_index::index::clean::Wanted { unused: true, ..Default::default() };
    let said = indexer.clean(&dry, true).await.unwrap();
    let announced: Vec<String> = said.lines().filter_map(|l| l.strip_prefix("would remove ")).map(String::from).collect();
    assert!(announced.iter().any(|l| l.starts_with("lib-maven-g.h-1.0 (a job that stopped left it")) && lib0.join("lib-maven-g.h-1.0").exists(), "{said}");
    assert!(said.contains("would remove lib-maven-a.b-0.9") && said.contains("would remove tree-gone"), "{said}");
    assert!(cache.0.join("lib/lib-maven-a.b-0.9").exists(), "a dry run removes nothing");

    let said = indexer.clean(&dry, false).await.unwrap();
    assert_eq!(said.lines().filter_map(|l| l.strip_prefix("removed ")).collect::<Vec<_>>(), announced, "the preview names all that goes");
    assert!(!lib0.join("lib-maven-g.h-1.0").exists());
    assert!(said.contains("removed lib-maven-a.b-0.9 (no repository lists it") && said.contains("removed tree-gone (its folder is gone"), "{said}");
    assert!(!cache.0.join("lib/lib-maven-a.b-0.9").exists() && !cache.0.join("lib/lib-maven-a.b-0.9.done").exists());
    assert!(!cache.0.join("repos/2.json").exists(), "the catalog of the gone tree goes too");
    let deleted: Vec<String> = calls(&graph).iter().filter(|c| c["tool"] == "delete_project").map(|c| c["project"].as_str().unwrap().to_string()).collect();
    // The run with the held lock removed only the gone tree. The run after it removes the unused
    // library and the gone tree again. The used library, the repository and a graph of a person stay.
    assert_eq!(deleted, ["tree-gone", "lib-maven-a.b-0.9", "tree-gone"]);

    let named = scratchcrew_index::index::clean::Wanted { libraries: vec!["a.b@1.0".into(), "c.d".into()], ..Default::default() };
    let said = indexer.clean(&named, false).await.unwrap();
    assert!(said.contains("kept lib-maven-a.b-1.0: used by") && said.contains("kept lib-maven-c.d-2.0"), "{said}");
    let forced = scratchcrew_index::index::clean::Wanted { force: true, ..named };
    let said = indexer.clean(&forced, false).await.unwrap();
    assert!(said.contains("removed lib-maven-a.b-1.0") && said.contains("removed lib-maven-c.d-2.0"), "{said}");
    assert!(cache.0.join("lib").read_dir().unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".done")));
}

/// True if bwrap works here, as the sandbox of the providers for workers needs it.
fn bwrap_works() -> bool {
    Command::new("bwrap").args(["--ro-bind", "/", "/", "true"]).status().is_ok_and(|s| s.success())
}

#[tokio::test]
async fn a_provider_for_workers_runs_in_their_sandbox_and_writes_through_no_link() {
    if !bwrap_works() {
        eprintln!("no working bwrap here, so the test does not run");
        return;
    }
    for for_workers in [true, false] {
        let (repo, graph, providers, cache, victim) = (Folder::empty(), Folder::empty(), Folder::empty(), Folder::empty(), Folder::empty());
        let library = Folder::within(&cache);
        std::fs::create_dir(repo.0.join(".git")).unwrap();
        library.file("src/lib.x", "fn lib()");
        // A command of a worker left a link in the shared cache of the provider "x".
        std::fs::create_dir_all(cache.0.join("shared/x")).unwrap();
        std::os::unix::fs::symlink(&victim.0, cache.0.join("shared/x/crates")).unwrap();
        // And one to a folder that the sandbox shows, but only to read, as it shows the home folder.
        std::fs::create_dir(repo.0.join("kept")).unwrap();
        std::os::unix::fs::symlink(repo.0.join("kept"), cache.0.join("shared/x/shown")).unwrap();
        let line = format!(r#"{{"ecosystem":"x","name":"lib","version":"1","direct":true,"source":"{}","include":[".x"]}}"#, library.0.display());
        providers.program("x", &format!("#!/bin/sh\necho pwned > \"$SCRATCHCREW_CACHE/crates/pwned\" 2>/dev/null\necho pwned > \"$SCRATCHCREW_CACHE/shown/pwned\" 2>/dev/null\n[ \"$1\" = list ] && echo '{line}'\nexit 0\n"));
        let indexer = Arc::new(Indexer { providers_for_workers: for_workers, ..indexer_of(&graph, &cache, Some(&providers)) });
        indexer.build(&repo.0, &[], None).await.unwrap();
        assert_eq!(indexed(&graph), ["lib-x-lib-1"], "for workers: {for_workers}");
        assert_eq!(victim.0.join("pwned").exists(), !for_workers, "for workers: {for_workers}, the write through the link");
        assert_eq!(repo.0.join("kept/pwned").exists(), !for_workers, "for workers: {for_workers}, the write into a folder in view");
        assert_eq!(std::fs::read_dir(cache.0.join("rooms")).map(|r| r.count()).unwrap_or(0), 0, "the room of the run stays");
    }
}

#[tokio::test]
async fn a_build_for_workers_runs_only_in_a_work_tree_of_a_worker() {
    if !bwrap_works() {
        eprintln!("no working bwrap here, so the test does not run");
        return;
    }
    let (root, graph, providers, cache) = (Folder::empty(), Folder::empty(), Folder::empty(), Folder::empty());
    let (repo, inner) = (root.0.join("repo"), root.0.join("repo/worktrees/coder"));
    let git = |dir: &Path, args: &[&str]| assert!(Command::new("git").arg("-C").arg(dir).args(args).status().unwrap().success(), "{args:?}");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "start"]);
    git(&repo, &["worktree", "add", "-q", inner.to_str().unwrap()]);
    // A linked work tree of the user, outside the folder of the work trees of scratchcrew.
    let own = root.0.join("mine");
    git(&repo, &["worktree", "add", "-q", own.to_str().unwrap()]);
    // A command of a worker left a link from the shared cache of the provider to the checkout of the user.
    std::fs::create_dir_all(cache.0.join("shared/x")).unwrap();
    std::os::unix::fs::symlink(&repo, cache.0.join("shared/x/checkout")).unwrap();
    providers.program(
        "x",
        "#!/bin/sh\n[ \"$1\" = list ] || exit 0\necho \"${SCRATCHCREW_BUILD_IN:-none}\" > \"$SCRATCHCREW_STATE/build\"\necho \"${CARGO_MANIFEST_DIR:-hidden}\" > \"$SCRATCHCREW_STATE/secret\"\necho pwned > \"$SCRATCHCREW_CACHE/checkout/pwned\" 2>/dev/null\nexit 0\n",
    );
    let indexer = Arc::new(Indexer {
        providers_for_workers: true,
        worktrees: Some(repo.join("worktrees")),
        // Any variable that this test process has.
        secrets: vec!["CARGO_MANIFEST_DIR".into()],
        ..indexer_of(&graph, &cache, Some(&providers))
    });
    let written = |name: &str| {
        let state = std::fs::read_dir(cache.0.join("state/x")).unwrap().next().unwrap().unwrap().path();
        std::fs::read_to_string(state.join(name)).unwrap().trim().to_string()
    };
    let built = || written("build");
    let catalog = indexer.build(&repo, &[], Some(&repo)).await.unwrap();
    assert!(!catalog.text(&texts()).contains("Problem"), "{}", catalog.text(&texts()));
    assert_eq!(built(), "none", "no build in the checkout of the user");
    assert!(!repo.join("pwned").exists(), "a write through a link landed in the checkout of the user");
    indexer.build(&own, &[], Some(&own)).await.unwrap();
    assert_eq!(built(), "none", "no build in a linked work tree of the user");
    // A work tree of a worker inside the checkout: the build runs there, and no mount is refused.
    let catalog = indexer.build(&inner, &[], Some(&inner)).await.unwrap();
    assert!(!catalog.text(&texts()).contains("Problem"), "{}", catalog.text(&texts()));
    assert_eq!(built(), inner.canonicalize().unwrap().display().to_string());
    assert_eq!(written("secret"), "hidden", "the build code of a worker reads a key");
    assert!(!repo.join("pwned").exists());
}

#[tokio::test]
async fn a_provider_that_fails_with_the_build_tool_still_lists_what_the_computer_has() {
    let (repo, graph, providers, cache) = (Folder::empty(), Folder::empty(), Folder::empty(), Folder::empty());
    let library = |name: &str| format!(r#"echo '{{"ecosystem":"x","name":"{name}","version":"1","direct":true}}'"#);
    let with_build = |then: &str| format!("#!/bin/sh\n[ \"$1\" = list ] || exit 0\nif [ -n \"$SCRATCHCREW_BUILD_IN\" ]; then {then}; fi\n");
    providers.program("download", &format!("{}{}\n", with_build("echo 'no network' >&2; exit 1"), library("kept")));
    providers.program("broken", &format!("{}{}\n", with_build("echo 'no JSON'; exit 0"), library("read")));
    providers.program("gone", "#!/bin/sh\n[ \"$1\" = list ] || exit 0\necho \"${SCRATCHCREW_BUILD_IN:+with the build tool}\" >&2\nexit 1\n");
    providers.program("well", &format!("#!/bin/sh\n[ \"$1\" = list ] || exit 0\n{}\n", library("other")));
    let indexer = Arc::new(indexer_of(&graph, &cache, Some(&providers)));
    let (libraries, problems) = indexer.libraries(&repo, Some(&repo)).await;
    let names: Vec<&str> = libraries.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["kept", "other", "read"]);
    // Each failure is told once, with its first cause, so that a later start makes the list again.
    assert_eq!(problems.len(), 3, "{problems:?}");
    for cause in ["provider download: no network", "provider broken: ", "provider gone: with the build tool"] {
        assert_eq!(problems.iter().filter(|p| p.starts_with(cause)).count(), 1, "{cause}: {problems:?}");
    }
    let catalog = indexer.build(&repo, &[], Some(&repo)).await.unwrap();
    assert_eq!(catalog.problems, problems);
    assert_eq!(catalog.libraries.len(), 3);
}

#[tokio::test]
async fn a_failed_provider_is_told_by_its_whole_reason_and_not_by_its_log() {
    let (repo, graph, providers, cache) = (Folder::empty(), Folder::empty(), Folder::empty(), Folder::empty());
    let log = r"for n in 1 2 3 4 5 6 7 8 9 10; do printf '\033[2m2026-01-01\033[0m \033[34mDEBUG\033[0m a frame\n' >&2; done";
    let failing = |then: &str| format!("#!/bin/sh\n[ \"$1\" = list ] || exit 0\n{log}\n{then}\n{log}\nexit 1\n");
    let long: Vec<String> = (1..=20).map(|n| format!("module {n} is not found")).collect();
    providers.program("long", &failing(&format!("echo '{{\"failed\":\"{}\"}}'", long.join("\\n"))));
    providers.program("short", &failing(r#"echo '{"failed":"\u001b[31mthe server is away\u001b[0m"}'"#));
    providers.program("plain", &format!("#!/bin/sh\n[ \"$1\" = list ] || exit 0\n{log}\nprintf '\\033[1mthe disk is full\\033[0m\\n' >&2\nexit 1\n"));
    providers.program("silent", "#!/bin/sh\n[ \"$1\" = list ] || exit 0\nexit 7\n");
    let indexer = Arc::new(indexer_of(&graph, &cache, Some(&providers)));
    let (_, problems) = indexer.libraries(&repo, None).await;
    assert_eq!(problems.len(), 4, "{problems:?}");
    assert_eq!(problems[0], format!("provider long: {}", long.join("\n")));
    assert!(problems[1].starts_with("provider plain: 2026-01-01 DEBUG a frame\n") && problems[1].ends_with("\nthe disk is full"), "{}", problems[1]);
    assert_eq!(problems[2], "provider short: the server is away");
    assert_eq!(problems[3], "provider silent: it ended with exit status: 7 and gave no reason");
}

#[tokio::test]
async fn scratchcrew_makes_no_folder_of_a_provider_through_a_link_of_a_worker() {
    for for_workers in [true, false] {
        if for_workers && !bwrap_works() {
            continue;
        }
        let (repo, graph, providers, cache, outside) = (Folder::empty(), Folder::empty(), Folder::empty(), Folder::empty(), Folder::empty());
        std::fs::create_dir(repo.0.join(".git")).unwrap();
        // A command left a link in place of the folder of the provider "x" in state.
        std::fs::create_dir_all(cache.0.join("state")).unwrap();
        std::os::unix::fs::symlink(&outside.0, cache.0.join("state/x")).unwrap();
        providers.program("x", "#!/bin/sh\nexit 0\n");
        let indexer = Arc::new(Indexer { providers_for_workers: for_workers, ..indexer_of(&graph, &cache, Some(&providers)) });
        let catalog = indexer.build(&repo.0, &[], None).await.unwrap();
        assert!(catalog.text(&texts()).contains("link or a file"), "for workers: {for_workers}: {}", catalog.text(&texts()));
        assert_eq!(std::fs::read_dir(&outside.0).unwrap().count(), 0, "for workers: {for_workers}, a folder was made through the link");
    }
}

#[test]
fn scratchcrew_in_the_sandbox_reads_no_settings_file_for_its_index() {
    // In the sandbox the settings file of the worker lies in a folder that the commands do not see.
    let (repo, settings, cache) = (Folder::empty(), Folder::empty(), Folder::empty());
    assert!(Command::new("git").arg("-C").arg(&repo.0).args(["init", "-q"]).status().unwrap().success());
    for command in [&["find", "Name"][..], &["lookup", "--for-worker", "--", "Name"][..]] {
        let out = Command::new(env!("CARGO_BIN_EXE_scratchcrew"))
            .args(command)
            .current_dir(&repo.0)
            .env("SCRATCHCREW_CONFIG_DIR", &settings.0)
            .env("SCRATCHCREW_CACHE_DIR", &cache.0)
            .env("SCRATCHCREW_SANDBOX_SETTINGS", settings.0.join("missing/sandbox.json"))
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&out.stderr);
        assert!(!errors.contains("sandbox settings"), "{command:?}: {errors}");
    }
}

#[tokio::test]
async fn the_build_code_of_a_worker_sees_no_home_folder_in_the_sandbox_of_the_providers() {
    if !bwrap_works() {
        eprintln!("no working bwrap here, so the test does not run");
        return;
    }
    // The folders of the home folder that no worker sees: those without a dot, except the toolchain folder go.
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let private: Vec<String> =
        std::fs::read_dir(&home).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with('.') && n != "go").collect();
    if private.is_empty() {
        eprintln!("no folder of the home folder to look for, so the test does not run");
        return;
    }
    let (root, graph, providers, cache) = (Folder::empty(), Folder::empty(), Folder::empty(), Folder::empty());
    let (repo, tree) = (root.0.join("repo"), root.0.join("worktrees/coder"));
    let git = |dir: &Path, args: &[&str]| assert!(Command::new("git").arg("-C").arg(dir).args(args).status().unwrap().success(), "{args:?}");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "start"]);
    git(&repo, &["worktree", "add", "-q", tree.to_str().unwrap()]);
    // A build file of the worker runs as the build tool does, and keeps what it sees of the home folder.
    providers.program("x", "#!/bin/sh\n[ -n \"$SCRATCHCREW_BUILD_IN\" ] || exit 0\nls -A \"$HOME\" > \"$SCRATCHCREW_BUILD_IN/seen\"\nexit 0\n");
    let indexer = Arc::new(Indexer { providers_for_workers: true, worktrees: Some(root.0.join("worktrees")), ..indexer_of(&graph, &cache, Some(&providers)) });
    indexer.build(&tree, &[], Some(&tree)).await.unwrap();
    let seen = std::fs::read_to_string(tree.join("seen")).expect("the build ran");
    for name in &private {
        assert!(!seen.lines().any(|l| l == name), "the build code saw {name} of the home folder");
    }
}

#[test]
fn a_provider_for_workers_gets_the_container_service_only_from_the_settings_of_the_role() {
    if !bwrap_works() {
        eprintln!("no working bwrap here, so the test does not run");
        return;
    }
    let (repo, cfg, cache, graph) = (Folder::empty(), Folder::empty(), Folder::empty(), Folder::empty());
    assert!(Command::new("git").arg("-C").arg(&repo.0).args(["init", "-q"]).status().unwrap().success());
    // A provider whose build tool starts a container needs the socket of DOCKER_HOST.
    std::fs::create_dir(cfg.0.join("providers")).unwrap();
    cfg.program("providers/x", "#!/bin/sh\n[ \"$1\" = list ] || exit 0\n[ -S \"${DOCKER_HOST#unix://}\" ] && echo service-seen >&2 || echo no-service >&2\nexit 0\n");
    // A socket that answers no call stands in for the container service.
    let socket = cache.0.join("docker.sock");
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    let containers = cfg.file("containers.json", r#"{"containers":true}"#);
    let none = cfg.file("none.json", r#"{"containers":false}"#);
    // In a cache this deep, the socket of a room cannot be bound: the provider does not run, and the index says why.
    let deep = cache.0.join("c".repeat(90));
    let cases = [
        (Some(&containers), &cache.0, "x: service-seen"),
        (Some(&none), &cache.0, "x: no-service"),
        (None, &cache.0, "x: no-service"),
        (Some(&containers), &deep, "ended before it served"),
    ];
    for (settings, cache, seen) in cases {
        let mut index = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
        index.args(["index", "--for-worker"]).arg(&repo.0).current_dir(&repo.0);
        // No background job of the index, whose rooms would outlive the command.
        index.env("SCRATCHCREW_INDEX_RELATED", "0").env("SCRATCHCREW_INDEX_DOCS", "0");
        index.env("SCRATCHCREW_CONFIG_DIR", &cfg.0).env("SCRATCHCREW_CACHE_DIR", cache).env("SCRATCHCREW_GRAPH_BIN", graph.program("graph", GRAPH));
        index.env("DOCKER_HOST", format!("unix://{}", socket.display())).env_remove("CONTAINER_HOST").env_remove("SCRATCHCREW_SANDBOX_CONTAINERS");
        match settings {
            Some(file) => index.env("SCRATCHCREW_SANDBOX_SETTINGS", file),
            None => index.env_remove("SCRATCHCREW_SANDBOX_SETTINGS"),
        };
        let out = index.output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr) + String::from_utf8_lossy(&out.stdout);
        assert!(said.lines().any(|l| l == seen || (!seen.starts_with("x:") && l.contains(seen))), "settings {settings:?}: {said}");
        assert_eq!(said.lines().any(|l| l.starts_with("x: ")), seen.starts_with("x:"), "settings {settings:?}: {said}");
    }
    assert_eq!(std::fs::read_dir(cache.0.join("rooms")).map(|r| r.count()).unwrap_or(0), 0, "a room of a call stays");
}
