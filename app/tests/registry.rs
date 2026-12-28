//! The call "resolve" of each provider: one library from its package registry. The
//! registries are folders with `file://` addresses, so these tests need no network.
//! The tests at the end download small real packages. They run only with
//! `-- --ignored`. Needs tar.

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
    call(provider, "resolve", tree, cache, arguments, environment)
}

/// Run "PROVIDER CALL TREE ARGUMENTS" with a cache and a state folder of its own.
fn call(provider: &str, call: &str, tree: &Folder, cache: &Folder, arguments: &[&str], environment: &[(&str, &str)]) -> Answer {
    let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
    command.args(["provider", provider]).arg(call).arg(&tree.0).args(arguments);
    command.env("SCRATCHCREW_CACHE", cache.0.join("cache")).env("SCRATCHCREW_STATE", cache.0.join("state")).env_remove("SCRATCHCREW_BUILD_IN");
    std::fs::create_dir_all(cache.0.join("state")).unwrap();
    for (key, value) in environment {
        command.env(key, value);
    }
    let output = command.output().unwrap();
    let lines = String::from_utf8_lossy(&output.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    Answer { ok: output.status.success(), lines, errors: String::from_utf8_lossy(&output.stderr).into_owned() }
}

/// The libraries of "jvm related TREE" with these registries, and with the build in the folder `state`.
fn related(tree: &Folder, cache: &Folder, registries: &str) -> Vec<Value> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
    command.args(["provider", "jvm", "related"]).arg(&tree.0).env("SCRATCHCREW_MAVEN_REPOSITORIES", registries);
    command.env("SCRATCHCREW_CACHE", cache.0.join("cache")).env("SCRATCHCREW_STATE", cache.0.join("state")).env_remove("SCRATCHCREW_BUILD_IN");
    let output = command.output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect()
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

#[test]
fn jvm_gets_sources_from_a_maven_repository() {
    let (tree, cache, repository, tools) =
        (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
    let javap = tools.program("bin/javap", "#!/bin/sh\nexit 0\n");
    let java_home = tools.0.to_str().unwrap().to_string();
    let urls = format!("{}/missing {}", repository.url(), repository.url());
    let environment = [("SCRATCHCREW_MAVEN_REPOSITORIES", urls.as_str()), ("JAVA_HOME", java_home.as_str())];
    let metadata =
        "<metadata><versioning><versions><version>1.0</version><version>1.10</version><version>1.9</version><version>2.0-RC1</version></versions></versioning></metadata>";
    repository.file("io/demo/demo-core/maven-metadata.xml", metadata);
    repository.zip("io/demo/demo-core/1.10/demo-core-1.10-sources.jar", &[("io/demo/Core.java", "class Core {}")]);
    repository.zip("io/demo/demo-core/1.0/demo-core-1.0-sources.jar", &[("io/demo/Core.java", "class Old {}")]);

    // Without a version: the newest stable one.
    let answer = resolve("jvm", &tree, &cache, &["io.demo:demo-core"], &environment);
    assert_eq!(answer.one()["name"], "io.demo.demo-core");
    assert_eq!(answer.one()["version"], "1.10");
    assert_eq!(answer.read("io/demo/Core.java"), "class Core {}");
    // With a version, in each form. Gradle writes the kind of a file after an `@`.
    for given in [
        &["io.demo:demo-core:1.0"][..],
        &["io.demo:demo-core", "1.0"],
        &["io.demo:demo-core@1.0"],
        &["io.demo:demo-core:1.0@aar"],
        &["io.demo:demo-core:1.0@tar.bz2"],
        &["io.demo:demo-core:1.0@klib"],
    ] {
        assert_eq!(resolve("jvm", &tree, &cache, given, &environment).read("io/demo/Core.java"), "class Old {}", "{given:?}");
    }
    let given = ["io.demo:demo-core:1.0", "1.10"];
    assert_eq!(resolve("jvm", &tree, &cache, &given, &environment).one()["version"], "1.10", "the version after the space counts");
    assert_eq!(resolve("jvm", &tree, &cache, &["io.demo:demo-core@aar"], &environment).one()["version"], "1.10", "a kind is no version");
    repository.zip("io/demo/demo-core/Finch.RELEASE/demo-core-Finch.RELEASE-sources.jar", &[("io/demo/Core.java", "class Finch {}")]);
    for given in [&["io.demo:demo-core", "Finch.RELEASE"][..], &["io.demo:demo-core@Finch.RELEASE"], &["io.demo:demo-core:Finch.RELEASE"]] {
        assert_eq!(resolve("jvm", &tree, &cache, given, &environment).read("io/demo/Core.java"), "class Finch {}", "{given:?}");
    }
    let absent = resolve("jvm", &tree, &cache, &["io.demo:demo-core", "LATEST"], &environment);
    assert!(!absent.ok && absent.lines.is_empty(), "no other version takes its place");

    // A short name and its version come from a platform of the last build.
    cache.file("state/resolved.json", r#"{"libraries": [], "managed": ["io.demo:demo-deployment:3.1"]}"#);
    repository.zip("io/demo/demo-deployment/3.1/demo-deployment-3.1-sources.jar", &[("D.java", "class D {}")]);
    let answer = resolve("jvm", &tree, &cache, &["demo-deployment"], &environment);
    assert_eq!((answer.one()["name"].as_str(), answer.one()["version"].as_str()), (Some("io.demo.demo-deployment"), Some("3.1")));

    // A version catalog of a Gradle build names libraries and plugins with versions.
    tree.file("settings.gradle.kts", "");
    tree.file("gradle/libs.versions.toml", "[versions]\ndemo = \"1.0\"\n[libraries]\ncore = { module = \"io.demo:demo-core\", version.ref = \"demo\" }\n[plugins]\ndemo = { id = \"io.demo.gradle\", version = \"4.2\" }\n");
    assert_eq!(resolve("jvm", &tree, &cache, &["demo-core"], &environment).one()["version"], "1.0");

    // A Gradle plugin id leads through its marker to the library with the code.
    repository.file("io/demo/gradle/io.demo.gradle.gradle.plugin/maven-metadata.xml", "<metadata><versioning><versions><version>9.9</version></versions></versioning></metadata>");
    repository.file(
        "io/demo/gradle/io.demo.gradle.gradle.plugin/4.2/io.demo.gradle.gradle.plugin-4.2.pom",
        "<project xmlns=\"http://maven.apache.org/POM/4.0.0\"><dependencies><dependency><groupId>io.demo</groupId><artifactId>demo-plugin</artifactId><version>4.2</version></dependency></dependencies></project>",
    );
    repository.zip("io/demo/demo-plugin/4.2/demo-plugin-4.2-sources.jar", &[("P.kt", "class P")]);
    assert_eq!(resolve("jvm", &tree, &cache, &["io.demo.gradle"], &environment).one()["name"], "io.demo.demo-plugin");

    // Without a sources archive: signatures from the compiled code, also of an Android
    // library.
    let classes = tools.zip("classes.jar", &[("io/demo/A.class", "compiled")]);
    let mut aar = zip::ZipWriter::new(std::fs::File::create(repository.0.join("x")).unwrap());
    aar.start_file("classes.jar", zip::write::SimpleFileOptions::default()).unwrap();
    aar.write_all(&std::fs::read(&classes).unwrap()).unwrap();
    aar.finish().unwrap();
    repository.file("io/demo/demo-android/1.0/.keep", "");
    std::fs::rename(repository.0.join("x"), repository.0.join("io/demo/demo-android/1.0/demo-android-1.0.aar")).unwrap();
    let answer = resolve("jvm", &tree, &cache, &["io.demo:demo-android:1.0"], &environment);
    assert_eq!((answer.one()["version"].as_str(), answer.one()["signatures"].as_bool()), (Some("1.0-signatures"), Some(true)));
    let jar = answer.one()["fetch"].as_str().unwrap();
    assert!(zip::ZipArchive::new(std::fs::File::open(jar).unwrap()).unwrap().by_name("io/demo/A.class").is_ok());
    assert!(javap.is_file());

    // Clear failures, and silence for names of other registries.
    let answer = resolve("jvm", &tree, &cache, &["io.demo:absent"], &environment);
    assert!(!answer.ok && answer.errors.contains("no repository knows io.demo:absent"), "{}", answer.errors);
    let answer = resolve("jvm", &tree, &cache, &["lodash"], &environment);
    assert!(!answer.ok && answer.errors.contains("group:artifact"), "{}", answer.errors);
    let answer = resolve("jvm", &tree, &cache, &["@types/node"], &environment);
    assert!(answer.ok && answer.lines.is_empty(), "{}", answer.errors);
}

#[test]
fn jvm_finds_the_other_modules_and_the_used_libraries_of_a_direct_library() {
    let (tree, cache, repository, jars) =
        (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
    let sources = jars.zip("s.jar", &[("io/q/X.java", "class X {}")]).display().to_string();
    let library = |group: &str, artifact: &str, direct: bool| serde_json::json!({"group": group, "artifact": artifact, "version": "1.0", "direct": direct, "sources": sources, "binary": sources});
    let built = [
        library("io.q", "q-ext", true),
        library("io.q", "q-ext-spi", false),
        library("org.used", "used", false),
        library("org.test", "t", false),
        library("org.far", "far", false),
    ];
    cache.file("state/resolved.json", &serde_json::json!({"tree": tree.0, "libraries": built, "managed": []}).to_string());
    let pom = |body: &str| format!("<project xmlns=\"http://maven.apache.org/POM/4.0.0\">{body}</project>");
    let dependency =
        |group: &str, artifact: &str, scope: &str| format!("<dependency><groupId>{group}</groupId><artifactId>{artifact}</artifactId><scope>{scope}</scope></dependency>");
    repository.file(
        "io/q/q-ext/1.0/q-ext-1.0.pom",
        &pom(&format!(
            "<parent><groupId>io.q</groupId><artifactId>q-ext-parent</artifactId><version>1.0</version></parent><dependencies>{}{}</dependencies>",
            dependency("org.used", "used", "compile"),
            dependency("org.test", "t", "test")
        )),
    );
    repository.file("io/q/q-ext-parent/1.0/q-ext-parent-1.0.pom", &pom("<modules><module>deployment</module><module>runtime</module><module>spi</module></modules>"));
    repository.file("io/q/q-ext-deployment/1.0/q-ext-deployment-1.0.pom", &pom(""));
    repository.zip("io/q/q-ext-deployment/1.0/q-ext-deployment-1.0-sources.jar", &[("io/q/deployment/Step.java", "class Step {}")]);
    let lines = related(&tree, &cache, &repository.url());
    let names: Vec<(&str, &str)> = lines.iter().map(|l| (l["name"].as_str().unwrap(), l["near"].as_str().unwrap())).collect();
    assert_eq!(names, [("io.q.q-ext-deployment", "io.q.q-ext"), ("io.q.q-ext-spi", "io.q.q-ext"), ("org.used.used", "io.q.q-ext")]);
    let deployment = &lines[0];
    assert!(deployment["source"].as_str().unwrap().ends_with("q-ext-deployment-1.0-sources.jar"), "{deployment}");
    assert_eq!((&deployment["direct"], &deployment["import"]), (&Value::from(false), &Value::from("import {folder}.{name};")));
    std::fs::remove_dir_all(repository.0.join("io/q/q-ext-deployment")).unwrap();
    assert_eq!(related(&tree, &cache, &repository.url()).len(), 3, "the downloaded module stays in the cache");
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

/// A build of `tree` with one direct library, io.q:q-ext, in the folder `state` of the cache.
fn one_direct_library(cache: &Folder, tree: &Folder) {
    let jar = cache.zip("s.jar", &[("io/q/X.java", "class X {}")]);
    let built = serde_json::json!({"group": "io.q", "artifact": "q-ext", "version": "1.0", "direct": true, "sources": jar, "binary": jar});
    cache.file("state/resolved.json", &serde_json::json!({"tree": tree.0, "libraries": [built], "managed": []}).to_string());
}

#[test]
fn only_the_registry_that_says_that_it_has_no_module_is_not_asked_for_it_again() {
    let (_held, port) = scratchcrew_testing::closed_port();
    let empty = Folder::new("scratchcrew-registry");
    // The registries of the first call, and whether the second call, to the registry `own` alone, still
    // asks for the module that `own` got in between.
    let cases = [
        ("the connection is refused", format!("http://127.0.0.1:{port}"), true),
        ("the registry is overloaded", answers("503 Service Unavailable").0, true),
        ("the registry wants a login", answers("401 Unauthorized").0, true),
        ("another registry has no such module", empty.url(), true),
        ("another registry has no such module, by HTTP", answers("404 Not Found").0, true),
        ("one registry has no such module and the next is away", format!("{} http://127.0.0.1:{port}", empty.url()), true),
        ("the same registry had no such module", "own".into(), false),
    ];
    for (case, first, asks) in cases {
        let (tree, cache, own) = (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
        one_direct_library(&cache, &tree);
        let first = if first == "own" { own.url() } else { first };
        assert!(related(&tree, &cache, &first).is_empty(), "{case}");
        own.file("io/q/q-ext-spi/1.0/q-ext-spi-1.0.pom", "<project/>");
        own.zip("io/q/q-ext-spi/1.0/q-ext-spi-1.0-sources.jar", &[("io/q/Spi.java", "class Spi {}")]);
        assert_eq!(related(&tree, &cache, &own.url()).len(), usize::from(asks), "{case}");
    }
}

#[test]
fn a_registry_is_not_asked_in_vain_and_no_password_of_its_address_is_kept() {
    for (status, once, again) in [
        // Without an answer, one question tells the state of the registry for this call.
        ("503 Service Unavailable", true, true),
        ("429 Too Many Requests", true, true),
        // Some registries refuse each file that they do not have, so this says nothing about the next file.
        ("403 Forbidden", false, true),
        ("404 Not Found", false, false),
    ] {
        let (tree, cache) = (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
        one_direct_library(&cache, &tree);
        let (url, calls) = answers(status);
        let with_user = |user: &str| url.replace("http://", &format!("http://{user}@"));
        assert!(related(&tree, &cache, &with_user("reader:pass-word-1")).is_empty(), "{status}");
        let first = calls.load(Ordering::SeqCst);
        assert_eq!(first == 1, once, "{status}: {first} calls");
        assert!(related(&tree, &cache, &with_user("reader:pass-word-2")).is_empty(), "{status}");
        assert_eq!(calls.load(Ordering::SeqCst) > first, again, "{status}: {first} calls, then {}", calls.load(Ordering::SeqCst));
        let kept = std::fs::read_to_string(cache.0.join("cache/maven-absent.json")).unwrap();
        assert!(!kept.contains("pass-word") && !kept.contains("reader"), "{kept}");
    }
}

#[test]
fn no_error_of_a_provider_holds_the_password_of_a_registry() {
    for (provider, setting, name) in [
        ("jvm", "SCRATCHCREW_MAVEN_REPOSITORIES", "io.q:left:1.0"),
        ("node", "SCRATCHCREW_NPM_REGISTRY", "left"),
        ("python", "SCRATCHCREW_PYPI_URL", "left"),
        ("rust", "SCRATCHCREW_CRATES_INDEX", "left"),
        ("go", "GOPROXY", "example.com/left"),
        ("dotnet", "SCRATCHCREW_NUGET_URL", "left"),
        ("ruby", "SCRATCHCREW_RUBYGEMS_URL", "left"),
    ] {
        for status in ["404 Not Found", "403 Forbidden", "503 Service Unavailable"] {
            let (tree, cache) = (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
            let (url, calls) = answers(status);
            let address = url.replace("http://", "http://reader:pass-word@");
            let answer = resolve(provider, &tree, &cache, &[name], &[(setting, &address)]);
            assert!(!answer.ok && calls.load(Ordering::SeqCst) > 0, "{provider}, {status}: {}", answer.errors);
            assert!(answer.errors.contains(&url), "{provider}, {status} does not name the registry: {}", answer.errors);
            assert!(!answer.errors.contains("reader") && !answer.errors.contains("pass-word"), "{provider}, {status}: {}", answer.errors);
        }
    }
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
    tree.file("package-lock.json", r#"{"packages": {"node_modules/demo": {"version": "1.5.0"}}}"#);
    registry.file("demo/1.5.0", &package("demo", "1.5.0", ""));
    assert_eq!(resolve("node", &tree, &cache, &["demo"], &environment).one()["version"], "1.5.0");
    assert!(resolve("node", &tree, &cache, &["io.demo:core"], &environment).lines.is_empty());
}

#[test]
fn python_gets_a_wheel_or_a_source_archive_from_pypi() {
    let (tree, cache, index) = (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
    let address = index.url();
    let environment = [("SCRATCHCREW_PYPI_URL", address.as_str())];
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
    tree.file(&format!("{site}/cv_dist-4.0.dist-info/RECORD"), "cv_mod/__init__.py,x,1\n");
    let answer = resolve("python", &tree, &cache, &["cv_mod"], &environment);
    assert_eq!((answer.one()["name"].as_str(), answer.one()["version"].as_str()), (Some("cv-dist"), Some("4.0")));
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
    tree.file("Cargo.lock", "[[package]]\nname = \"demo\"\nversion = \"0.9.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n");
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
    assert_eq!((answer.one()["name"].as_str(), answer.one()["version"].as_str()), (Some("example.org/lib"), Some("v1.2.0")));
    assert_eq!(answer.read("sub/pkg/p.go"), "package pkg");
    // go.mod of the project decides the version, also of a path with a major version.
    let project = Folder::new("scratchcrew-registry");
    project.file("go.mod", "module app\n\ngo 1.22\n\nrequire example.org/lib/v2 v2.0.0\n");
    assert_eq!(resolve("go", &project, &cache, &["example.org/lib"], &environment).one()["name"], "example.org/lib/v2");
    // A package path leads to its module, and a major version to the path with it.
    assert_eq!(resolve("go", &tree, &cache, &["example.org/lib/sub/pkg@v1.2.0"], &environment).one()["name"], "example.org/lib");
    let answer = resolve("go", &tree, &cache, &["example.org/lib", "v2.0.0"], &environment);
    assert_eq!(answer.one()["name"], "example.org/lib/v2");
    assert_eq!(answer.read("lib.go"), "package lib // v2");
    // A zip that does not match go.sum of the project is refused.
    let other = Folder::new("scratchcrew-registry");
    other.file("go.sum", "example.org/lib v1.2.0 h1:AAAA=\n");
    let answer = resolve("go", &other, &Folder::new("scratchcrew-registry"), &["example.org/lib@v1.2.0"], &environment);
    assert!(!answer.ok && answer.errors.contains("does not match go.sum"), "{}", answer.errors);
    let answer = resolve("go", &tree, &cache, &["example.org/absent"], &environment);
    assert!(!answer.ok && answer.errors.contains("has no module"), "{}", answer.errors);
    assert!(resolve("go", &tree, &cache, &["serde"], &environment).lines.is_empty());
}

#[test]
fn dotnet_gets_a_package_from_nuget() {
    let (tree, cache, feed, packages, tools) = (
        Folder::new("scratchcrew-registry"),
        Folder::new("scratchcrew-registry"),
        Folder::new("scratchcrew-registry"),
        Folder::new("scratchcrew-registry"),
        Folder::new("scratchcrew-registry"),
    );
    let ilspy = tools.program("ilspycmd", "#!/bin/sh\nexit 0\n");
    let (address, folder, decompiler) = (feed.url(), packages.0.to_str().unwrap().to_string(), ilspy.to_str().unwrap().to_string());
    let environment = [("SCRATCHCREW_NUGET_URL", address.as_str()), ("NUGET_PACKAGES", folder.as_str()), ("SCRATCHCREW_ILSPY", decompiler.as_str())];
    tree.file("App/App.csproj", "<Project><PropertyGroup><TargetFramework>net8.0</TargetFramework></PropertyGroup></Project>");
    feed.file("demo.lib/index.json", r#"{"versions": ["1.0.0", "2.0.0-beta"]}"#);
    feed.zip("demo.lib/1.0.0/demo.lib.1.0.0.nupkg", &[("lib/net9.0/Demo.Lib.dll", "new"), ("lib/net6.0/Demo.Lib.dll", "fits"), ("lib/netstandard2.0/Demo.Lib.dll", "old")]);
    feed.zip("source.only/1.0.0/source.only.1.0.0.nupkg", &[("contentFiles/cs/any/Helper.cs", "class Helper {}")]);

    // The newest stable version, and the libraries for the framework of the project.
    let answer = resolve("dotnet", &tree, &cache, &["Demo.Lib"], &environment);
    assert_eq!(answer.one()["version"], "1.0.0");
    let dlls: Vec<String> = serde_json::from_str(answer.one()["fetch"].as_str().unwrap()).unwrap();
    assert!(dlls.len() == 1 && dlls[0].ends_with("lib/net6.0/Demo.Lib.dll"), "{dlls:?}");
    // A source package gives its source files.
    let answer = resolve("dotnet", &tree, &cache, &["Source.Only/1.0.0"], &environment);
    assert_eq!(answer.read("contentFiles/cs/any/Helper.cs"), "class Helper {}");
    let answer = resolve("dotnet", &tree, &cache, &["Absent.Package"], &environment);
    assert!(!answer.ok && answer.errors.contains("nuget.org has no package Absent.Package"), "{}", answer.errors);

    // An installed package counts before nuget.org, also one in a fallback folder of NuGet.
    let shared = Folder::new("scratchcrew-registry");
    let dll = shared.file("inst.lib/3.0.0/lib/net8.0/Inst.Lib.dll", "dll");
    let fallback = format!("/no/such/folder;{}", shared.0.display());
    let answer = resolve("dotnet", &tree, &cache, &["Inst.Lib/3.0.0"], &[environment[0], environment[1], environment[2], ("NUGET_FALLBACK_PACKAGES", fallback.as_str())]);
    let dlls: Vec<std::path::PathBuf> = serde_json::from_str(answer.one()["fetch"].as_str().unwrap()).unwrap();
    assert_eq!(dlls, [dll]);
}

/// A project that targets an older .NET than the SDK has gets the reference pack of its framework
/// from nuget.org during a build, and keeps it for later lists.
#[test]
fn dotnet_gets_the_reference_pack_of_an_older_framework_during_a_build() {
    let (tree, cache, feed, kit, tools) = (
        Folder::new("scratchcrew-registry"),
        Folder::new("scratchcrew-registry"),
        Folder::new("scratchcrew-registry"),
        Folder::new("scratchcrew-registry"),
        Folder::new("scratchcrew-registry"),
    );
    let ilspy = tools.program("ilspycmd", "#!/bin/sh\nexit 0\n");
    let dotnet = tools.program("dotnet", "#!/bin/sh\nexit 0\n");
    kit.file("packs/Microsoft.NETCore.App.Ref/10.0.1/ref/net10.0/System.Runtime.dll", "dll");
    // A framework that never existed, so that no .NET of this computer has it.
    tree.file("App/App.csproj", "<Project><PropertyGroup><TargetFramework>net1.7</TargetFramework></PropertyGroup></Project>");
    feed.file("microsoft.netcore.app.ref/index.json", r#"{"versions": ["1.7.10", "1.7.11", "9.0.0"]}"#);
    feed.zip("microsoft.netcore.app.ref/1.7.11/microsoft.netcore.app.ref.1.7.11.nupkg", &[("ref/net1.7/System.Runtime.dll", "dll"), ("ref/net1.7/System.Net.Http.dll", "dll")]);
    let std = |build: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
        command
            .args(["provider", "dotnet"])
            .arg("list")
            .arg(&tree.0)
            .env("SCRATCHCREW_CACHE", cache.0.join("cache"))
            .env("SCRATCHCREW_STATE", cache.0.join("state"))
            .env_remove("SCRATCHCREW_BUILD_IN");
        command.env("DOTNET_ROOT", &kit.0).env("SCRATCHCREW_ILSPY", &ilspy).env("SCRATCHCREW_DOTNET", &dotnet).env("SCRATCHCREW_NUGET_URL", feed.url());
        if build {
            command.env("SCRATCHCREW_BUILD_IN", &tree.0);
        }
        std::fs::create_dir_all(cache.0.join("state")).unwrap();
        let output = command.output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let lines: Vec<Value> = String::from_utf8_lossy(&output.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        lines.into_iter().find(|l| l["name"] == "std").unwrap()
    };
    assert!(std(false)["download"].as_str().unwrap().contains("scratchcrew index --build"), "the provider names the way");
    let built = std(true);
    assert_eq!(built["version"], "1.7.11", "the newest pack of the framework: {built}");
    assert!(built["fetch"].as_str().unwrap().contains("System.Net.Http.dll"));
    assert_eq!(std(false)["version"], "1.7.11", "the pack stays for a list without a build");
}

#[test]
fn lua_gets_a_source_rock_from_a_server_of_luarocks() {
    let (tree, cache, server) = (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
    let url = server.url();
    let resolve = |arguments: &[&str]| resolve("lua", &tree, &cache, arguments, &[("SCRATCHCREW_LUAROCKS_URL", &url), ("HOME", server.0.to_str().unwrap())]);
    tree.file("app-1.0-1.rockspec", "dependencies = { \"lua == 5.4\", \"zz-plain < 2\" }");
    server.file(
        "manifest-5.4.json",
        r#"{"commands": {}, "modules": {}, "repository": {"zz-plain": {"1.2-1": [{"arch": "src"}], "1.2-3": [{"arch": "src"}], "1.10-1": [], "1.11rc1-1": [], "2.0-1": [], "scm-1": []}, "zz-bare": {"1.0-1": [{"arch": "rockspec"}]}}}"#,
    );
    server.file("manifests/somebody/manifest-5.4.json", r#"{"repository": {"zz-plain": {"7.0-1": []}}}"#);
    let spec = |name: &str| format!("package = \"{name}\"\nsource = {{ url = \"git+https://127.0.0.1/somebody/{name}\", tag = \"v1\" }}\n");
    let plain = spec("zz-plain");
    // A path that leaves the folder never gets out of it.
    server.zip("zz-plain-1.10-1.src.rock", &[("zz-plain-1.10-1.rockspec", &plain), ("zz-plain/src/plain.lua", "-- 1.10"), ("../../escaped.lua", "-- out")]);
    server.zip("zz-plain-1.2-3.src.rock", &[("zz-plain-1.2-3.rockspec", &plain), ("zz-plain/src/plain.lua", "-- 1.2-3")]);
    server.zip("manifests/somebody/zz-plain-7.0-1.src.rock", &[("zz-plain/plain.lua", "-- somebody")]);
    server.file("zz-bare-1.0-1.rockspec", &spec("zz-bare"));

    let newest = resolve(&["ZZ-Plain"]);
    assert_eq!(
        (&newest.one()["name"], &newest.one()["version"], &newest.one()["ecosystem"]),
        (&"zz-plain".into(), &"1.10-1".into(), &"luarocks".into()),
        "the newest release that fits the rockspec"
    );
    assert_eq!(newest.read("zz-plain/src/plain.lua"), "-- 1.10");
    assert!(!cache.0.join("cache/escaped.lua").exists() && !cache.0.join("escaped.lua").exists());
    let given = resolve(&["zz-plain@1.2"]);
    assert_eq!((&given.one()["version"], given.read("zz-plain/src/plain.lua")), (&"1.2-3".into(), "-- 1.2-3".into()), "without a revision, the newest one");
    assert_eq!(resolve(&["zz-plain", "1.2-3"]).one()["version"], "1.2-3");
    assert_eq!(resolve(&["somebody/zz-plain@7.0"]).read("zz-plain/plain.lua"), "-- somebody");

    // An archive inside of the source rock.
    let inner = std::fs::read(cache.tgz("inner.tar.gz", "nested-1.0", &[("nested.lua", "-- nested")])).unwrap();
    let mut rock = zip::ZipWriter::new(std::fs::File::create(server.0.join("zz-nested-1.0-1.src.rock")).unwrap());
    rock.start_file("v1.0.tar.gz", zip::write::SimpleFileOptions::default()).unwrap();
    rock.write_all(&inner).unwrap();
    rock.finish().unwrap();
    assert_eq!(resolve(&["zz-nested@1.0-1"]).read("nested-1.0/nested.lua"), "-- nested");

    // Another project of the repository needs a version that this one excludes.
    tree.file("other/other-1.0-1.rockspec", "dependencies = { \"zz-plain >= 2\" }");
    assert_eq!(resolve(&["zz-plain"]).one()["version"], "1.10-1", "the first project counts");

    // An archive of a kind that `registry::unpack` does not read, and a rock without any code.
    for (name, held) in [("zz-bz", "v1.tar.bz2"), ("zz-xz", "v1.tar.xz"), ("zz-seven", "v1.7z"), ("zz-data", "data.bin")] {
        server.zip(&format!("{name}-1.0-1.src.rock"), &[(&format!("{name}-1.0-1.rockspec"), &spec(name)), (held, "x")]);
        let answer = resolve(&[&format!("{name}@1.0-1")]);
        let rock = answer.one();
        let why = rock["missing"].as_str().unwrap();
        assert!(why.contains(&format!("only: {held}, and refused: 127.0.0.1 is a private or local address")) && rock["source"].is_null(), "{rock}");
        assert_eq!(rock["download"], format!("whose code is at git+https://127.0.0.1/somebody/{name} at v1"));
    }

    let bare = resolve(&["zz-bare"]);
    assert_eq!(bare.one()["missing"], "luarocks.org has only its rockspec, and refused: 127.0.0.1 is a private or local address");
    assert_eq!(bare.one()["download"], "whose code is at git+https://127.0.0.1/somebody/zz-bare at v1");
    server.zip("zz-bare-1.0-1.src.rock", &[("zz-bare/bare.lua", "-- bare")]);
    assert_eq!(resolve(&["zz-bare"]).read("zz-bare/bare.lua"), "-- bare", "the code came to the server later");
    for (name, part) in [
        ("zz-none", "has no zz-none for Lua 5.4"),
        ("zz-plain@9", "the newest one is 2.0-1"),
        ("zz-plain@9.0-1", "has no zz-plain 9.0-1"),
        ("zz-plain@../x", "give a version of zz-plain"),
    ] {
        let answer = resolve(&[name]);
        assert!(!answer.ok && answer.errors.contains(part), "{name}: {}", answer.errors);
    }
    assert!(resolve(&["../zz-plain"]).lines.is_empty(), "no name of a rock");
}

/// The server has only the rockspec, and another host has the code.
#[test]
fn lua_gets_the_code_from_the_address_in_a_rockspec() {
    let (tree, cache, server) = (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
    let code = std::sync::Arc::new(std::sync::Mutex::new("-- one"));
    let served = code.clone();
    let archives = Folder::new("scratchcrew-registry");
    let host = scratchcrew_testing::http_server(move |path| {
        let code = *served.lock().unwrap();
        match path {
            "/tool-1.0.tar.gz" => ("200 OK", std::fs::read(archives.tgz("a.tgz", "tool-1.0", &[("tool.lua", code)])).unwrap()),
            "/tool.lua?raw=1" => ("200 OK", code.into()),
            "/page" => ("200 OK", b"<html>".to_vec()),
            "/login.zip" => ("401 Unauthorized", Vec::new()),
            _ => ("404 Not Found", Vec::new()),
        }
    });
    let (url, allowed) = (server.url(), format!("[\"{host}\"]"));
    let get = |name: &str, path: &str, allowed: &str| {
        server.file(&format!("{}.rockspec", name.replace('@', "-")), &format!("source = {{ url = 'http://{host}/{path}' }}"));
        resolve("lua", &tree, &cache, &[name], &[("SCRATCHCREW_LUAROCKS_URL", &url), ("HOME", server.0.to_str().unwrap()), ("SCRATCHCREW_ALLOW_HOSTS", allowed)])
    };
    for (name, path, why) in [("no-login@1-1", "login.zip", "asks for a login"), ("no-file@1-1", "none.zip", "is not there"), ("no-code@1-1", "page", "cannot unpack")] {
        assert!(get(name, path, &allowed).one()["missing"].as_str().unwrap().contains(why), "{path}");
    }
    // The address can lead to a service of this computer, so a private one needs the permission of the user.
    assert!(get("tool@1.0-1", "tool-1.0.tar.gz", "[]").one()["missing"].as_str().unwrap().contains("private or local address"));
    let release = get("tool@1.0-1", "tool-1.0.tar.gz", &allowed);
    let file = get("tool@2.0-1", "tool.lua?raw=1", &allowed);
    let moving = get("tool@scm-1", "tool.lua?raw=1", &allowed);
    assert_eq!([release.read("tool-1.0/tool.lua"), file.read("tool.lua"), moving.read("tool.lua")], ["-- one", "-- one", "-- one"]);
    // The host can change the file. The cache keeps that of a release, and the version names the content.
    *code.lock().unwrap() = "-- two";
    assert_eq!(get("tool@1.0-1", "tool-1.0.tar.gz", "[]").one()["version"], release.one()["version"]);
    let moved = get("tool@scm-1", "tool.lua?raw=1", &allowed);
    assert_eq!((moved.read("tool.lua"), moving.read("tool.lua")), ("-- two".into(), "-- one".into()));
    assert!(moved.one()["version"].as_str().unwrap().starts_with("scm-1#") && moved.one()["version"] != moving.one()["version"]);
    let origin = call("lua", "origin", &tree, &cache, &[&format!("tool@{}", release.one()["version"].as_str().unwrap())], &[("HOME", server.0.to_str().unwrap())]);
    assert!(origin.ok, "{}", origin.errors);
}

/// The code of a version in development moves on, and the index keeps one copy of each version.
#[test]
fn lua_names_the_content_of_a_version_in_development() {
    let (tree, cache, server) = (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
    let url = server.url();
    let asked = |arguments: &[&str]| resolve("lua", &tree, &cache, arguments, &[("SCRATCHCREW_LUAROCKS_URL", &url), ("HOME", server.0.to_str().unwrap())]);
    for version in ["scm-1", "dev-1", "2.0dev-1"] {
        let name = format!("zz-moving@{version}");
        let upload = |code: &str| server.zip(&format!("zz-moving-{version}.src.rock"), &[(&format!("zz-moving-{version}.rockspec"), "source = {}"), ("moving.lua", code)]);
        upload("-- one");
        let one = asked(&[&name]);
        let again = asked(&[&name]);
        assert_eq!((&again.one()["version"], again.read("moving.lua")), (&one.one()["version"], "-- one".into()));
        upload("-- two");
        let two = asked(&[&name]);
        assert_eq!((one.read("moving.lua"), two.read("moving.lua")), ("-- one".into(), "-- two".into()), "{name}");
        for answer in [&one, &two] {
            assert!(answer.one()["version"].as_str().unwrap().starts_with(&format!("{version}#")), "{:?}", answer.lines);
        }
        assert_ne!(one.one()["version"], two.one()["version"]);
        let marked = format!("zz-moving@{}", two.one()["version"].as_str().unwrap());
        assert_eq!(asked(&[&marked]).one()["version"], two.one()["version"], "the version of an answer is a version to ask for");
    }
}

/// The variables for a computer without Ruby. The last one asks for a build of the index.
fn without_ruby<'a>(address: &'a str, home: &'a Folder, tree: &'a Folder) -> [(&'static str, &'a str); 6] {
    let (home, build_in) = (home.0.to_str().unwrap(), tree.0.to_str().unwrap());
    let ruby = ("SCRATCHCREW_RUBY", "/nonexistent/ruby");
    [("SCRATCHCREW_RUBYGEMS_URL", address), ("HOME", home), ruby, ("GEM_HOME", ""), ("GEM_PATH", ""), ("SCRATCHCREW_BUILD_IN", build_in)]
}

/// Puts a gem on the server, and gives what the server says about it.
fn gem(registry: &Folder, full: &str, version: &str, platform: &str, entries: &[(&str, &str)]) -> Value {
    let sha = scratchcrew_testing::gem(&registry.0.join(format!("gems/{full}.gem")), entries).unwrap();
    serde_json::json!({"version": version, "platform": platform, "sha": sha, "gem_uri": "https://elsewhere.example/x.gem", "source_code_uri": "https://github.com/shop/demo/tree/v2", "homepage_uri": null})
}

#[test]
fn ruby_gets_a_gem_from_a_gem_server() {
    let (tree, cache, registry, home) =
        (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
    let (address, own) = (registry.url(), home.0.to_str().unwrap().to_string());
    let gems = format!("{own}/gems");
    let environment =
        [("SCRATCHCREW_RUBYGEMS_URL", address.as_str()), ("HOME", own.as_str()), ("SCRATCHCREW_RUBY", "/nonexistent/ruby"), ("GEM_HOME", gems.as_str()), ("GEM_PATH", "")];
    let files = [("lib/demo.rb", "module Demo; end"), ("test/demo_test.rb", "")];
    registry.file("api/v1/gems/demo.json", &gem(&registry, "demo-2.1.0", "2.1.0", "ruby", &files).to_string());
    registry.file("api/v2/rubygems/demo/versions/1.5.0.json", &gem(&registry, "demo-1.5.0-x86_64-linux-gnu", "1.5.0", "x86_64-linux-gnu", &files).to_string());
    let with = |key: &str, value: Value| {
        let mut about = gem(&registry, "bad-1.0", "1.0", "ruby", &files);
        about[key] = value;
        registry.file("api/v1/gems/bad.json", &about.to_string());
        resolve("ruby", &tree, &cache, &["bad"], &environment)
    };

    let answer = resolve("ruby", &tree, &cache, &["demo"], &environment);
    assert_eq!((&answer.one()["version"], &answer.one()["ecosystem"], &answer.one()["parts"]), (&"2.1.0".into(), &"rubygems".into(), &serde_json::json!(["lib"])));
    assert_eq!(answer.read("lib/demo.rb"), "module Demo; end");
    let left: Vec<_> = std::fs::read_dir(cache.0.join("cache/gems/demo")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    assert!(left.len() == 2 && left.contains(&"2.1.0.json".to_string()), "a download stays: {left:?}");
    // The version of the lock file counts, and a gem for one platform has the same Ruby files.
    tree.file("Gemfile.lock", "GEM\n  remote: https://rubygems.org/\n  specs:\n    demo (1.5.0-x86_64-linux-gnu)\n");
    assert_eq!(resolve("ruby", &tree, &cache, &["demo"], &environment).one()["version"], "1.5.0");
    // A gem that keeps its files in a folder of its own gets no line that requires them.
    assert_eq!(answer.one()["import"], "require \"{module/}\"");
    registry.file("api/v1/gems/deeper.json", &gem(&registry, "deeper-1.0", "1.0", "ruby", &[("lib/deeper/deeper.rb", "")]).to_string());
    assert_eq!(resolve("ruby", &tree, &cache, &["deeper"], &environment).one()["import"], Value::Null);
    // What the call got once needs no server.
    std::fs::remove_dir_all(registry.0.join("api/v2")).unwrap();
    for asked in ["resolve", "origin"] {
        assert_eq!(call("ruby", asked, &tree, &cache, &["demo@1.5.0"], &environment).one()["version"], "1.5.0", "{asked}");
    }
    for (key, value, problem) in [
        ("sha", Value::from("0000"), "checksum does not match"),
        ("sha", Value::Null, "no checksum"),
        ("version", Value::from("../../x"), "no version"),
        ("platform", Value::from("../x"), "no version"),
    ] {
        let answer = with(key, value);
        assert!(!answer.ok && answer.errors.contains(problem), "{key}: {}", answer.errors);
    }
    let answer = resolve("ruby", &tree, &cache, &["absent"], &environment);
    assert!(!answer.ok && answer.errors.contains("has no gem absent"), "{}", answer.errors);
    // An installed gem that the server does not have can be from anywhere.
    home.file("gems/gems/deep-0.3.0/lib/deep.rb", "");
    home.file("gems/specifications/deep-0.3.0.gemspec", "");
    let answer = resolve("ruby", &tree, &cache, &["deep", "0.3.0"], &environment);
    assert_eq!(answer.one()["source"].as_str().unwrap(), format!("{gems}/gems/deep-0.3.0"));
    assert!(answer.one()["version"].as_str().unwrap().starts_with("0.3.0#"));
    for name in ["io.demo:core", "@scope/x", "../x", "example.org/lib"] {
        assert!(resolve("ruby", &tree, &cache, &[name], &environment).lines.is_empty(), "{name}");
    }
}

#[test]
fn ruby_gets_the_build_of_a_gem_for_java() {
    let [tree, cache, registry, home] = std::array::from_fn(|_| Folder::new("scratchcrew-registry"));
    let (address, own) = (registry.url(), home.0.to_str().unwrap().to_string());
    let environment = [("SCRATCHCREW_RUBYGEMS_URL", address.as_str()), ("HOME", own.as_str()), ("SCRATCHCREW_RUBY", "/nonexistent/ruby")];
    let files = [("lib/demo.rb", "module Demo; end")];
    // The build for Java is another version than the gem for all platforms, and a server that does not know
    // the platform gives the other one.
    registry.file("api/v2/rubygems/both/versions/1.0.json", &gem(&registry, "both-1.0-java", "1.0", "java", &files).to_string());
    let java = resolve("ruby", &tree, &cache, &["both@1.0-java"], &environment);
    assert_eq!((&java.one()["version"], java.read("lib/demo.rb")), (&"1.0-java".into(), "module Demo; end".into()));
    let other = resolve("ruby", &tree, &cache, &["both@1.0-jruby"], &environment);
    assert!(!other.ok && other.errors.contains("has no gem both 1.0-jruby"), "{}", other.errors);
}

/// The project uses the gems that such a gem names, and calls nothing of the gem itself.
#[test]
fn a_direct_gem_without_code_makes_the_gems_that_it_uses_direct() {
    let [tree, cache, registry, home] = std::array::from_fn(|_| Folder::new("scratchcrew-registry"));
    for (name, text) in [("frame", ""), ("parts", "require 'records'"), ("records", "def find; end"), ("model", "def name; end")] {
        let about = gem(&registry, &format!("{name}-1.0"), "1.0", "ruby", &[(&format!("lib/{name}.rb"), text)]);
        registry.file(&format!("api/v2/rubygems/{name}/versions/1.0.json"), &about.to_string());
    }
    tree.file(
        "Gemfile.lock",
        "GEM\n  remote: https://rubygems.org/\n  specs:\n    frame (1.0)\n      parts\n    model (1.0)\n    parts (1.0)\n      records\n    records (1.0)\n      model\n\nDEPENDENCIES\n  frame\n",
    );
    let address = registry.url();
    let environment = without_ruby(&address, &home, &tree);
    let direct = |asked: &str, environment: &[(&str, &str)]| {
        let answer = call("ruby", asked, &tree, &cache, &[], environment);
        assert!(answer.ok, "{}", answer.errors);
        let gems = answer.lines.iter().filter(|line| line["ecosystem"] == "rubygems");
        gems.map(|line| (line["name"].as_str().unwrap().to_string(), line["direct"] == true, line["source"].is_string())).collect::<Vec<_>>()
    };
    let wanted = [("frame", true, true), ("model", false, false), ("parts", true, true), ("records", true, true)].map(|(name, direct, here)| (name.to_string(), direct, here));
    assert_eq!(direct("list", &environment), wanted);
    assert_eq!(direct("list", &environment[..5]), wanted, "a later list without the build");
    assert_eq!(direct("related", &environment[..5]), [wanted[1].clone()]);
}

#[test]
fn a_build_of_the_index_brings_the_public_gems_that_are_not_installed() {
    let [tree, cache, registry, home] = std::array::from_fn(|_| Folder::new("scratchcrew-registry"));
    for name in ["demo", "indirect", "private", "cloned"] {
        let about = gem(&registry, &format!("{name}-1.0"), "1.0", "ruby", &[(&format!("lib/{name}.rb"), "def call; end")]);
        registry.file(&format!("api/v2/rubygems/{name}/versions/1.0.json"), &about.to_string());
    }
    tree.file(
        "Gemfile.lock",
        "GIT\n  remote: https://example.org/cloned\n  revision: 0123456789abcdef\n  specs:\n    cloned (1.0)\n\n\
         GEM\n  remote: https://gems.example.org/\n  specs:\n    private (1.0)\n\n\
         GEM\n  remote: https://rubygems.org/\n  specs:\n    absent (1.0)\n    demo (1.0)\n      indirect\n    indirect (1.0)\n\n\
         DEPENDENCIES\n  absent\n  cloned!\n  demo\n  private!\n",
    );
    let address = registry.url();
    let environment = without_ruby(&address, &home, &tree);
    let with_sources = |environment: &[(&str, &str)]| {
        let answer = call("ruby", "list", &tree, &cache, &[], environment);
        assert!(answer.ok, "{}", answer.errors);
        let sources = answer.lines.iter().filter(|l| l["source"].is_string());
        sources.map(|l| format!("{} {}", l["name"].as_str().unwrap(), l["version"].as_str().unwrap())).collect::<Vec<_>>()
    };

    // A list without the build tool only reads files.
    assert!(with_sources(&environment[..5]).is_empty());
    // A gem that a command of the project put there can have other code than the public one.
    tree.file("vendor/bundle/ruby/3.4.0/gems/demo-1.0/lib/demo.rb", "def changed; end");
    tree.file("vendor/bundle/ruby/3.4.0/specifications/demo-1.0.gemspec", "");
    assert!(with_sources(&environment[..5]).iter().all(|demo| demo.starts_with("demo 1.0#")));
    // A gem of another source can be another one than the public gem of its name. An indirect gem
    // comes too if a command installed it, as each work tree would else have a copy of its own.
    assert_eq!(with_sources(&environment), ["demo 1.0"]);
    tree.file("vendor/bundle/ruby/3.4.0/gems/indirect-1.0/lib/indirect.rb", "");
    tree.file("vendor/bundle/ruby/3.4.0/specifications/indirect-1.0.gemspec", "");
    for environment in [&environment[..], &environment[..5]] {
        assert_eq!(with_sources(environment), ["demo 1.0", "indirect 1.0"]);
    }
    let other = resolve("ruby", &tree, &cache, &["demo@1.0#0123456789ab"], &environment);
    assert!(!other.ok && other.errors.contains("is not installed"), "the public gem is another content: {:?}", other.lines);
    let answer = resolve("ruby", &tree, &cache, &["demo"], &environment[..5]);
    assert_eq!(answer.read("lib/demo.rb"), "def call; end", "the copy of the server comes first");
    for version in ["1.0", "2.0"] {
        let answer = resolve("ruby", &tree, &cache, &["private", version], &environment);
        assert!(!answer.ok && answer.errors.contains("not get the gem private from rubygems.org"), "{}", answer.errors);
    }
}

#[test]
fn a_gem_that_is_code_of_the_repository_never_comes_from_the_gem_server() {
    let [tree, cache, registry, home] = std::array::from_fn(|_| Folder::new("scratchcrew-registry"));
    let released = gem(&registry, "own-3.0", "3.0", "ruby", &[("lib/own.rb", "")]).to_string();
    registry.file("api/v1/gems/own.json", &released);
    registry.file("api/v2/rubygems/own/versions/3.0.json", &released);
    let (address, home) = (registry.url(), home.0.to_str().unwrap());
    let environment = [("SCRATCHCREW_RUBYGEMS_URL", address.as_str()), ("HOME", home), ("SCRATCHCREW_RUBY", "/nonexistent/ruby"), ("GEM_HOME", ""), ("GEM_PATH", "")];
    let ask = |arguments: &[&str]| resolve("ruby", &tree, &cache, arguments, &environment);

    for folder in [".", "engines/own"] {
        tree.file("Gemfile.lock", &format!("PATH\n  remote: {folder}\n  specs:\n    own (0.0.1)\n"));
        for arguments in [&["own"][..], &["own", "0.0.1"], &["own@3.0"]] {
            let answer = ask(arguments);
            assert!(!answer.ok && answer.lines.is_empty() && answer.errors.contains("code of the repository"), "{folder} {arguments:?}: {}", answer.errors);
        }
    }
    // Another project of the repository can use the release.
    tree.file("shop/Gemfile.lock", "GEM\n  remote: https://rubygems.org/\n  specs:\n    own (3.0)\n");
    assert_eq!((&ask(&["own"]).one()["version"], &ask(&["own", "3.0"]).one()["version"]), (&"3.0".into(), &"3.0".into()));
    assert!(!ask(&["own", "0.0.1"]).ok);
}

#[test]
fn a_build_of_the_index_fails_if_the_gem_server_fails_and_still_brings_the_other_gems() {
    let [tree, cache, registry, home] = std::array::from_fn(|_| Folder::new("scratchcrew-registry"));
    for name in ["a-sum", "b-none", "c-version", "d-good"] {
        let mut about = gem(&registry, &format!("{name}-1.0"), "1.0", "ruby", &[("lib/x.rb", "")]);
        match name {
            "a-sum" => about["sha"] = Value::from("0000"),
            "b-none" => about["sha"] = Value::Null,
            "c-version" => about["version"] = Value::from("../x"),
            _ => {}
        }
        registry.file(&format!("api/v2/rubygems/{name}/versions/1.0.json"), &about.to_string());
    }
    let names = ["a-sum", "b-none", "c-version", "d-good"];
    let lines = |indent: &str, end: &str| names.iter().map(|name| format!("{indent}{name}{end}\n")).collect::<String>();
    tree.file("Gemfile.lock", &format!("GEM\n  remote: https://rubygems.org/\n  specs:\n{}\nDEPENDENCIES\n{}", lines("    ", " (1.0)"), lines("  ", "")));
    let (address, own, build_in) = (registry.url(), home.0.to_str().unwrap(), tree.0.to_str().unwrap());
    let list = |server: &str, more: &[(&str, &str)]| {
        let environment = [("SCRATCHCREW_RUBYGEMS_URL", server), ("HOME", own), ("SCRATCHCREW_RUBY", "/nonexistent/ruby"), ("GEM_HOME", ""), ("GEM_PATH", "")];
        call("ruby", "list", &tree, &cache, &[], &[&environment[..], more].concat())
    };
    let build = ("SCRATCHCREW_BUILD_IN", build_in);

    // While the way to the web is closed, the list holds what the computer has.
    let answer = list("http://127.0.0.1:9", &[build, ("SCRATCHCREW_WEB_CLOSED", r#"{"cause":{"kind":"refused"},"calls":3,"keys":3}"#)]);
    assert!(answer.ok && answer.lines.iter().any(|l| l["name"] == "d-good"), "{}", answer.errors);
    // Nothing listens on this port. Each gem after the first one would fail the same way.
    let answer = list("http://127.0.0.1:9", &[build]);
    assert!(!answer.ok && answer.errors.contains("a-sum 1.0") && !answer.errors.contains("b-none"), "{}", answer.errors);
    let answer = list(&address, &[build]);
    assert!(!answer.ok && names[..3].iter().all(|name| answer.errors.contains(name)) && !answer.errors.contains("d-good"), "{}", answer.errors);
    let answer = list(&address, &[]);
    assert!(answer.ok && answer.lines.iter().any(|l| l["name"] == "d-good" && l["source"].is_string()), "{}", answer.errors);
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
    std::fs::create_dir(repo.0.join(".git")).unwrap();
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
