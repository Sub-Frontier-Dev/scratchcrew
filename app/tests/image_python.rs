//! A Python project without `.venv` whose build command runs in a container image: the Python
//! provider asks pip of the build command for the packages, and reads those that only the image has.
//! The build command and the container program are made-up scripts, and the "image" is a folder. The
//! report of pip is a real one, with its folders moved to a place that no computer has.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use scratchcrew_index::index::Indexer;
use scratchcrew_testing::Folder;
use serde_json::{Value, json};

/// The sentences of a catalog, as the project ships them.
fn texts() -> scratchcrew_base::prompts::Parts {
    scratchcrew_base::prompts::Parts::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../worker"), scratchcrew_index::index::Catalog::TEXTS).unwrap()
}

/// The folder of the packages in the image. No computer has it.
const SITE: &str = "/scratchcrew-test-image/site-packages";

/// The folder of the packages in the real report.
const REPORTED: &str = "/usr/local/lib/python3.13/site-packages";

/// A Python of the build command that runs in an image and gives the report of its pip.
const PYTHON: &str = r#"#!/bin/sh
echo "$*" >> "$LOG/python"
[ "$*" = "-I -m pip --isolated --disable-pip-version-check inspect" ] || exit 2
cat "$REPORT"
"#;

/// A container program over two images. Only the image `sha256:b01dface` has files, in the folder `$IMAGE`.
const PODMAN: &str = r#"#!/bin/sh
echo "$*" >> "$LOG/podman"
case "$1" in
  images) printf 'sha256:0badc0de\n%s\n' "$IMAGES" ;;
  create) echo "container-${4#sha256:}" ;;
  cp)
    container=${2%%:*}
    place=${2#*:}
    [ "$container" = container-b01dface ] || exit 125
    tar -C "$IMAGE$(dirname "$place")" -cf - "$(basename "$place")" ;;
  rm) ;;
  *) exit 2 ;;
esac
"#;

struct Setup {
    project: Folder,
    bin: Folder,
    log: Folder,
    image: Folder,
}

impl Setup {
    fn new() -> Setup {
        let setup = Setup {
            project: Folder::new("scratchcrew-pyimage"),
            bin: Folder::new("scratchcrew-pyimage"),
            log: Folder::new("scratchcrew-pyimage"),
            image: Folder::new("scratchcrew-pyimage"),
        };
        setup.project.file("requirements.txt", "six==1.17.0\nattrs\njaraco.functools\n");
        setup.bin.program("python3", PYTHON);
        setup.bin.program("podman", PODMAN);
        let report = include_str!("data/pip-inspect.json").replace(REPORTED, SITE);
        setup.log.file("report.json", &report);
        let site = |name: &str, text: &str| setup.image.file(&format!("{}/{name}", SITE.trim_start_matches('/')), text);
        let package = |info: &str, name: &str, version: &str, files: &[&str]| {
            let record: String = files.iter().map(|f| format!("{f},sha256=x,1\n")).collect::<String>() + &format!("{info}/METADATA,sha256=x,1\n{info}/RECORD,,\n");
            site(&format!("{info}/RECORD"), &record);
            site(&format!("{info}/METADATA"), &format!("Metadata-Version: 2.1\nName: {name}\nVersion: {version}\n\nName: not-in-the-head\n"));
            for file in files {
                site(file, &format!("# {file}\ndef in_the_image(): pass\n"));
            }
        };
        package("six-1.17.0.dist-info", "six", "1.17.0", &["six.py", "__pycache__/six.cpython-313.pyc"]);
        package("attrs-25.3.0.dist-info", "attrs", "25.3.0", &["attr/__init__.py", "attr/_make.py", "attrs/__init__.py"]);
        package("jaraco.functools-4.1.0.dist-info", "jaraco.functools", "4.1.0", &["jaraco/functools/__init__.py", "jaraco/functools/__init__.pyi"]);
        package("jaraco.context-6.0.1.dist-info", "jaraco.context", "6.0.1", &["jaraco/context/__init__.py"]);
        package("more_itertools-11.2.1.dist-info", "more-itertools", "11.2.1", &["more_itertools/__init__.py"]);
        // The package pip lies in the image without a RECORD.
        site("pip-26.2.2.dist-info/METADATA", "Name: pip\nVersion: 26.2.2\n");
        std::os::unix::fs::symlink("/etc/passwd", setup.image.0.join(SITE.trim_start_matches('/')).join("attr/link.py")).unwrap();
        setup
    }

    fn command(&self, path: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
        command
            .env("PATH", path)
            .env("LOG", &self.log.0)
            .env("REPORT", self.log.0.join("report.json"))
            .env("IMAGE", &self.image.0)
            .env("IMAGES", "sha256:b01dface")
            .env("SCRATCHCREW_STATE", self.project.0.join(".state"))
            .env("SCRATCHCREW_CACHE", self.project.0.join(".cache"))
            .env_remove("SCRATCHCREW_BUILD_IN");
        std::fs::create_dir_all(self.project.0.join(".state")).unwrap();
        command
    }

    /// `scratchcrew provider python CALL ARGUMENTS`, with the made-up commands in front of `PATH`.
    fn provider(&self, call: &str, arguments: &[&Path], build: bool) -> std::process::Output {
        let mut command = self.command(&format!("{}:{}", self.bin.0.display(), std::env::var("PATH").unwrap_or_default()));
        command.args(["provider", "python", call]).args(arguments);
        if build {
            command.env("SCRATCHCREW_BUILD_IN", &self.project.0);
        }
        command.output().unwrap()
    }

    fn lines(&self, call: &str, arguments: &[&Path], build: bool) -> Vec<Value> {
        let output = self.provider(call, arguments, build);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    fn list(&self, build: bool) -> Vec<Value> {
        self.lines("list", &[&self.project.0], build)
    }

    fn calls(&self, program: &str) -> Vec<String> {
        std::fs::read_to_string(self.log.0.join(program)).unwrap_or_default().lines().map(String::from).collect()
    }

    fn fetch(&self, library: &Value, into: &str) -> (std::process::Output, PathBuf) {
        let target = self.project.0.join(into);
        std::fs::create_dir_all(&target).unwrap();
        (self.provider("fetch", &[Path::new(library["fetch"].as_str().unwrap()), &target], false), target)
    }
}

fn one<'a>(lines: &'a [Value], name: &str) -> &'a Value {
    lines.iter().find(|l| l["name"] == name).unwrap_or_else(|| panic!("no {name} in {lines:?}"))
}

fn key(library: &Value) -> Value {
    serde_json::from_str(library["fetch"].as_str().unwrap()).unwrap()
}

#[test]
fn a_package_that_only_the_image_of_the_build_has_is_read_out_of_the_image() {
    let setup = Setup::new();
    let lines = setup.list(true);
    let six = one(&lines, "six");
    assert!(six["missing"].is_null() && six["source"].is_null(), "{six}");
    assert_eq!((&six["direct"], &six["names"]), (&json!(true), &json!(["six"])));
    assert_eq!(
        key(six),
        json!({"image": "sha256:b01dface", "folder": SITE, "entries": ["six.py", "six-1.17.0.dist-info/METADATA"], "name": "six", "version": "1.17.0", "info": "six-1.17.0.dist-info"})
    );
    // A package can own several entries, and a namespace folder that packages share is none of them.
    assert_eq!((&one(&lines, "attrs")["parts"], &one(&lines, "attrs")["names"]), (&json!(["attr", "attrs"]), &json!(["attr", "attrs"])));
    assert_eq!(one(&lines, "jaraco-functools")["parts"], json!(["jaraco/functools"]));
    assert_eq!(one(&lines, "more-itertools")["direct"], false);
    assert_eq!(one(&lines, "pip")["missing"], "in the image of the build, the list of its files could not be read");
    assert_eq!(setup.calls("python"), ["-I -m pip --isolated --disable-pip-version-check inspect"]);

    // A call without a build uses what the build learned, and starts no build command.
    let later = setup.list(false);
    assert_eq!(one(&later, "six")["fetch"], six["fetch"]);
    assert_eq!(setup.calls("python").len(), 1);

    let (output, target) = setup.fetch(six, "made-six");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(std::fs::read_to_string(target.join("six.py")).unwrap().contains("def in_the_image"));
    let (output, target) = setup.fetch(one(&lines, "jaraco-functools"), "made-functools");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(target.join("jaraco/functools/__init__.pyi").is_file());
    assert!(!target.join("jaraco/context").exists(), "the copy holds a package that shares the namespace");
    let (output, target) = setup.fetch(one(&lines, "attrs"), "made-attrs");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(target.join("attr/_make.py").is_file() && target.join("attrs/__init__.py").is_file());
    assert!(!target.join("attr/link.py").exists());

    // What a direct package requires, where it comes from, and a package by its import name.
    let related = setup.lines("related", &[&setup.project.0], false);
    let shown: Vec<(&str, &str)> = related.iter().map(|l| (l["name"].as_str().unwrap(), l["near"].as_str().unwrap())).collect();
    assert_eq!(shown, [("more-itertools", "jaraco-functools")]);
    assert!(related[0]["fetch"].is_string());
    let origin = setup.lines("origin", &[&setup.project.0, Path::new("six")], false);
    assert_eq!(origin[0]["repository"], "https://github.com/benjaminp/six");
    let resolved = setup.lines("resolve", &[&setup.project.0, Path::new("attr")], false);
    assert_eq!((&resolved[0]["name"], &resolved[0]["fetch"]), (&json!("attrs"), &one(&lines, "attrs")["fetch"]));

    // Containers are made, read and removed. None starts, and no image is pulled.
    let calls = setup.calls("podman");
    let verbs: std::collections::BTreeSet<&str> = calls.iter().filter_map(|c| c.split(' ').next()).collect();
    assert_eq!(verbs, ["cp", "create", "images", "rm"].into(), "{calls:?}");
    assert!(calls.iter().filter(|c| c.starts_with("create ")).all(|c| c.contains("--pull=never")), "{calls:?}");
}

#[test]
fn a_build_without_pip_gives_a_note_and_keeps_what_an_earlier_build_reported() {
    let setup = Setup::new();
    let dependencies = |lines: &[Value]| one(lines, "dependencies")["missing"].as_str().unwrap().to_string();
    setup.bin.program("python3", "#!/bin/sh\necho '/usr/local/bin/python3: No module named pip' >&2\nexit 1\n");
    let note = dependencies(&setup.list(true));
    assert!(note.starts_with("no .venv in the repository, and the build lists no packages: python3 -I -m pip inspect in "), "{note}");
    assert!(note.contains(" finds no module pip: python3 -I -c with importlib.metadata failed: "), "{note}");
    // The calls without a build give the same note.
    assert_eq!(dependencies(&setup.list(false)), note);

    // Without a Python at all.
    let mut command = setup.command(&format!("{}:/scratchcrew-no-such-folder", setup.bin.0.display()));
    std::fs::remove_file(setup.bin.0.join("python3")).unwrap();
    let output = command.args(["provider", "python", "list"]).arg(&setup.project.0).env("SCRATCHCREW_BUILD_IN", &setup.project.0).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(String::from_utf8_lossy(&output.stdout).contains("there is no python3 or python on PATH"));

    // A build that reported packages once keeps them while the next one fails.
    setup.bin.program("python3", PYTHON);
    assert!(one(&setup.list(true), "six")["fetch"].is_string());
    setup.bin.program("python3", "#!/bin/sh\nexit 1\n");
    assert!(one(&setup.list(true), "six")["fetch"].is_string());
    // A report of a newer form is no answer.
    setup.bin.program("python3", "#!/bin/sh\necho '{\"version\": \"2\", \"installed\": []}'\n");
    assert!(one(&setup.list(true), "six")["fetch"].is_string());
}

/// A Python of the build command without pip, as in a virtual environment that uv made. It gives the
/// list of `importlib.metadata`, a real one with its folders moved.
const PYTHON_WITHOUT_PIP: &str = r#"#!/bin/sh
echo "$*" >> "$LOG/python"
case "$2" in
  -m) echo '/opt/venv/bin/python3: No module named pip' >&2; exit 1 ;;
  -c) cat "$LOG/listed.json" ;;
esac
"#;

#[test]
fn a_python_without_pip_gives_its_packages_through_the_standard_library() {
    let setup = Setup::new();
    let listed = include_str!("data/importlib-metadata.json").replace("/opt/venv/lib/python3.13/site-packages", SITE);
    setup.log.file("listed.json", &listed);
    setup.bin.program("python3", PYTHON_WITHOUT_PIP);
    let lines = setup.list(true);
    let calls = setup.calls("python");
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(calls[0].starts_with("-I -m pip ") && calls[1].starts_with("-I -c import importlib.metadata"), "{calls:?}");
    let six = one(&lines, "six");
    assert_eq!(key(six)["entries"], json!(["six.py", "six-1.17.0.dist-info/METADATA"]));
    assert_eq!(one(&lines, "jaraco-functools")["parts"], json!(["jaraco/functools"]));
    let (output, target) = setup.fetch(six, "made-six");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(std::fs::read_to_string(target.join("six.py")).unwrap().contains("def in_the_image"));
    let related = setup.lines("related", &[&setup.project.0], false);
    assert_eq!(related.iter().map(|l| l["name"].as_str().unwrap()).collect::<Vec<_>>(), ["more-itertools"]);

    // Both ways fail: the note names both reasons.
    let setup = Setup::new();
    setup.bin.program("python3", "#!/bin/sh\necho \"$*\" >> \"$LOG/python\"\ncase \"$2\" in\n  -m) echo '/opt/venv/bin/python3: No module named pip' >&2 ;;\n  -c) echo 'SyntaxError: invalid syntax' >&2 ;;\nesac\nexit 1\n");
    let note = one(&setup.list(true), "dependencies")["missing"].as_str().unwrap().to_string();
    assert!(note.starts_with("no .venv in the repository, and the build lists no packages: python3 -I -m pip inspect in "), "{note}");
    assert!(note.ends_with(" finds no module pip: python3 -I -c with importlib.metadata failed: SyntaxError: invalid syntax"), "{note}");
    // Another failure of pip does not ask the other way.
    let setup = Setup::new();
    setup.bin.program("python3", "#!/bin/sh\necho \"$*\" >> \"$LOG/python\"\necho 'ERROR: unknown command \"inspect\"' >&2\nexit 1\n");
    let note = one(&setup.list(true), "dependencies")["missing"].as_str().unwrap().to_string();
    assert!(note.ends_with("ERROR: unknown command \"inspect\""), "{note}");
    assert_eq!(setup.calls("python").len(), 1);
}

#[test]
fn a_copy_out_of_the_image_counts_only_for_the_package_of_its_key() {
    let setup = Setup::new();
    let six = one(&setup.list(true), "six").clone();
    setup.image.file(&format!("{}/six-1.17.0.dist-info/METADATA", SITE.trim_start_matches('/')), "Name: six\nVersion: 1.16.0\n");
    let (output, target) = setup.fetch(&six, "made");
    assert!(!output.status.success());
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(errors.contains("in the image of the build, could not be read: the folder") && errors.contains("does not hold the package six 1.17.0"), "{errors}");
    assert!(!target.exists(), "a copy of another package stays");

    // A key whose entries or folder of metadata could leave the target is refused before a container is made.
    let before = setup.calls("podman").len();
    let mut keys = Vec::new();
    for entry in ["../six.py", "/etc/passwd", "a/../../b", ""] {
        keys.push(json!({"image": "sha256:b01dface", "folder": SITE, "entries": [entry], "name": "six", "version": "1.17.0", "info": "six-1.17.0.dist-info"}));
    }
    keys.push(json!({"image": "sha256:b01dface", "folder": "/", "entries": ["six.py"], "name": "six", "version": "1.17.0", "info": "six-1.17.0.dist-info"}));
    for key in keys {
        let output = setup.provider("fetch", &[Path::new(&key.to_string()), &setup.project.0.join("made")], false);
        assert!(!output.status.success(), "{key}");
    }
    assert_eq!(setup.calls("podman").len(), before);
}

#[tokio::test]
async fn the_first_message_lists_the_package_of_the_image_as_a_library_project() {
    let setup = Setup::new();
    let (graph, providers, cache) = (Folder::new("scratchcrew-pyimage"), Folder::new("scratchcrew-pyimage"), Folder::new("scratchcrew-pyimage"));
    let path = format!("{}:{}", setup.bin.0.display(), std::env::var("PATH").unwrap_or_default());
    providers.program(
        "python",
        &format!(
            "#!/bin/sh\nPATH='{path}' LOG='{}' REPORT='{}' IMAGE='{}' IMAGES=sha256:b01dface exec '{}' provider python \"$@\"\n",
            setup.log.0.display(),
            setup.log.0.join("report.json").display(),
            setup.image.0.display(),
            env!("CARGO_BIN_EXE_scratchcrew")
        ),
    );
    scratchcrew_testing::git(&setup.project.0, &["init", "-q"]).unwrap();
    let indexer = Arc::new(Indexer {
        providers: scratchcrew_index::index::provider::Providers { built_in: Vec::new(), folders: vec![providers.0.clone()] },
        ..Indexer::plain(graph.program("graph", include_str!("data/graph.py")), cache.0.clone())
    });
    let catalog = indexer.build(&setup.project.0, &[], Some(&setup.project.0)).await.unwrap();
    let text = catalog.text(&texts());
    assert!(text.contains("Library projects: ") && text.contains("lib-python-six-1.17.0") && text.contains("lib-python-jaraco-functools-4.1.0"), "{text}");
    assert!(!text.contains("Not indexed: six"), "{text}");
    let copies = std::fs::read_dir(cache.0.join("lib")).unwrap().map(|entry| entry.unwrap().path());
    let copy = copies.into_iter().find(|copy| copy.is_dir() && copy.file_name().unwrap().to_string_lossy().starts_with("lib-python-jaraco-functools-4.1.0-")).unwrap();
    assert!(std::fs::read_to_string(copy.join("jaraco/functools/__init__.py")).unwrap().contains("def in_the_image"));
    assert!(!copy.join("jaraco/context").exists() && !copy.join("jaraco.functools-4.1.0.dist-info").exists());
}

/// The full path of a program on the `PATH` of the test, before the made-up programs come in front.
fn on_path(name: &str) -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).map(|folder| folder.join(name)).find(|p| p.is_file()).unwrap_or_else(|| panic!("no {name} on PATH"))
}

#[test]
fn the_index_says_for_each_asked_library_whether_it_holds_it_or_its_sources_are_not_here() {
    let setup = Setup::new();
    assert!(Command::new("git").arg("-C").arg(&setup.project.0).args(["init", "-q"]).status().unwrap().success());
    let (graph, settings, cache, state) =
        (Folder::new("scratchcrew-pyimage"), Folder::new("scratchcrew-pyimage"), Folder::new("scratchcrew-pyimage"), Folder::new("scratchcrew-pyimage"));
    // The made-up python3 comes first on PATH, so the graph program names the Python of the test.
    let script = graph.file("graph.py", include_str!("data/graph.py"));
    let program = graph.program("graph", &format!("#!/bin/sh\nexec '{}' '{}' \"$@\"\n", on_path("python3").display(), script.display()));
    let path = format!("{}:{}", setup.bin.0.display(), std::env::var("PATH").unwrap_or_default());
    let index = |names: &[&str]| -> Value {
        let mut command = setup.command(&path);
        command.arg("index").arg(&setup.project.0).arg("--build").arg("--json");
        for name in names {
            command.args(["--library", name]);
        }
        command
            .env("SCRATCHCREW_CONFIG_DIR", &settings.0)
            .env("SCRATCHCREW_CACHE_DIR", &cache.0)
            .env("SCRATCHCREW_STATE_DIR", &state.0)
            .env("SCRATCHCREW_GRAPH_BIN", &program)
            .env("SCRATCHCREW_INDEX_MEMORY_MB", "0")
            .env("SCRATCHCREW_PYPI_URL", "file:///scratchcrew-no-such-registry")
            .env("SCRATCHCREW_INDEX_RELATED", "0")
            .env("SCRATCHCREW_INDEX_DOCS", "0");
        let output = command.output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        serde_json::from_slice(&output.stdout).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&output.stdout)))
    };
    let held = index(&["six", "attr"]);
    // Nothing says which index the packages of an image came from, so each version has a mark of the files.
    for (library, name, project) in [(&held["libraries"][0], "six", "lib-python-six-1.17.0-"), (&held["libraries"][1], "attr", "lib-python-attrs-25.3.0-")] {
        assert_eq!((&library["name"], &library["reached"]["outcome"]), (&json!(name), &json!("held")), "{held}");
        let projects = library["reached"]["projects"].as_array().unwrap();
        assert!(projects.len() == 1 && projects[0]["from_registry"] == false && projects[0]["project"].as_str().unwrap().starts_with(project), "{held}");
    }

    // The image is gone: the package has no sources on this computer, and a read by hand finds none.
    std::fs::remove_dir_all(setup.image.0.join(SITE.trim_start_matches('/'))).unwrap();
    let gone = index(&["six"]);
    assert_eq!(gone["libraries"][0]["reached"]["outcome"], "not_here", "{gone}");
    let reason = gone["libraries"][0]["reached"]["reason"].as_str().unwrap();
    assert!(
        reason.starts_with("six 1.17.0#")
            && reason.contains(" is not indexed: in the image of the build, could not be read: no image of the container service has the folder of this package"),
        "{reason}"
    );

    // A name that neither the build nor its registry knows.
    let unknown = index(&["no-such-package"]);
    assert_eq!(unknown["libraries"][0]["reached"]["outcome"], "not_here", "{unknown}");
    assert!(unknown["libraries"][0]["reached"]["reason"].as_str().unwrap().contains("no package registry gives the library \"no-such-package\""), "{unknown}");
}
