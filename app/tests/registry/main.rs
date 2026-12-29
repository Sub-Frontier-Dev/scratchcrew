//! The call "resolve" of each provider: one library from its package registry. The
//! registries are folders with `file://` addresses, so these tests need no network.
//! The tests at the end download small real packages. They run only with
//! `-- --ignored`. Needs tar.

mod dotnet;
mod jvm;
mod lua;
mod ruby;
mod servers;

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use scratchcrew_testing::Folder;
use serde_json::Value;

/// The sentences of a catalog, as the project ships them.
fn texts() -> scratchcrew_base::prompts::Parts {
    scratchcrew_base::prompts::Parts::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../worker"), scratchcrew_index::index::Catalog::TEXTS).unwrap()
}

/// The archives and the address of a folder of a registry.
trait Registry {
    fn zip(&self, name: &str, entries: &[(&str, &str)]) -> PathBuf;
    /// A tar.gz archive with the files below one top folder, as npm, crates.io and
    /// PyPI make them.
    fn tgz(&self, name: &str, top: &str, entries: &[(&str, &str)]) -> PathBuf;
    fn url(&self) -> String;
}

impl Registry for Folder {
    fn zip(&self, name: &str, entries: &[(&str, &str)]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        for (entry, text) in entries {
            zip.start_file(*entry, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    fn tgz(&self, name: &str, top: &str, entries: &[(&str, &str)]) -> PathBuf {
        let work = Folder::new("scratchcrew-registry");
        for (entry, text) in entries {
            work.file(&format!("{top}/{entry}"), text);
        }
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        assert!(Command::new("tar").arg("czf").arg(&path).arg("-C").arg(&work.0).arg(top).status().unwrap().success());
        path
    }

    fn url(&self) -> String {
        format!("file://{}", self.0.display())
    }
}

struct Answer {
    ok: bool,
    lines: Vec<Value>,
    errors: String,
}

/// Run "PROVIDER resolve TREE ARGUMENTS" with a cache and a state folder of its own.
fn resolve(provider: &str, tree: &Folder, cache: &Folder, arguments: &[&str], environment: &[(&str, &str)]) -> Answer {
    let answer = call(provider, "resolve", tree, cache, arguments, environment);
    // Only for Go, a file of the build tool can prove more than the project.
    let is_downloaded = |library: &Value| library["source"].as_str().is_some_and(|source| Path::new(source).starts_with(&cache.0));
    let is_served = |library: &Value| library["public"] == true && is_downloaded(library);
    if provider != "go" && answer.lines.iter().any(is_served) {
        let of_a_company: Vec<_> = environment.iter().copied().chain([("SCRATCHCREW_REGISTRIES_ARE_PUBLIC", "yes")]).collect();
        let other = call(provider, "resolve", &Folder::new("scratchcrew-registry"), cache, arguments, &of_a_company);
        assert!(!other.lines.iter().any(is_served), "a server that the user names proves nothing: {:?}", other.lines);
    }
    answer
}

/// Run "PROVIDER CALL TREE ARGUMENTS" with a cache and a state folder of its own.
fn call(provider: &str, call: &str, tree: &Folder, cache: &Folder, arguments: &[&str], environment: &[(&str, &str)]) -> Answer {
    let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
    command.args(["provider", provider]).arg(call).arg(&tree.0).args(arguments);
    command.env("SCRATCHCREW_CACHE", cache.0.join("cache")).env("SCRATCHCREW_STATE", cache.0.join("state")).env_remove("SCRATCHCREW_BUILD_IN");
    command.env("SCRATCHCREW_REGISTRIES_ARE_PUBLIC", "1");
    std::fs::create_dir_all(cache.0.join("state")).unwrap();
    for (key, value) in environment {
        command.env(key, value);
    }
    let output = command.output().unwrap();
    let lines = scratchcrew_testing::answers(&String::from_utf8_lossy(&output.stdout));
    Answer { ok: output.status.success(), lines, errors: String::from_utf8_lossy(&output.stderr).into_owned() }
}

impl Answer {
    fn one(&self) -> &Value {
        assert!(self.ok && self.lines.len() == 1, "{:?} {}", self.lines, self.errors);
        &self.lines[0]
    }

    /// The text of the file below the source of the library.
    fn read(&self, file: &str) -> String {
        let source = PathBuf::from(self.one()["source"].as_str().unwrap());
        if source.is_dir() {
            return std::fs::read_to_string(source.join(file)).unwrap();
        }
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&source).unwrap()).unwrap();
        std::io::read_to_string(zip.by_name(file).unwrap()).unwrap()
    }
}

/// A server that answers each call with this status and no file, and the count of its calls. It lives
/// as long as the test program.
fn answers(status: &'static str) -> (String, Arc<AtomicUsize>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            counted.fetch_add(1, Ordering::SeqCst);
            // Read the call first, because a connection that closes with unread bytes is reset.
            let mut call = std::io::BufReader::new(&stream);
            let mut line = String::new();
            while call.read_line(&mut line).is_ok_and(|bytes| bytes > 2) {
                line.clear();
            }
            write!(&stream, "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        }
    });
    (url, calls)
}

#[test]
fn no_error_of_a_provider_holds_a_login_of_a_registry() {
    for (provider, setting, name) in [
        ("jvm", "SCRATCHCREW_MAVEN_REPOSITORIES", "io.q:left:1.0"),
        ("node", "SCRATCHCREW_NPM_REGISTRY", "left"),
        ("python", "SCRATCHCREW_PYPI_URL", "left"),
        ("rust", "SCRATCHCREW_CRATES_INDEX", "left"),
        ("go", "GOPROXY", "example.com/left"),
        ("dotnet", "SCRATCHCREW_NUGET_URL", "left"),
        ("ruby", "SCRATCHCREW_RUBYGEMS_URL", "left"),
        ("lua", "SCRATCHCREW_LUAROCKS_URL", "left"),
        ("php", "SCRATCHCREW_PACKAGIST_URL", "left/left"),
    ] {
        for status in ["404 Not Found", "403 Forbidden", "503 Service Unavailable"] {
            let (tree, cache) = (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
            let (url, calls) = answers(status);
            // Some servers take a key in the path of their address.
            let address = format!("{}/feed/path-key", url.replace("http://", "http://reader:pass-word@"));
            let answer = resolve(provider, &tree, &cache, &[name], &[(setting, &address)]);
            assert!(!answer.ok && calls.load(Ordering::SeqCst) > 0, "{provider}, {status}: {}", answer.errors);
            assert!(answer.errors.contains(&url), "{provider}, {status} does not name the registry: {}", answer.errors);
            let shown = ["reader", "pass-word", "path-key"].into_iter().find(|part| answer.errors.contains(part));
            assert_eq!(shown, None, "{provider}, {status}: {}", answer.errors);
        }
    }
}

/// A registry can keep its files on another server, which must not learn the login for the registry.
#[test]
fn a_redirect_takes_no_login_to_another_server() {
    let (tree, cache) = (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
    // The server gives the head of each call that it gets, and leads to `target` if there is one.
    let serve = |target: Option<String>| {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (heads, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let lines = std::io::BufReader::new(&stream).lines().map_while(Result::ok).take_while(|line| !line.is_empty());
                heads.send(lines.collect::<Vec<_>>().join("\n").to_lowercase()).unwrap();
                let status = target.as_ref().map_or("404 Not Found".into(), |target| format!("302 Found\r\nLocation: {target}"));
                write!(&stream, "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            }
        });
        (address, heard)
    };
    let (files, asked) = serve(None);
    let (registry, first) = serve(Some(format!("http://{files}/lib")));
    let answer = resolve("go", &tree, &cache, &["example.com/left"], &[("GOPROXY", &format!("http://reader:pass-word@{registry}"))]);
    assert!(!answer.ok);
    assert!(first.recv().unwrap().contains("authorization: basic"), "the registry itself needs the login");
    let head = asked.recv().unwrap();
    assert!(!head.contains("authorization") && !head.contains("reader") && !head.contains("pass-word"), "{head}");
}

#[test]
fn node_gets_a_package_from_the_npm_registry() {
    let (tree, cache, registry) = (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
    let address = registry.url();
    let environment = [("SCRATCHCREW_NPM_REGISTRY", address.as_str())];
    let package = |name: &str, version: &str, shasum: &str| {
        let file = format!("{}-{version}.tgz", name.replace('/', "-"));
        let archive = registry.tgz(&file, "package", &[("package.json", &format!(r#"{{"name":"{name}"}}"#)), ("index.d.ts", "export declare const x: number")]);
        let about = serde_json::json!({"version": version, "dist": {"tarball": format!("file://{}", archive.display()), "shasum": shasum}});
        about.to_string()
    };
    registry.file("demo/latest", &package("demo", "2.1.0", ""));
    registry.file("@scope/demo/1.0.0", &package("@scope/demo", "1.0.0", ""));
    registry.file("bad/latest", &package("bad", "1.0.0", "0000"));

    let answer = resolve("node", &tree, &cache, &["demo"], &environment);
    assert_eq!(answer.one()["version"], "2.1.0");
    assert_eq!(answer.read("index.d.ts"), "export declare const x: number");
    assert!(answer.one()["include"].as_array().unwrap().contains(&Value::from(".d.ts")));
    for asked in ["resolve", "origin"] {
        assert_eq!(call("node", asked, &tree, &cache, &["@scope/demo@1.0.0"], &environment).one()["name"], "@scope/demo", "{asked}");
    }
    let answer = resolve("node", &tree, &cache, &["bad"], &environment);
    assert!(!answer.ok && answer.errors.contains("checksum"), "{}", answer.errors);
    let answer = resolve("node", &tree, &cache, &["absent"], &environment);
    assert!(!answer.ok && answer.errors.contains("has no absent"), "{}", answer.errors);
    // An installed package that the project does not name needs no download.
    tree.file("node_modules/deep/package.json", r#"{"name":"deep","version":"0.3.0"}"#);
    let answer = resolve("node", &tree, &cache, &["deep"], &environment);
    assert_eq!(answer.one()["source"].as_str().unwrap(), tree.0.join("node_modules/deep").to_str().unwrap());
    // The version of the lock file counts.
    tree.file("package.json", r#"{"dependencies": {"demo": "1"}}"#);
    tree.file("package-lock.json", r#"{"packages": {"node_modules/demo": {"version": "1.5.0", "resolved": "https://registry.npmjs.org/demo/-/demo-1.5.0.tgz"}}}"#);
    registry.file("demo/1.5.0", &package("demo", "1.5.0", ""));
    assert_eq!(resolve("node", &tree, &cache, &["demo"], &environment).one()["version"], "1.5.0");
    assert!(resolve("node", &tree, &cache, &["io.demo:core"], &environment).lines.is_empty());
}

#[test]
fn python_gets_a_wheel_or_a_source_archive_from_pypi() {
    let (tree, cache, index) = (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
    let address = index.url();
    let uv = Folder::new("scratchcrew-registry");
    let environment = [("SCRATCHCREW_PYPI_URL", address.as_str()), ("UV_CACHE_DIR", uv.0.to_str().unwrap()), ("PIP_CACHE_DIR", uv.0.to_str().unwrap())];
    let wheel = index.zip("files/demo_dist-1.0-py3-none-any.whl", &[("demo_mod/__init__.py", "def run(): ..."), ("demo_dist-1.0.dist-info/METADATA", "x")]);
    let sdist = index.tgz("files/other-2.0.tar.gz", "other-2.0", &[("src/other/__init__.py", "VALUE = 2")]);
    let file =
        |path: &Path, kind: &str| serde_json::json!({"filename": path.file_name().unwrap().to_str().unwrap(), "url": format!("file://{}", path.display()), "packagetype": kind});
    index.file("pypi/demo-dist/json", &serde_json::json!({"info": {"version": "1.0"}, "urls": [file(&sdist, "sdist"), file(&wheel, "bdist_wheel")]}).to_string());
    index.file("pypi/other/2.0/json", &serde_json::json!({"info": {"version": "2.0"}, "urls": [file(&sdist, "sdist")]}).to_string());

    // A pure wheel comes first, and it names the import names.
    let answer = resolve("python", &tree, &cache, &["demo-dist"], &environment);
    assert_eq!(answer.one()["names"], serde_json::json!(["demo_mod"]));
    assert_eq!(answer.read("demo_mod/__init__.py"), "def run(): ...");
    // With a version, in each form.
    for given in [&["other==2.0"][..], &["other", "2.0"], &["other@2.0"], &["other[extra]@2.0"]] {
        assert_eq!(resolve("python", &tree, &cache, given, &environment).one()["version"], "2.0", "{given:?}");
    }
    // A source archive is unpacked. The version can come from a requirements file.
    tree.file("requirements.txt", "Other[extra] == 2.0\n");
    let refused = resolve("python", &tree, &cache, &["other"], &environment);
    assert!(!refused.ok && refused.errors.contains("no public registry was asked for"), "{}", refused.errors);
    uv.file("wheels-v5/pypi/other/2.0-py3-none-any/other/__init__.py", "");
    let answer = resolve("python", &tree, &cache, &["other"], &environment);
    assert_eq!(answer.one()["version"], "2.0");
    assert_eq!(answer.read("src/other/__init__.py"), "VALUE = 2");
    // A well-known import name leads to its package, and the error says so.
    let answer = resolve("python", &tree, &cache, &["yaml"], &environment);
    assert!(!answer.ok && answer.errors.contains("belongs to the package PyYAML"), "{}", answer.errors);
    // An installed package is found by its import name.
    tree.file(".venv/pyvenv.cfg", "home = /nonexistent/bin\n");
    let site = ".venv/lib/python3.12/site-packages";
    tree.file(&format!("{site}/cv_mod/__init__.py"), "");
    tree.file(&format!("{site}/cv_dist-4.0.dist-info/RECORD"), "cv_mod/__init__.py,sha256=x,1\n");
    let answer = resolve("python", &tree, &cache, &["cv_mod"], &environment);
    assert_eq!(answer.one()["name"], "cv-dist");
    assert!(answer.one()["version"].as_str().unwrap().starts_with("4.0#"), "nothing says which index it came from");
    assert!(resolve("python", &tree, &cache, &["@scope/x"], &environment).lines.is_empty());
}

#[test]
fn rust_gets_a_crate_from_the_registry() {
    let (tree, cache, index, cargo) =
        (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
    let downloads = Folder::new("scratchcrew-registry");
    let (address, cargo_home) = (index.url(), cargo.0.to_str().unwrap().to_string());
    let environment = [("SCRATCHCREW_CRATES_INDEX", address.as_str()), ("CARGO_HOME", cargo_home.as_str())];
    index.file("config.json", &format!(r#"{{"dl": "{}"}}"#, downloads.url()));
    let lines = [
        r#"{"name":"demo","vers":"0.9.0","cksum":"","yanked":false}"#,
        r#"{"name":"demo","vers":"1.0.0","yanked":false}"#,
        r#"{"name":"demo","vers":"1.1.0","yanked":true}"#,
        r#"{"name":"demo","vers":"2.0.0-beta.1","yanked":false}"#,
    ];
    index.file("de/mo/demo", &lines.join("\n"));
    for version in ["0.9.0", "1.0.0"] {
        let archive = downloads.tgz(&format!("demo-{version}.crate"), &format!("demo-{version}"), &[("src/lib.rs", &format!("// {version}"))]);
        std::fs::create_dir_all(downloads.0.join(format!("demo/{version}"))).unwrap();
        std::fs::rename(archive, downloads.0.join(format!("demo/{version}/download"))).unwrap();
    }

    let answer = resolve("rust", &tree, &cache, &["demo"], &environment);
    assert_eq!(answer.one()["version"], "1.0.0");
    assert_eq!(answer.read("src/lib.rs"), "// 1.0.0");
    // The lock file decides the version.
    tree.file("Cargo.toml", "[package]\nname = \"app\"\n[dependencies]\ndemo = \"0.9\"\n");
    tree.file("Cargo.lock", "[[package]]\nname = \"demo\"\nversion = \"0.9.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"0a1b\"\n");
    cargo.file("registry/index/index.crates.io-1/.cache/de/mo/demo", "0a1b");
    assert_eq!(resolve("rust", &tree, &cache, &["demo"], &environment).read("src/lib.rs"), "// 0.9.0");
    // A crate that Cargo has unpacked already needs no download.
    cargo.file("registry/src/index.crates.io-1/demo-0.8.0/src/lib.rs", "// local");
    assert_eq!(resolve("rust", &tree, &cache, &["demo@0.8.0"], &environment).read("src/lib.rs"), "// local");
    assert_eq!(call("rust", "origin", &tree, &cache, &["demo@0.8.0"], &environment).one()["version"], "0.8.0");
    let answer = resolve("rust", &tree, &cache, &["absent"], &environment);
    assert!(!answer.ok && answer.errors.contains("crates.io has no crate absent"), "{}", answer.errors);
    assert!(resolve("rust", &tree, &cache, &["io.demo:core"], &environment).lines.is_empty());
}

#[test]
fn go_gets_a_module_from_the_proxy() {
    let (tree, cache, proxy, modules) =
        (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
    let (address, cache_folder) = (proxy.url(), modules.0.to_str().unwrap().to_string());
    let environment = [("GOPROXY", address.as_str()), ("GOMODCACHE", cache_folder.as_str()), ("GOFLAGS", "")];
    proxy.file("example.org/lib/@latest", r#"{"Version":"v1.2.0"}"#);
    proxy.file("example.org/lib/@v/v1.2.0.info", r#"{"Version":"v1.2.0"}"#);
    proxy.zip("example.org/lib/@v/v1.2.0.zip", &[("example.org/lib@v1.2.0/lib.go", "package lib"), ("example.org/lib@v1.2.0/sub/pkg/p.go", "package pkg")]);
    proxy.file("example.org/lib/v2/@v/v2.0.0.info", r#"{"Version":"v2.0.0"}"#);
    proxy.zip("example.org/lib/v2/@v/v2.0.0.zip", &[("example.org/lib/v2@v2.0.0/lib.go", "package lib // v2")]);

    let answer = resolve("go", &tree, &cache, &["example.org/lib"], &environment);
    assert_eq!(answer.one()["name"], "example.org/lib");
    assert!(answer.one()["version"].as_str().unwrap().starts_with("v1.2.0#"), "the proxy is not the public one");
    assert_eq!(answer.read("sub/pkg/p.go"), "package pkg");
    // go.mod of the project decides the version, also of a path with a major version.
    let project = Folder::new("scratchcrew-registry");
    project.file("go.mod", "module app\n\ngo 1.22\n\nrequire example.org/lib/v2 v2.0.0\n");
    let refused = resolve("go", &project, &cache, &["example.org/lib"], &environment);
    assert!(!refused.ok && refused.errors.contains("no public registry was asked for"), "{}", refused.errors);
    modules.file("cache/download/sumdb/sum.golang.org/lookup/example.org/lib/v2@v2.0.0", "");
    assert_eq!(resolve("go", &project, &cache, &["example.org/lib"], &environment).one()["name"], "example.org/lib/v2");
    // A package path leads to its module, and a major version to the path with it.
    assert_eq!(resolve("go", &tree, &cache, &["example.org/lib/sub/pkg@v1.2.0"], &environment).one()["name"], "example.org/lib");
    let answer = resolve("go", &tree, &cache, &["example.org/lib", "v2.0.0"], &environment);
    assert_eq!(answer.one()["name"], "example.org/lib/v2");
    assert_eq!(answer.read("lib.go"), "package lib // v2");
    // A zip that does not match go.sum of the project is refused.
    let other = Folder::new("scratchcrew-registry");
    other.file("go.mod", "module app\n\ngo 1.22\n");
    other.file("go.sum", "example.org/lib v1.2.0 h1:AAAA=\n");
    modules.file("cache/download/sumdb/sum.golang.org/lookup/example.org/lib@v1.2.0", "");
    let answer = resolve("go", &other, &Folder::new("scratchcrew-registry"), &["example.org/lib@v1.2.0"], &environment);
    assert!(!answer.ok && answer.errors.contains("does not match go.sum"), "{}", answer.errors);
    let answer = resolve("go", &tree, &cache, &["example.org/absent"], &environment);
    assert!(!answer.ok && answer.errors.contains("has no module"), "{}", answer.errors);
    assert!(resolve("go", &tree, &cache, &["serde"], &environment).lines.is_empty());
}

/// Downloads of small real packages. Run with: cargo test --test registry -- --ignored
#[test]
#[ignore = "needs the network"]
fn real_registries_give_small_packages() {
    let (tree, empty, tools) = (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
    let ilspy = tools.program("ilspycmd", "#!/bin/sh\nexit 0\n");
    let (nothing, decompiler) = (empty.0.to_str().unwrap().to_string(), ilspy.to_str().unwrap().to_string());
    let isolated = [("CARGO_HOME", nothing.as_str()), ("GOMODCACHE", nothing.as_str()), ("NUGET_PACKAGES", nothing.as_str()), ("SCRATCHCREW_ILSPY", decompiler.as_str())];
    let cases = [
        ("jvm", "javax.inject:javax.inject:1", "javax/inject/Inject.java"),
        ("node", "is-number@7.0.0", "index.js"),
        ("python", "six==1.16.0", "six.py"),
        ("rust", "cfg-if@1.0.0", "src/lib.rs"),
        ("go", "github.com/google/uuid@v1.6.0", "uuid.go"),
        ("lua", "inspect@3.1.1-0", "inspect.lua-3.1.1/inspect.lua"),
        ("ruby", "rack@3.1.8", "lib/rack.rb"),
    ];
    let cache = Folder::new("scratchcrew-registry");
    for (provider, name, file) in cases {
        let answer = resolve(provider, &tree, &cache, &[name], &isolated);
        assert!(!answer.read(file).is_empty(), "{provider} {name}");
    }
    let answer = resolve("dotnet", &tree, &cache, &["Newtonsoft.Json@13.0.3"], &isolated);
    assert!(answer.one()["fetch"].as_str().unwrap().contains("Newtonsoft.Json.dll"));
}

/// `scratchcrew index --library` with the real providers, for a build-time module of a
/// framework that no build file names. A stand-in replaces the graph program.
/// Run with: cargo test --test registry -- --ignored
#[tokio::test]
#[ignore = "needs the network"]
async fn a_library_outside_the_build_is_indexed_from_its_registry() {
    let (repo, cache, graph) = (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
    scratchcrew_testing::git(&repo.0, &["init", "-q"]).unwrap();
    let tool = graph.program(
        "graph",
        "#!/usr/bin/env python3\nimport json, sys\nasked = json.load(sys.stdin)\nanswer = {\"project\": asked.get(\"name\", \"repo\")} if sys.argv[3] == \"index_repository\" else {\"projects\": []}\nprint(json.dumps({\"content\": [{\"type\": \"text\", \"text\": json.dumps(answer)}], \"structuredContent\": answer}))\n",
    );
    // The program of a test links only the library, so a script starts each provider.
    let providers = Folder::new("scratchcrew-registry");
    for name in scratchcrew_providers::names() {
        providers.program(name, &format!("#!/bin/sh\nexec '{}' provider {name} \"$@\"\n", env!("CARGO_BIN_EXE_scratchcrew")));
    }
    let indexer = std::sync::Arc::new(scratchcrew_index::index::Indexer {
        providers: scratchcrew_index::index::provider::Providers { built_in: Vec::new(), folders: vec![providers.0.clone()] },
        ..scratchcrew_index::index::Indexer::plain(tool, cache.0.clone())
    });
    let name = "io.quarkus:quarkus-smallrye-openapi-deployment:3.15.1";
    let catalog = indexer.build(&repo.0, &[name.to_string()], None).await.unwrap();
    let project = "lib-maven-io.quarkus.quarkus-smallrye-openapi-deployment-3.15.1";
    assert!(catalog.text(&texts()).contains(&format!("Library \"{name}\": {project} (from its package registry)")), "{}", catalog.text(&texts()));
    let copy = cache.0.join("lib").join(project);
    assert!(copy.join("io/quarkus/smallrye/openapi/deployment/SmallRyeOpenApiProcessor.java").is_file());
}

#[test]
fn a_provider_asks_no_registry_while_the_way_to_the_web_is_closed() {
    let (tree, cache, cargo) = (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
    // A registry that would hear each connection: its socket listens, and nobody accepts.
    let registry = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    registry.set_nonblocking(true).unwrap();
    let site = registry.local_addr().unwrap().to_string();
    let (address, cargo_home) = (format!("http://{site}"), cargo.0.to_str().unwrap().to_string());
    let closed = |reached: &[&str]| serde_json::json!({"cause": {"kind": "answer", "status": 403, "page": 1}, "calls": 3, "keys": 3, "reached": reached}).to_string();
    let shut = closed(&[]);
    let environment = [("SCRATCHCREW_CRATES_INDEX", address.as_str()), ("CARGO_HOME", cargo_home.as_str()), ("SCRATCHCREW_WEB_CLOSED", shut.as_str())];
    let answer = resolve("rust", &tree, &cache, &["demo"], &environment);
    assert!(!answer.ok && answer.errors.contains("was not asked, as the way to the web is closed"), "{}", answer.errors);
    assert!(registry.accept().is_err(), "the registry got no connection");
    cargo.file("registry/src/index.crates.io-1/demo-0.8.0/src/lib.rs", "// local");
    assert_eq!(resolve("rust", &tree, &cache, &["demo@0.8.0"], &environment).read("src/lib.rs"), "// local", "a crate on this computer needs no web");
    let open_for_it = closed(&[&site]);
    let reached = [("SCRATCHCREW_CRATES_INDEX", address.as_str()), ("CARGO_HOME", cargo_home.as_str()), ("SCRATCHCREW_WEB_CLOSED", open_for_it.as_str())];
    // The registry answered before, so it is asked, and the test drops the connection unanswered.
    let asking = std::thread::spawn(move || {
        for _ in 0..200 {
            if let Ok((connection, _)) = registry.accept() {
                drop(connection);
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        false
    });
    assert!(!resolve("rust", &tree, &cache, &["demo"], &reached).ok);
    assert!(asking.join().unwrap(), "a registry that answered before is asked");
}
