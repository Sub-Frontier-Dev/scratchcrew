//! The sentences that the code says to a model are parts of files in `worker/prompts`. Each part
//! that a source names is in its file once, and a source names each part of its file. So a
//! sentence cannot go missing unseen, and no part stays that nothing says.

const FILES: [(&str, &str, &[&str]); 3] = [
    (
        include_str!("../../worker/prompts/plan-check.md"),
        "plan-check.md",
        &[
            include_str!("../crates/plan/src/plan_check/mod.rs"),
            include_str!("../crates/plan/src/skeleton.rs"),
            include_str!("../crates/plan/src/design.rs"),
            include_str!("../crates/plan/src/plan/splice.rs"),
            include_str!("../crates/plan/src/plan/head.rs"),
        ],
    ),
    (
        include_str!("../../worker/prompts/tools.md"),
        "tools.md",
        &[include_str!("../crates/serve/src/lib.rs"), include_str!("../crates/serve/src/graph.rs"), include_str!("../crates/serve/src/tools.rs")],
    ),
    (include_str!("../../worker/prompts/catalog.md"), "catalog.md", &[include_str!("../crates/index/src/index/catalog.rs")]),
];

/// The names of the parts in the `texts.say("...")` calls of a source.
fn said(source: &'static str) -> Vec<&'static str> {
    let named = |rest: &'static str| rest.trim_start().strip_prefix('"').and_then(|rest| rest.split_once('"')).map(|(name, _)| name);
    source.split("texts.say(").skip(1).filter_map(named).collect()
}

#[test]
fn each_sentence_that_the_code_says_is_a_part_of_its_file_and_each_part_is_said() {
    for (file, name, sources) in FILES {
        let parts: Vec<&str> = scratchcrew_base::prompts::parts(file).into_iter().map(|(part, _)| part).collect();
        let said: Vec<&str> = sources.iter().flat_map(|source| said(source)).collect();
        assert!(!said.is_empty(), "{name}: the sources name their parts");
        for part in &said {
            assert_eq!(parts.iter().filter(|p| p == &part).count(), 1, "{name}: the part `{part}` is in the file once");
        }
        for part in &parts {
            assert!(said.contains(part), "{name}: no code says the part `{part}`");
        }
    }
}
