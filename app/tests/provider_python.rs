//! The version that the provider `python` gives an installed package. The index keeps one copy of a
//! version for all work trees, so two contents need two versions. Each test has two work trees with the
//! same build files, and with the metadata that pip and uv write.

use std::path::Path;
use std::process::Command;

use scratchcrew_testing::Folder;
use serde_json::{Value, json};

const COMMIT: &str = "ebd9b3af90247b8858d415a05e96e9ee61e48d07";
const SUM: &str = "c1f5c31626260fcb1aba41a84cb59a3e7b6f1e872396a800b2f0aee90a0d44ec";

fn folder() -> Folder {
    Folder::new("scratchcrew-python")
}

fn call(tree: &Folder, state: &Folder, call: &[&str], environment: &[(&str, &str)]) -> Vec<Value> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
    command.args(["provider", "python", call[0]]).arg(&tree.0).args(&call[1..]).env_remove("SCRATCHCREW_BUILD_IN");
    let output = command.env("SCRATCHCREW_STATE", &state.0).env("SCRATCHCREW_CACHE", &state.0).envs(environment.iter().copied()).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn library(lines: &[Value]) -> Value {
    lines.iter().find(|l| l["name"] == "lib").unwrap_or_else(|| panic!("no lib in {lines:?}")).clone()
}

/// The version of the installed package with a mark of its files.
const OF_FILES: &str = "1.0#79d2cc5e4940";

/// Puts the package `lib` into a folder of packages, with its `direct_url.json` if it has one.
fn install(site: &Path, direct: Option<&str>) {
    let info = site.join("lib-1.0.dist-info");
    std::fs::create_dir_all(&info).unwrap();
    std::fs::write(site.join("lib.py"), "# lib\n").unwrap();
    std::fs::write(info.join("RECORD"), "lib.py,sha256=f98R1M2T4PbmabGt0Die3re49w0FyoIgD3o8OuIHEcQ,6\n").unwrap();
    std::fs::write(info.join("METADATA"), "Name: lib\nVersion: 1.0\n").unwrap();
    if let Some(direct) = direct {
        std::fs::write(info.join("direct_url.json"), direct).unwrap();
    }
}

#[test]
fn a_package_of_an_environment_has_the_version_of_its_content_or_of_its_work_tree() {
    let git = json!({"url": "https://github.com/acme/lib", "vcs_info": {"vcs": "git", "commit_id": COMMIT}}).to_string();
    let archive = json!({"url": "file:///w/dist/lib-1.0.tar.gz", "archive_info": {"hash": format!("sha256={SUM}"), "hashes": {"sha256": SUM}}}).to_string();
    let local = json!({"url": "file:///w/lib", "dir_info": {}}).to_string();
    let uv = format!("[[package]]\nname = \"lib\"\nversion = \"1.0\"\nsource = {{ git = \"https://github.com/acme/lib?rev=main#{COMMIT}\" }}\n");
    let poetry = format!("[[package]]\nname = \"lib\"\nversion = \"1.0\"\nfiles = [{{ file = \"lib-1.0.tar.gz\", hash = \"sha256:{SUM}\" }}]\n");
    let mark = |text: &str| text.get(..12).map(|start| format!("1.0#{start}"));
    for (why, direct, lock, version) in [
        ("from a package index that nothing names", None, "", Some(OF_FILES.to_string())),
        ("a commit of the lock file", Some(git.as_str()), uv.as_str(), mark(COMMIT)),
        ("an archive of the lock file", Some(&archive), &poetry, mark(SUM)),
        ("a commit that no lock file names", Some(&git), "", None),
        ("an archive that no lock file names", Some(&archive), "", None),
        ("a folder", Some(&local), &uv, None),
        ("an address without a checksum", Some(r#"{"url": "https://site.example/lib.zip", "archive_info": {}}"#), &uv, None),
        ("metadata that cannot be read", Some("{"), &uv, None),
    ] {
        let (trees, state) = ([folder(), folder()], folder());
        let found = trees.each_ref().map(|tree| {
            tree.file("pyproject.toml", "[project]\nname = \"app\"\ndependencies = [\"lib\"]\n");
            tree.file(if lock.contains("source") { "uv.lock" } else { "poetry.lock" }, lock);
            tree.file(".venv/pyvenv.cfg", "version = 3.13.1\n");
            install(&tree.0.join(".venv/lib/python3.13/site-packages"), direct);
            let library = library(&call(tree, &state, &["list"], &[]));
            for asked in ["lib".to_string(), "lib==1.0".to_string(), format!("lib=={}", library["version"].as_str().unwrap())] {
                assert_eq!(call(tree, &state, &["resolve", &asked], &[])[0]["version"], library["version"], "{why}: {asked}");
            }
            library
        });
        let of_tree = version.is_none();
        assert_eq!(found.each_ref().map(|l| l["of_tree"] == true), [of_tree; 2], "{why}: {found:?}");
        assert_eq!(found[0]["version"] != found[1]["version"], of_tree, "{why}: {found:?}");
        assert!(version.is_none_or(|version| found[0]["version"] == version), "{why}: {found:?}");
    }
}

/// Only a lock file says which package index a package came from.
#[test]
fn a_package_of_another_index_than_pypi_has_the_version_of_its_checksums_or_of_its_work_tree() {
    let uv = |registry: &str, version: &str, wheels: &str| {
        format!("[[package]]\nname = \"Lib\"\nversion = \"{version}\"\nsource = {{ registry = \"{registry}\" }}\nwheels = [{wheels}]\n")
    };
    let hashed = |sum: &str| format!("{{ url = \"https://site.example/lib-1.0.whl\", hash = \"sha256:{sum}\" }},");
    let poetry = |source: &str| format!("[[package]]\nname = \"lib\"\nversion = \"1.0\"\nfiles = [{{file = \"lib-1.0.whl\", hash = \"sha256:{SUM}\"}}]\n{source}");
    let pylock = |index: &str, url: &str| {
        format!("[[packages]]\nname = \"lib\"\nversion = \"1.0\"\n{index}\n[[packages.wheels]]\nurl = \"{url}\"\n[packages.wheels.hashes]\nsha256 = \"{SUM}\"\n")
    };
    let (pypi, wheel) = ("https://pypi.org/simple", "{ path = \"lib-1.0.whl\" },");
    let (release, content) = (Some("1.0".to_string()), SUM.get(..12).map(|start| format!("1.0#{start}")));
    let legacy = "[package.source]\ntype = \"legacy\"\nurl = \"http://localhost:8000/simple\"\nreference = \"local\"\n";
    for (why, file, lock, version) in [
        ("nothing names the index", "requirements.txt", "lib==1.0\n".to_string(), Some(OF_FILES.to_string())),
        ("uv: PyPI", "uv.lock", uv(pypi, "1.0", &hashed(SUM)), release.clone()),
        ("uv: a folder of archives", "uv.lock", uv("wheels", "1.0", wheel), None),
        ("uv: a server", "uv.lock", uv("https://site.example/simple", "1.0", &hashed(SUM)), content.clone()),
        ("uv: two archives, one without a checksum", "uv.lock", uv("https://site.example/simple", "1.0", &(hashed(SUM) + wheel)), None),
        ("uv: a server for this version, and PyPI for another one", "uv.lock", uv("https://site.example/simple", "1.0", &hashed(SUM)) + &uv(pypi, "2.0", ""), content.clone()),
        ("uv: an environment that is older than the lock file", "uv.lock", uv("https://site.example/simple", "2.0", &hashed(SUM)), None),
        ("uv: PyPI and a folder", "uv.lock", uv(pypi, "1.0", "") + &uv("wheels", "1.0", wheel), None),
        ("Poetry: PyPI", "poetry.lock", poetry(""), release.clone()),
        ("Poetry: a server", "poetry.lock", poetry(legacy), content.clone()),
        ("pylock.toml of uv", "pylock.toml", pylock("index = \"http://localhost:8000/simple\"", "https://files.pythonhosted.org/lib-1.0.whl"), content.clone()),
        ("pylock.toml of pip: PyPI", "pylock.toml", pylock("", "https://files.pythonhosted.org/packages/lib-1.0.whl"), release.clone()),
        ("pylock.toml of pip: a server", "pylock.toml", pylock("", "http://localhost:8000/simple/lib-1.0.whl"), content),
    ] {
        let found = [folder(), folder()].map(|tree| {
            tree.file("pyproject.toml", "[project]\nname = \"app\"\ndependencies = [\"lib\"]\n");
            tree.file(file, &lock);
            tree.file(".venv/pyvenv.cfg", "version = 3.13.1\n");
            install(&tree.0.join(".venv/lib/python3.13/site-packages"), None);
            library(&call(&tree, &folder(), &["list"], &[]))
        });
        assert_eq!(found.each_ref().map(|l| l["of_tree"] == true), [version.is_none(); 2], "{why}: {found:?}");
        assert_eq!(found[0]["version"] != found[1]["version"], version.is_none(), "{why}: {found:?}");
        assert_eq!(found[0]["public"] == true, version == release, "{why}: {found:?}");
        assert!(version.is_none_or(|version| found[0]["version"] == version), "{why}: {found:?}");
    }
}

/// uv installs the project itself with a link to its folder. That must not end the takeover of its list.
#[test]
fn a_package_without_files_or_with_its_code_in_the_repository_belongs_to_no_work_tree() {
    let (tree, state, outside) = (folder(), folder(), folder());
    let at = |folder: &Path, more: &str| format!("{{\"url\": \"file://{}\", \"dir_info\": {{{more}}}}}", folder.display());
    tree.file("pyproject.toml", "[project]\nname = \"app\"\ndependencies = [\"lib\"]\n");
    tree.file(".venv/pyvenv.cfg", "version = 3.13.1\n");
    let site = tree.0.join(".venv/lib/python3.13/site-packages");
    let own = |direct: &str, record: &str| {
        install(&site, Some(direct));
        std::fs::write(site.join("lib-1.0.dist-info/RECORD"), record).unwrap();
    };
    for (why, direct, record, listed) in [
        ("the project itself", at(&tree.0, "\"editable\": true"), "__editable__.lib.pth,,\n", false),
        ("a part of a workspace", at(&tree.0.join("packages/lib"), "\"editable\": true"), "__editable__.lib.pth,,\n", false),
        ("a copy of a part of a workspace", at(&tree.0.join("packages/lib"), ""), "lib.py,,\n", false),
        ("a link to a folder outside of the repository", at(&outside.0, "\"editable\": true"), "__editable__.lib.pth,,\n", true),
        ("a compiled package", at(&outside.0, ""), "lib.so,,\n", true),
    ] {
        own(&direct, record);
        let list = call(&tree, &state, &["list"], &[]);
        assert_eq!(list.iter().any(|l| l["name"] == "lib"), listed, "{why}: {list:?}");
        assert!(list.iter().all(|l| l["of_tree"].is_null()), "{why}: {list:?}");
        let asked = library(&call(&tree, &state, &["resolve", "lib"], &[]));
        assert!(asked["missing"].is_string() && asked["version"] == "1.0", "PyPI is not asked for it: {why}: {asked}");
    }
}

/// All work trees of a repository read the saved answer of the build.
#[test]
fn a_local_package_that_the_build_of_one_work_tree_reports_is_missing_in_another_one() {
    let local = json!({"url": "file:///w/lib", "dir_info": {}});
    for (direct, shared) in [(Value::Null, true), (local, false)] {
        let (one, two, state, python) = (folder(), folder(), folder(), folder());
        install(&python.0.join("site"), None);
        let report = json!({"version": "1", "installed": [{"metadata": {"name": "lib", "version": "1.0"}, "metadata_location": python.0.join("site/lib-1.0.dist-info"), "direct_url": direct}]});
        python.program("python3", &format!("#!/bin/sh\ncat <<'END'\n{report}\nEND\n"));
        for tree in [&one, &two] {
            tree.file("requirements.txt", "lib\n");
        }
        let path = format!("{}:{}", python.0.display(), std::env::var("PATH").unwrap());
        let built = library(&call(&one, &state, &["list"], &[("SCRATCHCREW_BUILD_IN", one.0.to_str().unwrap()), ("PATH", &path)]));
        assert!(built["source"].is_string(), "{built}");
        assert_eq!(library(&call(&one, &state, &["list"], &[])), built, "the saved answer");
        let other = library(&call(&two, &state, &["list"], &[]));
        assert_eq!((other["source"].is_string(), other["missing"].is_string()), (shared, !shared), "{other}");
    }
}

#[test]
fn each_file_that_names_what_a_project_needs_gives_its_direct_packages() {
    let cases = [
        ("requirements-dev.txt", "Lib>=1\n"),
        ("pyproject.toml", "[project]\ndependencies = [\"lib>=1\"]\n"),
        ("pyproject.toml", "[project.optional-dependencies]\nall = [\"lib\"]\n"),
        ("pyproject.toml", "[dependency-groups]\ndev = [\"lib\"]\n"),
        ("pyproject.toml", "[tool.poetry.dependencies]\npython = \"^3.12\"\nLib = \"^1\"\n"),
        ("pyproject.toml", "[tool.poetry.dev-dependencies]\nlib = \"^1\"\n"),
        ("pyproject.toml", "[tool.poetry.group.test.dependencies]\nlib = { version = \"^1\" }\n"),
        ("Pipfile", "[packages]\nLib = \"*\"\n\n[requires]\npython_version = \"3.12\"\n"),
        ("Pipfile", "[dev-packages]\nlib = {version = \"==1.0\", index = \"corp\"}\n"),
    ];
    for (file, text) in cases {
        let (tree, state) = (folder(), folder());
        tree.file(file, text);
        tree.file(".venv/pyvenv.cfg", "version = 3.12.1\n");
        install(&tree.0.join(".venv/lib/python3.12/site-packages"), None);
        let found = call(&tree, &state, &["list"], &[]);
        assert_eq!(library(&found)["direct"], true, "{text}");
        // The entry with `reads` names files and no library.
        assert!(found.iter().all(|l| l["standard"] == true || l["name"] == "lib" || l["reads"].is_array()), "{text}: {found:?}");
    }
}

#[test]
fn the_caches_of_pip_and_of_pipenv_hold_proofs() {
    let home = folder();
    let output = Command::new(env!("CARGO_BIN_EXE_scratchcrew"))
        .args(["provider", "python", "caches"])
        .env("XDG_CACHE_HOME", &home.0)
        .envs([("PIPENV_CACHE_DIR", home.0.join("elsewhere")), ("PIP_CACHE_DIR", "".into())])
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    for place in ["pip/http-v2", "elsewhere/http-v2"] {
        let place = home.0.join(place).display().to_string();
        assert!(text.lines().any(|line| line == place), "{place}: {text}");
    }
}
