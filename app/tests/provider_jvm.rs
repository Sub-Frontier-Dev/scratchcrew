//! The version that the provider `jvm` gives a library of a build. The index keeps one copy of a
//! version for all repositories, and a build tool also takes an archive that a build of this computer
//! made: from the local repository of Maven, from a folder of the project, or as a snapshot.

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

    fn call(&self, tree: &Folder, call: &[&str], build: Option<&Folder>) -> Result<Vec<Value>, String> {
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
        match build {
            Some(build) => command.env("SCRATCHCREW_BUILD_IN", &build.0),
            None => command.env_remove("SCRATCHCREW_BUILD_IN"),
        };
        let output = command.output().unwrap();
        match output.status.success() {
            true => Ok(String::from_utf8(output.stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()),
            false => Err(String::from_utf8_lossy(&output.stderr).into()),
        }
    }

    /// The last build of the repository has the library `io.demo:lib` with these sources.
    fn built(&self, version: &str, sources: &Path) {
        let library = json!({"group": "io.demo", "artifact": "lib", "version": version, "direct": true, "sources": sources});
        self.home.file("state/resolved.json", &json!({"libraries": [library]}).to_string());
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

#[test]
fn only_a_release_of_a_repository_has_a_version_without_a_mark() {
    let bed = Bed::new();
    let tree = project();
    let mut versions = Vec::new();
    // The version, the file of the sources, the list of Maven beside it, and whether it is a release.
    for (version, file, list, release) in [
        ("1.0", &*format!("{CACHED}/1.0/f00d/lib-1.0-sources.jar"), None, true),
        ("1.0", "m2/io/demo/lib/1.0/lib-1.0-sources.jar", Some("#NOTE\nlib-1.0-sources.jar>central=\nlib-1.0.pom>central=\n"), true),
        ("1.0-20240101.120000-1", "m2/io/demo/lib/1.0-SNAPSHOT/lib-1.0-20240101.120000-1-sources.jar", Some("lib-1.0-20240101.120000-1-sources.jar>feed=\n"), true),
        // `mvn install`, also over a release that Maven downloaded before.
        ("1.0", "m2/io/demo/lib/1.0/lib-1.0-sources.jar", Some("lib-1.0-sources.jar>=\nlib-1.0.pom>=\n"), false),
        ("1.0", "m2/io/demo/lib/1.0/lib-1.0-sources.jar", Some("lib-1.0-sources.jar>central=\nlib-1.0-sources.jar>=\n"), false),
        ("1.0", "m2/io/demo/lib/1.0/lib-1.0-sources.jar", Some("lib-1.0.pom>central=\n"), false),
        ("1.0", "feed/io/demo/lib/1.0/lib-1.0-sources.jar", None, false),
        ("1.0-SNAPSHOT", &format!("{CACHED}/1.0-SNAPSHOT/f00d/lib-1.0-sources.jar"), None, false),
        ("1.0-SNAPSHOT", "m2/io/demo/lib/1.0-SNAPSHOT/lib-1.0-SNAPSHOT-sources.jar", Some("lib-1.0-SNAPSHOT-sources.jar>feed=\n"), false),
    ] {
        let sources = bed.home.file(file, &format!("content {}", versions.len()));
        let origins = sources.with_file_name("_remote.repositories");
        match list {
            Some(list) => std::fs::write(&origins, list).unwrap(),
            None => assert!(!origins.exists()),
        }
        bed.built(version, &sources);
        let list = bed.call(&tree, &["list"], None).unwrap();
        let library = lib(&list);
        let named = library["version"].as_str().unwrap();
        assert_eq!((named == version, library["of_tree"] == true), (release, !release), "{file}: {library}");
        assert!(named.starts_with(version) && library["source"] == sources.to_str().unwrap(), "{file}: {library}");
        if !release {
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

#[test]
fn the_signatures_of_a_local_archive_name_its_content_too() {
    let bed = Bed::new();
    let tree = project();
    bed.home.program("bin/javap", "#!/bin/sh\nexit 0\n");
    let mut versions = Vec::new();
    for content in ["one", "two"] {
        let binary = bed.home.file("m2/io/demo/lib/1.0/lib-1.0.jar", content);
        let library = json!({"group": "io.demo", "artifact": "lib", "version": "1.0", "direct": true, "binary": binary});
        bed.home.file("state/resolved.json", &json!({"libraries": [library]}).to_string());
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
