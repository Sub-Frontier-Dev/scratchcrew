//! A library that an agent reads by hand comes into the code index: the program `scratchcrew index
//! --library` for it, and the notes that name its project. Users: the refusal of the first read by
//! hand (`hand_first`) and the notes after a command (`notes`). The state of the agent is the one of
//! the notes, under their lock.

use std::process::Command;
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::Result;
use regex::Regex;

use super::later::{self, Started};
use super::notes::{ARCHIVES, Setup, Texts, for_worker, with_state};

/// How long a call waits for a library that comes into the index. A library that is there already answers within it.
const BRING_WAIT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });

/// The note for a library whose program gave `made`, or None if it brought no project.
pub(super) fn library_note(library: &str, made: &str, texts: &Texts) -> Option<String> {
    static MADE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?m)^Library "[^"\n]*": (lib-[^\s,]+)"#).expect("a valid pattern"));
    MADE.captures(made).map(|project| texts.get("library", &[("PROJECT", &project[1]), ("LIBRARY", library), ("HOW", &texts.how())]))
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
/// `BRING_WAIT` runs on, and a later call of the agent `session` notes it.
pub(super) fn bring_libraries(libraries: &[(&'static str, String)], session: &str, setup: &Setup, texts: &Texts) -> Result<String> {
    let mut notes: Vec<String> = Vec::new();
    let mut coming = Vec::new();
    for (provider, library) in libraries {
        let args = for_worker("index", &[setup.folder.display().to_string(), "--library".into(), library.clone(), "--provider".into(), provider.to_string()]);
        let mut command = Command::new(&setup.scratchcrew);
        command.args(&args).current_dir(&setup.folder).env_remove("SCRATCHCREW_NO_GRAPH");
        let output = setup.run.index_later(&crate::config::random_hex(6));
        match later::start(&mut command, &output, library, session, BRING_WAIT) {
            Some(Started::Done(made)) => notes.extend(library_note(library, &made, texts)),
            Some(Started::Later(later)) => {
                notes.push(texts.get("library-coming", &[("LIBRARY", library), ("HOW", &texts.how())]));
                coming.push(later);
            }
            None => {}
        }
    }
    if !coming.is_empty() {
        with_state(setup, |state| state.coming.extend(coming))?;
    }
    Ok(notes.join("\n"))
}
