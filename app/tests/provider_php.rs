//! The provider `php` with projects and package registries in folders, so that these tests need no
//! PHP, no Composer and no network.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use scratchcrew_testing::Folder;
use serde_json::{Value, json};

/// A project, the cache of scratchcrew, the cache of Composer and a Packagist, each in a folder.
struct Bed {
    tree: Folder,
    cache: Folder,
    composer: Folder,
    packagist: Folder,
}

struct Answer {
    ok: bool,
    lines: Vec<Value>,
    errors: String,
}

impl Answer {
    fn one(&self, name: &str) -> &Value {
        self.lines.iter().find(|l| l["name"] == name).unwrap_or_else(|| panic!("no {name} in {:?} {}", self.lines, self.errors))
    }

    fn names(&self) -> Vec<&str> {
        self.lines.iter().map(|l| l["name"].as_str().unwrap()).collect()
    }

    fn source(&self, name: &str) -> PathBuf {
        self.one(name)["source"].as_str().unwrap_or_else(|| panic!("no sources of {name}: {:?}", self.lines)).into()
    }
}

impl Bed {
    fn new() -> Bed {
        let folder = || Folder::new("scratchcrew-php");
        Bed { tree: folder(), cache: folder(), composer: folder(), packagist: folder() }
    }

    fn json(&self, file: &str, value: &Value) {
        self.tree.file(file, &value.to_string());
    }

    fn command(&self, call: &str, arguments: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
        command.args(["provider", "php", call]);
        if call != "public" {
            command.arg(&self.tree.0);
        }
        command.args(arguments).env("SCRATCHCREW_CACHE", self.cache.0.join("cache")).env("SCRATCHCREW_STATE", self.cache.0.join("state"));
        command.env("COMPOSER_CACHE_DIR", &self.composer.0).env("SCRATCHCREW_PACKAGIST_URL", self.url(""));
        for name in ["SCRATCHCREW_BUILD_IN", "COMPOSER_VENDOR_DIR", "COMPOSER_HOME"] {
            command.env_remove(name);
        }
        std::fs::create_dir_all(self.cache.0.join("state")).unwrap();
        command
    }

    fn call(&self, call: &str, arguments: &[&str]) -> Answer {
        answer(&mut self.command(call, arguments))
    }

    fn url(&self, file: &str) -> String {
        format!("file://{}", self.packagist.0.join(file).display())
    }

    /// Put a package on Packagist, with the releases as Packagist writes them.
    fn publish(&self, name: &str, releases: &Value) {
        self.packagist.file(&format!("p2/{name}.json"), &json!({"packages": {name: releases}, "minified": "composer/2.0"}).to_string());
    }
}

fn answer(command: &mut Command) -> Answer {
    let output = command.output().unwrap();
    let lines = String::from_utf8_lossy(&output.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    Answer { ok: output.status.success(), lines, errors: String::from_utf8_lossy(&output.stderr).into_owned() }
}

fn zip(path: &Path, entries: &[(&str, &str)]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (entry, text) in entries {
        zip.start_file(*entry, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

/// An archive of a commit, as Composer writes the place of a package.
fn site(name: &str, commit: &str) -> Value {
    json!({"type": "zip", "url": format!("https://api.github.com/repos/{name}/zipball/{commit}"), "reference": commit, "shasum": ""})
}

/// A project with a direct, an indirect and a development package, one of a path repository, and one
/// that is not installed. `vendor` is the vendor folder.
fn project(vendor: &str) -> Bed {
    let bed = Bed::new();
    let logger = json!({"name": "acme/logger", "version": "v2.1.0", "dist": site("acme/logger", "a1a1a1"), "require": {"php": ">=8.1", "acme/contracts": "^1", "ext-json": "*"},
        "autoload": {"psr-4": {"Acme\\Log\\": "src/"}}, "source": {"type": "git", "url": "https://github.com/acme/logger.git", "reference": "a1a1a1"}});
    let contracts = json!({"name": "acme/contracts", "version": "1.4.2", "dist": site("acme/contracts", "b2b2b2"), "require": []});
    let tester = json!({"name": "acme/tester", "version": "dev-main", "dist": site("acme/tester", "c3c3c3")});
    let own = json!({"name": "team/own", "version": "1.0.0", "dist": {"type": "path", "url": "packages/own", "reference": "d4d4d4"}});
    let gone = json!({"name": "acme/gone", "version": "3.0.0", "dist": site("acme/gone", "e5e5e5")});
    let mut manifest = json!({"name": "team/app", "require": {"php": "^8.2", "ext-mbstring": "*", "acme/logger": "^2", "team/own": "*", "acme/gone": "^3"}, "require-dev": {"acme/tester": "dev-main"}});
    if vendor != "vendor" {
        manifest["config"] = json!({"vendor-dir": vendor});
    }
    bed.json("composer.json", &manifest);
    bed.json("composer.lock", &json!({"packages": [logger, contracts, own, gone], "packages-dev": [tester], "platform": []}));
    let installed = [&logger, &contracts, &tester, &own].map(|package| {
        let mut package = package.clone();
        package["install-path"] = format!("../{}", package["name"].as_str().unwrap()).into();
        package
    });
    bed.json(&format!("{vendor}/composer/installed.json"), &json!({"packages": installed, "dev": true}));
    for (file, text) in [("acme/logger/src/Logger.php", "<?php class Logger {}"), ("acme/contracts/Contract.php", "<?php"), ("acme/tester/Tester.php", "<?php")] {
        bed.tree.file(&format!("{vendor}/{file}"), text);
    }
    // A package brings a composer.json of its own, which is no project of the repository.
    bed.tree.file(&format!("{vendor}/acme/logger/composer.json"), r#"{"name": "acme/logger", "require": {"acme/never": "1"}}"#);
    bed.tree.file("packages/own/composer.json", r#"{"name": "team/own"}"#);
    std::fs::create_dir_all(bed.tree.0.join(vendor).join("team")).unwrap();
    std::os::unix::fs::symlink(bed.tree.0.join("packages/own"), bed.tree.0.join(vendor).join("team/own")).unwrap();
    bed
}

#[test]
fn the_list_holds_the_packages_of_the_lock_file_with_their_installed_sources() {
    // The vendor folder can have another name.
    for vendor in ["vendor", "lib/php"] {
        let bed = project(vendor);
        let list = bed.call("list", &[]);
        // The package of the path repository is code of the repository, and PHP extensions have no entry.
        assert_eq!(list.names(), ["std", "acme/contracts", "acme/gone", "acme/logger", "acme/tester"], "{vendor}: {}", list.errors);
        let logger = list.one("acme/logger");
        assert_eq!((&logger["ecosystem"], &logger["version"], &logger["direct"]), (&"composer".into(), &"v2.1.0".into(), &true.into()));
        assert_eq!((&logger["import"], &logger["import_skip"]), (&r"use Acme\Log\{folder\}\{name};".into(), &1.into()));
        assert_eq!(std::fs::read_to_string(list.source("acme/logger").join("src/Logger.php")).unwrap(), "<?php class Logger {}");
        assert_eq!(list.one("acme/contracts")["direct"], false);
        let tester = list.one("acme/tester");
        assert_eq!((&tester["version"], &tester["direct"]), (&"dev-main#c3c3c3".into(), &true.into()), "a branch names its commit");
        let gone = list.one("acme/gone");
        assert_eq!((&gone["missing"], &gone["download"]), (&"not installed".into(), &"run: composer install".into()));
        let related = bed.call("related", &[]);
        assert_eq!(related.names(), ["acme/contracts"]);
        assert_eq!(related.lines[0]["near"], "acme/logger");
    }
}

#[test]
fn a_project_without_its_packages_says_why_each_has_no_sources() {
    let bed = project("vendor");
    std::fs::remove_dir_all(bed.tree.0.join("vendor")).unwrap();
    let list = bed.call("list", &[]);
    assert_eq!(list.names(), ["std", "acme/contracts", "acme/gone", "acme/logger", "acme/tester"]);
    for line in &list.lines {
        assert!(line["missing"].is_string() && line["download"].is_string() && line["source"].is_null(), "{line}");
    }
    assert_eq!(list.one("std")["version"], "8.2", "the lowest PHP that the project allows");
    // Without a lock file, only the names are known.
    std::fs::remove_file(bed.tree.0.join("composer.lock")).unwrap();
    let list = bed.call("list", &[]);
    assert_eq!(list.names(), ["std", "acme/gone", "acme/logger", "acme/tester"]);
    assert!(list.one("acme/logger")["missing"].as_str().unwrap().contains("no composer.lock"));
}

#[test]
fn an_installed_package_of_another_version_or_commit_does_not_count() {
    let bed = project("vendor");
    let logger = |version: &str, commit: &str| {
        let package = json!({"name": "acme/logger", "version": version, "dist": site("acme/logger", commit), "install-path": "../acme/logger"});
        bed.json("vendor/composer/installed.json", &json!({"packages": [package]}));
        bed.call("list", &[]).one("acme/logger")["missing"].clone()
    };
    assert_eq!(logger("v2.1.0", "a1a1a1"), Value::Null);
    assert!(logger("v2.0.0", "a1a1a1").as_str().unwrap().contains("installed v2.0.0"));
    assert!(logger("v2.1.0", "f0f0f0").as_str().unwrap().contains("another version or commit"));
}

#[test]
fn an_archive_in_the_cache_of_composer_gives_sources_only_for_the_address_of_a_site() {
    let bed = Bed::new();
    bed.json("composer.json", &json!({"require": {"acme/cached": "1", "acme/local": "1"}}));
    let local = json!({"type": "zip", "url": "dist/local.zip"});
    bed.json(
        "composer.lock",
        &json!({"packages": [{"name": "acme/cached", "version": "1.0.0", "dist": site("acme/cached", "c1c1c1")}, {"name": "acme/local", "version": "1.0.0", "dist": local}]}),
    );
    // Composer names an archive by the SHA-1 of its address, here of the two addresses above.
    zip(&bed.composer.0.join("files/acme/cached/dc265e1c55c4fa3b3576cca29cdcdc9c2d9c6347.zip"), &[("acme-cached-c1/src/Cached.php", "<?php class Cached {}")]);
    zip(&bed.composer.0.join("files/acme/local/53a9acf8a960ab277ea401de3656c829134d3756.zip"), &[("Local.php", "<?php // of another work tree")]);
    let list = bed.call("list", &[]);
    assert!(list.source("acme/cached").join("src/Cached.php").is_file(), "{}", list.errors);
    assert_eq!(list.one("acme/local")["missing"], "not installed", "the same address is another archive in another work tree");
}

#[test]
fn resolve_gets_the_pinned_or_the_newest_stable_release_from_packagist() {
    let bed = Bed::new();
    let dist = |file: &str| json!({"type": "zip", "url": bed.url(file), "shasum": "", "reference": file});
    // Each release after the first holds only what differs from the one before.
    bed.publish(
        "acme/tool",
        &json!([
            {"name": "acme/tool", "version": "v3.0.0-RC1", "version_normalized": "3.0.0.0-RC1", "dist": dist("rc.zip"), "autoload": {"psr-4": {"Acme\\Tool\\": "src"}}, "homepage": "https://tool.example",
             "source": {"type": "git", "url": "https://github.com/acme/tool.git"}},
            {"version": "v2.10.0", "version_normalized": "2.10.0.0", "dist": dist("ten.zip")},
            {"version": "v2.9.0", "version_normalized": "2.9.0.0", "dist": dist("nine.zip"), "autoload": "__unset"},
            {"version": "v2.8.0", "version_normalized": "2.8.0.0", "dist": "__unset"}
        ]),
    );
    zip(&bed.packagist.0.join("ten.zip"), &[("acme-tool-1/src/Tool.php", "ten"), ("acme-tool-1/composer.json", "{}")]);
    zip(&bed.packagist.0.join("nine.zip"), &[("src/Tool.php", "nine"), ("Other.php", "")]);
    let read = |answer: &Answer| std::fs::read_to_string(answer.source("acme/tool").join("src/Tool.php")).unwrap();

    let newest = bed.call("resolve", &["acme/tool"]);
    assert_eq!((newest.one("acme/tool")["version"].as_str(), read(&newest).as_str()), (Some("v2.10.0"), "ten"), "{}", newest.errors);
    assert_eq!(newest.one("acme/tool")["import"], r"use Acme\Tool\{folder\}\{name};");
    let given = bed.call("resolve", &["Acme/Tool@2.9.0"]);
    assert_eq!((read(&given).as_str(), &given.one("acme/tool")["import"]), ("nine", &Value::Null), "a removed field does not come from the release before");
    for (name, reason) in
        [("acme/tool@2.8.0", "no zip archive"), ("acme/tool@9.9.9", "no release 9.9.9"), ("acme/absent", "no package acme/absent"), ("acme/tool@^2", "exact version")]
    {
        let answer = bed.call("resolve", &[name]);
        assert!(!answer.ok && answer.errors.contains(reason), "{name}: {}", answer.errors);
    }
    // A name of another registry is no package of Composer.
    for name in ["react", "@scope/name", "io.demo:core", "github.com/a/b"] {
        let answer = bed.call("resolve", &[name]);
        assert!(answer.ok && answer.lines.is_empty(), "{name}: {}", answer.errors);
    }

    // The version of the lock file counts, but not if the project has another commit of it.
    bed.json("composer.json", &json!({"require": {"acme/tool": "^2"}}));
    let lock = |reference: &str| {
        let dist = json!({"type": "zip", "url": "https://git.example/x.zip", "reference": reference});
        bed.json("composer.lock", &json!({"packages": [{"name": "acme/tool", "version": "v2.9.0", "dist": dist}]}));
        bed.call("resolve", &["acme/tool"])
    };
    assert_eq!(read(&lock("nine.zip")), "nine");
    let changed = lock("changed");
    assert!(!changed.ok && changed.errors.contains("another commit"), "{}", changed.errors);
}

#[test]
fn an_archive_writes_nothing_outside_its_folder_and_a_wrong_checksum_gives_nothing() {
    let bed = Bed::new();
    let release = |file: &str, shasum: &str| json!([{"name": "acme/evil", "version": "1.0.0", "version_normalized": "1.0.0.0", "dist": {"type": "zip", "url": bed.url(file), "shasum": shasum}}]);
    let outside = bed.cache.0.join("absolute.php");
    zip(&bed.packagist.0.join("evil.zip"), &[("src/Good.php", "good"), ("../above.php", "x"), ("src/../../../../far.php", "x"), (outside.to_str().unwrap(), "x")]);
    bed.publish("acme/evil", &release("evil.zip", "0000000000000000000000000000000000000000"));
    let wrong = bed.call("resolve", &["acme/evil"]);
    assert!(!wrong.ok && wrong.lines.is_empty(), "{:?}", wrong.lines);
    bed.publish("acme/evil", &release("evil.zip", ""));
    let folder = bed.call("resolve", &["acme/evil"]).source("acme/evil");
    let mut waiting = vec![bed.cache.0.clone()];
    let mut written = Vec::new();
    while let Some(next) = waiting.pop() {
        for entry in std::fs::read_dir(next).unwrap().flatten() {
            if entry.path().is_dir() { waiting.push(entry.path()) } else { written.push(entry.path()) }
        }
    }
    written.retain(|path| path.extension().is_some_and(|e| e == "php"));
    assert!(written.contains(&folder.join("src/Good.php")) && written.iter().all(|path| path.starts_with(&folder)), "{written:?}");
    assert!(!written.iter().any(|path| path.ends_with("above.php") || path.ends_with("far.php")), "{written:?}");
}

#[test]
fn origin_and_public_read_the_lock_file_and_packagist() {
    let bed = project("vendor");
    bed.publish("acme/logger", &json!([{"name": "acme/logger", "version": "v2.1.0", "version_normalized": "2.1.0.0"}]));
    let origins = bed.call("origins", &[]);
    assert_eq!(origins.one("acme/logger")["repository"], "https://github.com/acme/logger", "{}", origins.errors);
    for (arguments, public) in [
        (["composer", "acme/logger", "2.1.0"], "true"),
        (["composer", "acme/logger", "9.0.0"], "false"),
        (["composer", "team/private", "1.0.0"], "false"),
        (["npm", "acme/logger", "2.1.0"], "false"),
        (["composer", "../acme/logger", "2.1.0"], "false"),
    ] {
        let output = bed.command("public", &arguments).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), public, "{arguments:?} {}", String::from_utf8_lossy(&output.stderr));
    }
}

#[test]
fn the_signature_files_of_php_come_with_a_build_and_stay() {
    let bed = Bed::new();
    bed.json("composer.json", &json!({"require": {"php": ">=8.1"}, "config": {"platform": {"php": "8.3.4"}}}));
    let stubs = "jetbrains/phpstorm-stubs";
    bed.publish(stubs, &json!([{"name": stubs, "version": "v2025.3", "version_normalized": "2025.3.0.0", "dist": {"type": "zip", "url": bed.url("stubs.zip")}}]));
    zip(&bed.packagist.0.join("stubs.zip"), &[("x-1/standard/standard_1.php", "<?php function strlen(string $s): int {}"), ("x-1/meta/a.php", ""), ("x-1/Map.php", "")]);
    let before = bed.call("list", &[]);
    assert_eq!(before.one("std")["version"], "8.3", "the platform of the project");
    assert!(before.one("std")["download"].as_str().unwrap().contains("scratchcrew index --build"));
    let built = answer(bed.command("list", &[]).env("SCRATCHCREW_BUILD_IN", &bed.tree.0));
    let standard = built.one("std");
    assert_eq!((&standard["ecosystem"], &standard["version"], &standard["standard"]), (&"php".into(), &"8.3-stubs-2025.3".into(), &true.into()), "{}", built.errors);
    assert_eq!(standard["parts"], json!(["standard"]));
    assert!(built.source("std").join("standard/standard_1.php").is_file());
    std::fs::remove_dir_all(bed.packagist.0.join("p2")).unwrap();
    assert_eq!(bed.call("list", &[]).one("std"), standard, "a later list needs no Packagist");
}
