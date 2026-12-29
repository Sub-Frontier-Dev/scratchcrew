//! Libraries from a Maven repository.

use std::io::Write;
use std::process::Command;
use std::sync::atomic::Ordering;

use scratchcrew_testing::Folder;
use serde_json::Value;

use super::{Registry, answers, resolve};

/// The libraries of "jvm related TREE" with these registries, and with the build in the folder `state`.
fn related(tree: &Folder, cache: &Folder, registries: &str) -> Vec<Value> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
    command.args(["provider", "jvm", "related"]).arg(&tree.0).env("SCRATCHCREW_MAVEN_REPOSITORIES", registries);
    command.env("SCRATCHCREW_CACHE", cache.0.join("cache")).env("SCRATCHCREW_STATE", cache.0.join("state")).env_remove("SCRATCHCREW_BUILD_IN");
    let output = command.output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect()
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
    cache.file(
        "state/resolved.json",
        r#"{"libraries": [], "managed": ["io.demo:demo-deployment:3.1"], "public_managed": [{"group": "io.demo", "artifact": "demo-deployment", "version": "3.1"}]}"#,
    );
    repository.zip("io/demo/demo-deployment/3.1/demo-deployment-3.1-sources.jar", &[("D.java", "class D {}")]);
    let answer = resolve("jvm", &tree, &cache, &["demo-deployment"], &environment);
    assert_eq!((answer.one()["name"].as_str(), answer.one()["version"].as_str()), (Some("io.demo.demo-deployment"), Some("3.1")));

    // A Gradle plugin id leads through its marker to the library with the code.
    repository.file("io/demo/gradle/io.demo.gradle.gradle.plugin/maven-metadata.xml", "<metadata><versioning><versions><version>9.9</version></versions></versioning></metadata>");
    repository.file(
        "io/demo/gradle/io.demo.gradle.gradle.plugin/4.2/io.demo.gradle.gradle.plugin-4.2.pom",
        "<project xmlns=\"http://maven.apache.org/POM/4.0.0\"><dependencies><dependency><groupId>io.demo</groupId><artifactId>demo-plugin</artifactId><version>4.2</version></dependency></dependencies></project>",
    );
    repository.zip("io/demo/demo-plugin/4.2/demo-plugin-4.2-sources.jar", &[("P.kt", "class P")]);
    assert_eq!(resolve("jvm", &tree, &cache, &["io.demo.gradle@4.2"], &environment).one()["name"], "io.demo.demo-plugin");
    // The names of a version catalog are private until a build says that each of its repositories is public.
    let project = Folder::new("scratchcrew-registry");
    project.file("settings.gradle.kts", "");
    project.file("gradle/libs.versions.toml", "[libraries]\ncore = \"io.demo:demo-core:1.0\"\n[plugins]\ndemo = { id = \"io.demo.gradle\", version = \"4.2\" }\n");
    for name in ["demo-core", "io.demo:demo-core", "io.demo.gradle"] {
        let refused = resolve("jvm", &project, &Folder::new("scratchcrew-registry"), &[name], &environment);
        assert!(!refused.ok && !refused.errors.contains(&repository.url()), "{name}: {}", refused.errors);
    }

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
    let key: Vec<std::path::PathBuf> = serde_json::from_str(answer.one()["fetch"].as_str().unwrap()).unwrap();
    assert!(zip::ZipArchive::new(std::fs::File::open(&key[0]).unwrap()).unwrap().by_name("io/demo/A.class").is_ok());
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
    let library = |group: &str, artifact: &str, direct: bool| serde_json::json!({"group": group, "artifact": artifact, "version": "1.0", "direct": direct, "public": true, "sources": sources, "binary": sources});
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

/// A build of `tree` with one direct library, io.q:q-ext, in the folder `state` of the cache.
fn one_direct_library(cache: &Folder, tree: &Folder) {
    let jar = cache.zip("s.jar", &[("io/q/X.java", "class X {}")]);
    let built = serde_json::json!({"group": "io.q", "artifact": "q-ext", "version": "1.0", "direct": true, "public": true, "sources": jar, "binary": jar});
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
