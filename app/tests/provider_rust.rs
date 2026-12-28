//! The version that the provider `rust` gives a crate. The index keeps one copy of a version for all
//! repositories, so a crate of another registry than crates.io, or of a commit, has another version
//! than the release of the same name on crates.io.

use std::path::Path;
use std::process::Command;

use scratchcrew_testing::Folder;
use serde_json::Value;

const CRATES_IO: &str = "registry+https://github.com/rust-lang/crates.io-index";
const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
/// The SHA-256 of the text "ours", which stands for an archive.
const OURS: &str = "ae0bec9e9d33c56354bd612c8a6010840324fc5b9786ce0a18b696b304b09397";

fn folder() -> Folder {
    Folder::new("scratchcrew-rust")
}

fn call(tree: &Folder, cargo: &Folder, call: &[&str]) -> Vec<Value> {
    let state = folder();
    let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
    command.args(["provider", "rust", call[0]]).arg(&tree.0).args(&call[1..]).env("CARGO_HOME", &cargo.0).env_remove("SCRATCHCREW_BUILD_IN");
    let output = command.env("SCRATCHCREW_STATE", &state.0).env("SCRATCHCREW_CACHE", &state.0).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn locked(source: &str, checksum: &str) -> Folder {
    let tree = folder();
    tree.file("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\nlib = \"1\"\n");
    tree.file("Cargo.lock", &format!("[[package]]\nname = \"lib\"\nversion = \"1.0.0\"\nsource = \"{source}\"\nchecksum = \"{checksum}\"\n"));
    tree
}

#[test]
fn a_crate_that_is_no_release_of_crates_io_has_a_version_and_a_folder_of_its_own() {
    let cargo = folder();
    for (registry, archive) in [("a.example-1", "theirs"), ("index.crates.io-1", "public"), ("z.example-1", "ours")] {
        cargo.file(&format!("registry/cache/{registry}/lib-1.0.0.crate"), archive);
        cargo.file(&format!("registry/src/{registry}/lib-1.0.0/src/lib.rs"), archive);
    }
    cargo.file(&format!("git/checkouts/lib-1/{}/Cargo.toml", COMMIT.chars().take(7).collect::<String>()), "[package]\nname = \"lib\"\n");
    let ours = format!("1.0.0#{}", OURS.chars().take(12).collect::<String>());
    for (source, checksum, version, place) in [
        (CRATES_IO, "", "1.0.0", Some("registry/src/index.crates.io-1/lib-1.0.0")),
        ("sparse+https://index.crates.io/", "", "1.0.0", Some("registry/src/index.crates.io-1/lib-1.0.0")),
        ("sparse+https://z.example/index/", OURS, ours.as_str(), Some("registry/src/z.example-1/lib-1.0.0")),
        ("registry+https://z.example/index", OURS, &ours, Some("registry/src/z.example-1/lib-1.0.0")),
        (&format!("git+https://z.example/lib?branch=main#{COMMIT}"), "", "1.0.0#0123456789ab", Some("git/checkouts/lib-1/0123456")),
    ] {
        let tree = locked(source, checksum);
        let list = call(&tree, &cargo, &["list"]);
        let library = list.iter().find(|l| l["name"] == "lib").unwrap();
        assert_eq!((library["version"].as_str(), library["of_tree"] == true), (Some(version), false), "{source}: {library}");
        assert_eq!(library["source"].as_str().map(Path::new), place.map(|place| cargo.0.join(place)).as_deref(), "{source}");
        for asked in ["lib".to_string(), "lib@1.0.0".into(), format!("lib@{version}")] {
            let found = call(&tree, &cargo, &["resolve", &asked]);
            assert_eq!((&found[0]["version"], &found[0]["source"]), (&library["version"], &library["source"]), "{source}: {asked}");
        }
    }
    // An archive that is not the one of the lock file is another crate, in a folder of the same name.
    let tree = locked("sparse+https://z.example/index/", &OURS.replace('8', "9"));
    let list = call(&tree, &cargo, &["list"]);
    assert!(list.iter().find(|l| l["name"] == "lib").unwrap()["missing"].is_string(), "{list:?}");
}

/// Cargo has a folder for each registry. That of a mirror of crates.io has the archives of crates.io.
#[test]
fn a_release_of_crates_io_comes_from_no_folder_of_another_registry() {
    for (why, folders, found) in [
        ("another registry alone", vec![("a.example-1", "theirs")], None),
        ("a registry whose index lies on the host of the old index", vec![("github.com-2", "theirs")], None),
        ("a mirror beside another registry", vec![("a.example-1", "theirs"), ("mirror.example-1", "ours")], Some("mirror.example-1")),
        ("the old folder of crates.io", vec![("github.com-1", "ours"), ("github.com-2", "theirs")], Some("github.com-1")),
        ("crates.io itself", vec![("a.example-1", "ours"), ("index.crates.io-1", "ours")], Some("index.crates.io-1")),
    ] {
        let cargo = folder();
        for (registry, archive) in folders {
            cargo.file(&format!("registry/cache/{registry}/lib-1.0.0.crate"), archive);
            cargo.file(&format!("registry/src/{registry}/lib-1.0.0/src/lib.rs"), archive);
        }
        let tree = locked(CRATES_IO, OURS);
        let place = found.map(|registry| cargo.0.join(format!("registry/src/{registry}/lib-1.0.0")));
        let list = call(&tree, &cargo, &["list"]);
        let library = list.iter().find(|l| l["name"] == "lib").unwrap();
        assert_eq!((library["version"].as_str(), library["source"].as_str().map(Path::new)), (Some("1.0.0"), place.as_deref()), "{why}");
        if place.is_some() {
            assert_eq!(call(&tree, &cargo, &["resolve", "lib"])[0]["source"], library["source"], "{why}");
        }
    }
}

#[test]
fn a_registry_without_a_checksum_in_the_lock_file_gives_a_crate_of_its_work_tree() {
    let cargo = folder();
    cargo.file("registry/src/z.example-1/lib-1.0.0/src/lib.rs", "");
    let versions = [locked("sparse+http://localhost:8000/", ""), locked("sparse+http://localhost:8000/", "")].map(|tree| {
        let list = call(&tree, &cargo, &["list"]);
        let library = list.iter().find(|l| l["name"] == "lib").unwrap();
        assert_eq!((library["of_tree"] == true, library["source"].is_null()), (true, true), "{library}");
        library["version"].clone()
    });
    assert_ne!(versions[0], versions[1]);
}
