//! The code index and the libraries that another library brings, with a made-up provider and graph
//! program. Needs python3.

#[path = "data/brought.rs"]
mod data;

use data::{Bed, texts};
use scratchcrew_index::index::Catalog;
use serde_json::{Value, json};

impl Bed {
    /// The list after the build and the job in the background.
    async fn build(&self) -> Catalog {
        self.indexer.build(&self.repo.0, &[], None).await.unwrap();
        self.indexer.index_related(&self.repo.0).await.unwrap();
        self.indexer.catalog(&self.repo.0).unwrap()
    }
}

/// The libraries that the index holds as direct ones, with what brought them.
fn direct(catalog: &Catalog) -> Vec<(&str, Option<&str>)> {
    let mut found: Vec<_> = catalog.libraries.iter().filter(|entry| entry.direct && entry.project.is_some()).map(|entry| (entry.name.as_str(), entry.near.as_deref())).collect();
    found.sort_unstable();
    found
}

/// A lock file names the indirect libraries before anything downloads them. The provider gets the ones that a
/// library brings when the index asks for them, after it gave its list.
#[tokio::test]
async fn a_brought_library_that_the_list_misses_comes_with_the_sources_that_the_provider_got() {
    let bed = Bed::new();
    let absent = |name: &str, more: Value| {
        let mut library = json!({"ecosystem": "x", "name": name, "version": "1", "missing": "not installed"});
        library.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        library
    };
    let near = |name: &str| json!({"near": name});
    bed.answer(
        "list",
        &[
            bed.library("meta", "a text", json!({"direct": true, "include": [".y"]})),
            absent("record", json!({})),
            absent("inner", json!({})),
            absent("log", json!({})),
            absent("gone", json!({})),
        ],
    );
    bed.answer("used-meta", &[bed.library("record", "fn record()", near("meta")), bed.library("inner", "use log", near("meta")), absent("gone", near("meta"))]);
    bed.answer("used-inner", &[bed.library("log", "fn log()", near("inner"))]);
    let catalog = bed.build().await;
    assert_eq!(direct(&catalog), [("inner", Some("meta")), ("log", Some("inner")), ("record", Some("meta"))]);
    let notes: Vec<_> = catalog.libraries.iter().filter_map(|entry| Some((entry.name.as_str(), entry.note.as_deref()?))).filter(|(name, _)| *name != "meta").collect();
    assert_eq!(notes, [("gone", "not installed")]);
}

#[tokio::test]
async fn a_library_without_code_brings_the_ones_that_it_uses_over_all_levels() {
    let bed = Bed::new();
    let named = json!({"direct": true});
    let near = |name: &str| json!({"near": name});
    bed.answer(
        "list",
        &[
            // Its archive has no file that the index takes.
            bed.library("starter", "a text", json!({"direct": true, "include": [".y"]})),
            // It has files, and they define nothing.
            bed.library("umbrella", "use parts", named.clone()),
            // The provider says that it has none.
            json!({"ecosystem": "x", "name": "meta", "version": "1", "direct": true, "without_code": true, "missing": "it has no files"}),
            bed.library("code", "fn run()", named.clone()),
            // Nobody knows what is in it.
            json!({"ecosystem": "x", "name": "absent", "version": "1", "direct": true, "missing": "not installed"}),
            // This list has the indirect libraries too, as the lists of some languages do.
            bed.library("web", "fn serve()", json!({})),
            bed.library("deep", "fn dig()", json!({})),
        ],
    );
    bed.answer("used-starter", &[bed.library("web", "fn serve()", near("starter")), bed.library("inner", "use log", near("starter"))]);
    bed.answer("used-inner", &[bed.library("log", "fn log()", near("inner")), bed.library("starter", "a text", near("inner"))]);
    bed.answer("used-umbrella", &[bed.library("parts", "fn part()", near("umbrella"))]);
    bed.answer("used-meta", &[bed.library("tool", "fn tool()", near("meta"))]);
    for owner in ["code", "web", "absent"] {
        bed.answer(&format!("used-{owner}"), &[bed.library("deep", "fn dig()", near(owner))]);
    }
    let wanted =
        [("code", None), ("inner", Some("starter")), ("log", Some("inner")), ("parts", Some("umbrella")), ("tool", Some("meta")), ("umbrella", None), ("web", Some("starter"))];
    for time in ["first", "second"] {
        let catalog = bed.build().await;
        assert_eq!(direct(&catalog), wanted, "the {time} build");
        let note = |name: &str| catalog.libraries.iter().find(|entry| entry.name == name).unwrap().note.clone().unwrap();
        assert_eq!(note("starter"), "it has no code for the index and brings other libraries, such as web, inner");
        assert!(note("meta").ends_with("such as tool") && note("absent") == "not installed");
        assert!(catalog.job_problems.is_empty(), "{:?}", catalog.job_problems);
    }
    // What a brought library uses is related, as for one that the project names.
    let catalog = bed.indexer.catalog(&bed.repo.0).unwrap();
    assert_eq!(catalog.related.iter().map(|entry| (entry.name.as_str(), entry.near.as_deref())).collect::<Vec<_>>(), [("deep", Some("web"))]);
}

#[tokio::test]
async fn a_library_with_very_many_others_behind_it_does_not_fill_the_index() {
    let bed = Bed::new();
    let first = json!({"ecosystem": "x", "name": "huge", "version": "1", "direct": true, "without_code": true, "missing": "it has no files"});
    let second = json!({"ecosystem": "x", "name": "small", "version": "1", "direct": true, "without_code": true, "missing": "it has no files"});
    // Those without code, such as the translations of a library, take no place of the others.
    let empty = (0..150).map(|n| json!({"ecosystem": "x", "name": format!("empty-{n}"), "version": "1", "near": "huge", "without_code": true, "missing": "it has no files"}));
    let used: Vec<Value> = empty.chain((0..200).map(|n| bed.library(&format!("part-{n}"), "fn part()", json!({"near": "huge"})))).collect();
    bed.answer("used-huge", &used);
    bed.answer("used-small", &[bed.library("only", "fn only()", json!({"near": "small"}))]);
    let listed: Vec<Value> = (0..200).map(|n| bed.library(&format!("part-{n}"), "fn part()", json!({}))).chain([first, second]).collect();
    bed.answer("list", &listed);
    // How often the index was built changes nothing.
    let once = direct(&bed.build().await).into_iter().map(|(name, _)| name.to_string()).collect::<Vec<_>>();
    assert_eq!(once.len(), 120);
    bed.build().await;
    let catalog = bed.build().await;
    let found = direct(&catalog);
    assert_eq!(found.iter().map(|(name, _)| *name).collect::<Vec<_>>(), once);
    assert!(found.contains(&("only", Some("small"))), "each library without code gets its turn");
    let text = catalog.text(&texts());
    assert!(text.contains("Not indexed: huge 1") && text.contains("such as part-0") && !text.contains("Not indexed: empty") && !text.contains("Not indexed: part"), "{text}");
}

#[tokio::test]
async fn a_provider_that_does_not_know_the_owners_brings_nothing_wrong() {
    let bed = Bed::new();
    let meta = json!({"ecosystem": "x", "name": "meta", "version": "1", "direct": true, "without_code": true, "missing": "it has no files"});
    bed.answer("list", &[meta, bed.library("code", "fn run()", json!({"direct": true}))]);
    // It gives what the direct ones use, whatever the call asks for.
    bed.answer("used-meta", &[bed.library("tool", "fn tool()", json!({"near": "meta"})), bed.library("deep", "fn dig()", json!({"near": "code"}))]);
    assert_eq!(direct(&bed.build().await), [("code", None), ("tool", Some("meta"))]);
    // A provider that fails for this call loses none of its list.
    bed.home.file("answers/used-meta", "no JSON\n");
    let catalog = bed.build().await;
    assert_eq!(direct(&catalog), [("code", None)]);
    assert!(catalog.job_problems.iter().any(|problem| problem.starts_with("provider x: ")), "{:?}", catalog.job_problems);
}

/// A library brings the libraries whose names it passes on as its own, and all that it uses if it has nothing of its
/// own.
#[tokio::test]
async fn a_library_brings_what_it_passes_on_or_all_if_it_has_nothing() {
    let bed = Bed::new();
    // What the provider and the files say, and what the library brings of `one` and `two`, which it uses.
    let cases: [(&str, &str, Value, &[&str]); 8] = [
        ("starter", "a text", json!({"include": [".y"]}), &["one", "two"]),
        ("framework", "use parts", json!({}), &["one", "two"]),
        ("facade", "use parts", json!({"passes_on": ["one"]}), &["one"]),
        ("partly", "fn own()", json!({"passes_on": ["two"]}), &["two"]),
        ("types", "use parts", json!({"passes_on": []}), &[]),
        ("whole", "fn own()", json!({}), &[]),
        ("module", "a text", json!({"include": [".y"], "without_code": true}), &["one", "two"]),
        ("bare", "a text", json!({"include": [".y"], "passes_on": []}), &["one", "two"]),
    ];
    let library = |name: &str, text: &str, more: &Value, direct: bool| {
        let mut library = bed.library(name, text, more.clone());
        library["direct"] = direct.into();
        library
    };
    for (name, ..) in &cases {
        bed.answer(&format!("used-{name}"), &["one", "two"].map(|part| library(&format!("{name}-{part}"), "fn part()", &json!({"near": name}), false)));
    }
    // The names of the libraries that each one uses begin with its own name.
    let list: Vec<Value> = cases
        .iter()
        .map(|(name, text, more, _)| {
            let mut library = library(name, text, more, true);
            if let Some(names) = library["passes_on"].as_array().cloned() {
                library["passes_on"] = names.iter().map(|part| format!("{name}-{}", part.as_str().unwrap())).collect();
            }
            library
        })
        .collect();
    bed.answer("list", &list);
    let catalog = bed.build().await;
    for (name, .., wanted) in cases {
        let brought: Vec<&str> = catalog.libraries.iter().filter(|entry| entry.near.as_deref() == Some(name)).filter_map(|entry| entry.name.split('-').next_back()).collect();
        assert_eq!(brought, wanted, "{name}");
    }
}
