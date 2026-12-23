//! The records of the session file of one agent, as crewhand writes them: its requests and tokens, its
//! role, the helpers that it started, whether a turn is open, and what the agent does now (`Doing`).
//! This module owns the reading of a session file. `Workers` in `workers.rs` builds the state of each worker from it.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::Value;

use crate::thinking::Thinking;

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
    fn of(data: &Value) -> Call {
        let arguments = match &data["arguments"] {
            Value::String(raw) => serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.clone())),
            other @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_)) => other.clone(),
        };
        let command = crate::index::notes::command_of(&arguments);
        let line = command.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        let mut call: String = line.chars().take(CALL_SHOWN).collect();
        if line.chars().count() > CALL_SHOWN || command.trim().lines().count() > 1 {
            call.push_str(" ...");
        }
        Call { id: string(&data["callId"]), tool: string(&data["name"]), call }
    }
}

impl Doing {
    /// The state after one record of the kind `kind`, written at `time`.
    fn after(&mut self, kind: &str, data: &Value, time: f64) {
        match kind {
            // A compaction runs inside the request of a step, and the request goes on after it.
            "step/start" | "compaction/start" | "compaction/summary" | "compaction/end" => *self = Doing::Model { since: time },
            "assistant/message" | "turn/end" => *self = Doing::Nothing { since: time },
            "tool/call" => match self {
                Doing::Tools { calls, .. } => calls.push(Call::of(data)),
                Doing::Model { .. } | Doing::Nothing { .. } => *self = Doing::Tools { since: time, calls: vec![Call::of(data)] },
            },
            "tool/result" => {
                if let Doing::Tools { calls, .. } = self {
                    let id = &data["message"]["toolCallId"];
                    calls.retain(|c| id.as_str() != Some(c.id.as_str()));
                    if calls.is_empty() {
                        *self = Doing::Nothing { since: time };
                    }
                }
            }
            _ => {}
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

pub(super) fn seconds(ms: &Value) -> f64 {
    ms.as_f64().unwrap_or(0.0) / 1000.0
}

pub(super) fn text_of(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts.iter().filter_map(|p| p.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n"),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => String::new(),
    }
}

/// The role from the system prompt: the first "You are a X" that names a role. A longer name is
/// tried first, so that "code-researcher" is not taken for "researcher".
fn role_in_prompt(text: &str) -> Option<String> {
    let mut roles = crate::roles::BUILT_IN;
    roles.sort_by_key(|r| std::cmp::Reverse(r.len()));
    text.split("You are a").skip(1).find_map(|rest| {
        let rest = rest.strip_prefix('n').unwrap_or(rest).trim_start().replace(' ', "-");
        roles.iter().find(|role| rest.starts_with(*role)).map(|role| role.to_string())
    })
}

/// The role from the name of a work tree that scratchcrew made, such as `coder-AbC123`.
pub(crate) fn role_in_folder(cwd: &str) -> Option<String> {
    let name = Path::new(cwd).file_name()?.to_str()?;
    let (role, tail) = name.rsplit_once('-')?;
    (tail.len() == 6 && tail.chars().all(|c| c.is_ascii_alphanumeric())).then(|| role.to_string())
}

/// One request from the record of its answer. `sent` is the time of its step.
fn request(data: &Value, sent: f64, done: f64, model: &str, compaction: bool) -> Request {
    let usage = &data["usage"];
    let tools = data["message"]["content"]
        .as_array()
        .map(|parts| parts.iter().filter(|p| p["type"] == "tool-call").filter_map(|p| p["name"].as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let output = usage["outputTokens"].as_u64().unwrap_or(0);
    Request {
        sent,
        done,
        model: model.to_string(),
        input: usage["inputTokens"].as_u64().unwrap_or(0),
        output,
        cached: usage["cacheReadTokens"].as_u64().unwrap_or(0),
        thinking: Thinking::of_record(data, output),
        tools,
        compaction,
        served_model: data["servedModel"].as_str().map(str::to_string),
        served_provider: data["servedProvider"].as_str().map(str::to_string),
    }
}

/// Read the records of one session. A file that is still written can end in the middle of
/// a line, so a line that does not parse is skipped.
pub(crate) fn parse_session(text: &str) -> Session {
    let mut session = Session::default();
    // A request starts with its step. The header with the model comes only with some of them.
    let (mut step, mut model) = (None::<f64>, String::new());
    for line in text.lines() {
        let Ok(record) = serde_json::from_str::<Value>(line) else { continue };
        let kind = record.get("type").and_then(Value::as_str).unwrap_or("");
        let data = record.get("data").cloned().unwrap_or(Value::Null);
        let time = seconds(&record["time"]);
        if time > 0.0 {
            session.last = session.last.max(time);
        }
        session.doing.after(kind, &data, time);
        match kind {
            "session" => {
                session.id = record["id"].as_str().unwrap_or("").to_string();
                session.cwd = record["cwd"].as_str().unwrap_or("").to_string();
                session.created = seconds(&record["createdAt"]);
                session.last = session.last.max(session.created);
                session.doing = Doing::Nothing { since: session.created };
            }
            "system/message" if session.role.is_none() => {
                session.role = role_in_prompt(&text_of(&data["message"]["content"]));
            }
            "user/message" if session.first_input.is_empty() => {
                session.first_input = text_of(&data["content"]).chars().take(400).collect();
            }
            "step/start" => step = Some(time),
            "turn/start" => (session.in_turn, session.failed) = (true, false),
            "turn/end" => (session.in_turn, session.failed) = (false, data["reason"]["kind"] == "error"),
            "subagent/catalog" => {
                if let Some(child) = data["childId"].as_str() {
                    session.helpers.push(Started { child: child.to_string(), time, tool: string(&data["tool"]) });
                }
            }
            "request/header" => {
                if let Some(name) = data["header"]["config"]["model"].as_str() {
                    model = name.to_string();
                }
            }
            "request/context" => {
                session.context_window = data["contextWindow"].as_u64().or(session.context_window);
            }
            "assistant/message" | "compaction/summary" => {
                session.requests.push(request(&data, step.take().unwrap_or(time), time, &model, kind == "compaction/summary"));
            }
            _ => {}
        }
    }
    if session.role.is_none() || session.role.as_deref() == Some("reviewer") {
        // The task-reviewer and the final-reviewer share the prompt of the reviewer.
        session.role = role_in_folder(&session.cwd).or(session.role.take());
    }
    session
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

pub(crate) fn string(value: &Value) -> String {
    value.as_str().unwrap_or("").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_come_from_the_prompt_and_the_folder() {
        assert_eq!(role_in_prompt("You are an AI agent.\n\nYou are a planner. You turn"), Some("planner".into()));
        assert_eq!(role_in_prompt("You are a task-reviewer."), Some("task-reviewer".into()));
        assert_eq!(role_in_folder("/x/scratchcrew-worktrees/task-reviewer-wro0pq"), Some("task-reviewer".into()));
        assert_eq!(role_in_folder("/x/work/viewing-history"), None);
        assert_eq!(role_in_prompt("You are a code researcher. You"), Some("code-researcher".into()));
    }

    #[test]
    fn a_session_gives_each_request_with_its_time_and_tokens() {
        let lines = [
            r#"{"type":"session","id":"session-1","createdAt":1000000,"cwd":"/w/coder-AbC123"}"#,
            r#"{"type":"system/message","time":1000001,"data":{"message":{"content":[{"type":"text","text":"You are an AI agent.\n\nYou are a coder."}]}}}"#,
            r#"{"type":"user/message","time":1000002,"data":{"content":[{"type":"text","text":"<!-- scratchcrew run tmp.x -->\n## Task"}]}}"#,
            r#"{"type":"step/start","time":1000003,"data":{}}"#,
            r#"{"type":"request/header","time":1000003,"data":{"header":{"config":{"model":"small"}}}}"#,
            r#"{"type":"request/context","time":1000003,"data":{"contextWindow":100000}}"#,
            r#"{"type":"assistant/message","time":1004003,"data":{"usage":{"inputTokens":500,"outputTokens":200,"cacheReadTokens":100},"message":{"content":[{"type":"tool-call","name":"bash"}]}}}"#,
            r#"{"type":"step/start","time":1005000,"data":{}}"#,
            r#"{"type":"assistant/message","time":1007000,"data":{"usage":{"inputTokens":50,"outputTokens":100},"message":{"content":[]}}}"#,
            r#"{"type":"assistant/mess"#,
        ];
        let session = parse_session(&lines.join("\n"));
        assert_eq!(session.role.as_deref(), Some("coder"));
        assert_eq!(session.context_window, Some(100000));
        assert!(session.first_input.contains("scratchcrew run tmp.x"));
        assert_eq!(session.requests.len(), 2);
        let first = &session.requests[0];
        assert_eq!((first.sent, first.done, first.output, first.cached), (1000.003, 1004.003, 200, 100));
        assert_eq!(first.tools, vec!["bash".to_string()]);
        assert_eq!((session.requests[1].sent, session.requests[1].model.as_str()), (1005.0, "small"));
    }

    #[test]
    fn a_session_names_its_helpers_and_tells_if_a_turn_is_open() {
        let head = r#"{"type":"session","id":"session-1","createdAt":1000000,"cwd":"/w/senior-AbC123","delegationDepth":0}"#;
        let catalog = r#"{"type":"subagent/catalog","time":1004000,"data":{"childId":"0254306d","cwd":"/w/senior-AbC123","label":"Map it","mode":"continuable","name":"map","tool":"start_code_researcher","version":3}}"#;
        let start = r#"{"type":"turn/start","time":1001000,"data":{"turn":1}}"#;
        let completed = r#"{"type":"turn/end","time":1009000,"data":{"reason":{"kind":"completed"},"turn":1}}"#;
        let error = r#"{"type":"turn/end","time":1009000,"data":{"reason":{"kind":"error","error":{"message":"no answer","code":"x"}},"turn":1}}"#;
        let open = parse_session(&[head, start, catalog].join("\n"));
        assert_eq!(open.helpers, [Started { child: "0254306d".into(), time: 1004.0, tool: "start_code_researcher".into() }]);
        assert_eq!((open.in_turn, open.failed), (true, false));
        let done = parse_session(&[head, start, catalog, completed].join("\n"));
        assert_eq!((done.in_turn, done.failed, done.helpers.len()), (false, false, 1));
        let failed = parse_session(&[head, start, error].join("\n"));
        assert_eq!((failed.in_turn, failed.failed), (false, true));
        // A session that a second turn continues works again, and its old error is over.
        let again = parse_session(&[head, start, error, start].join("\n"));
        assert_eq!((again.in_turn, again.failed), (true, false));
        // A record that is cut in the middle of a write names no helper.
        assert!(parse_session(&[head, catalog.get(..catalog.len() - 40).unwrap()].join("\n")).helpers.is_empty());
    }

    #[test]
    fn a_session_tells_the_calls_and_the_request_that_have_no_end() {
        let record = |kind: &str, seconds: u64, data: Value| serde_json::json!({"type": kind, "time": seconds * 1000, "data": data}).to_string();
        let call = |seconds, id: &str, name: &str, arguments: &str| record("tool/call", seconds, serde_json::json!({"callId": id, "name": name, "arguments": arguments}));
        let result = |seconds, id: &str| record("tool/result", seconds, serde_json::json!({"message": {"role": "tool", "toolCallId": id, "content": []}}));
        let shown = |id: &str, tool: &str, call: &str| Call { id: id.into(), tool: tool.into(), call: call.into() };
        let long = "x".repeat(200);
        let head = r#"{"type":"session","id":"session-1","createdAt":1000000,"cwd":"/w/coder-AbC123"}"#.to_string();
        let step = record("step/start", 1010, serde_json::json!({}));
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
                vec![head.clone(), step.clone(), record("compaction/start", 1011, serde_json::json!({})), record("compaction/end", 1015, serde_json::json!({"failed": false}))],
                Doing::Model { since: 1015.0 },
            ),
            (
                "the end of a turn",
                vec![head.clone(), step.clone(), record("turn/end", 1400, serde_json::json!({"reason": {"kind": "completed"}}))],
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
                Doing::Tools {
                    since: 1021.0,
                    calls: vec![shown("c3", "bash", r#"{"command": "ls -la /home/x"#), shown("c4", "bash", &format!("{} ...", long.get(..160).unwrap()))],
                },
            ),
        ];
        for (name, lines, doing) in cases {
            assert_eq!(parse_session(&lines.join("\n")).doing, doing, "{name}");
        }
    }
}
