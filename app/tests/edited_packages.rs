//! A package that somebody edits in the folder of a project keeps its version. Its content must then stay in
//! its work tree, whatever tool installed it.

use std::path::Path;
use std::process::Command;
use std::time::{Duration, SystemTime};

use scratchcrew_testing::Folder;
use serde_json::{Value, json};

const SUM: &str = "sha512-Wu1VHeILBK8KAWJUAiSZQX94GmOE45Rg6/538fKwiloUu21KncEkYGPqob2oSZ5mUT73vLGrHQjKw3KMPwfDzg==";

/// The entry of the library `name` in the list of a provider.
fn listed(provider: &str, tree: &Folder, name: &str) -> Value {
    let state = Folder::new("scratchcrew-state");
    let output = Command::new(env!("CARGO_BIN_EXE_scratchcrew"))
        .args(["provider", provider, "list"])
        .arg(&tree.0)
        .env("SCRATCHCREW_STATE", &state.0)
        .env("SCRATCHCREW_CACHE", state.0.join("cache"))
        .env("COMPOSER_HOME", state.0.join("composer"))
        .env_remove("SCRATCHCREW_BUILD_IN")
        .env_remove("COMPOSER_VENDOR_DIR")
        .output()
        .unwrap();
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
        (".venv/lib/python3.13/site-packages/left-1.0.0.dist-info/RECORD", "left/__init__.py,,\nleft/a.py,,\n".into()),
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
        }
        assert_ne!(one["version"], two["version"], "{provider}");
    }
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
