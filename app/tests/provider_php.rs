//! The provider `php` with projects and package registries in folders, so that these tests need no
//! PHP, no Composer and no network.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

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
        command.env("COMPOSER_CACHE_DIR", &self.composer.0).env("SCRATCHCREW_PACKAGIST_URL", self.url("")).env("SCRATCHCREW_REGISTRIES_ARE_PUBLIC", "1");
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
    let lines = scratchcrew_testing::answer_of_registry(&String::from_utf8_lossy(&output.stdout));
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

/// The status and the body for each path.
type Answers = BTreeMap<String, (u16, Vec<u8>)>;

/// A server on this computer that knows what was asked. An answer has a status and a body, or the target of
/// a redirect. Any other path is not there.
struct Server {
    address: String,
    asked: Arc<Mutex<Vec<String>>>,
    answers: Arc<Mutex<Answers>>,
}

impl Server {
    fn new() -> Server {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let server = Server { address: listener.local_addr().unwrap().to_string(), asked: Arc::default(), answers: Arc::default() };
        let (asked, answers) = (server.asked.clone(), server.answers.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let path = line.split(' ').nth(1).unwrap_or_default().to_string();
                let (status, body) = answers.lock().unwrap().get(&path).cloned().unwrap_or((404, Vec::new()));
                asked.lock().unwrap().push(path);
                let location = if status == 302 { format!("Location: {}\r\n", String::from_utf8_lossy(&body)) } else { String::new() };
                write!(&stream, "HTTP/1.1 {status} x\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
                (&stream).write_all(&body).unwrap();
            }
        });
        server
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    fn answer(&self, path: &str, status: u16, body: impl Into<Vec<u8>>) {
        self.answers.lock().unwrap().insert(path.into(), (status, body.into()));
    }

    /// The paths that were asked since the last call.
    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }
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

/// The list of the installed packages in the form of Composer 1.
fn as_of_composer_1(bed: &Bed, vendor: &str) {
    let file = format!("{vendor}/composer/installed.json");
    let list: Value = serde_json::from_str(&std::fs::read_to_string(bed.tree.0.join(&file)).unwrap()).unwrap();
    let mut packages = list["packages"].as_array().unwrap().clone();
    for package in &mut packages {
        package.as_object_mut().unwrap().remove("install-path").unwrap();
    }
    bed.json(&file, &packages.into());
}

#[test]
fn the_list_holds_the_packages_of_the_lock_file_with_their_installed_sources() {
    // The vendor folder can have another name.
    for (vendor, is_old) in [("vendor", false), ("lib/php", false), ("vendor", true), ("lib/php", true)] {
        let bed = project(vendor);
        if is_old {
            as_of_composer_1(&bed, vendor);
        }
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
fn a_name_in_the_manifest_of_a_public_package_is_public() {
    let with = |mut package: Value, other: &str| {
        for table in ["require", "require-dev", "conflict", "suggest", "replace", "provide"] {
            package[table] = json!({format!("{other}/{table}"): "*", "acme/own": "*", "corp/lib": "*", "ext-json": "*"});
        }
        package
    };
    let bed = Bed::new();
    bed.json("composer.json", &json!({"require": {"acme/lib": "1", "corp/lib": "1"}, "name": "acme/own"}));
    let public = with(listed("acme/lib", "1.0.0", &site("acme/lib", "aa")), "known");
    let private = with(json!({"name": "corp/lib", "version": "1.0.0", "dist": site("corp/lib", "bb")}), "corp");
    bed.json("composer.lock", &json!({"packages": [public, private]}));
    let list = bed.call("list", &[]);
    let entries: Vec<&Value> = list.lines.iter().filter(|library| library["unlisted"].is_array()).collect();
    assert_eq!(entries.len(), 1, "{:?}", list.lines);
    assert_eq!(entries[0]["public"], true);
    let names = json!(["known/conflict", "known/provide", "known/replace", "known/require", "known/require-dev", "known/suggest"]);
    assert_eq!(entries[0]["unlisted"], names);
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
    let list = || bed.call("list", &[]);
    let build = || answer(bed.command("list", &[]).env("SCRATCHCREW_BUILD_IN", &bed.tree.0));
    let whole = build().source("std");
    std::fs::rename(&whole, whole.with_file_name(".jetbrains+phpstorm-stubs@v2026.3.1.9f3a1c")).unwrap();
    std::fs::create_dir_all(whole.with_file_name(".jetbrains+phpstorm-stubs@v9999.1.77/Core")).unwrap();
    assert!(list().one("std")["source"].is_null() && list().one("std")["missing"].is_string(), "{:?}", list().lines);
    for answer in [build(), list()] {
        assert_eq!(answer.one("std")["version"], "8.1-stubs-2026.3.1");
        assert_eq!(answer.source("std"), whole);
    }
}

/// A project that takes `corp/secret` from a private server, a Packagist that notes each question, and a
/// release of the package as the server describes it.
struct Private {
    bed: Bed,
    server: Server,
    packagist: Server,
}

impl Private {
    fn new() -> Private {
        let private = Private { bed: Bed::new(), server: Server::new(), packagist: Server::new() };
        private.project(&json!([{"type": "composer", "url": private.server.url("")}]));
        private
    }

    fn project(&self, repositories: &Value) {
        self.bed.json("composer.json", &json!({"require": {"corp/secret": "^1"}, "repositories": repositories}));
    }

    /// Puts an archive on the server.
    fn release(&self, version: &str) -> Value {
        let file = self.bed.composer.0.join("made.zip");
        zip(&file, &[("top/src/Secret.php", version), ("top/composer.json", "{}")]);
        let body = std::fs::read(&file).unwrap();
        let sum: String = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, &body).as_ref().iter().map(|b| format!("{b:02x}")).collect();
        let path = format!("/dist/{version}.zip");
        self.server.answer(&path, 200, body);
        // A server can copy the sign of Packagist to a package of its own.
        let mut release = listed("corp/secret", version, &json!({"type": "zip", "url": self.server.url(&path), "shasum": sum, "reference": commit("5e")}));
        release["version_normalized"] = format!("{version}.0").into();
        release
    }

    fn command(&self, call: &str, arguments: &[&str]) -> Command {
        let mut command = self.bed.command(call, arguments);
        command.env("SCRATCHCREW_PACKAGIST_URL", self.packagist.url("")).env("SCRATCHCREW_ALLOW_HOSTS", json!([self.server.address]).to_string());
        command
    }

    fn call(&self, call: &str, arguments: &[&str]) -> Answer {
        answer(&mut self.command(call, arguments))
    }

    /// The text of the class in the sources that the key of a library gives, or the error.
    fn fetch(&self, library: &Value) -> Result<String, String> {
        let target = Folder::new("scratchcrew-php");
        let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
        command.args(["provider", "php", "fetch", library["fetch"].as_str().unwrap()]).arg(&target.0);
        let done = command.env("COMPOSER_CACHE_DIR", &self.bed.composer.0).env("SCRATCHCREW_ALLOW_HOSTS", json!([self.server.address]).to_string()).output().unwrap();
        match done.status.success() {
            true => {
                assert_eq!(std::fs::read_dir(&target.0).unwrap().count(), 2, "only the files of the package");
                Ok(std::fs::read_to_string(target.0.join("src/Secret.php")).unwrap())
            }
            false => Err(String::from_utf8_lossy(&done.stderr).into_owned()),
        }
    }
}

#[test]
fn a_locked_package_of_a_private_server_comes_from_there_and_not_into_the_shared_cache() {
    let private = Private::new();
    let release = private.release("1.2.0");
    let version = format!("1.2.0#{}", release["dist"]["shasum"].as_str().unwrap().get(..12).unwrap());
    private.bed.json("composer.lock", &json!({"packages": [release]}));
    let listed = private.call("list", &[]).one("corp/secret").clone();
    assert_eq!((&listed["version"], &listed["of_tree"], &listed["missing"]), (&json!(version), &Value::Null, &Value::Null), "each work tree has this version");
    assert_eq!(private.server.asked(), [""; 0], "the list asks no server");
    let resolved = private.call("resolve", &["corp/secret"]);
    assert_eq!((&resolved.one("corp/secret")["version"], &resolved.one("corp/secret")["fetch"]), (&listed["version"], &listed["fetch"]));
    assert_eq!(private.fetch(&listed).as_deref(), Ok("1.2.0"));
    assert_eq!(private.server.asked(), ["/dist/1.2.0.zip"]);
    assert!(!private.bed.cache.0.join("cache").exists(), "all workers can read the shared cache");

    // Composer got the archive before.
    let kept = private.bed.composer.0.join("files/corp/secret");
    let url = release["dist"]["url"].as_str().unwrap();
    let name: String = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, url.as_bytes()).as_ref().iter().map(|b| format!("{b:02x}")).collect();
    std::fs::create_dir_all(&kept).unwrap();
    std::fs::rename(private.bed.composer.0.join("made.zip"), kept.join(format!("{name}.zip"))).unwrap();
    assert_eq!((private.fetch(&listed).as_deref(), private.server.asked().len()), (Ok("1.2.0"), 0));
    std::fs::write(kept.join(format!("{name}.zip")), "another archive of this address").unwrap();
    assert_eq!((private.fetch(&listed).as_deref(), private.server.asked().len()), (Ok("1.2.0"), 1));

    for (status, body, reason) in [
        (200, "changed", "another checksum"),
        (401, "", "127.0.0.1 asks for a login, and scratchcrew uses none. Run: composer install"),
        (403, "", "asks for a login"),
        (404, "", "Run: composer install"),
        (302, "http://127.0.0.2/x.zip?key=k3y", "private or local address"),
    ] {
        std::fs::remove_dir_all(&kept).ok();
        private.server.answer("/dist/1.2.0.zip", status, body);
        let error = private.fetch(&listed).unwrap_err();
        assert!(error.contains(reason) && !error.contains("k3y"), "{status}: {error}");
    }
    assert_eq!(private.packagist.asked(), [""; 0]);
}

/// Satis, Packagist and older servers describe their packages in different files.
#[test]
fn a_package_without_a_lock_file_comes_from_each_form_of_a_composer_server() {
    let both = |private: &Private| json!({"packages": {"corp/secret": {"1.2.0": private.release("1.2.0"), "1.3.0": private.release("1.3.0")}}});
    let set = |private: &Private, files: &[(&str, Value)]| files.iter().for_each(|(path, text)| private.server.answer(path, 200, text.to_string()));
    type Form = fn(&Value) -> Vec<(&'static str, Value)>;
    let forms: [(&str, Form); 8] = [
        ("a file for each package", |all| vec![("/packages.json", json!({"packages": [], "metadata-url": "/p2/%package%.json"})), ("/p2/corp/secret.json", all.clone())]),
        ("only named packages", |all| {
            vec![("/packages.json", json!({"metadata-url": "/p2/%package%.json", "available-packages": ["Corp/Secret"]})), ("/p2/corp/secret.json", all.clone())]
        }),
        ("all packages in one file", |all| vec![("/packages.json", all.clone())]),
        ("other files with all packages", |all| vec![("/packages.json", json!({"includes": {"include/all.json": {"sha1": "x"}}})), ("/include/all.json", all.clone())]),
        ("a file that another one includes", |all| {
            vec![
                ("/packages.json", json!({"includes": {"include/all.json": {"sha1": "x"}}})),
                ("/include/all.json", json!({"packages": [], "includes": {"include/all.json": {"sha1": "x"}, "include/more.json": {"sha1": "x"}}})),
                ("/include/more.json", all.clone()),
            ]
        }),
        ("a list of checksums that another one includes", |all| {
            vec![
                ("/packages.json", json!({"providers-url": "/p/%package%$%hash%.json", "provider-includes": {"p/list$%hash%.json": {"sha256": "aa"}}})),
                ("/p/list$aa.json", json!({"provider-includes": {"p/list$%hash%.json": {"sha256": "aa"}, "p/more$%hash%.json": {"sha256": "cc"}}})),
                ("/p/more$cc.json", json!({"providers": {"corp/secret": {"sha256": "bb"}}})),
                ("/p/corp/secret$bb.json", all.clone()),
            ]
        }),
        ("a file with a checksum for each package, in the first file", |all| {
            vec![
                ("/packages.json", json!({"packages": [], "providers-url": "/p/%package%$%hash%.json", "providers": {"corp/secret": {"sha256": "bb"}}})),
                ("/p/corp/secret$bb.json", all.clone()),
            ]
        }),
        ("a file with a checksum for each package", |all| {
            vec![
                ("/packages.json", json!({"providers-url": "/p/%package%$%hash%.json", "provider-includes": {"p/list$%hash%.json": {"sha256": "aa"}}})),
                ("/p/list$aa.json", json!({"providers": {"corp/secret": {"sha256": "bb"}}})),
                ("/p/corp/secret$bb.json", all.clone()),
            ]
        }),
    ];
    for (why, form) in forms {
        let private = Private::new();
        set(&private, &form(&both(&private)));
        for (name, text) in [("corp/secret", "1.3.0"), ("corp/secret@1.2.0", "1.2.0")] {
            let found = private.call("resolve", &[name]);
            let library = found.lines.first().unwrap_or_else(|| panic!("{why}: {}", found.errors));
            assert!(library["version"].as_str().unwrap().starts_with(&format!("{text}#")), "{why}: {library}");
            assert_eq!(private.fetch(library).as_deref(), Ok(text), "{why}");
            let version = library["version"].as_str().unwrap();
            let origin = private.call("origin", &["corp/secret", version]);
            assert!(origin.ok, "{why}: {}", origin.errors);
        }
        assert_eq!(private.packagist.asked(), [""; 0], "{why}");
    }
}

/// The name of a private package is private too.
#[test]
fn packagist_does_not_learn_a_name_that_can_belong_to_a_private_server() {
    let ask = |private: &Private, name: &str| {
        let answer = private.call("resolve", &[name]);
        assert!(!answer.ok && answer.lines.is_empty(), "{name}: {:?}", answer.lines);
        (answer.errors, private.packagist.asked())
    };
    let nothing = json!({"packages": []});
    for (status, body, reason) in [
        (200, nothing.to_string(), "composer update"),
        (401, String::new(), "127.0.0.1 asks for a login"),
        (500, String::new(), "HTTP 500"),
        (404, String::new(), "does not exist"),
        (200, "<html>".into(), "not in the form of a Composer server"),
        (302, "http://127.0.0.2/packages.json".into(), "private or local address"),
    ] {
        let private = Private::new();
        private.server.answer("/packages.json", status, body);
        let (errors, asked) = ask(&private, "corp/secret");
        assert!(errors.contains(reason) && asked.is_empty(), "{status}: {errors} {asked:?}");
    }

    // A name that the project does not have goes to Packagist, unless the project says where it belongs.
    let private = Private::new();
    private.server.answer("/packages.json", 200, nothing.to_string());
    let url = private.server.url("");
    let server = |more: Value| {
        let mut server = json!({"type": "composer", "url": url});
        server.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        server
    };
    let plain = server(json!({}));
    for (repositories, asks) in [
        (json!([plain]), true),
        (json!({"corp": plain}), true),
        (json!([server(json!({"exclude": ["corp/*"]}))]), true),
        (json!([server(json!({"only": ["other/*"]}))]), true),
        (json!([server(json!({"only": ["corp/*"]}))]), false),
        (json!([plain, {"packagist.org": false}]), false),
        (json!({"corp": plain, "packagist.org": false}), false),
        (json!({"corp": plain, "packagist": false}), false),
        (json!([{"type": "composer", "url": "http://user:pass@127.0.0.1/"}]), false),
        (json!([{"type": "composer", "url": "../satis"}]), false),
    ] {
        private.project(&repositories);
        let (errors, asked) = ask(&private, "corp/unknown");
        assert_eq!(!asked.is_empty(), asks, "{repositories}: {errors}");
        assert!(!errors.contains("pass"), "{errors}");
    }

    // A lock file that is not readable can hold any name.
    private.project(&json!([plain]));
    for broken in ["<<<<<<< HEAD", r#"{"packages": 3}"#] {
        private.bed.tree.file("composer.lock", broken);
        let (errors, asked) = ask(&private, "corp/unknown");
        assert!(errors.contains("composer.lock is not read") && asked.is_empty(), "{errors} {asked:?}");
    }

    // A package from the web address of a server is a private one, whatever its description says.
    let mut release = private.release("1.2.0");
    release["dist"]["shasum"] = "".into();
    release["dist"]["reference"] = "main".into();
    private.project(&json!([plain]));
    private.bed.json("composer.lock", &json!({"packages": [release]}));
    let (errors, asked) = ask(&private, "corp/secret");
    assert!(errors.contains("not from Packagist") && asked.is_empty(), "{errors} {asked:?}");
    std::fs::remove_file(private.bed.tree.0.join("composer.lock")).unwrap();
    private.bed.json("composer.json", &json!({"repositories": [plain]}));
    release["install-path"] = "../corp/secret".into();
    private.bed.json("vendor/composer/installed.json", &json!({"packages": [release]}));
    let (errors, asked) = ask(&private, "corp/secret");
    assert!(errors.contains("composer update") && asked.is_empty(), "{errors} {asked:?}");
}
