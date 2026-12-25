//! The recovery of a lost worker: a worker of a task whose process is gone and that left no result,
//! for example after the computer stopped. If its session and its work tree are left, it goes on in
//! that session with the note `lost-worker` of worker/prompts/notes.md. Else a new worker starts, as
//! for any lost job. The start event of the worker in the event log names its work tree and the
//! mark that finds its session. The log of the run names the path that ran.

use std::path::{Path, PathBuf};

use super::Runner;
use super::state::{Job, Kind};
use scratchcrew_worker::events::Start;

/// A start event can come a little before the job that the run recorded.
const SLACK_SECS: f64 = 60.0;

/// How a lost worker goes on.
#[derive(Debug, PartialEq)]
enum Recovery {
    Resume { session: String, worktree: PathBuf },
    Fresh(Why),
}

/// Why a lost worker cannot go on in its session.
#[derive(Debug, PartialEq)]
enum Why {
    NoEventLog,
    NoStart,
    NoWorkTree,
    NoSession,
    /// A process of its group still runs, and it may still write the session.
    StillRuns,
}

impl Why {
    fn text(&self) -> &'static str {
        match self {
            Why::NoEventLog => "the run has no event log",
            Why::NoStart => "the event log has no start of it",
            Why::NoWorkTree => "its work tree is gone",
            Why::NoSession => "its session was not found",
            Why::StillRuns => "a process of it still runs",
        }
    }
}

/// What the run found of a lost worker.
struct Found<'a> {
    start: Option<&'a Start>,
    worktree_exists: bool,
    session: Option<String>,
    group_alive: bool,
}

fn recovery(found: Found) -> Recovery {
    if found.group_alive {
        return Recovery::Fresh(Why::StillRuns);
    }
    let Some(start) = found.start else { return Recovery::Fresh(Why::NoStart) };
    let Some(worktree) = start.worktree.as_ref().filter(|_| found.worktree_exists) else { return Recovery::Fresh(Why::NoWorkTree) };
    match found.session {
        Some(session) => Recovery::Resume { session, worktree: PathBuf::from(worktree) },
        None => Recovery::Fresh(Why::NoSession),
    }
}

/// The session of the worker of `start`: the one that it continued, or the one whose first input
/// holds its mark. A session folder that is gone counts as none.
fn session_of(start: &Start) -> Option<String> {
    let sessions = Path::new(start.sessions.as_deref()?);
    let id = start.session.clone().or_else(|| scratchcrew_worker::delegate::session::find(sessions, start.mark.as_deref()?))?;
    sessions.join(&id).is_dir().then_some(id)
}

impl Runner<'_> {
    fn recovery_of(&self, job: &Job) -> Recovery {
        let (Some(events), Some(id)) = (&self.events, &job.worker) else { return Recovery::Fresh(Why::NoEventLog) };
        let start = scratchcrew_worker::events::start_of(events, id, job.started - SLACK_SECS);
        let found = Found {
            start: start.as_ref(),
            worktree_exists: start.as_ref().and_then(|s| s.worktree.as_deref()).is_some_and(|tree| Path::new(tree).is_dir()),
            session: start.as_ref().and_then(session_of),
            group_alive: scratchcrew_base::procs::group_alive(job.pid),
        };
        recovery(found)
    }

    /// Task `n` lost the worker of `job`. A fix in the session repeats its last note after the
    /// note of the stop, as the stop can have come before the session read it.
    pub(super) fn recover_lost(&mut self, n: u64, job: &Job) {
        let worker = job.worker.clone().unwrap_or_default();
        let earlier = self.state.of(n).note.clone().filter(|_| job.kind == Kind::Fix);
        let note = |dir: &Path| -> anyhow::Result<String> {
            let note = scratchcrew_base::prompts::note(dir, "lost-worker", "")?;
            Ok(match &earlier {
                Some(text) => format!("{note}\n\n{}", scratchcrew_base::prompts::note(dir, "lost-worker-note", text)?),
                None => note,
            })
        };
        let recovery = self.recovery_of(job);
        let line = match (recovery, note(&self.config.worker_dir)) {
            (Recovery::Resume { session, worktree }, Ok(note)) => {
                let line = format!("task {n}: the worker {worker} was lost, so its session {session} goes on in {}", worktree.display());
                self.task(n).resume_lost(session, worktree, note);
                line
            }
            (Recovery::Resume { .. }, Err(e)) => {
                self.task(n).recover(false);
                format!("task {n}: the worker {worker} was lost, and its note cannot be read ({e:#}), so the step starts again")
            }
            (Recovery::Fresh(why), _) => {
                self.task(n).recover(false);
                format!("task {n}: the worker {worker} was lost, and {}, so the step starts again", why.text())
            }
        };
        self.log(&line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_worker_goes_on_in_its_session_only_when_its_session_and_its_work_tree_are_left() {
        let start = Start { worktree: Some("/w/coder-AbC123".into()), ..Start::default() };
        let found = |start, worktree_exists, session: Option<&str>, group_alive| recovery(Found { start, worktree_exists, session: session.map(str::to_string), group_alive });
        let resume = Recovery::Resume { session: "session-1".into(), worktree: "/w/coder-AbC123".into() };
        assert_eq!(found(Some(&start), true, Some("session-1"), false), resume);
        assert_eq!(found(Some(&start), true, None, false), Recovery::Fresh(Why::NoSession), "crewhand stopped before it wrote a session");
        assert_eq!(found(Some(&start), false, Some("session-1"), false), Recovery::Fresh(Why::NoWorkTree), "the work tree was removed");
        assert_eq!(found(None, true, Some("session-1"), false), Recovery::Fresh(Why::NoStart), "the worker stopped before its harness started");
        let bare = Start::default();
        assert_eq!(found(Some(&bare), true, Some("session-1"), false), Recovery::Fresh(Why::NoWorkTree), "a start without a work tree");
        assert_eq!(found(Some(&start), true, Some("session-1"), true), Recovery::Fresh(Why::StillRuns), "a harness that outlived its worker still writes the session");
    }

    #[test]
    fn the_session_of_a_lost_worker_is_the_one_that_it_continued_or_the_one_with_its_mark() {
        let sessions = std::env::temp_dir().join(format!("scratchcrew-lost-{}", scratchcrew_base::paths::random_hex(6)));
        let mark = "<!-- scratchcrew run r1 -->";
        std::fs::create_dir_all(sessions.join("session-a")).unwrap();
        std::fs::write(sessions.join("session-a").join("session.jsonl"), format!("{{\"type\":\"user/message\",\"data\":{{\"content\":\"{mark}\"}}}}\n")).unwrap();
        std::fs::create_dir_all(sessions.join("session-b")).unwrap();
        let folder = Some(sessions.display().to_string());
        let start = |session: Option<&str>, mark: Option<&str>| Start {
            sessions: folder.clone(),
            session: session.map(str::to_string),
            mark: mark.map(str::to_string),
            ..Start::default()
        };
        assert_eq!(session_of(&start(None, Some(mark))).as_deref(), Some("session-a"));
        assert_eq!(session_of(&start(Some("session-b"), None)).as_deref(), Some("session-b"), "a fix names the session that it continued");
        assert_eq!(session_of(&start(Some("session-gone"), None)), None, "a removed session folder");
        assert_eq!(session_of(&start(None, Some("<!-- scratchcrew run r2 -->"))), None, "no session holds the mark");
        assert_eq!(session_of(&Start { sessions: None, ..start(Some("session-b"), None) }), None, "no sessions folder");
        std::fs::remove_dir_all(sessions).unwrap();
    }
}
