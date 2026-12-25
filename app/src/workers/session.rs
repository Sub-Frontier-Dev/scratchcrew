//! The records of the session file of one agent, as crewhand writes them: its requests and tokens, its
//! role, the helpers that it started, whether a turn is open, and what the agent does now (`Doing`).
//! This module owns the reading of a session file. `Workers` in `workers.rs` builds the state of each worker from it.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use crewhand_protocol::session::{Assistant, Called, Content, Head, Line, Part, Reason, Record, Summary, Tokens};
use serde::Serialize;
use serde_json::Value;

use scratchcrew_base::thinking::Thinking;

/// The start of the folder name of the session of a main agent, as crewhand names it. The session of
/// a helper has a plain id.
const MAIN: &str = "session-";

pub(super) fn is_main(name: &str) -> bool {
    name.starts_with(MAIN)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Request {
    pub sent: f64,
    pub done: f64,
    pub model: String,
    pub input: u64,
    pub output: u64,
    pub cached: u64,
    pub thinking: Thinking,
    pub tools: Vec<String>,
    pub compaction: bool,
    /// The names that the server gave in its answer. See [`super::Served`].
    pub served_model: Option<String>,
    pub served_provider: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Session {
    pub id: String,
    pub cwd: String,
    pub created: f64,
    pub last: f64,
    pub role: Option<String>,
    pub context_window: Option<u64>,
    pub first_input: String,
    pub requests: Vec<Request>,
    /// The helpers that the agent of this session started.
    pub helpers: Vec<Started>,
    /// A turn started and did not end: the agent works now, or it was stopped.
    pub in_turn: bool,
    /// The last turn ended with an error.
    pub failed: bool,
    /// What its last records leave open.
    pub doing: Doing,
}

/// The most characters of a call that a view shows.
const CALL_SHOWN: usize = 160;

/// What the agent of a session does, by the records that have no end yet.
#[derive(Clone, Debug, PartialEq, Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Doing {
    /// Calls of tools without a result, since `since`. crewhand records each call of an answer before
    /// the first one runs, and their results after the last one, so the session cannot tell which of
    /// them runs now.
    Tools { since: f64, calls: Vec<Call> },
    /// A request to the model, sent at `since`, without an answer yet.
    Model { since: f64 },
    /// Nothing is open since `since`. The worker works outside of its model, such as in the checks of
    /// its task after a turn.
    Nothing { since: f64 },
}

impl Default for Doing {
    fn default() -> Doing {
        Doing::Nothing { since: 0.0 }
    }
}

/// A call of a tool: its name and a short form of its arguments, such as the first line of a command.
#[derive(Clone, Debug, PartialEq, Serialize, serde::Deserialize)]
pub struct Call {
    pub id: String,
    pub tool: String,
    pub call: String,
}

impl Call {
    fn of(called: &Called) -> Call {
        let arguments = serde_json::from_str(&called.arguments).unwrap_or_else(|_no_json| Value::String(called.arguments.clone()));
        let command = scratchcrew_index::index::notes::command_of(&arguments);
        let line = command.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        let mut call: String = line.chars().take(CALL_SHOWN).collect();
        if line.chars().count() > CALL_SHOWN || command.trim().lines().count() > 1 {
            call.push_str(" ...");
        }
        Call { id: called.call_id.clone(), tool: called.name.clone(), call }
    }
}

impl Doing {
    /// The state after one record, written at `time`.
    fn after(&mut self, record: &Record, time: f64) {
        match record {
            // A compaction runs inside the request of a step, and the request goes on after it.
            Record::StepStart { .. } | Record::CompactionStart(_) | Record::CompactionSummary(_) | Record::CompactionEnd(_) => *self = Doing::Model { since: time },
            Record::AssistantMessage(_) | Record::TurnEnd { .. } => *self = Doing::Nothing { since: time },
            Record::ToolCall(called) => match self {
                Doing::Tools { calls, .. } => calls.push(Call::of(called)),
                Doing::Model { .. } | Doing::Nothing { .. } => *self = Doing::Tools { since: time, calls: vec![Call::of(called)] },
            },
            Record::ToolResult(result) => {
                if let Doing::Tools { calls, .. } = self {
                    calls.retain(|c| c.id != result.message.tool_call_id);
                    if calls.is_empty() {
                        *self = Doing::Nothing { since: time };
                    }
                }
            }
            Record::SystemMessage(_)
            | Record::UserMessage(_)
            | Record::TurnStart { .. }
            | Record::StepEnd { .. }
            | Record::RequestHeader { .. }
            | Record::RequestContext(_)
            | Record::CompactionPrune(_)
            | Record::TodoWrite { .. }
            | Record::AgentCwd { .. }
            | Record::SubagentCatalog(_) => {}
        }
    }
}

/// The start of a helper, as the session of its parent records it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Started {
    pub child: String,
    pub time: f64,
    pub tool: String,
}

/// A time of a record, which counts milliseconds, in seconds.
pub(super) fn seconds(ms: u64) -> f64 {
    ms as f64 / 1000.0
}

/// The text parts of a message, one below the other.
pub(super) fn text_of(content: &Content) -> String {
    match content {
        Content::Plain(text) => text.clone(),
        Content::Parts(parts) => parts.iter().filter(|part| part.kind == "text").map(|part| part.text.as_str()).collect::<Vec<_>>().join("\n"),
    }
}

/// One request from the usage and the parts of its answer. `sent` is the time of its step.
fn request(usage: &Tokens, answer: Option<&Assistant>, sent: f64, done: f64, model: &str) -> Request {
    let parts = answer.map_or(&[][..], |answer| answer.message.content.as_slice());
    let tools = parts.iter().filter_map(|part| if let Some(Part::ToolCall { name, .. }) = &part.0 { Some(name.clone()) } else { None }).collect();
    Request {
        sent,
        done,
        model: model.to_string(),
        input: usage.input_tokens,
        output: usage.output_tokens,
        cached: usage.cache_read_tokens,
        thinking: Thinking::of_record(usage, parts, usage.output_tokens),
        tools,
        compaction: answer.is_none(),
        served_model: answer.and_then(|answer| answer.served_model.clone()),
        served_provider: answer.and_then(|answer| answer.served_provider.clone()),
    }
}

/// What the reader keeps between the records of one session.
#[derive(Default)]
struct Reader {
    session: Session,
    /// A request starts with its step.
    step: Option<f64>,
    /// The header with the model comes only with some of the requests.
    model: String,
}

impl Reader {
    fn head(&mut self, head: Head) {
        let session = &mut self.session;
        session.created = seconds(head.created_at);
        session.last = session.last.max(session.created);
        session.doing = Doing::Nothing { since: session.created };
        session.role = head.labels.get(crate::crewhand::ROLE_LABEL).cloned();
        (session.id, session.cwd) = (head.id, head.cwd);
    }

    fn record(&mut self, line: Line) {
        let (session, time) = (&mut self.session, seconds(line.time));
        if time > 0.0 {
            session.last = session.last.max(time);
        }
        session.doing.after(&line.record, time);
        match line.record {
            Record::UserMessage(user) if session.first_input.is_empty() => session.first_input = text_of(&user.content).chars().take(400).collect(),
            Record::StepStart { .. } => self.step = Some(time),
            Record::TurnStart { .. } => (session.in_turn, session.failed) = (true, false),
            Record::TurnEnd { reason, .. } => (session.in_turn, session.failed) = (false, matches!(reason, Reason::Error { .. })),
            Record::SubagentCatalog(helper) if !helper.child_id.is_empty() => session.helpers.push(Started { child: helper.child_id, time, tool: helper.tool }),
            Record::RequestHeader { header } => self.model = header.config.model,
            Record::RequestContext(context) => session.context_window = Some(context.context_window),
            Record::AssistantMessage(answer) => session.requests.push(request(&answer.usage, Some(&answer), self.step.take().unwrap_or(time), time, &self.model)),
            Record::CompactionSummary(Summary { usage, .. }) => session.requests.push(request(&usage, None, self.step.take().unwrap_or(time), time, &self.model)),
            Record::SystemMessage(_)
            | Record::UserMessage(_)
            | Record::StepEnd { .. }
            | Record::ToolCall(_)
            | Record::ToolResult(_)
            | Record::CompactionPrune(_)
            | Record::CompactionStart(_)
            | Record::CompactionEnd(_)
            | Record::TodoWrite { .. }
            | Record::AgentCwd { .. }
            | Record::SubagentCatalog(_) => {}
        }
    }
}

/// Read the records of one session, with the types of crewhand. A file that is still written can end
/// in the middle of a line, and a newer crewhand can write a kind that these types do not know, so a
/// line that does not parse is skipped. The role is the label that scratchcrew gave to the session. A
/// session without that label has no role.
pub(crate) fn parse_session(text: &str) -> Session {
    let mut reader = Reader::default();
    for line in text.lines() {
        if let Ok(line) = serde_json::from_str::<Line>(line) {
            reader.record(line);
        } else if let Ok(head) = serde_json::from_str::<Head>(line) {
            reader.head(head);
        }
    }
    reader.session
}

pub(crate) fn read_session_file(file: &Path) -> Result<String> {
    if file.extension().is_some_and(|e| e == "zstd" || e == "zst") {
        // The file can be in the middle of a write, so zstd may fail at its end. What it
        // wrote before that is still good.
        let out = std::process::Command::new("zstd").args(["-dcq", "--"]).arg(file).output().context("cannot run zstd, which reads the session files")?;
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Ok(std::fs::read_to_string(file)?)
    }
}

pub(crate) fn session_file(folder: &Path) -> Option<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("session") && n.contains(".jsonl")))
        .collect();
    files.sort();
    files.into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The head of a session file, with the label of the role if the session has one.
    fn head(role: Option<&str>) -> String {
        let labels = role.map_or(serde_json::json!({}), |role| serde_json::json!({ "role": role }));
        serde_json::json!({"type": "session", "version": 4, "id": "session-1", "createdAt": 1_000_000, "cwd": "/w/coder-AbC123", "isSeeded": false, "delegationDepth": 0, "labels": labels}).to_string()
    }

    fn record(kind: &str, ms: u64, data: Value) -> String {
        serde_json::json!({"seq": 1, "time": ms, "type": kind, "data": data}).to_string()
    }

    #[test]
    fn the_role_is_the_label_of_the_session_and_nothing_else() {
        let prompt = record("system/message", 1_000_001, serde_json::json!({"message": {"role": "system", "content": [{"type": "text", "text": "You are a planner."}]}}));
        assert_eq!(parse_session(&[head(Some("task-reviewer")), prompt.clone()].join("\n")).role.as_deref(), Some("task-reviewer"));
        let without = parse_session(&[head(None), prompt].join("\n"));
        assert_eq!((without.role, without.cwd.as_str()), (None, "/w/coder-AbC123"), "a session without the label has no role: no prompt and no folder name gives one");
        let old = r#"{"type":"session","version":4,"id":"session-1","createdAt":1000000,"cwd":"/w/coder-AbC123","isSeeded":false,"delegationDepth":0}"#;
        assert_eq!(parse_session(old).role, None, "a head from before the labels");
    }

    #[test]
    fn a_session_gives_each_request_with_its_time_and_tokens() {
        let step = |ms| record("step/start", ms, serde_json::json!({"turn": 1, "step": 1}));
        let lines = [
            head(Some("coder")),
            record("user/message", 1_000_002, serde_json::json!({"role": "user", "content": [{"type": "text", "text": "<!-- scratchcrew run tmp.x -->\n## Task"}]})),
            step(1_000_003),
            record("request/header", 1_000_003, serde_json::json!({"header": {"config": {"provider": "p", "model": "small"}, "tools": []}})),
            record("request/context", 1_000_003, serde_json::json!({"provider": "p", "model": "small", "contextWindow": 100_000})),
            record(
                "assistant/message",
                1_004_003,
                serde_json::json!({"usage": {"inputTokens": 500, "outputTokens": 200, "cacheReadTokens": 100}, "message": {"role": "assistant", "content": [{"type": "tool-call", "id": "c1", "name": "bash", "arguments": "{}"}, {"type": "new-kind"}]}}),
            ),
            step(1_005_000),
            record("assistant/message", 1_007_000, serde_json::json!({"usage": {"inputTokens": 50, "outputTokens": 100}, "message": {"content": []}})),
            record("new/kind", 1_008_000, serde_json::json!({"x": 1})),
            r#"{"seq":9,"type":"assistant/mess"#.to_string(),
        ];
        let session = parse_session(&lines.join("\n"));
        assert_eq!(session.role.as_deref(), Some("coder"));
        assert_eq!(session.context_window, Some(100_000));
        assert!(session.first_input.contains("scratchcrew run tmp.x"));
        assert_eq!(session.requests.len(), 2, "a record of an unknown kind and a line that is cut are left out");
        let [first, second] = session.requests.as_slice() else { panic!("{:?}", session.requests) };
        assert_eq!((first.sent, first.done, first.output, first.cached), (1000.003, 1004.003, 200, 100));
        assert_eq!(first.tools, vec!["bash".to_string()], "a part of an unknown kind is left out, and the others stay");
        assert_eq!((second.sent, second.model.as_str()), (1005.0, "small"));
    }

    #[test]
    fn a_session_names_its_helpers_and_tells_if_a_turn_is_open() {
        let head = head(Some("senior"));
        let catalog = record(
            "subagent/catalog",
            1_004_000,
            serde_json::json!({"childId": "0254306d", "cwd": "/w/senior-AbC123", "label": "Map it", "mode": "continuable", "name": "map", "tool": "start_code_researcher", "version": 3}),
        );
        let start = record("turn/start", 1_001_000, serde_json::json!({"turn": 1}));
        let completed = record("turn/end", 1_009_000, serde_json::json!({"reason": {"kind": "completed"}, "turn": 1}));
        let error = record("turn/end", 1_009_000, serde_json::json!({"reason": {"kind": "error", "error": {"message": "no answer", "code": "MALFORMED_RESPONSE"}}, "turn": 1}));
        let parse = |lines: &[&String]| parse_session(&lines.iter().map(|line| line.as_str()).collect::<Vec<_>>().join("\n"));
        let open = parse(&[&head, &start, &catalog]);
        assert_eq!(open.helpers, [Started { child: "0254306d".into(), time: 1004.0, tool: "start_code_researcher".into() }]);
        assert_eq!((open.in_turn, open.failed), (true, false));
        let done = parse(&[&head, &start, &catalog, &completed]);
        assert_eq!((done.in_turn, done.failed, done.helpers.len()), (false, false, 1));
        let failed = parse(&[&head, &start, &error]);
        assert_eq!((failed.in_turn, failed.failed), (false, true));
        // A session that a second turn continues works again, and its old error is over.
        let again = parse(&[&head, &start, &error, &start]);
        assert_eq!((again.in_turn, again.failed), (true, false));
        // A newer crewhand can name a code or a kind of reason that this version does not know. The turn still ends.
        for (reason, fails) in [
            (serde_json::json!({"kind": "error", "error": {"message": "no", "code": "NEW_CODE"}}), true),
            (serde_json::json!({"kind": "error", "error": {"message": "no", "code": 7}}), true),
            (serde_json::json!({"kind": "paused", "until": 3}), false),
        ] {
            let end = record("turn/end", 1_009_000, serde_json::json!({"turn": 1, "reason": reason}));
            let ended = parse(&[&head, &start, &end]);
            assert_eq!((ended.in_turn, ended.failed), (false, fails), "{end}");
        }
        // A record that is cut in the middle of a write names no helper.
        let cut: String = catalog.chars().take(catalog.chars().count() - 40).collect();
        assert!(parse(&[&head, &cut]).helpers.is_empty());
    }

    #[test]
    fn a_session_tells_the_calls_and_the_request_that_have_no_end() {
        let record = |kind: &str, seconds: u64, data: Value| record(kind, seconds * 1000, data);
        let call = |seconds, id: &str, name: &str, arguments: &str| {
            record("tool/call", seconds, serde_json::json!({"turn": 1, "step": 1, "callId": id, "name": name, "arguments": arguments}))
        };
        let result = |seconds, id: &str| record("tool/result", seconds, serde_json::json!({"message": {"role": "tool", "toolCallId": id, "content": []}}));
        let shown = |id: &str, tool: &str, call: &str| Call { id: id.into(), tool: tool.into(), call: call.into() };
        let long = "x".repeat(200);
        let head = head(Some("coder"));
        let step = record("step/start", 1010, serde_json::json!({"turn": 1, "step": 1}));
        let answer = record("assistant/message", 1020, serde_json::json!({"message": {"content": []}}));
        let build = call(1021, "c1", "bash", r#"{"description": "test", "command": "  \n./gradlew test --info\necho done"}"#);
        let read = call(1021, "c2", "read", r#"{"file_path": "/w/a.kt"}"#);
        let cases: Vec<(&str, Vec<String>, Doing)> = vec![
            ("only the head", vec![head.clone()], Doing::Nothing { since: 1000.0 }),
            ("a request without an answer", vec![head.clone(), step.clone()], Doing::Model { since: 1010.0 }),
            (
                "two calls without results",
                vec![head.clone(), step.clone(), answer.clone(), build.clone(), read.clone()],
                Doing::Tools { since: 1021.0, calls: vec![shown("c1", "bash", "./gradlew test --info ..."), shown("c2", "read", r#"{"file_path":"/w/a.kt"}"#)] },
            ),
            (
                "one of them has its result",
                vec![head.clone(), step.clone(), answer.clone(), build.clone(), read.clone(), result(1300, "c2")],
                Doing::Tools { since: 1021.0, calls: vec![shown("c1", "bash", "./gradlew test --info ...")] },
            ),
            ("all have their results", vec![head.clone(), step.clone(), answer.clone(), build.clone(), result(1300, "c1")], Doing::Nothing { since: 1300.0 }),
            (
                "a compaction inside the request of a step",
                vec![
                    head.clone(),
                    step.clone(),
                    record("compaction/start", 1011, serde_json::json!({"compactionId": "k", "turn": 1})),
                    record("compaction/end", 1015, serde_json::json!({"compactionId": "k", "turn": 1, "failed": false})),
                ],
                Doing::Model { since: 1015.0 },
            ),
            (
                "the end of a turn",
                vec![head.clone(), step.clone(), record("turn/end", 1400, serde_json::json!({"turn": 1, "reason": {"kind": "completed"}}))],
                Doing::Nothing { since: 1400.0 },
            ),
            (
                "arguments that are no JSON, and a long command",
                vec![
                    head.clone(),
                    step.clone(),
                    answer.clone(),
                    call(1021, "c3", "bash", r#"{"command": "ls -la /home/x"#),
                    call(1021, "c4", "bash", &format!(r#"{{"command": "{long}"}}"#)),
                ],
                Doing::Tools { since: 1021.0, calls: vec![shown("c3", "bash", r#"{"command": "ls -la /home/x"#), shown("c4", "bash", &format!("{} ...", "x".repeat(160)))] },
            ),
        ];
        for (name, lines, doing) in cases {
            assert_eq!(parse_session(&lines.join("\n")).doing, doing, "{name}");
        }
    }
}
