//! The last build of a provider that failed: for which build files, when, and how. The file lies in the
//! state folder of the provider, so that the next start of a worker does not run the same build again.

use std::path::{Path, PathBuf};

use anyhow::Result;
use scratchcrew_index::index::source::servers_only;
use serde::{Deserialize, Serialize};

use crate::Place;

/// How long a failed build counts for the same build files. Each start of a worker asks for the
/// build, and a build that fails by its build files fails each time in the same way. After this
/// time a failure with a cause outside of them, such as the network, gets a new try.
const HOLDS_SECS: u64 = 15 * 60;

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Failure {
    stamp: String,
    /// Seconds since 1970.
    at: u64,
    text: String,
    /// It ran offline, as the way to the web was closed.
    #[serde(default)]
    offline: bool,
    /// The libraries that the build wanted, in a form of the provider.
    #[serde(default)]
    wanted: Vec<String>,
}

impl Failure {
    /// True if this failure still stands for the build files with `stamp` at the time `now`, while the
    /// way to the web is `closed` or not. An offline build fails the same way while the way stays
    /// closed, and once it is open, the build with downloads must get its try.
    fn holds(&self, stamp: &str, now: u64, closed: bool) -> bool {
        let lasts = if self.offline { closed } else { now >= self.at && now - self.at < HOLDS_SECS };
        self.stamp == stamp && lasts
    }
}

/// Seconds since 1970.
pub(crate) fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

fn file(state: &Path) -> PathBuf {
    state.join("build-failed.json")
}

/// A file that cannot be read is no failure, so the build runs.
fn read(state: &Path) -> Option<Failure> {
    serde_json::from_str(&std::fs::read_to_string(file(state)).ok()?).ok()
}

/// How the last build of the build files with `stamp` failed, if that failure still counts while the way
/// to the web is `closed` or not. It never counts for a person who asks for the build.
pub(crate) fn held(at: &Place, stamp: &str, closed: bool) -> Option<String> {
    read(&at.state).filter(|failure| !at.at_once && failure.holds(stamp, now(), closed)).map(|failure| failure.text)
}

/// How the last build of the build files with `stamp` failed, at whatever time, and the libraries that it wanted.
pub(crate) fn last(state: &Path, stamp: &str) -> Option<(String, Vec<String>)> {
    read(state).filter(|failure| failure.stamp == stamp).map(|failure| (failure.text, failure.wanted))
}

/// True if a build of the time `at` with a fault outside of the build files gets no new try yet.
pub(crate) fn is_recent(at: u64) -> bool {
    (0..HOLDS_SECS).contains(&now().saturating_sub(at))
}

/// Keeps the failure `text` of a build of the build files with `stamp`, which wanted some libraries and ran `offline` or not.
/// Without it, the next call only runs the build again.
pub(crate) fn keep(state: &Path, stamp: String, text: &str, wanted: Vec<String>, offline: bool) {
    let kept = serde_json::to_string(&Failure { stamp, at: now(), text: text.into(), offline, wanted })
        .map_err(anyhow::Error::from)
        .and_then(|json| Ok(std::fs::write(file(state), json)?));
    if let Err(error) = kept {
        eprintln!("the failure of the build is not kept: {error:#}");
    }
}

/// After a build that worked.
pub(crate) fn clear(state: &Path) -> Result<()> {
    scratchcrew_base::shared_files::remove_mark(file(state))
}

/// The failure of a build in `folder` as one short line. Without the folder: a worker that reads this
/// must not go there, because it works in another work tree.
pub(crate) fn told(problem: &anyhow::Error, folder: &Path) -> String {
    let place = folder.display().to_string();
    let text = format!("{problem:#}").replace(&format!("file://{place}/"), "").replace(&format!("{place}/"), "").replace(&place, "the repository");
    // The state of the repository keeps this text.
    servers_only(&text).split_whitespace().collect::<Vec<_>>().join(" ").chars().take(400).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_build_counts_for_its_build_files_for_a_while_and_then_gets_a_new_try() {
        let failure = Failure { stamp: "a1".into(), at: 1_000, text: "the build script fails at line 3".into(), offline: false, wanted: Vec::new() };
        for closed in [false, true] {
            assert!(failure.holds("a1", 1_000, closed) && failure.holds("a1", 1_000 + HOLDS_SECS - 1, closed));
            assert!(!failure.holds("a1", 1_000 + HOLDS_SECS, closed), "after the time, a cause outside the build files can be gone");
            assert!(!failure.holds("b2", 1_001, closed), "changed build files get a build at once");
            assert!(!failure.holds("a1", 999, closed), "a failure from the future is a wrong clock");
        }
        // A file of an older version has no mark of an offline build.
        let old = r#"{"stamp":"a1","at":1000,"text":"the build failed"}"#;
        assert!(!serde_json::from_str::<Failure>(old).unwrap().offline);
    }

    #[test]
    fn an_offline_build_that_failed_counts_while_the_web_stays_closed_and_never_after() {
        let failure = Failure { stamp: "a1".into(), at: 1_000, text: "cannot access central in offline mode".into(), offline: true, wanted: Vec::new() };
        for (stamp, now, closed, holds, why) in [
            ("a1", 1_001, true, true, "the way is still closed"),
            ("a1", 1_000 + 10 * HOLDS_SECS, true, true, "a long closed time"),
            ("a1", 1_001, false, false, "the way opened again: the build downloads now"),
            ("b2", 1_001, true, false, "changed build files can need no download"),
            ("a1", 999, true, true, "the clock does not count, only the way"),
        ] {
            assert_eq!(failure.holds(stamp, now, closed), holds, "{why}");
        }
    }

    #[test]
    fn the_file_of_a_failure_is_read_back_until_a_build_works() {
        let state = scratchcrew_testing::Folder::new("build-failure");
        let cache = crate::downloads::Cache::at(state.0.clone());
        let at = Place { tree: state.0.clone(), state: state.0.clone(), cache, build_in: Some(state.0.clone()), at_once: false, private: None };
        assert_eq!(held(&at, "a1", false), None);
        keep(&state.0, "a1".into(), "the build script fails at line 3", vec!["a:b:1".into()], false);
        assert_eq!(held(&at, "a1", false).as_deref(), Some("the build script fails at line 3"));
        assert_eq!(held(&Place { at_once: true, ..at.clone() }, "a1", false), None, "a person asks for the build");
        clear(&state.0).unwrap();
        assert_eq!(held(&at, "a1", false), None);
        std::fs::write(file(&state.0), "no json").unwrap();
        assert_eq!(held(&at, "a1", false), None, "a file that cannot be read is no failure");
    }

    #[test]
    fn a_failure_names_no_folder_of_the_build() {
        let problem = anyhow::anyhow!("a.kts at file:///w/tree/a.kts and /w/tree/b\n   in /w/tree");
        assert_eq!(told(&problem, Path::new("/w/tree")), "a.kts at a.kts and b in the repository");
    }
}
