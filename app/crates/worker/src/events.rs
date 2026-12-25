//! The event log of the workers: one JSON line for each start, session, review, state, merge and
//! end. This module owns its format, its path and its writer. Writers: `scratchcrew delegate`
//! and `scratchcrew run`. Readers: `workers`, for the dashboard and `scratchcrew workers`.
//! See docs/monitoring.md.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub time: f64,
    #[serde(flatten)]
    pub event: Event,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// Boxed, because a start holds far more than any other event.
    Start(Box<Start>),
    Session {
        id: String,
        session: String,
    },
    Task {
        id: String,
        task_no: u64,
        plan: String,
        kind: String,
    },
    State {
        id: Option<String>,
        task_no: u64,
        state: String,
    },
    /// `scratchcrew run` read the catalog of the code index: the projects that are fresh.
    Index {
        fresh: Vec<String>,
    },
    Review {
        id: Option<String>,
        #[serde(default)]
        task_no: Option<u64>,
        round: u32,
        verdict: Option<String>,
        #[serde(default)]
        reviewer: Option<String>,
    },
    Merge {
        id: Option<String>,
        task_no: u64,
        files: usize,
    },
    End(End),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Start {
    pub id: String,
    /// The process of `scratchcrew delegate`, and its start in clock ticks since boot, so that a reused pid
    /// is not taken for the worker.
    pub pid: Option<u32>,
    #[serde(default)]
    pub ticks: Option<u64>,
    pub run: Option<String>,
    pub parent: Option<String>,
    pub role: String,
    pub model: Option<String>,
    pub task: Option<String>,
    pub task_no: Option<u64>,
    pub plan: Option<String>,
    pub worktree: Option<String>,
    pub sessions: Option<String>,
    /// The text in the first input of the session that names this worker.
    pub mark: Option<String>,
    pub session: Option<String>,
    #[serde(default)]
    pub retry: u32,
    #[serde(default)]
    pub review: u32,
    /// Missing in the lines of older versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<crate::stages::Stage>,
    /// How long each step before the first request of the worker took.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<Box<Setup>>,
}

/// The steps of `scratchcrew delegate` between its start and the start of the harness, in
/// milliseconds: the choice of the model with the work folder, the code index, the sandbox and
/// the launch of the harness.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Setup {
    pub model_ms: u64,
    pub index_ms: u64,
    pub sandbox_ms: u64,
    pub launch_ms: u64,
    /// How the start got the graph of the work folder and the list of its libraries: built, taken
    /// over or kept. Missing without a code index, and in the lines of older versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index_graph: Option<scratchcrew_index::index::takeover::Origin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index_libraries: Option<scratchcrew_index::index::takeover::Origin>,
}

pub const USAGE: [&str; 4] = ["requests", "input", "output", "cached"];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct End {
    pub id: String,
    pub status: Option<i32>,
    pub seconds: Option<u64>,
    pub session: Option<String>,
    pub report: Option<String>,
    /// Whether the model server took back the earlier reasoning of the worker, and the line that
    /// told the orchestrator so (`replay.rs`). Only for a worker of whom crewhand warned. Missing in
    /// the lines of older versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_replay: Option<scratchcrew_base::crewhand_outcome::ReplaySummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay_note: Option<String>,
    /// Counts: the token use (`USAGE`) and the use of the code index (`workers::INDEX_COUNTS`).
    #[serde(flatten)]
    pub counts: Map<String, Value>,
}

impl End {
    pub fn count(&self, key: &str) -> Option<u64> {
        self.counts.get(key).and_then(Value::as_u64)
    }
}

/// The event log: SCRATCHCREW_EVENTS, or `scratchcrew/events.jsonl` in the state folder of the user. None if
/// SCRATCHCREW_EVENTS is `none`.
pub fn path() -> Option<PathBuf> {
    match std::env::var_os("SCRATCHCREW_EVENTS") {
        Some(v) if v == "none" => None,
        Some(v) if !v.is_empty() => Some(PathBuf::from(v)),
        _ => {
            let state =
                std::env::var_os("XDG_STATE_HOME").filter(|s| !s.is_empty()).map(PathBuf::from).or_else(|| scratchcrew_base::paths::home().ok().map(|h| h.join(".local/state")))?;
            Some(state.join("scratchcrew/events.jsonl"))
        }
    }
}

pub fn append(path: &Path, event: Event) -> std::io::Result<()> {
    let line = Line { time: (scratchcrew_base::clock::now() * 1000.0).round() / 1000.0, event };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string(&line).map_err(std::io::Error::other)? + "\n";
    // One write for each line, so that lines of workers that end at once do not mix.
    std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(path)?.write_all(text.as_bytes())
}

/// The events of the log at `path` from the time `since` on. A line that is not an event of this
/// version is left out.
pub fn read(path: &Path, since: f64) -> Vec<Line> {
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    text.lines().filter_map(|line| serde_json::from_str::<Line>(line).ok()).filter(|l| l.time >= since).collect()
}

/// The `state` of an `Event::State` for a task whose check runs. `scratchcrew run` writes the names
/// of its task states into these events, and a test of the run holds this one against its state.
pub const CHECKING: &str = "checking";

/// The start of the worker `id` in the log at `path`, from the time `since` on. The last one wins,
/// as a worker id names one start.
pub fn start_of(path: &Path, id: &str, since: f64) -> Option<Start> {
    read(path, since).into_iter().rev().find_map(|line| match line.event {
        Event::Start(start) if start.id == id => Some(*start),
        Event::Start(_) | Event::Session { .. } | Event::Task { .. } | Event::State { .. } | Event::Index { .. } | Event::Review { .. } | Event::Merge { .. } | Event::End(_) => {
            None
        }
    })
}

/// The counts in a JSON object of counts, such as the counts of the code index notes. Only
/// whole numbers count.
pub fn counts_file(path: &Path) -> Map<String, Value> {
    let Ok(text) = std::fs::read_to_string(path) else { return Map::new() };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => map.into_iter().filter(|(_, v)| v.is_u64()).collect(),
        _ => Map::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_event_goes_out_and_comes_back_the_same() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-events-{}", std::process::id()));
        let file = dir.join("log/events.jsonl");
        let start = Start { id: "w-1".into(), pid: Some(7), ticks: Some(99), role: "coder".into(), task_no: Some(3), retry: 1, ..Start::default() };
        let counts = Map::from_iter([("requests", 4), ("input", 10), ("hand_reads", 2)].map(|(name, count)| (name.to_string(), Value::from(count))));
        let replay = scratchcrew_base::crewhand_outcome::ReplaySummary {
            verdict: scratchcrew_base::crewhand_outcome::ReplayVerdict::NotCounted,
            counted_steps: 2,
            not_counted_steps: 40,
            turns_to_not_counted: 1,
        };
        let end = End {
            id: "w-1".into(),
            status: Some(0),
            seconds: Some(60),
            report: Some("done".into()),
            reasoning_replay: Some(replay),
            replay_note: Some("The model server of the role coder ([llm]) did not take back".into()),
            counts,
            ..End::default()
        };
        let events = [
            Event::Start(Box::new(start)),
            Event::Session { id: "w-1".into(), session: "session-a".into() },
            Event::Review { id: Some("w-1".into()), task_no: None, round: 1, verdict: Some("approve".into()), reviewer: None },
            Event::State { id: None, task_no: 3, state: "review".into() },
            Event::End(end.clone()),
        ];
        for event in &events {
            append(&file, event.clone()).unwrap();
        }
        let read: Vec<Event> = read(&file, 0.0).into_iter().map(|l| l.event).collect();
        assert_eq!(read, events);
        assert_eq!((end.count("requests"), end.count("hand_reads"), end.count("other")), (Some(4), Some(2), None));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lines_of_older_writers_are_read() {
        // A line with numbers for digits and null for empty values is read too.
        let old = r#"{"time": 1.5, "event": "start", "id": "w-1", "pid": 42, "run": "/r", "parent": null, "role": "coder", "model": "m", "task": "/t.md", "task_no": null, "plan": null, "worktree": "/w", "sessions": "/s", "mark": "scratchcrew-worker w-1", "session": null, "retry": 0, "review": 0}"#;
        let line: Line = serde_json::from_str(old).unwrap();
        assert!(matches!(line.event, Event::Start(ref start) if start.pid == Some(42) && start.ticks.is_none()));
        let end = r#"{"time": 2.0, "event": "end", "id": "w-1", "status": 0, "seconds": 60, "session": "s", "report": null, "requests": 3, "hand_reads": 1}"#;
        let Event::End(end) = serde_json::from_str::<Line>(end).unwrap().event else { panic!("an end") };
        assert_eq!((end.count("requests"), end.count("hand_reads")), (Some(3), Some(1)));
        assert_eq!((end.reasoning_replay, end.replay_note), (None, None), "an end of an older version has no verdict on the replay of reasoning");
        assert!(serde_json::from_str::<Line>(r#"{"time": 1, "event": "unknown"}"#).is_err(), "an unknown event is left out");
    }

    #[test]
    fn a_start_names_the_time_of_its_steps_and_an_old_line_has_none() {
        let setup = Setup { model_ms: 12, index_ms: 3400, sandbox_ms: 80, launch_ms: 150, ..Default::default() };
        let line = serde_json::to_string(&Event::Start(Box::new(Start { id: "w-1".into(), role: "coder".into(), setup: Some(Box::new(setup)), ..Start::default() }))).unwrap();
        assert!(line.contains(r#""setup":{"model_ms":12,"index_ms":3400,"sandbox_ms":80,"launch_ms":150}"#), "{line}");
        let without = serde_json::to_string(&Event::Start(Box::new(Start { id: "w-1".into(), role: "coder".into(), ..Start::default() }))).unwrap();
        assert!(!without.contains("setup"), "{without}");
        let Event::Start(old) = serde_json::from_str::<Event>(&without).unwrap() else { panic!("a start") };
        assert_eq!(old.setup, None);
    }
}
