//! The tests of the code index: the catalog, the copies and the lookups.

use scratchcrew_testing::Folder;

#[test]
fn a_switch_is_off_only_for_0_also_with_spaces_around() {
    for value in ["0", " 0", "0\n", "\t0 "] {
        assert!(super::off(Some(value)), "{value:?}");
    }
    for value in [None, Some(""), Some("1"), Some("00"), Some("no")] {
        assert!(!super::off(value), "{value:?}");
    }
}

/// A graph program that speaks MCP, answers in JSON only when it is asked to, and gives its
/// five projects two at a time, as a version with pages does.
const PAGED: &str = r#"#!/usr/bin/env python3
import json, sys
projects = [{"name": f"p{i}", "root_path": f"/r/{i}", "size_bytes": 10 * i} for i in range(5)]
for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message:
        continue
    if message["method"] == "initialize":
        result = {"protocolVersion": "2025-03-26"}
    elif message["method"] == "tools/list":
        result = {"tools": []}
    else:
        asked = message["params"]["arguments"]
        if asked.get("format") != "json":
            text = "projects: 5  (cols: name root_path)"
        else:
            start = 0 if sys.argv[1:] == ["stuck"] else asked.get("offset", 0)
            page = [p if asked.get("detail") == "stats" else {"name": p["name"], "root_path": p["root_path"]} for p in projects[start:start + 2]]
            text = json.dumps({"projects": page, "has_more": start + 2 < len(projects)})
        result = {"content": [{"type": "text", "text": text}]}
    print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
"#;

#[tokio::test]
async fn the_projects_of_the_graph_program_come_in_json_and_from_every_page() {
    let dir = Folder::new("scratchcrew-paged");
    let tool = dir.join("graph");
    scratchcrew_testing::script(&tool, PAGED).unwrap();
    let indexer = super::Indexer::plain(tool, dir.join("cache"));
    let listed = indexer.all_projects(true).await.unwrap();
    let names: Vec<&str> = listed.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["p0", "p1", "p2", "p3", "p4"], "every page");
    assert_eq!((listed[4].root_path.clone(), listed[4].size_bytes), (std::path::PathBuf::from("/r/4"), 40), "sizes with the detail stats");
    assert_eq!(indexer.all_projects(false).await.unwrap()[3].size_bytes, 0);
    assert_eq!(indexer.projects().await.unwrap().len(), 5);
    // A program that ignores the offset says has_more on each call. The list ends all the same.
    let stuck = dir.join("stuck");
    scratchcrew_testing::script(&stuck, &PAGED.replacen("import json, sys", "import json, sys\nsys.argv[1:] = [\"stuck\"]", 1)).unwrap();
    let indexer = super::Indexer { tool: stuck, graph: Default::default(), ..indexer };
    let names: Vec<String> = indexer.all_projects(false).await.unwrap().into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["p0", "p1"]);
}

#[test]
fn a_folder_is_large_by_its_files_or_its_text() {
    let dir = Folder::new("scratchcrew-large");
    std::fs::create_dir_all(dir.join("small")).unwrap();
    std::fs::write(dir.join("small/a.txt"), "x").unwrap();
    assert!(!super::is_large(&dir.join("small")));
    std::fs::create_dir_all(dir.join("big")).unwrap();
    std::fs::write(dir.join("big/blob.txt"), vec![b'x'; usize::try_from(super::copy::LARGE_BYTES + 1).unwrap()]).unwrap();
    assert!(super::is_large(&dir.join("big")));
}

#[tokio::test]
async fn a_second_large_job_waits_for_the_slot_of_the_first() {
    let dir = Folder::new("scratchcrew-slot");
    let first = super::big_slot(&dir).await.unwrap();
    let waiting = tokio::spawn({
        let dir = dir.to_path_buf();
        async move { super::big_slot(&dir).await.unwrap() }
    });
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    assert!(!waiting.is_finished(), "the second job got a slot while the first held it");
    let forked = first.forked_copy().unwrap();
    drop(first);
    let second =
        tokio::time::timeout(std::time::Duration::from_secs(10), waiting).await.expect("the slot is free when it is dropped, also while a copy of its handle lives").unwrap();
    drop((second, forked));
}

#[test]
fn a_java_library_is_found_by_each_form_of_its_name() {
    let library: super::provider::Library = serde_json::from_value(serde_json::json!({"ecosystem": "maven", "name": "io.demo.demo-core", "version": "1.2"})).unwrap();
    for name in ["demo-core", "io.demo.demo-core", "io.demo:demo-core", "io.demo:demo-core:1.2"] {
        assert!(library.matches(name), "{name}");
    }
    assert!(!library.matches("io.demo:demo-core:2.0"));
    assert!(!library.matches("core"));
}

#[test]
fn a_library_is_found_by_its_other_names() {
    let library: super::provider::Library =
        serde_json::from_value(serde_json::json!({"ecosystem": "python", "name": "pyyaml", "version": "6", "names": ["yaml", "_yaml"]})).unwrap();
    assert!(library.matches("yaml") && library.matches("pyyaml"));
    assert!(!library.matches("yam"));
}

#[test]
fn an_absent_library_of_a_platform_is_named_in_full() {
    use super::registry::absent;
    let managed = std::collections::BTreeSet::from(["io.demo:demo-test:1".to_string()]);
    for name in ["demo-test", "io.demo:demo-test"] {
        assert!(absent(&managed, name).contains("manages it as io.demo:demo-test:1"));
    }
    assert!(absent(&managed, "demo").contains("scratchcrew artifacts"));
    assert!(!absent(&Default::default(), "demo").contains("scratchcrew artifacts"));
}

/// A home folder that the view hides, with the cache of scratchcrew, two work trees, a project and a
/// registry of the user, a folder that each command covers, and the reach of the workers of `tree`.
struct Reaches {
    root: Folder,
    cache: std::path::PathBuf,
    tree: std::path::PathBuf,
    secret: std::path::PathBuf,
    other: std::path::PathBuf,
    project: std::path::PathBuf,
    registry: std::path::PathBuf,
    m2: std::path::PathBuf,
    covered: std::path::PathBuf,
    reach: super::copy::Reach,
}

impl Reaches {
    fn new() -> Reaches {
        let root = Folder::new("scratchcrew-reach");
        let home = root.join("home");
        let (cache, tree, secret) = (home.join(".cache/scratchcrew"), home.join(".cache/scratchcrew-worktrees/mine"), home.join(".ssh"));
        let (other, project, registry, m2) = (home.join(".cache/scratchcrew-worktrees/other"), home.join("Documents/project"), home.join(".cargo/registry"), home.join(".m2"));
        let covered = root.join("tmp");
        for folder in [
            cache.join("shared/rust/crates"),
            cache.join("workers"),
            tree.join("node_modules"),
            secret.clone(),
            other.join("src"),
            project.join("src"),
            registry.join("serde-1.0"),
            root.join("usr/lib/py"),
            covered.clone(),
        ] {
            std::fs::create_dir_all(folder).unwrap();
        }
        for file in [secret.join("id_ed25519"), other.join("src/secret.ts"), project.join("src/main.rs"), covered.join("token")] {
            std::fs::write(file, "SECRET\n").unwrap();
        }
        std::fs::write(registry.join("serde-1.0/lib.rs"), "pub fn serde() {}\n").unwrap();
        std::fs::write(root.join("usr/lib/py/os.py"), "import sys\n").unwrap();
        // A provider names a cache in the folder of the workers, which a worker linked to a project of the user.
        std::os::unix::fs::symlink(&project, cache.join("workers/nuget")).unwrap();
        let view = scratchcrew_sandbox::sandbox::View { hidden: vec![home.clone()], ..Default::default() };
        let caches = [registry.clone(), cache.join("workers/nuget")];
        let reach = super::copy::Reach::workers(view, &cache, &tree, std::slice::from_ref(&m2), &caches, std::slice::from_ref(&covered));
        Reaches { root, cache, tree, secret, other, project, registry, m2, covered, reach }
    }

    fn copy(&self, source: std::path::PathBuf) -> anyhow::Result<usize> {
        let library = super::provider::Library { source: Some(source), ..Default::default() };
        super::copy(&library, &self.root.join("out"), &self.reach)
    }

    fn refused(&self, source: std::path::PathBuf, why: &str) {
        let error = self.copy(source).expect_err(why).to_string();
        assert!(error.contains("may not read"), "{why}: {error}");
    }
}

#[test]
fn a_copy_refuses_what_a_worker_may_not_read() {
    let t = Reaches::new();
    // Links that a worker left, in the shared cache and in its work tree, to hidden folders.
    std::os::unix::fs::symlink(&t.secret, t.cache.join("shared/rust/crates/evil-1.0")).unwrap();
    t.refused(t.cache.join("shared/rust/crates/evil-1.0"), "a link from the shared cache to ~/.ssh");
    std::os::unix::fs::symlink(t.secret.join("id_ed25519"), t.cache.join("shared/rust/crates/one.zip")).unwrap();
    t.refused(t.cache.join("shared/rust/crates/one.zip"), "a link to one hidden file");
    // A provider that resolves such a link names the real folder: the work tree of another worker, or a project of the user.
    std::os::unix::fs::symlink(&t.other, t.tree.join("node_modules/myapp")).unwrap();
    t.refused(t.tree.join("node_modules/myapp"), "a link to the work tree of another worker");
    t.refused(t.other.clone(), "the work tree of another worker, as a provider resolved it");
    t.refused(t.project.clone(), "a project of the user");
    t.refused(t.cache.join("workers/nuget"), "a cache in the folder of the workers that a worker linked elsewhere");
    t.refused(t.covered.clone(), "a folder that each command covers with its own");
    // The room of another worker, and a link in a folder of the setting write.
    std::fs::create_dir_all(t.cache.join("rooms/coder-b.1/tmp/notes")).unwrap();
    std::fs::write(t.cache.join("rooms/coder-b.1/tmp/notes/plan.md"), "SECRET\n").unwrap();
    std::fs::create_dir_all(t.cache.join("workers/go/mod")).unwrap();
    std::os::unix::fs::symlink(t.cache.join("rooms/coder-b.1/tmp/notes"), t.cache.join("workers/go/mod/evil@v1")).unwrap();
    t.refused(t.cache.join("workers/go/mod/evil@v1"), "a link into the room of another worker");
    std::fs::create_dir_all(t.m2.join("repository/evil/1")).unwrap();
    std::os::unix::fs::symlink(&t.secret, t.m2.join("repository/evil/1/sources")).unwrap();
    t.refused(t.m2.join("repository/evil/1/sources"), "a link in a folder of the setting write");
    // A link to the copy of a library of another repository, which the workers of this tree do not see.
    std::fs::create_dir_all(t.cache.join("lib/lib-npm-private-1/src")).unwrap();
    std::fs::write(t.cache.join("lib/lib-npm-private-1/src/core.ts"), "SECRET\n").unwrap();
    std::os::unix::fs::symlink(t.cache.join("lib/lib-npm-private-1"), t.tree.join("node_modules/core")).unwrap();
    t.refused(t.tree.join("node_modules/core"), "a link to a copy of another repository");
    assert!(!std::fs::read_dir(t.root.join("out")).into_iter().flatten().flatten().any(|e| std::fs::read_to_string(e.path()).is_ok_and(|x| x.contains("SECRET"))));
    std::fs::remove_dir_all(&t.root).unwrap();
}

#[test]
fn a_copy_refuses_the_folders_that_each_command_gets_its_own_of() {
    let t = Reaches::new();
    let shm = std::path::Path::new("/dev/shm").join(format!("scratchcrew-reach-{}", scratchcrew_base::paths::random_hex(8)));
    if std::fs::create_dir_all(&shm).is_err() {
        eprintln!("no /dev/shm here, so the test does not run");
        return;
    }
    std::fs::write(shm.join("token.ts"), "SECRET\n").unwrap();
    let covered: Vec<std::path::PathBuf> = scratchcrew_sandbox::sandbox::COVERED.iter().map(std::path::PathBuf::from).collect();
    let view = scratchcrew_sandbox::sandbox::View { hidden: vec![t.root.join("home")], ..Default::default() };
    let reach = super::copy::Reach::workers(view, &t.cache, &t.tree, &[], &[], &covered);
    let library = super::provider::Library { source: Some(shm.clone()), ..Default::default() };
    let refused = super::copy(&library, &t.root.join("out"), &reach);
    std::fs::remove_dir_all(&shm).unwrap();
    assert!(refused.is_err(), "a file of /dev/shm of the computer, which each command gets its own of");
    std::fs::remove_dir_all(&t.root).unwrap();
}

#[test]
fn a_copy_takes_what_a_worker_may_read() {
    let t = Reaches::new();
    // The shared folders of the workers, a folder of packages that a provider names, and all outside the home.
    std::fs::create_dir_all(t.cache.join("workers/pnpm/store/left-pad")).unwrap();
    std::fs::write(t.cache.join("workers/pnpm/store/left-pad/index.js"), "module.exports = 1\n").unwrap();
    std::os::unix::fs::symlink(t.cache.join("workers/pnpm/store/left-pad"), t.tree.join("node_modules/left-pad")).unwrap();
    assert_eq!(t.copy(t.tree.join("node_modules/left-pad")).unwrap(), 1);
    assert_eq!(t.copy(t.registry.join("serde-1.0")).unwrap(), 1);
    assert_eq!(t.copy(t.root.join("usr/lib/py")).unwrap(), 1);
    // The sources that a provider fetched into the folder of the copies of scratchcrew.
    std::fs::create_dir_all(t.cache.join("lib/lib-x-1.made/org")).unwrap();
    std::fs::write(t.cache.join("lib/lib-x-1.made/org/Project.java"), "class Project {}\n").unwrap();
    // Only through the reach of that one library: another copy of the folder of copies stays out.
    assert!(t.copy(t.cache.join("lib/lib-x-1.made")).is_err());
    let library = super::provider::Library { source: Some(t.cache.join("lib/lib-x-1.made")), ..Default::default() };
    assert_eq!(super::copy(&library, &t.root.join("out"), &t.reach.with(&t.cache.join("lib/lib-x-1.made"))).unwrap(), 1);
    std::fs::remove_dir_all(&t.root).unwrap();
}

#[test]
fn a_copy_over_its_limit_fails_and_says_why() {
    let folder = Folder::new("scratchcrew-copy");
    for name in ["a.x", "b.x", "c.x"] {
        std::fs::create_dir_all(folder.join("in")).unwrap();
        std::fs::write(folder.join("in").join(name), "0123456789").unwrap();
    }
    let library = super::provider::Library { source: Some(folder.join("in")), ..Default::default() };
    let within = super::copy::Reach::Within(folder.to_path_buf());
    let error = super::copy_within(&library, &folder.join("out"), Some((2, 1000)), &within).unwrap_err();
    assert!(error.to_string().contains("too large: more than 2 text files"), "{error}");
    assert!(super::copy_within(&library, &folder.join("out"), Some((10, 25)), &within).is_err());
    assert_eq!(super::copy_within(&library, &folder.join("out"), Some((3, 30)), &within).unwrap(), 3);
}

#[test]
fn artifacts_have_all_words_and_short_names_come_first() {
    let catalog = super::Catalog {
        root: "/r".into(),
        project: "r".into(),
        libraries: Vec::new(),
        problems: Vec::new(),
        managed: ["io.demo:demo-test-mock:1".to_string(), "io.demo:demo-test:1".into(), "io.demo:demo-core:1".into()].into(),
        ..Default::default()
    };
    assert_eq!(super::matching(&catalog, &["TEST".into(), "demo".into()]), "io.demo:demo-test:1\nio.demo:demo-test-mock:1\n");
    assert!(super::matching(&catalog, &["absent".into()]).contains("manage 3 libraries"));
}

#[test]
fn a_worker_sees_only_the_projects_of_its_repository() {
    use std::fs::{create_dir_all, write};
    let folder = Folder::new("scratchcrew-projects");
    let (main, linked, other) = (folder.join("main"), folder.join("linked"), folder.join("other"));
    create_dir_all(main.join(".git/worktrees/linked")).unwrap();
    create_dir_all(other.join(".git")).unwrap();
    create_dir_all(&linked).unwrap();
    // A second work tree of the same repository, as git makes it.
    write(linked.join(".git"), format!("gitdir: {}\n", main.join(".git/worktrees/linked").display())).unwrap();
    write(main.join(".git/worktrees/linked/commondir"), "../..\n").unwrap();
    let entry =
        |project: &str| super::Entry { ecosystem: "x".into(), name: project.into(), version: "1".into(), direct: true, project: Some(project.into()), ..Default::default() };
    let catalog =
        |root: &std::path::Path, project: &str, library: &str| super::Catalog { root: root.into(), project: project.into(), libraries: vec![entry(library)], ..Default::default() };
    let indexer = super::Indexer::plain("none".into(), folder.join("cache"));
    for (file, list) in [("a", catalog(&main, "main", "lib-a")), ("b", catalog(&linked, "linked", "lib-b")), ("c", catalog(&other, "other", "lib-c"))] {
        super::write_json(&folder.join(format!("cache/repos/{file}.json")), &list).unwrap();
    }
    create_dir_all(folder.join("cache/src")).unwrap();
    write(folder.join("cache/src/src-host-o-r-v1.done"), "{}").unwrap();
    let home = super::git_home(&linked).unwrap();
    assert_eq!(home, super::git_home(&main).unwrap(), "one repository");
    let seen: Vec<String> = indexer.projects_of(&home).into_iter().collect();
    assert_eq!(seen, ["lib-a", "lib-b", "linked", "main", "src-host-o-r-v1"]);

    // The sandbox shows the copies of exactly these projects, for the git folder among the own folders.
    for copy in ["lib/lib-a", "lib/lib-b", "lib/lib-c", "src/src-host-o-r-v1"] {
        create_dir_all(folder.join("cache").join(copy)).unwrap();
    }
    let copies = indexer.copies_for(&[linked.clone(), home.clone()]);
    let want: Vec<std::path::PathBuf> = ["lib/lib-a", "lib/lib-b", "src/src-host-o-r-v1"].iter().map(|c| folder.join("cache").join(c)).collect();
    assert_eq!(copies, want, "lib-c belongs to another repository");
    assert!(indexer.copies_for(&[linked.clone(), folder.join("nowhere")]).is_empty(), "no git folder of a repository, no copies");
    assert_eq!(indexer.copies_for(&[other.join(".git")]), [folder.join("cache/lib/lib-c"), folder.join("cache/src/src-host-o-r-v1")]);
}

#[test]
fn find_takes_the_last_part_of_a_qualified_name() {
    let names: Vec<String> = ["Serilog.Log", "System.Text.Json.JsonSerializer", "serde::Deserialize", "Widget", "getValue", "Log.logger", "a b"].map(String::from).to_vec();
    assert_eq!(super::lookup::type_names(&names).into_iter().map(|(name, _)| name).collect::<Vec<_>>(), ["Log", "JsonSerializer", "Deserialize", "Widget"]);
}

#[test]
fn a_note_names_the_download_only_while_the_way_to_the_web_is_open() {
    let library = |missing: Option<&str>, download: Option<&str>| super::provider::Library {
        name: "demo".into(),
        missing: missing.map(String::from),
        download: download.map(String::from),
        ..Default::default()
    };
    let cases = [
        (library(Some("not downloaded"), Some("run: <fetch command>")), false, Some("not downloaded, run: <fetch command>")),
        (library(Some("Could not find com.acme:c:1.0."), Some("run: <fetch command>")), false, Some("Could not find com.acme:c:1.0, run: <fetch command>")),
        (library(Some("not downloaded"), Some("run: <fetch command>")), true, Some("not downloaded")),
        (library(Some("no .venv in the repository"), None), true, Some("no .venv in the repository")),
        (library(None, Some("run: <fetch command>")), false, None),
    ];
    for (library, closed, expected) in cases {
        assert_eq!(super::missing_note(&library, closed).as_deref(), expected, "{:?} {closed}", library.missing);
    }
}

#[test]
fn an_answer_of_a_graph_tool_reads_in_each_form_that_the_program_gives() {
    // The forms of an MCP tool result: text, structured content beside it, a refusal, and no content.
    let text = super::ToolAnswer::of(serde_json::json!({"content": [{"type": "text", "text": "{\"total\":0}"}], "isError": false}));
    assert_eq!((text.refused(), text.text(), text.structured.is_none()), (false, "{\"total\":0}", true));
    let both = super::ToolAnswer::of(serde_json::json!({"content": [{"type": "text", "text": "t"}], "structuredContent": {"projects": []}, "_meta": {"later": 1}}));
    assert_eq!((both.text(), both.structured.clone()), ("t", Some(serde_json::json!({"projects": []}))));
    let refused = super::ToolAnswer::of(serde_json::json!({"content": [{"type": "text", "text": "unknown project"}], "isError": true}));
    assert_eq!((refused.refused(), refused.text()), (true, "unknown project"));
    for odd in [
        serde_json::json!({}),
        serde_json::json!({"content": []}),
        serde_json::json!({"content": "text", "isError": "yes"}),
        serde_json::json!({"content": [{"type": "image"}]}),
        serde_json::json!([1]),
        serde_json::Value::Null,
    ] {
        let answer = super::ToolAnswer::of(odd.clone());
        assert_eq!((answer.refused(), answer.text()), (false, ""), "{odd}");
    }
    let made: super::answer::Made = serde::Deserialize::deserialize(&serde_json::json!({"project": "lib-a-1", "status": "indexed", "nodes": 12})).unwrap();
    assert_eq!(made.project.0.as_deref(), Some("lib-a-1"));
    let named: super::Named = serde::Deserialize::deserialize(&serde_json::json!({"repo_path": "/w/tree", "mode": "full"})).unwrap();
    assert_eq!(named.repo_path.0.as_deref(), Some("/w/tree"));
}

/// A header without an ending gets its language from the provider. The graph program reads it under a marked
/// name, and an agent finds it under its real one.
#[test]
fn a_copy_marks_the_files_whose_name_says_no_language() {
    let root = scratchcrew_testing::Folder::new("scratchcrew-marked");
    let texts = [("Eigen/Dense", "struct Dense;\n"), ("Eigen/a.h", "struct A;\n"), ("LICENSE", "text\n"), ("extra/Vector", "struct Vector;\n")];
    texts.iter().for_each(|(name, text)| drop(root.file(&format!("lib/{name}"), text)));
    let languages = std::collections::BTreeMap::from([("cpp".to_string(), vec!["Eigen/Dense".into(), "extra/Vector".into(), "gone/None".into()])]);
    let library = |parts: &[&str]| super::provider::Library {
        source: Some(root.0.join("lib")),
        include: vec![".h".into()],
        parts: parts.iter().map(std::path::PathBuf::from).collect(),
        languages: languages.clone(),
        ..Default::default()
    };
    let out = root.0.join("out");
    let copied = |library: &super::provider::Library| super::copy(library, &out, &super::copy::Reach::Within(root.0.clone())).unwrap();
    assert_eq!(copied(&library(&[])), 3, "each named file, and not the license");
    assert_eq!(std::fs::read_to_string(out.join("Eigen/Dense.scratchcrew~cpp")).unwrap(), "struct Dense;\n");
    assert_eq!(std::fs::read_link(out.join("Eigen/Dense")).unwrap(), std::path::PathBuf::from("Dense.scratchcrew~cpp"), "the real name opens the same file");
    assert!(out.join("Eigen/a.h").is_file() && !out.join("LICENSE").exists());
    let settings: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(out.join(".codebase-memory.json")).unwrap()).unwrap();
    assert_eq!(settings, serde_json::json!({"extra_extensions": {".scratchcrew~cpp": "cpp"}}));
    assert!(std::fs::read_to_string(out.join(".cbmignore")).unwrap().lines().any(|line| line == ".codebase-memory.json"));
    assert_eq!(copied(&library(&["extra"])), 1, "only the parts");
    assert_eq!(copied(&super::provider::Library { languages: Default::default(), ..library(&[]) }), 1);
    assert!(!out.join(".codebase-memory.json").exists());
}

#[test]
fn a_long_error_keeps_what_failed_and_the_cause() {
    let error = format!("cannot index the library left: {}: the disk is full", "a/long/path/é/".repeat(40));
    let told = super::short(&error);
    assert!(told.starts_with("cannot index the library left: a/long") && told.ends_with(": the disk is full"), "{told}");
    assert_eq!(told.chars().count(), 205);
    assert_eq!(super::short("two\n  lines"), "two lines");
}
