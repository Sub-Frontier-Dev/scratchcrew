//! The lists that the providers give for the projects of the tests, kept in a file. The index takes its number of
//! the rules of the providers from this file, so an old list goes out of use as soon as a provider lists or
//! names the same files in another way. This test makes sure that the file tells the lists of now.

use std::path::Path;

use super::beds::{Bed, beds};
use serde_json::{Value, json};

const FILE: &str = "crates/providers/lists.jsonl";
/// The variable with which this test writes the file.
const WRITE: &str = "SCRATCHCREW_WRITE_LISTS";

/// The libraries of a project, one on each line, without the place of the test. The toolchain is of the computer
/// and not of the project, so its library stays out. Only the projects of C have a made-up compiler.
fn libraries(provider: &str, bed: &Bed) -> Vec<Value> {
    let places = [(bed.tree.0.as_path(), "TREE"), (&bed.home.0, "HOME"), (bed.tree.0.parent().unwrap(), "BESIDE")];
    let mut found = Vec::new();
    let listed = bed.call(provider, &["list"]).unwrap_or_else(|e| panic!("{provider} list: {e}"));
    let owners: Vec<String> = listed.iter().filter(|library| library["standard"] != true).map(Value::to_string).collect();
    let used: Vec<&str> = std::iter::once("related").chain(owners.iter().map(String::as_str)).collect();
    for (call, arguments) in [("list", &["list"][..]), ("related", &["related"]), ("related of each", &used)] {
        for library in bed.call(provider, arguments).unwrap_or_else(|e| panic!("{provider} {call}: {e}")) {
            if library["standard"] != true || provider == "c" {
                let text = places.iter().fold(library.to_string(), |text, (place, name)| text.replace(place.to_str().unwrap(), name));
                found.push(json!({"provider": provider, "call": call, "library": serde_json::from_str::<Value>(&text).unwrap()}));
            }
        }
    }
    found
}

/// The lines of the file. A mark that stands for a work tree or an address in it is another one in each run, so
/// two runs in other folders tell which marks these are.
fn lists() -> String {
    let mut lines = String::new();
    for ((provider, one), (_, other)) in beds().into_iter().zip(beds()) {
        let (one, other) = (libraries(provider, &one), libraries(provider, &other));
        assert_eq!(one.len(), other.len(), "{provider}");
        for (mut line, other) in one.into_iter().zip(other) {
            let version = line["library"]["version"].as_str().unwrap().to_string();
            if other["library"]["version"] != version.as_str() {
                let (release, _) = version.split_once('#').unwrap_or_else(|| panic!("{provider}: the version {version} is another one in each run"));
                line["library"]["version"] = json!(format!("{release}#of-its-place"));
            }
            lines += &format!("{line}\n");
        }
    }
    lines
}

#[test]
fn the_file_has_the_lists_that_the_providers_give() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join(FILE);
    let now = lists();
    if std::env::var_os(WRITE).is_some() {
        std::fs::write(&file, now).unwrap();
        return;
    }
    let kept = std::fs::read_to_string(&file).unwrap_or_default();
    let missing = |from: &str, other: &str| from.lines().filter(|line| !other.lines().any(|o| o == *line)).map(|line| format!("  {line}\n")).collect::<String>();
    assert!(
        now == kept,
        "The providers give other lists than {FILE} has.\nOnly in the file:\n{}Only in the lists of now:\n{}If you want this change, write the file and commit it: {WRITE}=1 cargo test --test provider_rules",
        missing(&kept, &now),
        missing(&now, &kept)
    );
}

/// The file only sees a change in the kinds of libraries that it has.
#[test]
fn each_provider_has_its_kinds_of_libraries_in_the_file() {
    let mut known: Vec<&str> = beds().iter().map(|(provider, _)| *provider).collect();
    let mut all: Vec<&str> = scratchcrew_providers::names().collect();
    known.sort_unstable();
    known.dedup();
    all.sort_unstable();
    assert_eq!(known, all, "a new provider needs a project in tests/provider_rules/beds.rs");
    let lines: Vec<Value> = lists().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    for provider in all {
        let versions: Vec<&str> = lines.iter().filter(|line| line["provider"] == provider).map(|line| line["library"]["version"].as_str().unwrap()).collect();
        assert!(versions.iter().any(|version| version.contains('#')) && versions.len() > 1, "{provider}: {versions:?}");
    }
}
