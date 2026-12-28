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

/// A commit made of two digits.
fn commit(digits: &str) -> String {
    digits.repeat(20)
}

/// An archive of a commit, as Composer writes the place of a package.
fn site(name: &str, digits: &str) -> Value {
    json!({"type": "zip", "url": format!("https://api.github.com/repos/{name}/zipball/{}", commit(digits)), "reference": commit(digits), "shasum": ""})
}

/// A package that Packagist gave, as Composer writes it into its files.
fn listed(name: &str, version: &str, dist: &Value) -> Value {
    json!({"name": name, "version": version, "dist": dist, "notification-url": "https://packagist.org/downloads/"})
}

/// A project with a direct, an indirect and a development package, one of a path repository, and one
/// that is not installed. `vendor` is the vendor folder.
fn project(vendor: &str) -> Bed {
    let bed = Bed::new();
    let mut logger = listed("acme/logger", "v2.1.0", &site("acme/logger", "a1"));
    logger["require"] = json!({"php": ">=8.1", "acme/contracts": "^1", "ext-json": "*"});
    logger["autoload"] = json!({"psr-4": {"Acme\\Log\\": "src/"}});
    logger["source"] = json!({"type": "git", "url": "https://github.com/acme/logger.git", "reference": commit("a1")});
    let mut contracts = listed("acme/contracts", "1.4.2", &site("acme/contracts", "b2"));
    contracts["require"] = json!([]);
    let tester = listed("acme/tester", "dev-main", &site("acme/tester", "c3"));
    let own = json!({"name": "team/own", "version": "1.0.0", "dist": {"type": "path", "url": "packages/own", "reference": commit("d4")}});
    let gone = listed("acme/gone", "3.0.0", &site("acme/gone", "e5"));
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
        assert_eq!((&tester["version"], &tester["direct"]), (&"dev-main#c3c3c3c3c3c3".into(), &true.into()), "a branch names its commit");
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

/// The vendor folder can hold another package than the lock file pins, also under the same version.
#[test]
fn only_the_installed_package_that_the_lock_file_pins_gives_its_sources() {
    let bed = project("vendor");
    let zip = |url: &str, more: &Value| {
        let mut dist = json!({"type": "zip", "url": url});
        dist.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        dist
    };
    let foreign = |dist: &Value| json!({"name": "acme/logger", "version": "v2.1.0", "dist": dist});
    let released = listed("acme/logger", "v2.1.0", &site("acme/logger", "a1"));
    let (of_ccc, of_ddd) = (foreign(&zip("dist/l.zip", &json!({"shasum": commit("cc")}))), foreign(&zip("dist/l.zip", &json!({"shasum": commit("dd")}))));
    let (local, other_local) = (foreign(&zip("dist/l.zip", &json!({}))), foreign(&zip("dist/other.zip", &json!({}))));
    let is_missing = |locked: &Value, installed: &Value| {
        bed.json("composer.lock", &json!({"packages": [locked]}));
        let mut installed = installed.clone();
        installed["install-path"] = "../acme/logger".into();
        bed.json("vendor/composer/installed.json", &json!({"packages": [installed]}));
        let list = bed.call("list", &[]);
        let line = list.one("acme/logger");
        let reason = line["missing"].as_str().map(String::from);
        assert_eq!(reason.is_none(), line["source"].is_string());
        reason.is_some_and(|reason| reason.contains("another version or commit than the installed"))
    };
    for package in [&released, &of_ccc, &local, &foreign(&site("fork/logger", "a1"))] {
        assert!(!is_missing(package, package), "{package}");
    }
    let without_commit = listed("acme/logger", "v2.1.0", &zip(released["dist"]["url"].as_str().unwrap(), &json!({})));
    for (locked, installed) in [
        (&released, &listed("acme/logger", "v2.0.0", &site("acme/logger", "a1"))),
        (&released, &listed("acme/logger", "v2.1.0", &site("acme/logger", "f0"))),
        (&released, &local),
        (&released, &without_commit),
        (&without_commit, &released),
        (&local, &released),
        (&of_ddd, &of_ccc),
        (&of_ddd, &local),
        (&local, &other_local),
        (&released, &foreign(&site("fork/logger", "f0"))),
    ] {
        assert!(is_missing(locked, installed), "locked {locked}, installed {installed}");
    }
}

/// Two repositories can get two packages of one name and version. The index keeps one copy of each version.
#[test]
fn only_a_release_of_packagist_has_a_version_without_a_mark() {
    let version_in = |call: &str, package: &Value| {
        let bed = Bed::new();
        bed.json("composer.json", &json!({"require": {"acme/lib": "*"}}));
        bed.json("composer.lock", &json!({"packages": [package]}));
        bed.call(call, &[]).one("acme/lib")["version"].as_str().unwrap().to_string()
    };
    let version = |package: &Value| version_in("list", package);
    let with = |dist: Value| json!({"name": "acme/lib", "version": "v1.0.0", "dist": dist});
    let release = listed("acme/lib", "v1.0.0", &site("acme/lib", "aa"));
    assert_eq!(version(&release), "v1.0.0");
    let mut elsewhere = release.clone();
    elsewhere["notification-url"] = "https://packages.example/downloads/".into();
    let mut strange = release.clone();
    strange["notification-url"] = 7.into();
    for package in [&with(site("acme/lib", "aa")), &elsewhere, &strange] {
        assert_eq!(version(package), "v1.0.0#aaaaaaaaaaaa", "{package}");
    }
    assert_eq!(version(&with(site("fork/lib", "bb"))), "v1.0.0#bbbbbbbbbbbb");
    let mut fork = with(site("fork/lib", "bb"));
    fork["source"] = json!({"type": "git", "url": "https://github.com/fork/lib.git", "reference": commit("bb")});
    assert_eq!(version_in("origins", &fork), "v1.0.0", "the documentation has a tag of the release");
    // A word in place of a commit names no content, so the address does, and for a folder the work tree.
    let archive = |url: &str| with(json!({"type": "zip", "url": url, "reference": "stable"}));
    let folder = with(json!({"type": "path", "url": "../lib", "reference": commit("ab")}));
    let versions = [archive("https://one.example/lib.zip"), archive("https://two.example/lib.zip"), archive("dist/lib.zip"), archive("dist/lib.zip"), folder.clone(), folder];
    let marked: std::collections::BTreeSet<String> = versions.iter().map(version).collect();
    assert_eq!(marked.len(), versions.len(), "{marked:?}");
    assert!(marked.iter().all(|v| v.starts_with("v1.0.0#") && !v.contains("stable") && !v.contains("abab")), "{marked:?}");
}

/// The vendor folder can hold the project itself.
#[test]
fn a_project_whose_vendor_folder_is_its_own_or_one_above_it_stays_a_project() {
    let above = Folder::new("scratchcrew-php");
    for vendor in [".", "./", "", "..", "../..", above.0.join("x/..").to_str().unwrap()] {
        let bed = Bed::new();
        let mut package = listed("acme/lib", "1.0.0", &site("acme/lib", "aa"));
        bed.json("app/web/composer.json", &json!({"require": {"acme/lib": "1"}, "config": {"vendor-dir": vendor}}));
        bed.json("app/web/composer.lock", &json!({"packages": [package.clone()]}));
        bed.json("other/composer.json", &json!({"require": {"acme/other": "1"}}));
        package["install-path"] = "../acme/lib".into();
        let place = if vendor.starts_with('/') { Path::new(vendor).to_path_buf() } else { bed.tree.0.join("app/web").join(vendor) };
        for (file, text) in [("composer/installed.json", json!({"packages": [package]}).to_string()), ("acme/lib/composer.json", r#"{"require": {"acme/never": "1"}}"#.into())] {
            let file = place.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        let list = bed.call("list", &[]);
        assert_eq!(list.names(), ["std", "acme/lib", "acme/other"], "{vendor}: {}", list.errors);
        assert!(list.source("acme/lib").join("composer.json").is_file(), "{vendor}");
    }
}

/// The standard library has one copy for each version too.
#[test]
fn installed_signature_files_of_a_branch_or_a_fork_name_their_commit() {
    let stubs = "jetbrains/phpstorm-stubs";
    let standard = |mut package: Value| {
        let bed = Bed::new();
        bed.json("composer.json", &json!({"require": {"php": "^8.1"}, "require-dev": {stubs: "*"}}));
        bed.json("composer.lock", &json!({"packages-dev": [package.clone()]}));
        package["install-path"] = "../jetbrains/phpstorm-stubs".into();
        bed.json("vendor/composer/installed.json", &json!({"packages": [package]}));
        bed.tree.file("vendor/jetbrains/phpstorm-stubs/Core/Core.php", "<?php");
        bed.call("list", &[]).one("std").clone()
    };
    let version = |package: Value| standard(package)["version"].as_str().unwrap().to_string();
    assert_eq!(version(listed(stubs, "v2025.3", &site(stubs, "aa"))), "8.1-stubs-2025.3");
    assert_eq!(version(listed(stubs, "dev-master", &site(stubs, "aa"))), "8.1-stubs-dev-master#aaaaaaaaaaaa");
    assert_eq!(version(listed(stubs, "dev-master", &site(stubs, "bb"))), "8.1-stubs-dev-master#bbbbbbbbbbbb");
    assert_eq!(version(json!({"name": stubs, "version": "v2025.3", "dist": site("fork/stubs", "cc")})), "8.1-stubs-2025.3#cccccccccccc");
    let local = standard(json!({"name": stubs, "version": "v2025.3", "dist": {"type": "path", "url": "../stubs"}}));
    assert_eq!((&local["of_tree"], standard(listed(stubs, "v2025.3", &site(stubs, "aa"))).get("of_tree")), (&json!(true), None));
}

#[test]
fn a_lock_file_that_does_not_parse_is_the_reason_of_each_direct_package() {
    let bed = project("vendor");
    for broken in [r#"{"packages": [{"name": "acme/logger", "version": "1", "dist": {"reference": 123}}]}"#, r#"{"packages": ["#, "<<<<<<< HEAD"] {
        bed.tree.file("composer.lock", broken);
        let list = bed.call("list", &[]);
        assert!(list.one("acme/logger")["missing"].as_str().unwrap().starts_with("composer.lock is not read: "), "{broken}: {:?}", list.lines);
    }
}

#[test]
fn an_archive_in_the_cache_of_composer_gives_sources_only_for_the_address_of_a_site() {
    let bed = Bed::new();
    bed.json("composer.json", &json!({"require": {"acme/cached": "1", "acme/local": "1"}}));
    let local = json!({"type": "zip", "url": "dist/local.zip"});
    bed.json("composer.lock", &json!({"packages": [listed("acme/cached", "1.0.0", &site("acme/cached", "c1")), {"name": "acme/local", "version": "1.0.0", "dist": local}]}));
    // Composer names an archive by the SHA-1 of its address, here of the two addresses above.
    zip(&bed.composer.0.join("files/acme/cached/b018d3d9f697e88381762ceb871de5ed79feec74.zip"), &[("acme-cached-c1/src/Cached.php", "<?php class Cached {}")]);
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

    // The version of the lock file counts, but only if the project has the same commit of it.
    bed.json("composer.json", &json!({"require": {"acme/tool": "^2"}}));
    let lock = |mut dist: Value| {
        dist["type"] = "zip".into();
        bed.json("composer.lock", &json!({"packages": [listed("acme/tool", "v2.9.0", &dist)]}));
        bed.call("resolve", &["acme/tool"])
    };
    let elsewhere = "https://git.example/x.zip";
    assert_eq!(read(&lock(json!({"url": elsewhere, "reference": "nine.zip"}))), "nine");
    for dist in [json!({"url": elsewhere, "reference": "changed"}), json!({"url": elsewhere}), json!({"url": "dist/tool.zip", "reference": ""})] {
        let changed = lock(dist);
        assert!(!changed.ok && changed.errors.contains("another commit"), "{}", changed.errors);
    }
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
    assert_eq!(origins.one("acme/tester")["version"], "dev-main#c3c3c3c3c3c3", "a branch has other documentation at each commit");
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

/// An unpack writes into a folder beside its target, and a stopped one leaves that folder.
#[test]
fn an_unfinished_unpack_of_the_signature_files_does_not_count() {
    let bed = Bed::new();
    let stubs = "jetbrains/phpstorm-stubs";
    bed.json("composer.json", &json!({"require": {"php": "^8.1"}}));
    bed.publish(stubs, &json!([{"name": stubs, "version": "v2026.3.1", "version_normalized": "2026.3.1.0", "dist": {"type": "zip", "url": bed.url("stubs.zip")}}]));
    zip(&bed.packagist.0.join("stubs.zip"), &[("x-1/Core/Core.php", "<?php")]);
    for unfinished in [".v2026.3.1.9f3a1c", ".v2026.3.1.zip.0b", ".v9999.1.77"] {
        bed.cache.file(&format!("cache/stubs/{unfinished}/Core/Core.php"), "<?php // a part");
    }
    let list = || bed.call("list", &[]);
    assert!(list().one("std")["source"].is_null() && list().one("std")["missing"].is_string(), "{:?}", list().lines);
    let built = answer(bed.command("list", &[]).env("SCRATCHCREW_BUILD_IN", &bed.tree.0));
    for answer in [built, list()] {
        assert_eq!(answer.one("std")["version"], "8.1-stubs-2026.3.1");
        assert!(answer.source("std").ends_with("stubs/v2026.3.1"), "{:?}", answer.lines);
    }
}
