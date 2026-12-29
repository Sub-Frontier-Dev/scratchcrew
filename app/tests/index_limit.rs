//! The limit of the related libraries, in a process of its own because the setting is an environment variable.

use serde_json::{Value, json};

#[path = "data/brought.rs"]
mod brought;
use brought::{Bed, texts};

const SETTING: &str = "SCRATCHCREW_INDEX_RELATED";

/// What a lookup of a wrong name and the text of the index say.
fn said(most: &str, change: impl Fn(&mut Value)) -> [String; 2] {
    // SAFETY: the only test of this process sets it, and no other thread runs at this time.
    unsafe { std::env::set_var(SETTING, most) };
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    runtime.block_on(async {
        let bed = Bed::new();
        let (repo, near) = (&bed.repo.0, |name: &str| bed.library(name, "fn other()", json!({"near": "core"})));
        bed.answer("list", &[bed.library("core", "fn core()", json!({"direct": true}))]);
        bed.answer("related", &["one", "three", "two"].map(near));
        let list = bed.indexer.build(repo, &[], None).await.unwrap();
        bed.indexer.index_related(repo).await.unwrap();
        let file = bed.indexer.related_file(&list);
        let mut related = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        change(&mut related);
        std::fs::write(&file, related.to_string()).unwrap();
        let lookup = bed.indexer.lookup_in(Some(repo), &repo.join(".git"), "Gone", &texts()).await.unwrap().text;
        [lookup, bed.indexer.catalog(repo).unwrap().text(&texts())]
    })
}

#[test]
fn an_answer_names_the_related_libraries_above_the_limit() {
    let over = format!("The setting {SETTING} keeps 2 of these libraries out of the index");
    let [lookup, text] = said("1", |_| ());
    assert!(lookup.contains("2 libraries of the build are not in the index yet, so this answer does not cover them: three, two.") && lookup.contains(&over), "{lookup}");
    assert!(text.contains("2 libraries that other libraries use are not indexed yet.") && text.contains(&over), "{text}");
    let is_old = |related: &mut Value| assert!(related.as_object_mut().unwrap().remove("over_limit").is_some());
    for [lookup, text] in [said("3", |_| ()), said("1", is_old)] {
        assert!(!lookup.contains("not in the index yet") && !lookup.contains(SETTING) && !text.contains(SETTING), "{lookup}{text}");
    }
}
