//! The stored session of one worker: found by the mark in its first input, and its token use.

use std::path::Path;

use anyhow::Result;

use crate::workers::{self, read_session_file, session_file};

/// How many of the newest sessions of a work folder are searched for the mark of a worker.
const NEWEST: usize = 20;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Usage {
    pub requests: u64,
    pub input: u64,
    pub output: u64,
    pub cached: u64,
}

impl Usage {
    /// The counts by their names in the event log (`events::USAGE`).
    pub(crate) fn named(&self) -> [(&'static str, u64); 4] {
        let [requests, input, output, cached] = crate::events::USAGE;
        [(requests, self.requests), (input, self.input), (output, self.output), (cached, self.cached)]
    }

    /// The use in the records of `text` after the first `skip`.
    fn of(text: &str, skip: usize) -> Usage {
        let records: Vec<&str> = text.lines().skip(skip).collect();
        workers::parse_session(&records.join("\n")).requests.iter().fold(Usage::default(), |sum, r| Usage {
            requests: sum.requests + 1,
            input: sum.input + r.input,
            output: sum.output + r.output,
            cached: sum.cached + r.cached,
        })
    }
}

fn text(folder: &Path) -> Result<String> {
    session_file(folder).map_or(Ok(String::new()), |file| read_session_file(&file))
}

/// The newest session in the folder `sessions` whose text holds `mark`. A session that cannot be
/// read is passed over, as another worker may write it now.
pub fn find(sessions: &Path, mark: &str) -> Option<String> {
    let mut folders: Vec<_> = std::fs::read_dir(sessions)
        .ok()?
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("session-") && entry.path().is_dir())
        .map(|entry| (entry.metadata().and_then(|m| m.modified()).ok(), entry.path()))
        .collect();
    folders.sort_by(|a, b| b.cmp(a));
    let found = folders.into_iter().take(NEWEST).find(|(_, folder)| text(folder).is_ok_and(|t| t.contains(mark)))?.1;
    Some(found.file_name()?.to_string_lossy().into_owned())
}

pub(super) fn records(sessions: &Path, id: &str) -> usize {
    text(&sessions.join(id)).map_or(0, |t| t.lines().count())
}

/// The token use of a session after its first `skip` records, which an earlier worker wrote.
pub(super) fn usage(sessions: &Path, id: &str, skip: usize) -> Result<Usage> {
    Ok(Usage::of(&text(&sessions.join(id))?, skip))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = r#"{"seq":1,"type":"assistant/message","time":2,"data":{"usage":{"inputTokens":500,"outputTokens":20,"cacheReadTokens":100},"message":{"content":[]}}}"#;

    #[test]
    fn a_worker_finds_its_session_by_its_mark_and_counts_only_its_own_records() {
        let sessions = std::env::temp_dir().join(format!("scratchcrew-delegate-sessions-{}", scratchcrew_base::paths::random_hex(6)));
        for (id, mark) in [("session-a", "<!-- scratchcrew run one -->"), ("session-b", "<!-- scratchcrew run two -->")] {
            std::fs::create_dir_all(sessions.join(id)).unwrap();
            let summary = ANSWER.replace("assistant/message", "compaction/summary");
            let text = format!("{{\"seq\":1,\"type\":\"user/message\",\"data\":{{\"content\":\"{mark}\"}}}}\n{ANSWER}\n{summary}\nno json\n{ANSWER}\n");
            std::fs::write(sessions.join(id).join("session.jsonl"), text).unwrap();
        }
        std::fs::create_dir_all(sessions.join("session-empty")).unwrap();
        std::fs::write(sessions.join("other"), "<!-- scratchcrew run one -->").unwrap();
        assert_eq!(find(&sessions, "<!-- scratchcrew run one -->").as_deref(), Some("session-a"));
        assert_eq!(find(&sessions, "<!-- scratchcrew run three -->"), None);
        assert_eq!(find(&sessions.join("none"), "x"), None);
        assert_eq!((records(&sessions, "session-a"), records(&sessions, "session-none")), (5, 0));
        let count = |skip| usage(&sessions, "session-a", skip).unwrap();
        assert_eq!(count(0), Usage { requests: 3, input: 1500, output: 60, cached: 300 }, "a compaction is a request too");
        assert_eq!(count(2), Usage { requests: 2, input: 1000, output: 40, cached: 200 });
        assert_eq!(count(99), Usage::default());
        std::fs::remove_dir_all(sessions).unwrap();
    }
}
