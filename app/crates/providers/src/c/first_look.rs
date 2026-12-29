//! Whether the project is still as it was for a build folder of the user. The times of files do not tell it: a file
//! that is moved in place of another one keeps its old time, a file that is gone has none, and a checkout gives a new
//! time to the same content. So the first look at a build keeps the content of the project for the later ones.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result};
use scratchcrew_base::flock::{self, Held};
use scratchcrew_index::index::{read_json, write_json};
use serde::{Deserialize, Serialize};

const LOOKS: &str = "first-looks.json";
const LOCK: &str = "first-looks.lock";
/// How many builds stay. One that is gone counts as a new one.
const BUILDS: usize = 100;

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Look {
    /// The file that the build tool writes last, and its time.
    written: PathBuf,
    at: SystemTime,
    /// The content of the project. None if it changed before the first look, so nobody knows that of the build.
    content: Option<String>,
}

/// True if the project with the files of `content` is that of the build that wrote `written`. `is_newest`: no file of
/// the project has a later time, which is all that the first look can go by. `state` is the folder for the looks.
pub(super) fn is_unchanged(state: &Path, written: &Path, is_newest: bool, content: &str) -> bool {
    let Ok(at) = written.metadata().and_then(|about| about.modified()) else { return false };
    let is_same = |look: &Look| look.written == written && look.at == at;
    if let Some(look) = looks(state).iter().find(|look| is_same(look)) {
        return look.content.as_deref() == Some(content);
    }
    let look = Look { written: written.to_path_buf(), at, content: is_newest.then(|| content.to_string()) };
    // Without the note, the next look is a first one again.
    if let Err(e) = keep(state, look) {
        eprintln!("{e:#}");
    }
    is_newest
}

fn looks(state: &Path) -> Vec<Look> {
    read_json(&state.join(LOOKS)).unwrap_or_default()
}

fn keep(state: &Path, look: Look) -> Result<()> {
    let _held = Held::wait(flock::open(&state.join(LOCK))?).context("cannot lock the list of build folders")?;
    let mut looks = looks(state);
    looks.retain(|other| other.written != look.written);
    looks.insert(0, look);
    looks.truncate(BUILDS);
    write_json(&state.join(LOOKS), &looks)
}
