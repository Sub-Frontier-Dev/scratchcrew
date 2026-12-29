//! The version that the provider `jvm` gives a library of a build. The index keeps one copy of a
//! version for all repositories, and a build tool also takes an archive that a build of this computer
//! made: from the local repository of Maven, from a folder of the project, or as a snapshot.

use std::io::Write;
use std::path::Path;
use std::process::Command;

use scratchcrew_testing::Folder;
use serde_json::{Value, json};

const CACHED: &str = "gradle/caches/modules-2/files-2.1/io.demo/lib";

struct Bed {
    home: Folder,
}

impl Bed {
    fn new() -> Bed {
        Bed { home: Folder::new("scratchcrew-jvm") }
    }

    fn command(&self, tree: &Folder, call: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
        std::fs::create_dir_all(self.home.0.join("state")).unwrap();
        command
            .args(["provider", "jvm", call[0]])
            .arg(&tree.0)
            .args(&call[1..])
            .env("HOME", &self.home.0)
            .env("SDKMAN_DIR", self.home.0.join("sdkman"))
            .env("JAVA_HOME", &self.home.0);
        command.env("SCRATCHCREW_STATE", self.home.0.join("state")).env("SCRATCHCREW_CACHE", self.home.0.join("cache"));
        command.env("SCRATCHCREW_GRADLE", self.home.0.join("gradle-with-libraries")).env("SCRATCHCREW_MAVEN_REPOSITORIES", "file:///no/such/repository");
        command.env_remove("SCRATCHCREW_BUILD_IN").env_remove("SCRATCHCREW_ALLOW_HOSTS");
        command
    }

    fn call(&self, tree: &Folder, call: &[&str], build: Option<&Folder>) -> Result<Vec<Value>, String> {
        let mut command = self.command(tree, call);
        match build {
            Some(build) => command.env("SCRATCHCREW_BUILD_IN", &build.0),
            None => command.env_remove("SCRATCHCREW_BUILD_IN"),
        };
        let output = command.output().unwrap();
        match output.status.success() {
            true => {
                let lines: Vec<Value> = String::from_utf8(output.stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
                let told = std::fs::read_to_string(self.home.0.join("state/resolved.json")).unwrap_or_default().contains("\"public\":true");
                assert!(told || lines.iter().all(|library| library.get("public").is_none()), "no file of a build tells Maven Central from another repository: {lines:?}");
                Ok(lines)
            }
            false => Err(String::from_utf8_lossy(&output.stderr).into()),
        }
    }

    /// The last build of the repository, that of `tree`, has the library `io.demo:lib` with these sources.
    fn built(&self, tree: &Folder, version: &str, sources: &Path) {
        self.built_from(tree, version, sources, false);
    }

    /// As `built`, and the build says whether the library came from a public repository.
    fn built_from(&self, tree: &Folder, version: &str, sources: &Path, public: bool) {
        let library = json!({"group": "io.demo", "artifact": "lib", "version": version, "direct": true, "public": public, "sources": sources});
        self.home.file("state/resolved.json", &json!({"tree": tree.0, "libraries": [library]}).to_string());
    }
}

fn project() -> Folder {
    let tree = Folder::new("scratchcrew-jvm");
    tree.file("settings.gradle", "");
    tree
}

fn lib(lines: &[Value]) -> &Value {
    lines.iter().find(|l| l["name"] == "io.demo.lib").unwrap()
}

/// What a version names: only itself, the content of its archive, or the archive of one work tree.
#[derive(Debug, PartialEq, Clone, Copy)]
enum Names {
    Release,
    Content,
    Tree,
}

#[test]
fn only_a_release_of_a_public_repository_has_a_version_without_a_mark() {
    use Names::*;
    let bed = Bed::new();
    let tree = project();
    let mut versions = Vec::new();
    let sha = "f5c31626260fcb1aba41a84cb59a3e7b6f1e87";
    let central = Some("#NOTE\nlib-1.0-sources.jar>central=\nlib-1.0.pom>central=\n");
    let stamped = "m2/io/demo/lib/1.0-SNAPSHOT/lib-1.0-20240101.120000-1-sources.jar";
    let snapshot = "m2/io/demo/lib/1.0-SNAPSHOT/lib-1.0-SNAPSHOT-sources.jar";
    // The version, the file of the sources, the list of Maven beside it, if its repository is public, and what the version names.
    for (version, file, list, public, names) in [
        ("1.0", &*format!("{CACHED}/1.0/f00d/lib-1.0-sources.jar"), None, true, Release),
        ("1.0", &format!("{CACHED}/1.0/f00d/lib-1.0-sources.jar"), None, false, Content),
        ("1.0", &format!("{CACHED}/1.0/{sha}/lib-1.0-sources.jar"), None, false, Content),
        ("1.0", "m2/io/demo/lib/1.0/lib-1.0-sources.jar", central, true, Release),
        ("1.0", "m2/io/demo/lib/1.0/lib-1.0-sources.jar", central, false, Content),
        ("1.0-20240101.120000-1", stamped, Some("lib-1.0-20240101.120000-1-sources.jar>feed=\n"), true, Release),
        ("1.0-20240101.120000-1", stamped, Some("lib-1.0-20240101.120000-1-sources.jar>feed=\n"), false, Content),
        // `mvn install`, also over a release that Maven downloaded before.
        ("1.0", "m2/io/demo/lib/1.0/lib-1.0-sources.jar", Some("lib-1.0-sources.jar>=\nlib-1.0.pom>=\n"), true, Tree),
        ("1.0", "m2/io/demo/lib/1.0/lib-1.0-sources.jar", Some("lib-1.0-sources.jar>central=\nlib-1.0-sources.jar>=\n"), true, Tree),
        ("1.0", "m2/io/demo/lib/1.0/lib-1.0-sources.jar", Some("lib-1.0.pom>central=\n"), false, Tree),
        ("1.0", "feed/io/demo/lib/1.0/lib-1.0-sources.jar", None, false, Tree),
        ("1.0-SNAPSHOT", &format!("{CACHED}/1.0-SNAPSHOT/f00d/lib-1.0-sources.jar"), None, true, Tree),
        ("1.0-SNAPSHOT", snapshot, Some("lib-1.0-SNAPSHOT-sources.jar>feed=\n"), false, Tree),
        ("1.0-SNAPSHOT", snapshot, Some("lib-1.0-SNAPSHOT-sources.jar>feed=\n"), false, Tree),
    ] {
        let sources = bed.home.file(file, &format!("content {}", versions.len()));
        let origins = sources.with_file_name("_remote.repositories");
        match list {
            Some(list) => std::fs::write(&origins, list).unwrap(),
            None => assert!(!origins.exists()),
        }
        bed.built_from(&tree, version, &sources, public);
        let list = bed.call(&tree, &["list"], None).unwrap();
        let library = lib(&list);
        let named = library["version"].as_str().unwrap();
        let found = if library["of_tree"] == true {
            Tree
        } else if named == version {
            Release
        } else {
            Content
        };
        assert_eq!(found, names, "{file}: {library}");
        assert!(named.starts_with(version) && library["source"] == sources.to_str().unwrap(), "{file}: {library}");
        if file.contains(sha) {
            assert_eq!(named, "1.0#00f5c3162626", "Gradle leaves the zeros at the start of the checksum out");
        }
        if names != Release {
            versions.push(named.to_string());
            for asked in ["lib", "io.demo:lib", &format!("io.demo:lib:{version}"), &format!("io.demo:lib:{named}")] {
                let found = bed.call(&tree, &["resolve", asked], None).unwrap();
                assert_eq!((&found[0]["version"], &found[0]["source"]), (&library["version"], &library["source"]), "{file}: {asked}");
            }
            let other = bed.call(&tree, &["resolve", &format!("io.demo:lib:{version}#0123456789ab")], None);
            assert!(other.is_err(), "another content: {other:?}");
        }
    }
    let count = versions.len();
    versions.sort();
    versions.dedup();
    assert_eq!(versions.len(), count, "each content has a version of its own: {versions:?}");
}

/// Two projects can name the same coordinate on two servers.
#[test]
fn an_archive_of_a_repository_that_is_not_public_stays_with_the_repository() {
    let (bed, tree) = (Bed::new(), project());
    let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let mut packed = |text: &str| {
        archive.start_file("Lib.java", zip::write::SimpleFileOptions::default()).unwrap();
        archive.write_all(text.as_bytes()).unwrap();
        std::mem::replace(&mut archive, zip::ZipWriter::new(std::io::Cursor::new(Vec::new()))).finish().unwrap().into_inner()
    };
    let mut found = Vec::new();
    for (server, public) in [("one", "0"), ("two", "0"), ("one", "0"), ("three", "1"), ("two", "0")] {
        let place = bed.home.0.join(server).join("io/demo/lib/1.0/lib-1.0-sources.jar");
        std::fs::create_dir_all(place.parent().unwrap()).unwrap();
        std::fs::write(&place, packed(server)).unwrap();
        let mut command = bed.command(&tree, &["resolve", "io.demo:lib:1.0"]);
        command.env("SCRATCHCREW_MAVEN_REPOSITORIES", format!("file://{}", bed.home.0.join(server).display())).env("SCRATCHCREW_REGISTRIES_ARE_PUBLIC", public);
        let output = command.output().unwrap();
        let library: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
        found.push(library["version"].as_str().unwrap_or_else(|| panic!("{server}: {library}")).to_string());
    }
    assert_eq!((&found[0], &found[1], &*found[3]), (&found[2], &found[4], "1.0"), "{found:?}");
    assert!(found[0].starts_with("1.0#") && found[1].starts_with("1.0#") && found[0] != found[1], "{found:?}");
}

#[test]
fn the_signatures_of_a_local_archive_name_its_content_too() {
    let bed = Bed::new();
    let tree = project();
    bed.home.program("bin/javap", "#!/bin/sh\nexit 0\n");
    let mut versions = Vec::new();
    for content in ["one", "two"] {
        let binary = bed.home.file("m2/io/demo/lib/1.0/lib-1.0.jar", content);
        let library = json!({"group": "io.demo", "artifact": "lib", "version": "1.0", "direct": true, "binary": binary});
        bed.home.file("state/resolved.json", &json!({"tree": tree.0, "libraries": [library]}).to_string());
        let list = bed.call(&tree, &["list"], None).unwrap();
        let version = lib(&list)["version"].as_str().unwrap().to_string();
        assert!(version.starts_with("1.0#") && version.ends_with("-signatures"), "{version}");
        let found = bed.call(&tree, &["resolve", &format!("io.demo:lib:{version}")], None).unwrap();
        assert_eq!((found[0]["version"].as_str(), &found[0]["signatures"]), (Some(version.as_str()), &true.into()));
        versions.push(version);
    }
    assert_ne!(versions[0], versions[1]);
}

#[test]
fn an_archive_of_the_project_is_the_one_of_each_work_tree() {
    let bed = Bed::new();
    bed.home.program("gradle-with-libraries", "#!/bin/sh\nprintf 'SCRATCHCREW-LIB\\tio.demo\\tlib\\t1.0\\tdirect\\t%s/libs/lib-1.0-sources.jar\\t\\n' \"$PWD\"\n");
    let [one, two, three, build] = [project(), project(), project(), project()];
    for (tree, content) in [(&one, "one"), (&two, "two"), (&build, "one")] {
        tree.file("libs/lib-1.0-sources.jar", content);
    }
    let first = bed.call(&one, &["list"], Some(&build)).unwrap();
    let second = bed.call(&two, &["list"], None).unwrap();
    for (tree, list) in [(&one, &first), (&two, &second)] {
        let library = lib(list);
        assert_eq!((library["source"].as_str(), &library["of_tree"]), (tree.0.join("libs/lib-1.0-sources.jar").to_str(), &true.into()), "{library}");
    }
    assert_ne!(lib(&first)["version"], lib(&second)["version"]);
    let third = bed.call(&three, &["list"], None).unwrap();
    assert!(lib(&third)["missing"].is_string(), "a work tree without the archive: {third:?}");
}

/// A build file can name a folder by its way from the work tree, such as `../feed`, and all work trees read the
/// saved answer of one build. The local repository of Maven and the cache of Gradle are the same for all.
#[test]
fn an_archive_beside_a_work_tree_is_not_the_one_of_the_others() {
    for (place, is_beside) in [("$PWD/../feed", true), ("$HOME/.m2/repository/io/demo/lib/1.0", false), ("$HOME/gradle/caches/modules-2/files-2.1/io.demo/lib/1.0/ab", false)] {
        for (kind, line) in [("sources", "%s\\t"), ("binary", "\\t%s")] {
            let bed = Bed::new();
            bed.home.program("bin/javap", "#!/bin/sh\nexit 0\n");
            let script =
                format!("#!/bin/sh\necho x >> \"$HOME/runs\"\nprintf 'SCRATCHCREW-LIB\\tio.demo\\tlib\\t1.0\\tdirect\\t{line}\\n' \"$(realpath \"{place}\")/lib-1.0.jar\"\n");
            bed.home.program("gradle-with-libraries", &script);
            let roots = [Folder::new("scratchcrew-jvm"), Folder::new("scratchcrew-jvm")];
            let trees = roots.each_ref().map(|root| {
                root.file("tree/settings.gradle", "");
                root.file("feed/lib-1.0.jar", root.0.to_str().unwrap());
                Folder(root.join("tree"))
            });
            for folder in [".m2/repository/io/demo/lib/1.0", "gradle/caches/modules-2/files-2.1/io.demo/lib/1.0/ab"] {
                bed.home.file(&format!("{folder}/lib-1.0.jar"), "of all");
            }
            let archive = |list: &[Value]| lib(list).get("source").or(lib(list).get("fetch")).map(|path| path.as_str().unwrap().to_string());
            let first = bed.call(&trees[0], &["list"], Some(&trees[0])).unwrap();
            let read = bed.call(&trees[1], &["list"], None).unwrap();
            assert_eq!(
                (archive(&read) == archive(&first), archive(&read).is_none(), lib(&read)["of_tree"] == true && lib(&read)["missing"].is_string()),
                (!is_beside, is_beside, is_beside),
                "{place}, {kind}: {read:?}"
            );
            if is_beside {
                let named = bed.call(&trees[1], &["resolve", "io.demo:lib:1.0"], None).unwrap();
                assert!(lib(&named)["missing"].is_string(), "no registry is asked for it: {named:?}");
            }
            let second = bed.call(&trees[1], &["list"], Some(&trees[1])).unwrap();
            let runs = std::fs::read_to_string(bed.home.join("runs")).unwrap().lines().count();
            assert_eq!(runs, if is_beside { 2 } else { 1 }, "{place}, {kind}: the build runs again only if it can tell more");
            assert_eq!(archive(&second).unwrap() != archive(&first).unwrap(), is_beside, "{place}, {kind}: {second:?}");
        }
    }
}

/// A worker can change the build files, and the provider runs outside of its network.
#[test]
fn a_repository_of_a_build_file_leads_to_a_private_host_only_with_a_permission() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let host = listener.local_addr().unwrap().to_string();
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = calls.clone();
    std::thread::spawn(move || {
        for _ in listener.incoming() {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    });
    let gradle = |url: &str| ("build.gradle", format!("repositories {{ maven {{ url '{url}' }} }}\ndependencies {{ api 'io.demo:lib:1.0' }}\n"));
    let maven = |url: &str| ("pom.xml", format!("<project><repositories><repository><url>{url}</url></repository></repositories><artifactId>lib</artifactId></project>"));
    for ((file, text), url) in
        ["", "somebody:ZZZ@"].into_iter().map(|login| format!("https://{login}{host}/repo")).flat_map(|url| [(gradle(&url), url.clone()), (maven(&url), url)])
    {
        let (bed, tree) = (Bed::new(), Folder::new("scratchcrew-jvm"));
        tree.file(file, &text);
        for (call, allowed) in [(&["resolve", "io.demo:lib"][..], false), (&["resolve", "io.demo:lib", "1.0"], false), (&["resolve", "io.demo:lib", "1.0"], true)] {
            let mut command = bed.command(&tree, call);
            command.env_remove("SCRATCHCREW_MAVEN_REPOSITORIES");
            if allowed {
                command.env("SCRATCHCREW_ALLOW_HOSTS", json!([host]).to_string());
            }
            let output = command.output().unwrap();
            let errors = String::from_utf8(output.stderr).unwrap();
            assert_eq!(calls.swap(0, std::sync::atomic::Ordering::SeqCst) > 0, allowed, "{file} {url} {call:?}: {errors}");
            assert_eq!(errors.contains("127.0.0.1 is a private or local address"), !allowed, "{file} {url} {call:?}: {errors}");
            assert!(!errors.contains("ZZZ"), "{errors}");
        }
    }
}
