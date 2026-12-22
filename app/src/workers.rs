//! The state of the workers of a run: who runs or waits (`wait`), since when, in which session, with how many
//! requests and tokens, and what their messages say. It reads the event log and the
//! session files of the workers, and changes nothing. This module owns that reading.
//! A helper that a worker started has no event. It is a worker of this list too: the session of
//! its parent names it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

mod served;
mod wait;

pub use served::Served;
pub use wait::Wait;

use crate::events::{self, Event, Line};
use crate::procs;
use crate::thinking::{Split, Thinking};
use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::{Map, Value, json};

/// A worker without an end event and without a new request for this long is lost.
const QUIET: std::time::Duration = std::time::Duration::from_secs(1800);
/// The longest text of one message in the detail view.
const LONGEST: usize = 4000;
/// A session without an end and without a new record for this long has ended.
const IDLE: f64 = 120.0;
/// The clocks of the event log and of a session can differ by this many seconds.
const SLACK: f64 = 1.0;
/// The start of the folder name of the session of a main agent, as crewhand names it. The session of
/// a helper has a plain id.
const MAIN: &str = "session-";

fn is_main(name: &str) -> bool {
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
    /// The names that the server gave in its answer. See [`Served`].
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
}

/// The start of a helper, as the session of its parent records it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Started {
    pub child: String,
    pub time: f64,
    pub tool: String,
}

fn seconds(ms: &Value) -> f64 {
    ms.as_f64().unwrap_or(0.0) / 1000.0
}

fn text_of(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts.iter().filter_map(|p| p.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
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
        match kind {
            "session" => {
                session.id = record["id"].as_str().unwrap_or("").to_string();
                session.cwd = record["cwd"].as_str().unwrap_or("").to_string();
                session.created = seconds(&record["createdAt"]);
                session.last = session.last.max(session.created);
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

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn epoch(time: SystemTime) -> f64 {
    time.duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

pub(crate) use crate::clock::now;

#[derive(Clone, Debug, Default)]
pub(crate) struct Worker {
    pub(crate) id: String,
    pub(crate) parent: Option<String>,
    /// A worker started it with a tool, and no event tells of it.
    pub(crate) helper: bool,
    pub(crate) role: String,
    pub(crate) model: String,
    pub(crate) task: String,
    pub(crate) task_no: Option<u64>,
    pub(crate) worktree: String,
    pub(crate) plan: Option<String>,
    pub(crate) start: f64,
    pub(crate) end: Option<f64>,
    pub(crate) status: Option<i64>,
    pub(crate) report: Option<String>,
    pub(crate) retry: bool,
    pub(crate) reviews: Vec<Value>,
    pub(crate) session: Option<String>,
    pub(crate) sessions: Option<String>,
    pub(crate) mark: Option<String>,
    /// The process of `scratchcrew delegate`, and its run folder, from the start event.
    pub(crate) pid: Option<u32>,
    pub(crate) run: Option<String>,
    /// The process of `scratchcrew delegate` is gone, or another process has its pid, but the worker wrote
    /// no end.
    pub(crate) gone: bool,
    /// From the end event, for a worker whose session is gone.
    pub(crate) counted: Option<(u64, u64, u64, u64)>,
    /// How the worker used the code index, from the end event. See [`INDEX_COUNTS`].
    pub(crate) index: Option<Value>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerState {
    #[default]
    Running,
    /// It runs, but a nested worker works for it now, and it sends no request. See [`Wait`].
    Waiting,
    /// No end, but its process is gone or its session is quiet for too long.
    Lost,
    Done,
    Failed,
}

impl WorkerState {
    /// The process of the worker runs: it works or it waits.
    pub(crate) fn lives(self) -> bool {
        match self {
            WorkerState::Running | WorkerState::Waiting => true,
            WorkerState::Lost | WorkerState::Done | WorkerState::Failed => false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct WorkerView {
    pub id: String,
    pub parent: Option<String>,
    pub helper: bool,
    pub role: String,
    pub model: String,
    /// The model and the provider that the server named, when they add to `model`.
    pub served: Option<Served>,
    pub task: String,
    pub task_no: Option<u64>,
    pub worktree: String,
    pub start: f64,
    pub end: Option<f64>,
    pub seconds: f64,
    pub state: WorkerState,
    pub waits_for: Option<Wait>,
    pub status: Option<i64>,
    pub report: Option<String>,
    pub retry: bool,
    pub reviews: Vec<Value>,
    pub session: Option<String>,
    pub pid: Option<u32>,
    pub run: Option<String>,
    pub requests: u64,
    pub compactions: usize,
    pub input: u64,
    pub output: u64,
    pub cached: u64,
    /// How much of `output` was thinking. Flat in the JSON, beside `output`.
    #[serde(flatten)]
    pub split: Split,
    pub output_per_second: f64,
    pub context_window: Option<u64>,
    pub context_used: f64,
    pub index: Option<Value>,
    pub last_tools: Vec<String>,
    pub last_request: Option<f64>,
}

fn from_events(events: Vec<Line>) -> Vec<Worker> {
    let mut workers: Vec<Worker> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    // scratchcrew run links a worker to its task, also a fix in a continued session without TASK_NO.
    let mut linked: HashMap<String, (Option<u64>, Option<String>)> = HashMap::new();
    for Line { time, event } in events {
        match event {
            Event::Start(start) => {
                index.insert(start.id.clone(), workers.len());
                workers.push(started(time, start));
            }
            Event::Task { id, task_no, plan, .. } => {
                linked.insert(id, (Some(task_no), Some(plan)));
            }
            Event::Session { id, session } => {
                if let Some(&i) = index.get(&id) {
                    workers[i].session = Some(session);
                }
            }
            Event::Review { id: Some(id), round, verdict, .. } => {
                if let Some(&i) = index.get(&id) {
                    workers[i].reviews.push(json!({"round": round, "verdict": verdict, "time": time}));
                }
            }
            Event::End(end) => {
                if let Some(&i) = index.get(&end.id) {
                    ended(&mut workers[i], time, &end);
                }
            }
            _ => {}
        }
    }
    for worker in &mut workers {
        if let Some((task_no, plan)) = linked.get(&worker.id) {
            worker.task_no = worker.task_no.or(*task_no);
            worker.plan = worker.plan.clone().or_else(|| plan.clone());
        }
    }
    workers
}

fn started(time: f64, start: events::Start) -> Worker {
    // A worker without an end is running only while its process runs.
    let gone = match (start.pid, start.ticks) {
        (Some(pid), Some(ticks)) => procs::start_ticks(pid) != Some(ticks),
        _ => false,
    };
    Worker {
        id: start.id,
        parent: start.parent,
        role: start.role,
        model: start.model.unwrap_or_default(),
        task: name_of(&start.task.unwrap_or_default()),
        task_no: start.task_no,
        worktree: name_of(&start.worktree.unwrap_or_default()),
        plan: start.plan,
        start: time,
        retry: start.retry != 0,
        session: start.session,
        sessions: start.sessions,
        mark: start.mark,
        pid: start.pid,
        run: start.run,
        gone,
        ..Worker::default()
    }
}

fn ended(worker: &mut Worker, time: f64, end: &events::End) {
    worker.end = Some(time);
    worker.status = end.status.map(i64::from);
    worker.report = end.report.clone();
    if worker.session.is_none() {
        worker.session = end.session.clone();
    }
    let n = |k: &str| end.count(k).unwrap_or(0);
    if end.count("requests").is_some() {
        worker.counted = Some((n("requests"), n("input"), n("output"), n("cached")));
    }
    if INDEX_COUNTS.iter().any(|k| end.count(k).is_some()) {
        worker.index = Some(INDEX_COUNTS.iter().map(|k| (k.to_string(), json!(n(k)))).collect::<Map<String, Value>>().into());
    }
}

/// The counts of the code index notes in the end event of a worker.
pub(crate) const INDEX_COUNTS: [&str; 5] = ["index_lookups", "hand_reads", "index_notes", "notes_followed", "notes_ignored"];

/// The state of a worker and the time of its end, at the time `at`. `last` is the time of the last
/// record of its session. A worker without an end is lost if its process is gone or its session is quiet.
/// A worker that `waits` for a nested worker is quiet for as long as that one works, so it is not lost.
fn state_of(worker: &Worker, last: Option<f64>, at: f64, waits: bool) -> (WorkerState, f64) {
    let quiet = !waits && last.is_some_and(|last| at - last > QUIET.as_secs_f64());
    let lost = worker.end.is_none() && (worker.gone || quiet);
    let state = match (worker.end, worker.status) {
        (Some(_), Some(0) | None) => WorkerState::Done,
        (Some(_), Some(_)) => WorkerState::Failed,
        (None, _) if lost => WorkerState::Lost,
        (None, _) if waits => WorkerState::Waiting,
        (None, _) => WorkerState::Running,
    };
    (state, worker.end.unwrap_or(if lost { last.unwrap_or(at) } else { at }))
}

impl Worker {
    fn ran_at(&self, time: f64) -> bool {
        time >= self.start - SLACK && time <= self.end.unwrap_or(f64::MAX) + SLACK
    }

    /// Its process runs: it wrote no end, and the process of its start is still there.
    fn alive(&self) -> bool {
        self.end.is_none() && !self.gone
    }
}

fn helper_id(session: &str) -> String {
    format!("h-{session}")
}

/// The role of a helper from the tool that started it. A tool of no built-in role stands for itself.
fn helper_role(tool: &str) -> String {
    let role = crate::roles::BUILT_IN.iter().find(|role| crate::crewhand::start_tool(role) == tool);
    role.map_or_else(|| tool.to_string(), |role| role.to_string())
}

/// The worker of one helper. No event tells its state, so its session and its parent do: it runs
/// while a turn of its session is open and its parent runs. An open turn below a parent that does
/// not run is a lost helper.
fn helper(started: &Started, parent: &Worker, session: Option<&Session>) -> Worker {
    let last = session.map_or(started.time, |s| s.last);
    let in_turn = session.is_none_or(|s| s.in_turn);
    let alive = parent.alive();
    Worker {
        id: helper_id(&started.child),
        parent: Some(parent.id.clone()),
        helper: true,
        role: helper_role(&started.tool),
        model: session.and_then(|s| s.requests.first()).map(|r| r.model.clone()).unwrap_or_default(),
        worktree: session.map(|s| name_of(&s.cwd)).unwrap_or_default(),
        start: session.map(|s| s.created).filter(|created| *created > 0.0).unwrap_or(started.time),
        end: (!in_turn).then_some(last),
        // A helper has no exit status. A turn that ended with an error counts as a failure.
        status: session.is_some_and(|s| s.failed).then_some(1),
        session: Some(started.child.clone()),
        gone: in_turn && !alive,
        ..Worker::default()
    }
}

/// Adds the helpers of each worker, and the helpers of those helpers, from `helpers`: the sessions
/// of all helpers in the sessions folder by their ids. A session that several workers continued
/// gives a helper to the worker that ran at its start. Other runs keep their sessions in the same
/// folder, so a helper belongs to this list only if the session of one of its workers names it.
fn add_helpers(workers: &mut Vec<Worker>, by_id: &mut HashMap<String, Arc<Session>>, helpers: &HashMap<String, Arc<Session>>) {
    let mut next = 0;
    while next < workers.len() {
        let parent = workers[next].clone();
        next += 1;
        let Some(session) = by_id.get(&parent.id).cloned() else { continue };
        for started in session.helpers.iter().filter(|s| parent.ran_at(s.time)) {
            // A session names a helper again when it continues. The helper stays one worker.
            if workers.iter().any(|w| w.id == helper_id(&started.child)) {
                continue;
            }
            // A helper whose session has no file yet is a worker too.
            let own = helpers.get(&started.child);
            workers.push(helper(started, &parent, own.map(Arc::as_ref)));
            by_id.extend(own.map(|own| (helper_id(&started.child), own.clone())));
        }
    }
}

/// A session file: its project folder, the name of its own folder, and the file.
type SessionFile = (String, String, PathBuf);

struct Read {
    size: u64,
    time: Option<SystemTime>,
    session: Arc<Session>,
}

pub(crate) fn string(value: &Value) -> String {
    value.as_str().unwrap_or("").to_string()
}

pub(crate) fn name_of(path: &str) -> String {
    Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or(path).to_string()
}

/// The home folder of the workers: SCRATCHCREW_WORKER_HOME, or `.scratchcrew` of the home folder. Workers keep
/// their sessions there, in the session format of crewhand, and read skills and instruction files.
pub fn worker_home() -> Option<PathBuf> {
    home_of(std::env::var_os("SCRATCHCREW_WORKER_HOME"), crate::config::home().ok())
}

/// The home of the workers from the value of SCRATCHCREW_WORKER_HOME and the home folder. An empty value
/// counts as unset, as it does in the shell.
fn home_of(set: Option<std::ffi::OsString>, home: Option<PathBuf>) -> Option<PathBuf> {
    set.filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| home.map(|h| h.join(".scratchcrew")))
}

/// The sessions folder of the worker in the work tree `work`, as crewhand names it: the real path of the
/// tree without its first `/`, with `-` for each `/`, between `--` and `--`.
pub fn sessions_of(work: &Path) -> Result<PathBuf> {
    let folder = sessions_folder().context("no sessions folder: set HOME or SCRATCHCREW_WORKER_HOME")?;
    let real = work.canonicalize().with_context(|| format!("cannot find the work tree {}", work.display()))?;
    Ok(folder.join(format!("--{}--", real.to_string_lossy().trim_start_matches('/').replace('/', "-"))))
}

pub fn sessions_folder() -> Option<PathBuf> {
    worker_home().map(|home| home.join("sessions"))
}

/// Reads the workers from the event log and the sessions folder, and keeps each parsed session
/// until its file changes.
pub struct Workers {
    events: Option<PathBuf>,
    sessions: PathBuf,
    since: Option<f64>,
    cache: Mutex<HashMap<PathBuf, Read>>,
}

impl Workers {
    pub fn new(events: Option<PathBuf>, sessions: PathBuf, since: Option<f64>) -> Workers {
        Workers { events, sessions, since, cache: Mutex::new(HashMap::new()) }
    }

    fn events(&self) -> Vec<Line> {
        self.events.as_deref().map(|path| events::read(path, self.since.unwrap_or(0.0))).unwrap_or_default()
    }

    fn session(&self, file: &Path) -> Option<Arc<Session>> {
        let size = std::fs::metadata(file).ok()?.len();
        let time = modified(file);
        if let Some(read) = self.cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).get(file)
            && read.size == size
            && read.time == time
        {
            return Some(read.session.clone());
        }
        let session = Arc::new(parse_session(&read_session_file(file).ok()?));
        self.cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).insert(file.to_path_buf(), Read { size, time, session: session.clone() });
        Some(session)
    }

    fn session_files(&self, since: f64) -> Vec<SessionFile> {
        let mut found = Vec::new();
        let Ok(groups) = std::fs::read_dir(&self.sessions) else { return found };
        for group in groups.flatten() {
            let group_path = group.path();
            let Ok(entries) = std::fs::read_dir(&group_path) else { continue };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let Some(file) = session_file(&entry.path()) else { continue };
                if modified(&file).map(epoch).unwrap_or(0.0) < since {
                    continue;
                }
                found.push((group_path.to_string_lossy().into_owned(), name, file));
            }
        }
        found
    }

    pub(crate) fn workers(&self) -> (Vec<Worker>, HashMap<String, Arc<Session>>) {
        let mut workers = from_events(self.events());
        let since = self.since.or_else(|| workers.iter().map(|w| w.start).reduce(f64::min)).unwrap_or(now() - 86400.0);
        let files = self.session_files(since - 60.0);
        let mut by_id = self.with_sessions(&mut workers, &files);
        let helpers = files.iter().filter(|(_, name, _)| !is_main(name)).filter_map(|(_, name, file)| Some((name.clone(), self.session(file)?))).collect();
        add_helpers(&mut workers, &mut by_id, &helpers);
        workers.sort_by(|a, b| a.start.total_cmp(&b.start));
        (workers, by_id)
    }

    fn with_sessions(&self, workers: &mut Vec<Worker>, files: &[SessionFile]) -> HashMap<String, Arc<Session>> {
        let mut by_id: HashMap<String, Arc<Session>> = HashMap::new();
        let mut claimed: Vec<String> = Vec::new();
        for worker in workers.iter_mut() {
            let session = if let Some(id) = &worker.session {
                files.iter().find(|(_, name, _)| name == id).and_then(|(_, _, f)| self.session(f))
            } else if let Some(mark) = &worker.mark {
                // Before its end, a worker names no session. Its mark is in the first input.
                files
                    .iter()
                    // Compare the folder names only, so that a copy of the sessions in another place works too.
                    .filter(|(group, name, _)| is_main(name) && worker.sessions.as_deref().is_none_or(|s| name_of(s.trim_end_matches('/')) == name_of(group)))
                    .filter_map(|(_, _, f)| self.session(f))
                    .filter(|s| s.first_input.contains(mark.as_str()))
                    .max_by(|a, b| a.created.total_cmp(&b.created))
            } else {
                None
            };
            if let Some(session) = session {
                worker.session = Some(session.id.clone());
                claimed.push(session.id.clone());
                if worker.model.is_empty() {
                    worker.model = session.requests.first().map(|r| r.model.clone()).unwrap_or_default();
                }
                by_id.insert(worker.id.clone(), session);
            }
        }
        // Sessions without an event are workers too, such as those of a run without an event log.
        // The session of an earlier try of a worker carries the mark of that worker. It is no worker.
        let marks: Vec<String> = workers.iter().filter_map(|w| w.mark.clone()).collect();
        for (_, name, file) in files {
            if !is_main(name) || claimed.contains(name) {
                continue;
            }
            let Some(session) = self.session(file) else { continue };
            if marks.iter().any(|m| session.first_input.contains(m.as_str())) {
                continue;
            }
            let id = format!("s-{name}");
            workers.push(Worker {
                id: id.clone(),
                role: session.role.clone().unwrap_or_else(|| "worker".into()),
                model: session.requests.first().map(|r| r.model.clone()).unwrap_or_default(),
                worktree: name_of(&session.cwd),
                start: session.created,
                end: (now() - session.last > IDLE).then_some(session.last),
                session: Some(name.clone()),
                ..Worker::default()
            });
            by_id.insert(id, session);
        }
        by_id
    }

    pub(crate) fn requests<'a>(worker: &Worker, session: Option<&'a Arc<Session>>) -> Vec<&'a Request> {
        let Some(session) = session else { return Vec::new() };
        let end = worker.end.unwrap_or(f64::MAX);
        session.requests.iter().filter(|r| r.done >= worker.start - SLACK && r.sent <= end + SLACK).collect()
    }

    /// The view of each worker at the time `at`. A wait needs the states of the nested workers, so a
    /// worker that waits gets its view again with the wait.
    pub(crate) fn views(workers: &[Worker], sessions: &HashMap<String, Arc<Session>>, at: f64) -> Vec<WorkerView> {
        let mut views: Vec<WorkerView> = workers.iter().map(|w| Self::view(w, sessions.get(&w.id), at, None)).collect();
        let waits: Vec<Option<Wait>> = views.iter().zip(workers).map(|(view, worker)| wait::of(view, worker.alive(), &views)).collect();
        for ((view, worker), wait) in views.iter_mut().zip(workers).zip(waits) {
            if wait.is_some() {
                *view = Self::view(worker, sessions.get(&worker.id), at, wait);
            }
        }
        views
    }

    fn view(worker: &Worker, session: Option<&Arc<Session>>, at: f64, wait: Option<Wait>) -> WorkerView {
        let requests = Self::requests(worker, session);
        let (mut count, mut input, mut output, mut cached) = (requests.len() as u64, 0, 0, 0);
        let (mut busy, mut split) = (0.0, Split::default());
        let compactions = requests.iter().filter(|r| r.compaction).count();
        for r in &requests {
            input += r.input;
            output += r.output;
            cached += r.cached;
            split.add(r.output, r.thinking);
            busy += (r.done - r.sent).max(0.0);
        }
        if requests.is_empty()
            && let Some((n, i, o, c)) = worker.counted
        {
            (count, input, output, cached) = (n, i, o, c);
        }
        let last = requests.last();
        let named = requests.iter().rev().find(|r| r.served_model.is_some() || r.served_provider.is_some());
        let context = session.and_then(|s| s.context_window);
        let (state, end) = state_of(worker, session.map(|s| s.last), at, wait.is_some());
        WorkerView {
            id: worker.id.clone(),
            parent: worker.parent.clone(),
            helper: worker.helper,
            role: worker.role.clone(),
            model: worker.model.clone(),
            served: named.and_then(|r| Served::shown(&worker.model, r.served_model.as_deref(), r.served_provider.as_deref())),
            task: worker.task.clone(),
            task_no: worker.task_no,
            worktree: worker.worktree.clone(),
            start: worker.start,
            end: worker.end,
            seconds: (end - worker.start).max(0.0),
            state,
            waits_for: wait,
            status: worker.status,
            report: worker.report.clone(),
            retry: worker.retry,
            reviews: worker.reviews.clone(),
            session: worker.session.clone(),
            pid: worker.pid,
            run: worker.run.clone(),
            requests: count,
            compactions,
            input,
            output,
            cached,
            split,
            output_per_second: if busy > 0.0 { output as f64 / busy } else { 0.0 },
            context_window: context,
            context_used: match (last, context) {
                (Some(r), Some(window)) if window > 0 => (r.input + r.cached + r.output) as f64 / window as f64,
                _ => 0.0,
            },
            index: worker.index.clone(),
            last_tools: last.map(|r| r.tools.clone()).unwrap_or_default(),
            last_request: last.map(|r| r.done),
        }
    }

    pub fn find(&self, id: &str, messages: bool) -> Option<(WorkerView, Value)> {
        let at = now();
        let (workers, sessions) = self.workers();
        let i = workers.iter().position(|w| w.id == id)?;
        let session = sessions.get(id);
        let said = if messages { session.map(|s| self.messages(s, &workers[i])).unwrap_or(Value::Null) } else { Value::Null };
        Some((Self::views(&workers, &sessions, at).swap_remove(i), said))
    }

    pub fn detail(&self, id: &str, messages: bool) -> Option<Value> {
        let at = now();
        let (workers, sessions) = self.workers();
        let i = workers.iter().position(|w| w.id == id)?;
        let (worker, session) = (&workers[i], sessions.get(id));
        let mut out = serde_json::to_value(Self::views(&workers, &sessions, at).swap_remove(i)).ok()?;
        let requests: Vec<Value> = Self::requests(worker, session)
            .iter()
            .map(|r| {
                let time = (r.done - r.sent).max(0.0);
                json!({"sent": r.sent, "seconds": time, "model": r.model, "input": r.input, "output": r.output, "cached": r.cached,
                       "thinking": r.thinking.tokens, "thinking_estimated": r.thinking.estimated,
                       "output_per_second": if time > 0.0 { r.output as f64 / time } else { 0.0 }, "tools": r.tools})
            })
            .collect();
        out["request_list"] = Value::Array(requests);
        if messages {
            out["messages"] = session.map(|s| self.messages(s, worker)).unwrap_or(Value::Null);
        }
        Some(out)
    }

    fn messages(&self, session: &Session, worker: &Worker) -> Value {
        let files = self.session_files(0.0);
        let Some((_, _, file)) = files.iter().find(|(_, name, _)| *name == session.id) else { return Value::Null };
        let Ok(text) = read_session_file(file) else { return Value::Null };
        let end = worker.end.unwrap_or(f64::MAX) + 1.0;
        let mut list = Vec::new();
        for line in text.lines() {
            let Ok(record) = serde_json::from_str::<Value>(line) else { continue };
            let time = seconds(&record["time"]);
            if time < worker.start - 1.0 || time > end {
                continue;
            }
            let data = &record["data"];
            let (who, body) = match record["type"].as_str().unwrap_or("") {
                "user/message" => ("user", text_of(&data["content"])),
                "assistant/message" => {
                    let parts = data["message"]["content"].as_array().cloned().unwrap_or_default();
                    let body = parts
                        .iter()
                        .map(|p| match p["type"].as_str() {
                            Some("tool-call") => format!("[tool {}] {}", string(&p["name"]), string(&p["arguments"])),
                            Some("reasoning") => format!("[thinking] {}", string(&p["text"])),
                            _ => string(&p["text"]),
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    ("assistant", body)
                }
                "tool/result" => ("tool", text_of(&data["message"]["content"])),
                _ => continue,
            };
            let short: String = body.chars().take(LONGEST).collect();
            let cut = body.chars().count() > LONGEST;
            list.push(json!({"time": time, "who": who, "text": short, "cut": cut}));
        }
        Value::Array(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worker_without_an_end_runs_only_while_its_delegate_runs() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-workers-{}", std::process::id()));
        let log = dir.join("events.jsonl");
        let me = std::process::id();
        let ticks = procs::start_ticks(me);
        for (id, pid, ticks) in [("alive", Some(me), ticks), ("reused", Some(me), ticks.map(|t| t + 1)), ("old", Some(me), None)] {
            let start = events::Start { id: id.into(), pid, ticks, role: "coder".into(), ..events::Start::default() };
            events::append(&log, Event::Start(start)).unwrap();
        }
        let reader = Workers::new(Some(log), dir.join("sessions"), Some(0.0));
        let (workers, _) = reader.workers();
        let state = |id: &str| Workers::view(workers.iter().find(|w| w.id == id).unwrap(), None, now(), None).state;
        assert_eq!(state("alive"), WorkerState::Running);
        assert_eq!(state("reused"), WorkerState::Lost, "another process has the pid");
        assert_eq!(state("old"), WorkerState::Running, "an event without ticks cannot tell");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn roles_come_from_the_prompt_and_the_folder() {
        assert_eq!(role_in_prompt("You are an AI agent.\n\nYou are a planner. You turn"), Some("planner".into()));
        assert_eq!(role_in_prompt("You are a task-reviewer."), Some("task-reviewer".into()));
        assert_eq!(role_in_folder("/x/scratchcrew-worktrees/task-reviewer-wro0pq"), Some("task-reviewer".into()));
        assert_eq!(role_in_folder("/x/work/viewing-history"), None);
        assert_eq!(role_in_prompt("You are a code researcher. You"), Some("code-researcher".into()));
    }

    #[test]
    fn the_home_of_the_workers_takes_an_empty_variable_as_unset() {
        let home = Some(PathBuf::from("/h"));
        assert_eq!(home_of(Some("/w".into()), home.clone()), Some(PathBuf::from("/w")));
        for unset in [None, Some(std::ffi::OsString::new())] {
            assert_eq!(home_of(unset.clone(), home.clone()), Some(PathBuf::from("/h/.scratchcrew")), "{unset:?}");
        }
        assert_eq!(home_of(None, None), None, "no home folder, no default");
    }

    #[test]
    fn the_sessions_of_a_work_tree_are_in_the_folder_of_its_real_path() {
        let tree = std::env::temp_dir().join(format!("scratchcrew-sessions-{}", crate::config::random_hex(4))).join("coder-abc123");
        std::fs::create_dir_all(&tree).unwrap();
        let real = tree.canonicalize().unwrap();
        let folder = sessions_of(&tree.join("../coder-abc123")).unwrap();
        let name = format!("--{}--", real.to_string_lossy().trim_start_matches('/').replace('/', "-"));
        assert_eq!(folder.file_name().unwrap().to_string_lossy(), name);
        assert!(name.ends_with("-coder-abc123--") && !name.contains('/'));
        std::fs::remove_dir_all(tree.parent().unwrap()).unwrap();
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

    fn agent(created: f64, started: &[(&str, f64, &str)], in_turn: bool, failed: bool) -> Arc<Session> {
        let helpers = started.iter().map(|(child, time, tool)| Started { child: child.to_string(), time: *time, tool: tool.to_string() }).collect();
        Arc::new(Session { created, last: created + 5.0, helpers, in_turn, failed, ..Session::default() })
    }

    fn worker(id: &str, start: f64, end: Option<f64>) -> Worker {
        Worker { id: id.into(), start, end, ..Worker::default() }
    }

    #[test]
    fn a_helper_is_a_worker_below_the_worker_that_ran_at_its_start() {
        // Two workers continued the session of the planner, one after the other. A senior runs in its own session.
        let mut workers = vec![worker("w-1", 100.0, Some(200.0)), worker("w-2", 300.0, Some(400.0)), worker("w-3", 300.0, None)];
        let planner = agent(100.0, &[("a", 150.0, "start_researcher"), ("b", 350.0, "start_code_researcher")], false, false);
        let senior = agent(300.0, &[("c", 320.0, "start_scout"), ("f", 340.0, "start_of_a_role"), ("c", 345.0, "start_scout")], true, false);
        let mut by_id: HashMap<String, Arc<Session>> = [("w-1".to_string(), planner.clone()), ("w-2".to_string(), planner), ("w-3".to_string(), senior)].into();
        // The helper c started a helper of its own. The session of f has no file yet. No session of these
        // workers names e or its helper g: they are of another run that shares the sessions folder.
        let helpers: HashMap<String, Arc<Session>> = [
            ("a".to_string(), agent(150.0, &[], false, false)),
            ("b".to_string(), agent(350.0, &[], false, false)),
            ("c".to_string(), agent(320.0, &[("d", 330.0, "start_code_researcher")], true, false)),
            ("d".to_string(), agent(330.0, &[], true, false)),
            ("e".to_string(), agent(320.0, &[("g", 325.0, "start_scout")], true, false)),
            ("g".to_string(), agent(325.0, &[], false, false)),
        ]
        .into();
        add_helpers(&mut workers, &mut by_id, &helpers);
        let mut found: Vec<(&str, Option<&str>, &str)> = workers.iter().filter(|w| w.helper).map(|w| (w.id.as_str(), w.parent.as_deref(), w.role.as_str())).collect();
        found.sort();
        let expected = [
            ("h-a", Some("w-1"), "researcher"),
            ("h-b", Some("w-2"), "code-researcher"),
            ("h-c", Some("w-3"), "scout"),
            ("h-d", Some("h-c"), "code-researcher"),
            ("h-f", Some("w-3"), "start_of_a_role"),
        ];
        assert_eq!(found, expected);
        assert_eq!(workers.iter().filter(|w| !w.helper).count(), 3);
        assert_eq!(workers.len(), 8, "a helper that no worker of the list names is no worker");
        assert!(["h-a", "h-b", "h-c", "h-d"].iter().all(|id| by_id.contains_key(*id)));
        assert!(["h-e", "h-f", "h-g"].iter().all(|id| !by_id.contains_key(*id)));
    }

    #[test]
    fn a_helper_runs_while_its_turn_is_open_and_its_parent_runs() {
        let started = Started { child: "a".into(), time: 100.0, tool: "start_scout".into() };
        let runs = worker("w-1", 50.0, None);
        let ended = worker("w-1", 50.0, Some(300.0));
        let gone = Worker { gone: true, ..worker("w-1", 50.0, None) };
        // The session had its last record at 105.
        let cases = [
            ("an open turn below a parent that runs", &runs, true, false, 110.0, WorkerState::Running),
            ("an open turn below a parent that ended", &ended, true, false, 310.0, WorkerState::Lost),
            ("an open turn below a parent whose process is gone", &gone, true, false, 110.0, WorkerState::Lost),
            ("a turn that ended, while the parent still runs", &runs, false, false, 110.0, WorkerState::Done),
            ("a turn that ended with an error", &runs, false, true, 110.0, WorkerState::Failed),
            ("a turn that ended below a parent that ended", &ended, false, false, 310.0, WorkerState::Done),
        ];
        for (name, parent, in_turn, failed, at, state) in cases {
            let session = agent(100.0, &[], in_turn, failed);
            let view = Workers::view(&helper(&started, parent, Some(&session)), Some(&session), at, None);
            assert_eq!((view.state, view.start, view.helper), (state, 100.0, true), "{name}");
        }
        // Without a session file the start is the time in the session of the parent.
        let view = Workers::view(&helper(&started, &runs, None), None, 110.0, None);
        assert_eq!((view.state, view.start, view.requests), (WorkerState::Running, 100.0, 0));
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
        assert!(parse_session(&[head, &catalog[..catalog.len() - 40]].join("\n")).helpers.is_empty());
    }
}
