//! The version that the provider `jvm` gives a library of a build. The index keeps one copy of a
//! version for all repositories, and a build tool also takes an archive that a build of this computer
//! made: from the local repository of Maven, from a folder of the project, or as a snapshot.

use std::collections::BTreeSet;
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

    /// The last build of the repository, that of `tree`, has the library `io.demo:lib` with these sources, and it says
    /// whether the library came from a public repository.
    fn built(&self, tree: &Folder, version: &str, sources: &Path, public: bool) {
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
        bed.built(&tree, version, &sources, public);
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

const PROJECT: &str = "<project><modelVersion>4.0.0</modelVersion><groupId>own</groupId><artifactId>app</artifactId><version>1</version><properties><one>1.0</one></properties><dependencies>\
    <dependency><groupId>io.demo</groupId><artifactId>one</artifactId><version>${one}</version></dependency>\
    <dependency><groupId>io.demo</groupId><artifactId>two</artifactId></dependency></dependencies></project>";

/// Each library of the project and the entry for all of them, with the reason why it is missing.
fn missing(lines: &[Value]) -> Vec<(String, String)> {
    let of = |line: &Value| Some((format!("{} {}", line["name"].as_str()?, line["version"].as_str()?), line["missing"].as_str().unwrap_or_default().to_string()));
    let mut found: Vec<_> = lines.iter().filter(|line| line["standard"] != true).filter_map(of).collect();
    found.retain(|(name, _)| !name.is_empty() && !name.contains("-api ") && !name.starts_with(' '));
    found.sort();
    found
}

/// A build can end well and have no library, as Gradle and Maven take a library that no server gives for no error of
/// the call. Other work trees must not take such a list for the one of a good build.
#[test]
fn a_build_that_got_no_library_names_each_one_with_one_reason_and_counts_for_no_other_tree() {
    let refused = "[ERROR] io.demo:one:pom:1.0 (absent): Could not transfer artifact io.demo:one:pom:1.0 from/to corp (https://me:word@host.example/token/m2): Connection refused";
    let of_gradle = ["one\\t1.0", "two\\t"].map(|library| format!("printf 'SCRATCHCREW-UNRESOLVED\\tio.demo\\t{library}\\tdirect\\tother\\tConnection refused\\n'\n")).concat();
    let gradle = [("settings.gradle", ""), ("build.gradle", "dependencies {\n  implementation 'io.demo:one:1.0'\n  api(\"io.demo:two\")\n}\n")];
    let failing = "echo 'FAILURE: Plugin [id: x] was not found' >&2; exit 1\n".to_string();
    for (tool, files, program, reason) in [
        ("SCRATCHCREW_GRADLE", gradle.to_vec(), of_gradle, "the build failed: it got no library: Connection refused"),
        ("SCRATCHCREW_GRADLE", gradle.to_vec(), failing, "was not found"),
        ("SCRATCHCREW_MVN", vec![("pom.xml", PROJECT)], format!("echo '{refused}'; exit 1\n"), "no file from corp (https://host.example): Connection refused"),
    ] {
        let (bed, tree, other) = (Bed::new(), Folder::new("scratchcrew-jvm"), Folder::new("scratchcrew-jvm"));
        files.iter().for_each(|(file, text)| drop((tree.file(file, text), other.file(file, text))));
        bed.home.program("tool", &format!("#!/bin/sh\necho \"$*\" >> {}/runs\n{program}", bed.home.0.display()));
        let list = |tree: &Folder, builds: bool| {
            let mut command = bed.command(tree, &["list"]);
            command.env(tool, bed.home.join("tool"));
            if builds {
                command.env("SCRATCHCREW_BUILD_IN", &tree.0);
            }
            let output = command.output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8(output.stdout).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect::<Vec<Value>>()
        };
        let runs = || std::fs::read_to_string(bed.home.join("runs")).unwrap().lines().count();
        let see = "the build did not get it. The entry \"dependencies\" says why";
        for lines in [list(&tree, true), list(&tree, false)] {
            let found = missing(&lines);
            assert_eq!(
                found.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(),
                ["dependencies unresolved", "io.demo.one 1.0", "io.demo.two unresolved"],
                "{tool}: {lines:?}"
            );
            assert!(found[0].1.contains(reason) && !found[0].1.contains("word") && !found[0].1.contains("token"), "{tool}: {found:?}");
            assert!(found[1..].iter().all(|(_, why)| why == see), "{tool}: {found:?}");
            assert!(lines.iter().any(|line| line["name"] == "dependencies" && line["of_tree"] == true), "no other work tree takes over the list: {lines:?}");
        }
        other.file("gradle.properties", "x=1\n");
        other.file("pom.xml", &PROJECT.replace("<version>1<", "<version>2<"));
        assert_eq!(missing(&list(&other, false)).iter().map(|(_, why)| why.as_str()).collect::<Vec<_>>(), ["the build did not run"], "{tool}: other build files");
        let calls = std::fs::read_to_string(bed.home.join("runs")).unwrap();
        let once: BTreeSet<&str> = calls.lines().collect();
        assert_eq!(once.len(), calls.lines().count(), "{tool}: a build without an answer runs again only without the silent server: {calls}");
        let before = runs();
        list(&tree, true);
        assert_eq!(runs(), before, "{tool}: the same build does not run again by itself");
        let mut asked = bed.command(&tree, &["list"]);
        assert!(asked.env(tool, bed.home.join("tool")).env("SCRATCHCREW_BUILD_IN", &tree.0).env("SCRATCHCREW_BUILD_AT_ONCE", "1").status().unwrap().success());
        assert!(runs() > before, "{tool}: a person asks for the build");
        // Maven itself keeps for a day what a server did not have.
        let calls = std::fs::read_to_string(bed.home.join("runs")).unwrap();
        let asks_again = |call: &str| call.split(' ').any(|word| word == "-U");
        assert!(!calls.lines().take(before).any(asks_again), "{tool}: {calls}");
        assert!(calls.lines().skip(before).all(|call| asks_again(call) == tool.contains("MVN")), "{tool}: {calls}");
    }
}

/// One library that no server has takes nothing from the others.
#[test]
fn a_library_that_maven_did_not_get_is_in_the_list_with_the_reason() {
    let (bed, tree) = (Bed::new(), Folder::new("scratchcrew-jvm"));
    tree.file("pom.xml", PROJECT);
    for at in ["one/1.0/one-1.0", "gone/1.0/other"] {
        bed.home.file(&format!(".m2/repository/io/demo/{at}.jar"), "x");
        bed.home.file(&format!(".m2/repository/io/demo/{at}.pom"), "<project/>");
    }
    let node = |name: &str| json!({"groupId": "io.demo", "artifactId": name, "version": "1.0", "type": "jar", "scope": "compile", "classifier": "", "optional": "false"});
    let of_tree =
        json!({"groupId": "own", "artifactId": "app", "version": "1", "type": "jar", "scope": "", "classifier": "", "optional": "false", "children": [node("one"), node("two")]});
    let said = "[ERROR] dependency: io.demo:two:jar:1.0 (compile)\n[ERROR] \tCould not find artifact io.demo:two:jar:1.0 in corp (https://me:word@host.example/token/m2)";
    bed.home.program(
        "tool",
        &format!("#!/bin/sh\ncase \"$*\" in *:tree*) for word; do case \"$word\" in -DoutputFile=*) echo '{of_tree}' > \"${{word#*=}}\";; esac; done;; *:resolve*) echo '{said}';; esac\n"),
    );
    let output = bed.command(&tree, &["list"]).env("SCRATCHCREW_MVN", bed.home.join("tool")).env("SCRATCHCREW_BUILD_IN", &tree.0).output().unwrap();
    let lines: Vec<Value> = String::from_utf8(output.stdout).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let found = missing(&lines);
    let why = found.iter().find(|(name, _)| name == "io.demo.two 1.0").unwrap_or_else(|| panic!("{found:?} {}", String::from_utf8_lossy(&output.stderr))).1.as_str();
    assert_eq!(why, "the build did not get it: Could not find artifact io.demo:two:jar:1.0 in corp (https://host.example)");
    assert!(found.iter().any(|(name, why)| name.starts_with("io.demo.one 1.0") && !why.contains("did not get")), "{found:?}");
    for (name, runs) in [("SCRATCHCREW_UNUSED", false), ("SCRATCHCREW_BUILD_AT_ONCE", true)] {
        bed.home.program("tool", "#!/bin/sh\ntouch \"$HOME/ran\"\n");
        let mut again = bed.command(&tree, &["list"]);
        again.env("SCRATCHCREW_MVN", bed.home.join("tool")).env("SCRATCHCREW_BUILD_IN", &tree.0).env(name, "1").output().unwrap();
        assert_eq!(bed.home.join("ran").exists(), runs, "{name}: a list that lacks a library waits, but not for a person who asks");
    }
}

/// A server of a company gives no answer without its VPN. The libraries of the other servers must stay.
#[test]
fn a_server_without_an_answer_takes_only_its_own_libraries() {
    let maven = |node: &dyn Fn(&str) -> Value| {
        let of_tree = json!({"groupId": "own", "artifactId": "app", "version": "1", "type": "jar", "scope": "", "classifier": "", "optional": "false", "children": [node("one"), node("two")]});
        // One server after the other fails, and Maven names it. The file of a library names the last one.
        format!(
            "case \"$*\" in\n\
            *list-repositories*' -f '*) touch \"$HOME/plugin\"; echo ' * central (https://repo.maven.apache.org/maven2, default, releases)';;\n\
            *list-repositories*) [ -f \"$HOME/plugin\" ] || exit 0; echo ' * corp (https://corp.example/m2, default, releases)'; echo ' * beta (https://beta.example/m2, default, releases)'; echo ' * central (https://repo.maven.apache.org/maven2, default, releases)'\n\
              case \"$*\" in *hosts=repo.maven*) echo ' * late (https://late.example/m2, default, releases)';; esac;;\n\
            *:tree*) case \"$*\" in\n\
              '-o '*hosts=*corp*|'-o '*hosts=*beta*) echo '[ERROR] X: Could not transfer artifact io.demo:two:pom:1.0 from/to beta (https://me:word@beta.example/token/m2): no address) -> [Help 1]'; exit 1;;\n\
              '-o '*) for word; do case \"$word\" in -DoutputFile=*) echo '{of_tree}' > \"${{word#*=}}\";; esac; done;;\n\
              *) echo '[ERROR] Could not transfer artifact io.demo:two:pom:1.0 from/to corp (https://corp.example/m2): refused (no route) (additional failures: io.demo:two:pom:1.0 from central: absent)'; exit 1;; esac;;\n\
            *:resolve*) echo '[ERROR] Cannot access corp in offline mode and the artifact io.demo:two:jar:1.0 has not been downloaded';; esac\n"
        )
    };
    let node = |name: &str| json!({"groupId": "io.demo", "artifactId": name, "version": "1.0", "type": "jar", "scope": "compile", "classifier": "", "optional": "false"});
    let of_gradle = |first: &str, status: u8| {
        format!(
            "case \"$*\" in *-Dscratchcrew.silent=corp.example:443*) printf 'SCRATCHCREW-LIB\\tio.demo\\tone\\t1.0\\tdirect\\t%s\\t\\n' \"$HOME/.m2/repository/io/demo/one/1.0/one-1.0.jar\"\n\
            printf 'SCRATCHCREW-UNRESOLVED\\tio.demo\\ttwo\\t1.0\\tdirect\\tabsent\\tCould not find io.demo:two:1.0.\\n';;\n*) printf '{first}'; exit {status};; esac\n"
        )
    };
    let lost = "SCRATCHCREW-SILENT\\thttps://corp.example/token/two.pom\\trefused\\nSCRATCHCREW-UNRESOLVED\\tio.demo\\tone\\t1.0\\tdirect\\thttps://corp.example/token/two.pom\\trefused\\n";
    let of_file = "FAILURE: Build failed\\n> Could not resolve io.demo:p:1.\\n   > Could not get resource '\\''https://corp.example/token/p.pom'\\''.\\n      > refused\\n* Try:\\n> Run with --info\\n";
    let of_plugin = "SCRATCHCREW-SILENT\\thttps://corp.example/token/p.pom\\trefused\\nFAILURE: Plugin [id: '\\''p'\\''] was not found\\n  Searched in the following repositories:\\n    maven(https://corp.example/token/m2)\\n    maven2(https://plugins.gradle.org/m2/)\\n    Gradle Central Plugin Repository\\n";
    let build = "dependencies {\n  implementation 'io.demo:one:1.0'\n  implementation 'io.demo:two:1.0'\n}\n";
    for (tool, file, text, program, why) in [
        ("SCRATCHCREW_MVN", "pom.xml", PROJECT, maven(&node), "no file from beta (https://beta.example): no address, no file from corp (https://corp.example): refused (no route)"),
        ("SCRATCHCREW_GRADLE", "build.gradle", build, of_gradle(lost, 0), "no file from https://corp.example: refused"),
        ("SCRATCHCREW_GRADLE", "build.gradle", build, of_gradle(of_file, 1), "no file from https://corp.example: refused"),
        ("SCRATCHCREW_GRADLE", "build.gradle", build, of_gradle(of_plugin, 1), "no file from https://corp.example: refused"),
    ] {
        let (bed, tree) = (Bed::new(), Folder::new("scratchcrew-jvm"));
        tree.file(file, text);
        for end in [".jar", ".pom"] {
            bed.home.file(&format!(".m2/repository/io/demo/one/1.0/one-1.0{end}"), "x");
        }
        bed.home.program("tool", &format!("#!/bin/sh\necho \"$*\" >> {}/runs\n{program}", bed.home.0.display()));
        let output = bed.command(&tree, &["list"]).env(tool, bed.home.join("tool")).env("SCRATCHCREW_BUILD_IN", &tree.0).output().unwrap();
        let lines: Vec<Value> = String::from_utf8(output.stdout).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        let found = missing(&lines);
        let seen = || format!("{found:?} {} {}", String::from_utf8_lossy(&output.stderr), std::fs::read_to_string(bed.home.join("runs")).unwrap());
        let of = |name: &str| found.iter().find(|(own, _)| own.starts_with(name)).map(|(_, why)| why.clone());
        assert_eq!(of("io.demo.two 1.0").as_deref(), Some(format!("the build did not get it: {why}").as_str()), "{}", seen());
        assert!(of("io.demo.one 1.0").is_some_and(|why| !why.contains("did not get")), "{}", seen());
    }
}

/// The first run has what lies in the cache of Gradle, also from the server that gives no answer.
#[test]
fn a_run_without_a_silent_server_only_adds_to_the_first_one_and_each_library_keeps_its_own_reason() {
    let (bed, tree) = (Bed::new(), Folder::new("scratchcrew-jvm"));
    tree.file("build.gradle", "");
    let jar = |name: &str, version: &str| format!("printf 'SCRATCHCREW-LIB\\tio.demo\\t{name}\\t{version}\\tdirect\\t\\t%s\\n' \"$HOME/x.jar\"\n");
    let lost = |name: &str, reason: &str, why: &str| format!("printf 'SCRATCHCREW-UNRESOLVED\\tio.demo\\t{name}\\t1.0\\tdirect\\t{reason}\\t{why}\\n'\n");
    let server = "https://corp.example/token/x.pom";
    let first = [
        jar("cached", "1.0"),
        lost("gone", server, "refused"),
        lost("snap", server, "refused"),
        lost("other", server, "refused"),
        lost("new", "other", "only for version 17"),
        format!("printf 'SCRATCHCREW-SILENT\\t{server}\\trefused\\n'\n"),
    ];
    let next = [
        jar("cached", "2.0"),
        jar("other", "1.0"),
        lost("gone", "absent", "Could not find it"),
        lost("snap", "absent", "Could not find it"),
        lost("new", "other", "only for version 17"),
        lost("of-other", "absent", "Could not find it"),
    ];
    bed.home.file("x.jar", "x");
    bed.home.program("tool", &format!("#!/bin/sh\ncase \"$*\" in *-Dscratchcrew.silent=*)\n{};; *)\n{};; esac\n", next.concat(), first.concat()));
    let output = bed.command(&tree, &["list"]).env("SCRATCHCREW_GRADLE", bed.home.join("tool")).env("SCRATCHCREW_BUILD_IN", &tree.0).output().unwrap();
    let lines: Vec<Value> = String::from_utf8(output.stdout).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let found: Vec<_> = missing(&lines).into_iter().filter(|(name, _)| name.starts_with("io.")).collect();
    let see = "the build did not get it. The entry \"dependencies\" says why";
    let of = |name: &str| found.iter().filter(|(own, _)| own.starts_with(&format!("io.demo.{name} "))).cloned().collect::<Vec<_>>();
    for name in ["cached", "other"] {
        assert!(matches!(&of(name)[..], [(own, why)] if own.starts_with(&format!("io.demo.{name} 1.0")) && !why.contains("did not get")), "{found:?}");
    }
    for (name, why) in [("gone", see), ("snap", see), ("of-other", see), ("new", "the build did not get it: only for version 17")] {
        assert_eq!(of(name), [(format!("io.demo.{name} 1.0"), why.to_string())], "{found:?}");
    }
    assert!(missing(&lines).iter().any(|(name, why)| name.starts_with("dependencies") && why.contains("no file from https://corp.example: refused")), "{lines:?}");
}

/// Without a server that gave no answer, a second run can tell nothing more.
#[test]
fn a_build_runs_only_once_if_each_server_answered() {
    let searched = "FAILURE: Plugin [id: '\\''p'\\''] was not found\\n  Searched in the following repositories:\\n    maven(https://corp.example/token/m2)\\n";
    let absent = "SCRATCHCREW-UNRESOLVED\\tio.demo\\tone\\t1.0\\tdirect\\tabsent\\tCould not find it\\n";
    let unfit = "SCRATCHCREW-UNRESOLVED\\tio.demo\\tone\\t1.0\\tdirect\\tother\\tonly for version 17\\n";
    for (what, text, status) in [("a plugin that nobody has", searched, 1), ("a library that nobody has", absent, 0), ("a library that does not fit", unfit, 0)] {
        let (bed, tree) = (Bed::new(), Folder::new("scratchcrew-jvm"));
        tree.file("build.gradle", "");
        bed.home.program("tool", &format!("#!/bin/sh\necho run >> {}/runs\nprintf '{text}'\nexit {status}\n", bed.home.0.display()));
        bed.command(&tree, &["list"]).env("SCRATCHCREW_GRADLE", bed.home.join("tool")).env("SCRATCHCREW_BUILD_IN", &tree.0).output().unwrap();
        assert_eq!(std::fs::read_to_string(bed.home.join("runs")).unwrap().lines().count(), 1, "{what}");
    }
}

/// The first run fails, so only the cache of Gradle can tell what the silent server gave before.
#[test]
fn a_build_that_failed_for_a_silent_server_still_has_what_lies_in_the_cache() {
    let (bed, tree) = (Bed::new(), Folder::new("scratchcrew-jvm"));
    tree.file("build.gradle", "");
    bed.home.file("x.jar", "x");
    let jar = |name: &str| format!("printf 'SCRATCHCREW-LIB\\tio.demo\\t{name}\\t1.0\\tdirect\\t\\t%s\\n' \"$HOME/x.jar\"\n");
    let lost = |name: &str, reason: &str| format!("printf 'SCRATCHCREW-UNRESOLVED\\tio.demo\\t{name}\\t1.0\\tdirect\\t{reason}\\tCould not find it\\n'\n");
    bed.home.program(
        "tool",
        &format!(
            "#!/bin/sh\ncase \"$*\" in *--offline*)\n{}{};; *-Dscratchcrew.silent=*)\n{}{}{};; *) printf 'SCRATCHCREW-SILENT\\thttps://corp.example/p.pom\\trefused\\nFAILURE: no plugin\\n'; exit 1;; esac\n",
            jar("cached"),
            lost("gone", "other"),
            jar("other"),
            lost("cached", "absent"),
            lost("gone", "absent")
        ),
    );
    let output = bed.command(&tree, &["list"]).env("SCRATCHCREW_GRADLE", bed.home.join("tool")).env("SCRATCHCREW_BUILD_IN", &tree.0).output().unwrap();
    let lines: Vec<Value> = String::from_utf8(output.stdout).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let found: Vec<_> = missing(&lines).into_iter().filter(|(_, why)| why.contains("did not get")).collect();
    assert_eq!(found, [("io.demo.gone 1.0".to_string(), "the build did not get it: no file from https://corp.example: refused".to_string())]);
    assert_eq!(missing(&lines).iter().filter(|(name, _)| name.starts_with("io.demo.")).count(), 3, "{lines:?}");
}

/// The index starts with a standard library before the build only if the build takes the same one.
#[test]
fn a_java_that_nothing_names_before_the_build_is_a_guess() {
    // No computer has these versions.
    let (one, other, another) = ("91.0.1", "91.0.2", "92.0.1");
    for (installed, pin, built, guessed) in [
        (vec![another], "", None, true),
        (vec![one, another], "", None, true),
        (vec![one, another], "jvmToolchain(91)", None, false),
        (vec![one, other], "jvmToolchain(91)", None, true),
        (vec![one, another], "", Some(one), false),
        (vec![one, other], "jvmToolchain(91)", Some(one), false),
    ] {
        let (bed, tree) = (Bed::new(), project());
        tree.file("build.gradle.kts", pin);
        bed.home.file("sdkman/bin/sdkman-init.sh", "");
        let home = |version: &str| bed.home.join("sdkman/candidates/java").join(version);
        for version in &installed {
            bed.home.file(&format!("sdkman/candidates/java/{version}/release"), &format!("JAVA_VERSION=\"{version}\"\n"));
            bed.home.file(&format!("sdkman/candidates/java/{version}/lib/src.zip"), "");
        }
        if let Some(version) = built {
            bed.home.file("state/resolved.json", &json!({"tree": tree.0, "libraries": [], "jdk": home(version)}).to_string());
        }
        let lines = bed.call(&tree, &["list"], None).unwrap();
        let std = lines.iter().find(|line| line["ecosystem"] == "jdk").unwrap();
        assert_eq!(std["guessed"].as_bool().unwrap_or_default(), guessed, "{installed:?} {pin} {built:?}: {std}");
        assert!(built.is_none_or(|version| std["version"] == version), "{std}");
    }
}

/// Maven stops at the one file that a server refuses, before it gets any archive.
#[test]
fn a_server_that_refuses_one_library_still_gives_the_others_with_one_more_call() {
    let node = |name: &str| json!({"groupId": "io.demo", "artifactId": name, "version": "1.0", "type": "jar", "scope": "compile", "classifier": "", "optional": "false"});
    let of_tree =
        json!({"groupId": "own", "artifactId": "app", "version": "1", "type": "jar", "scope": "", "classifier": "", "optional": "false", "children": [node("one"), node("two")]});
    let program = format!(
        "case \"$*\" in\n\
        *list-repositories*) [ -f \"$HOME/mirrored\" ] && echo ' * own (https://own.example, default, releases) mirrored by mirror (https://corp.example/m2?a&b, default, releases)'; \
          echo ' * corp (https://corp.example/m2?a&b, default, releases)'; echo ' * another (https://another.example/m2, default, releases)';;\n\
        *:tree*) case x in *) [ -f \"$HOME/refuses\" ] && case \"$*\" in '-o '*) ;; *) echo '[ERROR] X: Could not transfer artifact io.demo:two:pom:1.0 from/to corp (https://corp.example/m2): HTTP Status: 401'; exit 1;; esac;\n\
          for word; do case \"$word\" in -DoutputFile=*) echo '{of_tree}' > \"${{word#*=}}\";; esac; done;; esac;;\n\
        *:resolve*' -f '*) cat \"$(dirname \"${{@: -1}}\")\"/*.xml > \"$HOME/poms\"; touch \"$HOME/.m2/repository/io/demo/one/1.0/one-1.0.jar\";; esac\n"
    );
    // Without the last call: the first tree, the servers of the settings and of the project, the second tree, the
    // servers once more, the sources, the archives, and the servers that count as public.
    for (what, giver, options, is_cached, refuses, calls) in [
        ("nothing is cached", "corp", ".mvn/wrapper/x", false, true, 9),
        ("the server of the library refused nothing", "another", "x", false, true, 8),
        ("no server is known", "gone", "x", false, true, 8),
        ("a mirror stands in for the server", "mirror", "x", false, true, 8),
        ("the project has options of its own", "corp", ".mvn/maven.config", false, true, 8),
        ("the library is cached", "corp", "x", true, true, 8),
        ("no server refuses", "corp", "x", true, false, 4),
    ] {
        let (bed, tree) = (Bed::new(), Folder::new("scratchcrew-jvm"));
        tree.file("pom.xml", PROJECT);
        tree.file(options, "");
        // A call that did not end left a file.
        bed.home.file("state/archives/7.xml", "old");
        let store = ".m2/repository/io/demo";
        bed.home.file(&format!("{store}/one/1.0/one-1.0.pom"), "x");
        bed.home.file(&format!("{store}/one/1.0/_remote.repositories"), &format!("#note\none-1.0.pom>{giver}=\n"));
        for (file, is_there) in [("one/1.0/one-1.0.jar", is_cached), ("two/1.0/two-1.0.pom", !refuses), ("two/1.0/two-1.0.jar", !refuses)] {
            is_there.then(|| bed.home.file(&format!("{store}/{file}"), "x"));
        }
        for (file, is_there) in [("refuses", refuses), ("mirrored", giver == "mirror")] {
            is_there.then(|| bed.home.file(file, ""));
        }
        bed.home.program("tool", &format!("#!/bin/bash\necho \"$*\" >> {}/runs\n{program}", bed.home.0.display()));
        let output = bed.command(&tree, &["list"]).env("SCRATCHCREW_MVN", bed.home.join("tool")).env("SCRATCHCREW_BUILD_IN", &tree.0).output().unwrap();
        let lines: Vec<Value> = String::from_utf8(output.stdout).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        let runs = std::fs::read_to_string(bed.home.join("runs")).unwrap();
        let lost: Vec<_> =
            missing(&lines).into_iter().filter(|(name, _)| name.starts_with("io.demo.")).filter(|(_, why)| why.contains("did not get")).map(|(name, _)| name).collect();
        let expected: &[&str] = if !refuses {
            &[]
        } else if is_cached || calls == 9 {
            &["io.demo.two 1.0"]
        } else {
            &["io.demo.one 1.0", "io.demo.two 1.0"]
        };
        assert_eq!((lost, runs.lines().count()), (expected.iter().map(|name| name.to_string()).collect(), calls), "{what}: {runs}");
        assert!(!bed.home.join("state/archives").exists(), "{what}");
        assert_eq!(bed.home.join("poms").exists(), calls == 9, "{what}");
        if calls == 9 {
            let poms = std::fs::read_to_string(bed.home.join("poms")).unwrap();
            assert!(poms.contains("<id>corp</id><url>https://corp.example/m2?a&amp;b</url>") && !poms.contains("another"), "{poms}");
            assert!(poms.contains("<id>central</id>") && poms.matches("<enabled>false</enabled>").count() == 2, "{poms}");
            assert!(poms.contains("<artifactId>one</artifactId>") && !poms.contains("<artifactId>two</artifactId>"), "{poms}");
            let again = runs.lines().find(|call| call.contains(" -f ") && call.contains(":resolve")).unwrap();
            assert!(again.starts_with("-o ") && again.contains("-Daether.offline.hosts=corp.example "), "{again}");
        }
    }
}
