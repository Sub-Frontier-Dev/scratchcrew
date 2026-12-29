//! A package that somebody edits in the folder of a project keeps its version. Its content must then stay in
//! its work tree, whatever tool installed it.

use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};

use scratchcrew_testing::Folder;
use serde_json::{Value, json};

const SUM: &str = "sha512-Wu1VHeILBK8KAWJUAiSZQX94GmOE45Rg6/538fKwiloUu21KncEkYGPqob2oSZ5mUT73vLGrHQjKw3KMPwfDzg==";

/// A call of a provider. No registry can answer it.
fn call(provider: &str, call: &str, tree: &Folder, more: &[&str]) -> Output {
    let state = Folder::new("scratchcrew-state");
    Command::new(env!("CARGO_BIN_EXE_scratchcrew"))
        .args(["provider", provider, call])
        .arg(&tree.0)
        .args(more)
        .env("SCRATCHCREW_NPM_REGISTRY", "http://127.0.0.1:9")
        .env("SCRATCHCREW_PYPI_URL", "http://127.0.0.1:9")
        .env("SCRATCHCREW_PACKAGIST_URL", "http://127.0.0.1:9")
        .env("SCRATCHCREW_STATE", &state.0)
        .env("SCRATCHCREW_CACHE", state.0.join("cache"))
        .env("COMPOSER_HOME", state.0.join("composer"))
        .env_remove("SCRATCHCREW_BUILD_IN")
        .env_remove("COMPOSER_VENDOR_DIR")
        .output()
        .unwrap()
}

/// The entry of the library `name` in the list of a provider.
fn listed(provider: &str, tree: &Folder, name: &str) -> Value {
    let output = call(provider, "list", tree, &[]);
    assert!(output.status.success(), "{provider}: {}", String::from_utf8_lossy(&output.stderr));
    let lines = scratchcrew_testing::answers(&String::from_utf8_lossy(&output.stdout));
    lines.iter().find(|line| line["name"] == name).unwrap_or_else(|| panic!("{provider}: {lines:?}")).clone()
}

/// The files of the project with an installed package, and the code of the package that a person edits.
type Installed = (&'static str, &'static str, Vec<(&'static str, String)>, &'static str);

fn projects() -> [Installed; 4] {
    let release = "https://registry.npmjs.org/left/-/left-1.0.0.tgz";
    let node = vec![
        ("package.json", json!({"dependencies": {"left": "1.0.0"}}).to_string()),
        ("node_modules/.package-lock.json", json!({"packages": {"node_modules/left": {"version": "1.0.0", "resolved": release}}}).to_string()),
        ("node_modules/left/package.json", json!({"name": "left", "version": "1.0.0"}).to_string()),
        ("node_modules/left/lib/a.js", "// a release\n".into()),
    ];
    let fork = json!({"packages": {"node_modules/left": {"version": "1.0.0", "resolved": "https://site.example/left.tgz", "integrity": SUM}}});
    let mut node_fork = node.clone();
    node_fork[1].1 = fork.to_string();
    node_fork.push(("package-lock.json", fork.to_string()));
    let python = vec![
        ("pyproject.toml", "[project]\nname = \"own\"\ndependencies = [\"left\"]\n".into()),
        (".venv/pyvenv.cfg", String::new()),
        (".venv/lib/python3.13/site-packages/left-1.0.0.dist-info/METADATA", "Name: left\nVersion: 1.0.0\n".into()),
        (
            ".venv/lib/python3.13/site-packages/left-1.0.0.dist-info/RECORD",
            "left/__init__.py,sha256=47DEQpj8HBSa-_TImW-5JCeuQeRkm5NMpJWZG3hSuFU,0\nleft/a.py,sha256=o8VCyof1HAnSM06gsMGzX1UnSLQbu6_pDlCPrvOGfkU,12\n".into(),
        ),
        (".venv/lib/python3.13/site-packages/left/__init__.py", String::new()),
        (".venv/lib/python3.13/site-packages/left/a.py", "# a release\n".into()),
    ];
    let package =
        json!({"name": "acme/left", "version": "1.0.0", "version_normalized": "1.0.0.0", "notification-url": "https://packagist.org/downloads/", "install-path": "../acme/left"});
    let php = vec![
        ("composer.json", json!({"require": {"acme/left": "1.0.0"}}).to_string()),
        ("composer.lock", json!({"packages": [&package]}).to_string()),
        ("vendor/composer/installed.json", json!({"packages": [&package]}).to_string()),
        ("vendor/acme/left/composer.json", json!({"name": "acme/left"}).to_string()),
        ("vendor/acme/left/src/A.php", "<?php // a release\n".into()),
    ];
    [
        ("node", "left", node, "node_modules/left/lib/a.js"),
        ("node", "left", node_fork, "node_modules/left/lib/a.js"),
        ("python", "left", python, ".venv/lib/python3.13/site-packages/left/a.py"),
        ("php", "acme/left", php, "vendor/acme/left/src/A.php"),
    ]
}

fn set_time(path: &Path, time: SystemTime) {
    std::fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
}

#[test]
fn an_edited_package_has_a_version_of_its_content_and_belongs_to_its_work_tree() {
    let installed = SystemTime::now() - Duration::from_secs(3600);
    for (provider, name, files, code) in projects() {
        let tree = Folder::new("scratchcrew-edited");
        for (file, text) in &files {
            set_time(&tree.file(file, text), installed);
        }
        let before = listed(provider, &tree, name);
        assert_ne!(before["of_tree"], true, "{before}");
        assert!(before["source"].is_string(), "{before}");

        let edit = |text: &str| {
            tree.file(code, text);
            listed(provider, &tree, name)
        };
        let (one, two) = (edit("debug(1)\n"), edit("debug(2)\n"));
        for edited in [&one, &two] {
            assert_eq!((&edited["of_tree"], edited["version"].as_str().unwrap().starts_with("1.0.0#")), (&json!(true), true), "{provider}: {edited}");
            assert_ne!(edited["version"], before["version"], "{provider}");
            assert_eq!(edited["public"], before["public"], "{provider}: the registry of the release knows the name all the same");
        }
        assert_ne!(one["version"], two["version"], "{provider}");
        only_its_content_answers_for(provider, name, &tree, &two, &one);
    }
}

/// A caller who asks for the version of an edited package gets its content or an error, and never the release.
fn only_its_content_answers_for(provider: &str, name: &str, tree: &Folder, now: &Value, before: &Value) {
    let resolve = |tree: &Folder, version: &Value| call(provider, "resolve", tree, &[name, version.as_str().unwrap()]);
    let found = resolve(tree, &now["version"]);
    let answer: Value = serde_json::from_slice(&found.stdout).unwrap_or_else(|_| panic!("{provider}: {}", String::from_utf8_lossy(&found.stderr)));
    assert_eq!((&answer["version"], &answer["source"]), (&now["version"], &now["source"]), "{provider}");
    let other = Folder::new("scratchcrew-edited");
    let (.., files, _) = projects().into_iter().find(|project| project.0 == provider).unwrap();
    let of_project = |file: &str| !["node_modules", ".venv", "vendor"].iter().any(|folder| file.starts_with(folder));
    files.iter().filter(|(file, _)| of_project(file)).for_each(|(file, text)| drop(other.file(file, text)));
    // An earlier state of the package, and another work tree in which nothing is installed.
    for (tree, version) in [(tree, before), (&other, now)] {
        let refused = resolve(tree, &version["version"]);
        let answer: Value = serde_json::from_slice(&refused.stdout).unwrap();
        let why = answer["failed"].as_str().unwrap_or_default();
        assert!(!refused.status.success() && why.contains("no registry has a version with a mark"), "{provider}: {answer}");
        assert!(answer["source"].is_null() && answer["fetch"].is_null(), "{provider}: {answer}");
    }
}

/// Git gives the files of a checkout the time of the checkout, so times say nothing about a package in a commit.
#[test]
fn a_package_in_a_commit_has_a_version_of_its_content_at_any_time_of_its_files() {
    let now = SystemTime::now();
    for (provider, name, files, code) in projects() {
        let of = |text: &str, code_is_newer: bool, in_commit: bool| {
            let tree = Folder::new("scratchcrew-committed");
            let git = |arguments: &[&str]| assert!(Command::new("git").arg("-C").arg(&tree.0).args(arguments).output().unwrap().status.success());
            for (file, text) in &files {
                set_time(&tree.file(file, text), now - Duration::from_secs(3600));
            }
            set_time(&tree.file(code, text), if code_is_newer { now } else { now - Duration::from_secs(3600) });
            git(&["init", "--quiet"]);
            if in_commit {
                git(&["add", "--force", "."]);
            }
            listed(provider, &tree, name)
        };
        let release = files.iter().find(|(file, _)| *file == code).map(|(_, text)| text.as_str()).unwrap();
        // The checksums in the RECORD of Python tell an edit better than Git does.
        if provider != "python" {
            let (clone, pulled) = (of(release, false, true), of(release, true, true));
            assert_eq!(clone["version"], pulled["version"], "{provider}: a pull writes only the changed files");
            assert_eq!(clone["of_tree"], true, "{provider}");
        }
        let (one, two) = (of("debug(1)\n", false, true), of("debug(2)\n", false, true));
        assert_ne!(one["version"], two["version"], "{provider}");
        assert_eq!((&one["of_tree"], &two["of_tree"]), (&json!(true), &json!(true)), "{provider}");
        assert_ne!(of(release, false, false)["of_tree"], true, "{provider}: Git does not have it");
    }
}

#[test]
fn a_package_of_python_without_one_of_its_files_is_an_edited_one() {
    let (provider, name, files, code) = projects().into_iter().find(|project| project.0 == "python").unwrap();
    let tree = Folder::new("scratchcrew-edited");
    files.iter().for_each(|(file, text)| drop(tree.file(file, text)));
    let before = listed(provider, &tree, name);
    assert_ne!(before["of_tree"], true, "the times of the files say nothing here: {before}");
    std::fs::remove_file(tree.join(code)).unwrap();
    let after = listed(provider, &tree, name);
    assert_eq!((&after["of_tree"], after["version"] == before["version"]), (&true.into(), false), "{after}");
}

/// patch-package changes a package during the installation, so the times of the files do not tell it.
#[test]
fn a_package_with_a_patch_of_the_project_has_a_version_of_its_content() {
    let (_, name, files, code) = projects().into_iter().next().unwrap();
    let of = |text: &str| {
        let tree = Folder::new("scratchcrew-patched");
        files.iter().for_each(|(file, text)| drop(tree.file(file, text)));
        tree.file(code, text);
        tree.file("patches/left+1.0.0.patch", "");
        listed("node", &tree, name)
    };
    let (one, same, two) = (of("patched(1)\n"), of("patched(1)\n"), of("patched(2)\n"));
    assert_eq!((&one["of_tree"], &one["version"]), (&json!(true), &same["version"]));
    assert_ne!(one["version"], two["version"], "another patch for the same version");
}
