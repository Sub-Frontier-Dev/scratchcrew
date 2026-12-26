//! A library that an agent reads by hand comes into the code index: the program `scratchcrew index
//! --library --json` for it, and the notes for what became of it (`part`). It owns the rule that the
//! code index is named as the way only while it can answer (`answers`). Users: the refusal of the first read by
//! hand (`hand_first`) and the notes after a command (`notes`). The state of the agent is the one of
//! the notes, under their lock.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use anyhow::Result;

use super::asked::{Outcomes, Reached};
use super::catalog::Catalog;
use super::later::{self, Started};
use super::notes::{ARCHIVES, Setup, Texts, for_worker, with_state};

/// How long a call waits for a library that comes into the index. A library that is there already answers within it.
const BRING_WAIT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });

/// The part of `index-notes.md` that a library gets for what became of it.
#[derive(Debug, PartialEq)]
enum Part<'a> {
    /// `library`: the project that holds it.
    Library(&'a str),
    /// `library-unheld`: it did not come into the index, and its files are on this computer, or that
    /// is not known.
    Unheld,
    /// `library-not-here`: it did not come into the index, and no sources of it are on this computer,
    /// for this reason.
    NotHere(&'a str),
}

/// The rule of the note for a library. `reached` is what became of it, None if the index gave no
/// answer. `waited` is true when an earlier note asked the agent to wait for it: then a library that
/// did not come needs a note too, which frees the agent from the wait. A read by hand is named as a
/// way only while the files can be on this computer.
fn part(reached: Option<&Reached>, waited: bool) -> Option<Part<'_>> {
    match reached {
        Some(Reached::Held { projects, .. }) => match projects.first() {
            Some(held) => Some(Part::Library(&held.project)),
            None => waited.then_some(Part::Unheld),
        },
        Some(Reached::NotHere { reason }) => Some(Part::NotHere(reason)),
        Some(Reached::Failed { .. }) | None => waited.then_some(Part::Unheld),
    }
}

fn note(library: &str, part: &Part<'_>, texts: &Texts) -> String {
    match part {
        Part::Library(project) => texts.get("library", &[("PROJECT", project), ("LIBRARY", library), ("HOW", &texts.how())]),
        Part::Unheld => texts.get("library-unheld", &[("LIBRARY", library)]),
        Part::NotHere(reason) => texts.get("library-not-here", &[("LIBRARY", library), ("REASON", reason)]),
    }
}

/// What became of `library`, from what `scratchcrew index --library NAME --json` printed as `made`.
/// None if it printed no outcome for it.
fn outcome(library: &str, made: &str) -> Option<Reached> {
    // A program that failed or was stopped prints nothing or a part, and that is no answer.
    let outcomes: Outcomes = serde_json::from_str(made.trim()).ok()?;
    outcomes.libraries.into_iter().find(|asked| asked.name == library).map(|asked| asked.reached)
}

/// Claims the first read by hand of `session` for the first of `libraries`, or for a command that
/// names none. None if that read was refused before, so the command runs. Otherwise the
/// libraries that no call brought into the index yet.
pub(super) fn first_hand_read(setup: &Setup, session: &str, libraries: Vec<(&'static str, String)>) -> Result<Option<Vec<(&'static str, String)>>> {
    let key = libraries.first().map(|(_, name)| name.clone()).unwrap_or_default();
    with_state(setup, |state| {
        if !state.refused.entry(session.to_string()).or_default().insert(key) {
            return None;
        }
        Some(libraries.into_iter().filter(|(_, name)| state.tried.insert(name.clone())).take(ARCHIVES).collect())
    })
}

/// Brings the libraries into the index and gives their notes. One that needs longer than
/// `BRING_WAIT` runs on, and a later call of the agent `session` notes it. A library that the index
/// cannot hold counts as unheld.
pub(super) fn bring_libraries(libraries: &[(&'static str, String)], session: &str, setup: &Setup, texts: &Texts) -> Result<String> {
    let mut notes: Vec<String> = Vec::new();
    let mut coming = Vec::new();
    let mut unheld = Vec::new();
    let closed = if libraries.is_empty() { None } else { scratchcrew_web::reach::report_of_worker().as_ref().and_then(scratchcrew_web::reach::var_of) };
    for (provider, library) in libraries {
        let args = for_worker("index", &[setup.folder.display().to_string(), "--library".into(), library.clone(), "--provider".into(), provider.to_string(), "--json".into()]);
        let mut command = Command::new(&setup.scratchcrew);
        command.args(&args).current_dir(&setup.folder).env_remove("SCRATCHCREW_NO_GRAPH");
        if let Some(closed) = &closed {
            command.env(scratchcrew_web::reach::CLOSED_VAR, closed);
        }
        let output = setup.run.index_later(&scratchcrew_base::paths::random_hex(6));
        match later::start(&mut command, &output, library, session, BRING_WAIT) {
            Some(Started::Done(made)) => {
                let reached = outcome(library, &made);
                let part = part(reached.as_ref(), false);
                if !matches!(part, Some(Part::Library(_))) {
                    unheld.push(library.clone());
                }
                notes.extend(part.map(|part| note(library, &part, texts)));
            }
            Some(Started::Later(later)) => {
                notes.push(texts.get("library-coming", &[("LIBRARY", library), ("HOW", &texts.how())]));
                coming.push(later);
            }
            None => unheld.push(library.clone()),
        }
    }
    if !coming.is_empty() || !unheld.is_empty() {
        with_state(setup, |state| {
            state.coming.extend(coming);
            state.unheld.extend(unheld);
        })?;
    }
    Ok(notes.join("\n"))
}

/// The note for a library whose way into the index ended after the call that started it. A library
/// without a project counts as unheld.
pub(super) fn arrival_note(library: &str, made: &str, setup: &Setup, texts: &Texts) -> Result<String> {
    let reached = outcome(library, made);
    let part = part(reached.as_ref(), true).unwrap_or(Part::Unheld);
    if !matches!(part, Part::Library(_)) {
        with_state(setup, |state| state.unheld.insert(library.to_string()))?;
    }
    Ok(note(library, &part, texts))
}

/// Whether the code index can answer for a command that reads the libraries `named` by hand.
pub(super) fn index_answers(setup: &Setup, named: &[String]) -> Result<bool> {
    with_state(setup, |state| answers(named, &state.unheld, holds_libraries(state.catalog.as_deref())))
}

/// The rule: a library that the command names can answer unless its way into the index failed. A
/// command that names none can only be answered from the libraries that the index holds for the
/// work folder. If that is unknown, the index counts as one that answers.
fn answers(named: &[String], unheld: &BTreeSet<String>, holds: Option<bool>) -> bool {
    if named.is_empty() {
        return holds.unwrap_or(true);
    }
    named.iter().any(|name| !unheld.contains(name))
}

/// Whether the catalog of the work folder lists a library with a project, other than a standard
/// library. A catalog that does not exist holds none. None: no catalog was named, or it does not parse.
fn holds_libraries(catalog: Option<&Path>) -> Option<bool> {
    let file = catalog?;
    if !file.exists() {
        return Some(false);
    }
    let catalog: Catalog = super::read_json(file)?;
    Some(catalog.libraries.iter().any(|entry| entry.project.is_some() && !entry.standard))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::index::catalog::Entry;
    use crate::index::hand_first::before_tool;
    use crate::index::notes::tests::{call, worker};
    use crate::index::notes::{after_tool, baseline};

    #[test]
    fn the_index_is_the_way_only_while_it_can_answer() {
        let unheld: BTreeSet<String> = ["gone@1.0".to_string()].into();
        let names = |list: &[&str]| list.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        for (named, holds, expected) in [
            (names(&["gone@1.0"]), Some(true), false),
            (names(&["gone@1.0", "serde@1.0"]), Some(false), true),
            (names(&["serde@1.0"]), Some(false), true),
            (names(&[]), Some(false), false),
            (names(&[]), Some(true), true),
            (names(&[]), None, true),
        ] {
            assert_eq!(answers(&named, &unheld, holds), expected, "{named:?} {holds:?}");
        }
    }

    #[test]
    fn a_read_by_hand_runs_when_the_index_cannot_hold_its_library() {
        let (root, setup) = worker();
        let read = call("bash", json!({"command": "ls ~/.cargo/registry/src/*/gone-syntect-5.3.0/src/highlighting"}), "", "a");
        assert_eq!(before_tool(&setup, &read).unwrap().reason.as_deref(), None, "the library cannot come into the index, so the command runs");
        let note = after_tool(&setup, &read).unwrap().map(|answer| answer.note).unwrap_or_default();
        assert!(!note.contains("Code index first"), "no note sends the agent to the index: {note}");
        let helper = call("bash", json!({"command": "tar -tzf gone-syntect-5.3.0.crate"}), "", "b");
        assert_eq!(before_tool(&setup, &helper).unwrap().reason.as_deref(), None, "another agent of the worker reads it at once too");
        let decompile = call("bash", json!({"command": "javap -cp gone-client-2.1.jar org.example.Client"}), "", "a");
        assert_eq!(before_tool(&setup, &decompile).unwrap().reason.as_deref(), None, "a library of another kind");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_library_that_fails_later_frees_the_agent_from_the_wait() {
        let (root, setup) = worker();
        let read = call("bash", json!({"command": "unzip -l slowgone-lib-1.0.jar"}), "", "a");
        let refused = before_tool(&setup, &read).unwrap();
        assert!(refused.reason.as_deref().is_some_and(|r| r.contains("Code index: the library slowgone-lib comes into the index now.")), "{refused:?}");
        std::thread::sleep(Duration::from_millis(3200));
        let later = after_tool(&setup, &call("read", json!({"path": "a"}), "", "a")).unwrap().unwrap().note;
        assert_eq!(later, "Code index: the library slowgone-lib did not come into the index, so the index cannot answer for it. Read its files by hand.");
        let helper = call("bash", json!({"command": "unzip -p slowgone-lib-1.0.jar META-INF/MANIFEST.MF"}), "", "b");
        assert_eq!(before_tool(&setup, &helper).unwrap().reason.as_deref(), None, "another agent of the worker reads it at once");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_read_by_hand_is_named_as_a_way_only_while_the_files_can_be_here() {
        use crate::index::asked::Project;
        let held = Reached::Held { projects: vec![Project { project: "lib-a-1".into(), from_registry: false }], registry: None };
        let empty = Reached::Held { projects: Vec::new(), registry: None };
        let not_here = Reached::NotHere { reason: "only in the image".into() };
        let failed = Reached::Failed { reason: "no source files".into() };
        for (reached, waited, expected) in [
            (Some(&held), false, Some(Part::Library("lib-a-1"))),
            (Some(&held), true, Some(Part::Library("lib-a-1"))),
            (Some(&not_here), false, Some(Part::NotHere("only in the image"))),
            (Some(&not_here), true, Some(Part::NotHere("only in the image"))),
            (Some(&failed), false, None),
            (Some(&failed), true, Some(Part::Unheld)),
            (None, false, None),
            (None, true, Some(Part::Unheld)),
            (Some(&empty), true, Some(Part::Unheld)),
        ] {
            assert_eq!(part(reached, waited), expected, "{reached:?} {waited}");
        }
    }

    #[test]
    fn only_the_outcome_of_the_named_library_counts() {
        let made =
            r#"{"libraries":[{"name":"other","reached":{"outcome":"held","projects":[{"project":"lib-other-1"}]}},{"name":"a","reached":{"outcome":"not_here","reason":"why"}}]}"#;
        assert_eq!(outcome("a", made), Some(Reached::NotHere { reason: "why".into() }));
        assert_eq!(outcome("missing", made), None);
        for broken in ["", "{\"libraries\":[", "Library \"a\": lib-a-1, made\n"] {
            assert_eq!(outcome("a", broken), None, "{broken}");
        }
    }

    #[test]
    fn a_library_without_sources_on_this_computer_gets_no_advice_to_read_it_by_hand() {
        let (root, setup) = worker();
        let read = call("bash", json!({"command": "unzip -l absent-lib-1.0.jar"}), "", "a");
        assert_eq!(before_tool(&setup, &read).unwrap().reason.as_deref(), None, "the index cannot hold it, so the command runs");
        let read = call("bash", json!({"command": "unzip -l slowabsent-lib-1.0.jar"}), "", "a");
        let refused = before_tool(&setup, &read).unwrap();
        assert!(refused.reason.as_deref().is_some_and(|r| r.contains("Code index: the library slowabsent-lib comes into the index now.")), "{refused:?}");
        std::thread::sleep(Duration::from_millis(3200));
        let later = after_tool(&setup, &call("read", json!({"path": "a"}), "", "a")).unwrap().unwrap().note;
        assert!(
            later.starts_with(
                "Code index: the library slowabsent-lib did not come into the index, and scratchcrew finds no sources of it on this computer: in the image of the build, could not be read: no image was found."
            ),
            "{later}"
        );
        assert!(!later.contains("Read its files by hand"), "{later}");
        let again = call("bash", json!({"command": "unzip -p slowabsent-lib-1.0.jar META-INF/MANIFEST.MF"}), "", "b");
        assert_eq!(before_tool(&setup, &again).unwrap().reason.as_deref(), None, "the index cannot answer for it, so a read runs at once");
        std::fs::remove_dir_all(root).unwrap();
    }

    /// A worker whose catalog of the work folder lists `libraries`, or names a catalog that was never written.
    fn with_catalog(libraries: Option<Vec<Entry>>) -> (scratchcrew_testing::Folder, Setup) {
        let (root, setup) = worker();
        let file = root.join("catalog.json");
        if let Some(libraries) = libraries {
            let catalog = Catalog { root: setup.folder.clone(), project: "own".into(), libraries, ..Default::default() };
            std::fs::write(&file, serde_json::to_string(&catalog).unwrap()).unwrap();
        }
        baseline(&setup, Vec::new(), Some(file)).unwrap();
        (root, setup)
    }

    #[test]
    fn a_read_by_hand_that_names_no_library_is_refused_only_while_the_index_holds_libraries() {
        let standard = Entry { ecosystem: "rust".into(), name: "std".into(), standard: true, project: Some("lib-std-1".into()), ..Default::default() };
        let missing = Entry { ecosystem: "rust".into(), name: "serde".into(), version: "1.0.0".into(), direct: true, note: Some("not downloaded".into()), ..Default::default() };
        let held = Entry { project: Some("lib-serde-1.0.0".into()), note: None, ..missing.clone() };
        let list = call("bash", json!({"command": "ls ~/.cargo/registry/src/"}), "", "a");
        for (libraries, refused, case) in [
            (Some(vec![standard.clone(), missing.clone()]), false, "only a standard library has a project"),
            (None, false, "the index of the work folder was never built"),
            (Some(vec![]), false, "an empty catalog"),
            (Some(vec![standard.clone(), held.clone()]), true, "a library of the project has a project"),
        ] {
            let (root, setup) = with_catalog(libraries);
            assert_eq!(before_tool(&setup, &list).unwrap().reason.as_deref().is_some(), refused, "{case}");
            if !refused {
                let note = after_tool(&setup, &list).unwrap().map(|answer| answer.note).unwrap_or_default();
                assert!(!note.contains("Code index first"), "{case}: {note}");
            }
            std::fs::remove_dir_all(root).unwrap();
        }
    }
}
