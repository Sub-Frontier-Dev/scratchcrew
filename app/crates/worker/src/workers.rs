//! The state of the workers of a run: who runs, waits (`wait`) or is quiet (`state`), since when, in which session, with how many
//! requests and tokens, and what their messages say. It reads the event log and the
//! session files of the workers, and changes nothing. This module owns that reading.
//! A helper that a worker started has no event. It is a worker of this list too: the session of
//! its parent names it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

mod served;
pub(crate) mod session;
mod state;
mod wait;

pub use served::Served;
pub use session::{Call, Doing};
pub use session::{Request, Session, Started};
pub(crate) use session::{parse_session, read_session_file, session_file};
pub use state::{QUIET, WorkerState, quiet_after};
pub use wait::Wait;

use crate::events::{self, Event, Line};
use anyhow::{Context, Result};
use crewhand_protocol::session::{Part, Record};
use scratchcrew_base::procs::{self, Life};
use scratchcrew_base::thinking::Split;
use serde::Serialize;
use serde_json::{Map, Value, json};
use session::{is_main, seconds, text_of};

/// The longest text of one message in the detail view.
const LONGEST: usize = 4000;
/// A session without an end and without a new record for this long has ended.
const IDLE: f64 = 120.0;
/// The clocks of the event log and of a session can differ by this many seconds.
const SLACK: f64 = 1.0;

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn epoch(time: SystemTime) -> f64 {
    time.duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

pub use scratchcrew_base::clock::now;

#[derive(Clone, Debug, Default)]
pub struct Worker {
    pub id: String,
    pub(crate) parent: Option<String>,
    /// A worker started it with a tool, and no event tells of it.
    pub(crate) helper: bool,
    pub role: String,
    pub(crate) model: String,
    pub(crate) task: String,
    pub task_no: Option<u64>,
    pub(crate) worktree: String,
    pub plan: Option<String>,
    pub(crate) start: f64,
    pub(crate) end: Option<f64>,
    pub(crate) status: Option<i64>,
    pub(crate) report: Option<String>,
    pub(crate) retry: bool,
    pub(crate) reviews: Vec<Value>,
    pub(crate) session: Option<String>,
    pub(crate) sessions: Option<String>,
    pub(crate) mark: Option<String>,
    /// The process of `scratchcrew delegate`, its start in clock ticks, and its run folder, from the start event.
    pub(crate) pid: Option<u32>,
    pub(crate) ticks: Option<u64>,
    pub(crate) run: Option<String>,
    /// Whether that process runs, for a worker without an end. A helper has the life of its parent.
    pub(crate) life: Life,
    /// From the end event, for a worker whose session is gone.
    pub(crate) counted: Option<(u64, u64, u64, u64)>,
    /// How the worker used the code index, from the end event. See [`INDEX_COUNTS`].
    pub(crate) index: Option<Value>,
    /// The line that told the orchestrator that the model server dropped the earlier reasoning of
    /// the worker, from the end event (`replay.rs`).
    pub(crate) replay_note: Option<String>,
    /// The start and the id of the later worker that went on in the session of this one, which has
    /// no end. From that start on, the requests of the session are the work of the later worker.
    pub(crate) successor: Option<(f64, String)>,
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
    #[serde(flatten)]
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
    /// The line that told the orchestrator that the model server dropped the earlier reasoning.
    pub replay_note: Option<String>,
    pub last_tools: Vec<String>,
    pub last_request: Option<f64>,
    /// The worker that went on in the session of this one, which was lost.
    pub successor: Option<String>,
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
                workers.push(started(time, *start));
            }
            Event::Task { id, task_no, plan, .. } => {
                linked.insert(id, (Some(task_no), Some(plan)));
            }
            Event::Session { id, session } => {
                if let Some(worker) = index.get(&id).and_then(|&i| workers.get_mut(i)) {
                    worker.session = Some(session);
                }
            }
            Event::Review { id: Some(id), round, verdict, .. } => {
                if let Some(worker) = index.get(&id).and_then(|&i| workers.get_mut(i)) {
                    worker.reviews.push(json!({"round": round, "verdict": verdict, "time": time}));
                }
            }
            Event::End(end) => {
                if let Some(worker) = index.get(&end.id).and_then(|&i| workers.get_mut(i)) {
                    ended(worker, time, &end);
                }
            }
            Event::State { .. } | Event::Index { .. } | Event::Review { .. } | Event::Merge { .. } => {}
        }
    }
    for worker in &mut workers {
        if let Some((task_no, plan)) = linked.get(&worker.id) {
            worker.task_no = worker.task_no.or(*task_no);
            worker.plan = worker.plan.clone().or_else(|| plan.clone());
        }
    }
    // A worker without an end runs only while its process runs.
    for worker in workers.iter_mut().filter(|w| w.end.is_none()) {
        worker.life = worker.pid.map_or(Life::Unknown, |pid| procs::life(pid, worker.ticks));
    }
    workers
}

fn started(time: f64, start: events::Start) -> Worker {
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
        ticks: start.ticks,
        run: start.run,
        ..Worker::default()
    }
}

fn ended(worker: &mut Worker, time: f64, end: &events::End) {
    worker.end = Some(time);
    worker.status = end.status.map(i64::from);
    worker.report = end.report.clone();
    worker.replay_note = end.replay_note.clone();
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
pub const INDEX_COUNTS: [&str; 5] = ["index_lookups", "hand_reads", "index_notes", "notes_followed", "notes_ignored"];

impl Worker {
    fn ran_at(&self, time: f64) -> bool {
        time >= self.start - SLACK && self.not_after(time)
    }

    /// Whether a record of its session at `time` is not later than its part of the session. That
    /// part ends with the end of the worker, or where the worker that went on in its session starts.
    fn not_after(&self, time: f64) -> bool {
        match (self.end, &self.successor) {
            (Some(end), _) => time <= end + SLACK,
            (None, Some((start, _))) => time < *start,
            (None, None) => true,
        }
    }

    /// Its process may run: it wrote no end, the process of its start is not surely gone, and no
    /// other worker went on in its session.
    fn alive(&self) -> bool {
        self.end.is_none() && !self.life.gone() && self.successor.is_none()
    }
}

fn helper_id(session: &str) -> String {
    format!("h-{session}")
}

/// The role of a helper from the tool that started it. A tool of no built-in role stands for itself.
fn helper_role(tool: &str) -> String {
    let role = scratchcrew_config::roles::BUILT_IN.iter().find(|role| crate::crewhand::start_tool(role) == tool);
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
        life: if in_turn && !alive { Life::Gone } else { parent.life },
        ..Worker::default()
    }
}

/// Names, for each worker without an end, the next worker that has the same session. A run that
/// finds a worker lost lets a new worker go on in its session, so one session file then holds the
/// work of both. `workers` is in the order of the starts.
fn name_successors(workers: &mut [Worker]) {
    let later = |i: usize, worker: &Worker| workers.iter().skip(i + 1).find(|w| w.session == worker.session).map(|w| (w.start, w.id.clone()));
    let successors: Vec<Option<(f64, String)>> =
        workers.iter().enumerate().map(|(i, worker)| if worker.end.is_none() && worker.session.is_some() { later(i, worker) } else { None }).collect();
    for (worker, successor) in workers.iter_mut().zip(successors) {
        worker.successor = successor;
    }
}

/// Adds the helpers of each worker, and the helpers of those helpers, from `helpers`: the sessions
/// of all helpers in the sessions folder by their ids. A session that several workers continued
/// gives a helper to the worker that ran at its start. Other runs keep their sessions in the same
/// folder, so a helper belongs to this list only if the session of one of its workers names it.
fn add_helpers(workers: &mut Vec<Worker>, by_id: &mut HashMap<String, Arc<Session>>, helpers: &HashMap<String, Arc<Session>>) {
    let mut next = 0;
    while let Some(parent) = workers.get(next).cloned() {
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

/// All of one worker: its view, each of its requests and, if asked for, its messages.
#[derive(Serialize)]
struct Detail {
    #[serde(flatten)]
    view: WorkerView,
    request_list: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    messages: Option<Value>,
}

/// One part of an answer, as the list of the messages of a worker shows it.
fn shown(part: &Part) -> String {
    match part {
        Part::ToolCall { name, arguments, .. } => format!("[tool {name}] {arguments}"),
        Part::Reasoning { text } => format!("[thinking] {text}"),
        Part::Text { text } => text.clone(),
    }
}

/// A session file: its project folder, the name of its own folder, and the file.
type SessionFile = (String, String, PathBuf);

struct Read {
    size: u64,
    time: Option<SystemTime>,
    session: Arc<Session>,
}

pub fn name_of(path: &str) -> String {
    Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or(path).to_string()
}

/// The home folder of the workers: SCRATCHCREW_WORKER_HOME, or `.scratchcrew` of the home folder. Workers keep
/// their sessions there, in the session format of crewhand, and read skills and instruction files.
pub fn worker_home() -> Option<PathBuf> {
    home_of(std::env::var_os("SCRATCHCREW_WORKER_HOME"), scratchcrew_base::paths::home().ok())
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
    /// A worker that lives and has no new record for this long is quiet. See [`quiet_after`].
    quiet: Duration,
    cache: Mutex<HashMap<PathBuf, Read>>,
}

impl Workers {
    pub fn new(events: Option<PathBuf>, sessions: PathBuf, since: Option<f64>, quiet: Duration) -> Workers {
        Workers { events, sessions, since, quiet, cache: Mutex::new(HashMap::new()) }
    }

    pub fn quiet(&self) -> Duration {
        self.quiet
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

    pub fn workers(&self) -> (Vec<Worker>, HashMap<String, Arc<Session>>) {
        let mut workers = from_events(self.events());
        let since = self.since.or_else(|| workers.iter().map(|w| w.start).reduce(f64::min)).unwrap_or(now() - 86400.0);
        let files = self.session_files(since - 60.0);
        let mut by_id = self.with_sessions(&mut workers, &files);
        let helpers = files.iter().filter(|(_, name, _)| !is_main(name)).filter_map(|(_, name, file)| Some((name.clone(), self.session(file)?))).collect();
        // The successors come first: a helper belongs to the worker that had the session at its start.
        workers.sort_by(|a, b| a.start.total_cmp(&b.start));
        name_successors(&mut workers);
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

    pub fn requests<'a>(worker: &Worker, session: Option<&'a Arc<Session>>) -> Vec<&'a Request> {
        let Some(session) = session else { return Vec::new() };
        // No request is open when another worker goes on in the session, so its answer tells whose it
        // is. Its start can be the time of an earlier step.
        let time = |r: &Request| if worker.successor.is_some() { r.done } else { r.sent };
        session.requests.iter().filter(|r| r.done >= worker.start - SLACK && worker.not_after(time(r))).collect()
    }

    /// The view of each worker at the time `at`. A wait needs the states of the nested workers, so a
    /// worker that waits gets its view again with the wait.
    pub fn views(workers: &[Worker], sessions: &HashMap<String, Arc<Session>>, at: f64, quiet: Duration) -> Vec<WorkerView> {
        let mut views: Vec<WorkerView> = workers.iter().map(|w| Self::view(w, sessions.get(&w.id), at, quiet, None)).collect();
        let waits: Vec<Option<Wait>> = views.iter().zip(workers).map(|(view, worker)| wait::of(view, worker.alive(), &views)).collect();
        for ((view, worker), wait) in views.iter_mut().zip(workers).zip(waits) {
            if wait.is_some() {
                *view = Self::view(worker, sessions.get(&worker.id), at, quiet, wait);
            }
        }
        views
    }

    fn view(worker: &Worker, session: Option<&Arc<Session>>, at: f64, quiet: Duration, wait: Option<Wait>) -> WorkerView {
        let requests = Self::requests(worker, session);
        let (mut count, mut input, mut output, mut cached) = (requests.len() as u64, 0, 0, 0);
        let (mut busy, mut split) = (0.0, Split::default());
        for r in &requests {
            (input, output, cached) = (input + r.input, output + r.output, cached + r.cached);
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
        let (state, end) = state::state_of(worker, session.map(Arc::as_ref), last.map(|r| r.done), at, wait.is_some(), quiet);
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
            compactions: requests.iter().filter(|r| r.compaction).count(),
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
            replay_note: worker.replay_note.clone(),
            last_tools: last.map(|r| r.tools.clone()).unwrap_or_default(),
            last_request: last.map(|r| r.done),
            successor: worker.successor.as_ref().map(|(_, id)| id.clone()),
        }
    }

    pub fn find(&self, id: &str, messages: bool) -> Option<(WorkerView, Value)> {
        let at = now();
        let (workers, sessions) = self.workers();
        let (i, worker) = workers.iter().enumerate().find(|(_, w)| w.id == id)?;
        let session = sessions.get(id);
        let said = if messages { session.map(|s| self.messages(s, worker)).unwrap_or(Value::Null) } else { Value::Null };
        Some((Self::views(&workers, &sessions, at, self.quiet).swap_remove(i), said))
    }

    pub fn detail(&self, id: &str, messages: bool) -> Option<Value> {
        let at = now();
        let (workers, sessions) = self.workers();
        let (i, worker) = workers.iter().enumerate().find(|(_, w)| w.id == id)?;
        let session = sessions.get(id);
        let view = Self::views(&workers, &sessions, at, self.quiet).swap_remove(i);
        let request_list: Vec<Value> = Self::requests(worker, session)
            .iter()
            .map(|r| {
                let time = (r.done - r.sent).max(0.0);
                json!({"sent": r.sent, "seconds": time, "model": r.model, "input": r.input, "output": r.output, "cached": r.cached,
                       "thinking": r.thinking.tokens, "thinking_estimated": r.thinking.estimated,
                       "output_per_second": if time > 0.0 { r.output as f64 / time } else { 0.0 }, "tools": r.tools})
            })
            .collect();
        let messages = messages.then(|| session.map(|s| self.messages(s, worker)).unwrap_or(Value::Null));
        serde_json::to_value(Detail { view, request_list, messages }).ok()
    }

    fn messages(&self, session: &Session, worker: &Worker) -> Value {
        let files = self.session_files(0.0);
        let Some((_, _, file)) = files.iter().find(|(_, name, _)| *name == session.id) else { return Value::Null };
        let Ok(text) = read_session_file(file) else { return Value::Null };
        let mut list = Vec::new();
        for line in text.lines() {
            let Ok(line) = serde_json::from_str::<crewhand_protocol::session::Line>(line) else { continue };
            let time = seconds(line.time);
            if time < worker.start - SLACK || !worker.not_after(time) {
                continue;
            }
            let (who, body) = match line.record {
                Record::UserMessage(user) => ("user", text_of(&user.content)),
                Record::AssistantMessage(answer) => ("assistant", answer.message.content.iter().filter_map(|part| part.0.as_ref()).map(shown).collect::<Vec<_>>().join("\n")),
                Record::ToolResult(result) => ("tool", text_of(&result.message.content)),
                Record::SystemMessage(_)
                | Record::TurnStart { .. }
                | Record::TurnEnd { .. }
                | Record::StepStart { .. }
                | Record::StepEnd { .. }
                | Record::RequestHeader { .. }
                | Record::RequestContext(_)
                | Record::ToolCall(_)
                | Record::CompactionPrune(_)
                | Record::CompactionStart(_)
                | Record::CompactionEnd(_)
                | Record::CompactionSummary(_)
                | Record::TodoWrite { .. }
                | Record::AgentCwd { .. }
                | Record::SubagentCatalog(_) => continue,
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
    use scratchcrew_testing::Folder;

    #[test]
    fn a_worker_without_an_end_runs_only_while_its_delegate_runs() {
        let dir = Folder::new("scratchcrew-workers");
        let log = dir.join("events.jsonl");
        let me = std::process::id();
        let ticks = procs::start_ticks(me);
        for (id, pid, ticks) in [("alive", Some(me), ticks), ("reused", Some(me), ticks.map(|t| t + 1)), ("old", Some(me), None)] {
            let start = events::Start { id: id.into(), pid, ticks, role: "coder".into(), ..events::Start::default() };
            events::append(&log, Event::Start(Box::new(start))).unwrap();
        }
        let reader = Workers::new(Some(log), dir.join("sessions"), Some(0.0), state::QUIET);
        let (workers, _) = reader.workers();
        let state = |id: &str| Workers::view(workers.iter().find(|w| w.id == id).unwrap(), None, now(), state::QUIET, None).state;
        assert_eq!(state("alive"), WorkerState::Running);
        assert_eq!(state("reused"), WorkerState::Lost, "another process has the pid");
        assert_eq!(state("old"), WorkerState::Running, "an event without ticks cannot tell");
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
        let folder = Folder::new("scratchcrew-sessions");
        let tree = folder.join("coder-abc123");
        std::fs::create_dir_all(&tree).unwrap();
        let real = tree.canonicalize().unwrap();
        let folder = sessions_of(&tree.join("../coder-abc123")).unwrap();
        let name = format!("--{}--", real.to_string_lossy().trim_start_matches('/').replace('/', "-"));
        assert_eq!(folder.file_name().unwrap().to_string_lossy(), name);
        assert!(name.ends_with("-coder-abc123--") && !name.contains('/'));
        std::fs::remove_dir_all(tree.parent().unwrap()).unwrap();
    }

    fn agent(created: f64, started: &[(&str, f64, &str)], in_turn: bool, failed: bool) -> Arc<Session> {
        let helpers = started.iter().map(|(child, time, tool)| Started { child: child.to_string(), time: *time, tool: tool.to_string() }).collect();
        Arc::new(Session { created, last: created + 5.0, helpers, in_turn, failed, ..Session::default() })
    }

    fn worker(id: &str, start: f64, end: Option<f64>) -> Worker {
        Worker { id: id.into(), start, end, ..Worker::default() }
    }

    #[test]
    fn a_lost_worker_leaves_the_later_requests_of_its_session_to_the_worker_that_goes_on_in_it() {
        let request = |sent: f64| Request { sent, done: sent + 10.0, output: 100, ..Request::default() };
        let session = Arc::new(Session {
            id: "session-1".into(),
            last: 9_000.0,
            requests: vec![request(1_100.0), request(1_200.0), request(5_000.0), request(8_990.0)],
            ..Session::default()
        });
        let worker =
            |id: &str, start: f64, end: Option<f64>, session: &str| Worker { id: id.into(), start, end, session: Some(session.into()), life: Life::Gone, ..Worker::default() };
        // w-1 was lost at a stop of the run, w-2 went on in its session, and w-3 has another session.
        let mut workers = vec![worker("w-1", 1_000.0, None, "session-1"), worker("w-3", 1_050.0, None, "session-3"), worker("w-2", 4_000.0, None, "session-1")];
        name_successors(&mut workers);
        let successors: Vec<Option<&str>> = workers.iter().map(|w| w.successor.as_ref().map(|(_, id)| id.as_str())).collect();
        assert_eq!(successors, [Some("w-2"), None, None]);
        assert_eq!(workers[0].successor.as_ref().map(|(start, _)| *start), Some(4_000.0));
        let sessions: HashMap<String, Arc<Session>> = [("w-1", &session), ("w-2", &session)].into_iter().map(|(id, s)| (id.to_string(), s.clone())).collect();
        let views = Workers::views(&workers, &sessions, 9_000.0, Duration::from_secs(600));
        let (lost, later) = (&views[0], &views[2]);
        assert_eq!((lost.requests, lost.output, lost.last_request), (2, 200, Some(1_210.0)), "only its own requests");
        assert_eq!((&lost.state, lost.seconds, lost.successor.as_deref()), (&WorkerState::Lost, 210.0, Some("w-2")), "it lived until its last answer");
        assert_eq!((later.requests, later.output, later.last_request), (2, 200, Some(9_000.0)));
        // A request whose step started before the stop, and whose answer came to the later worker, is of that worker.
        let late = Arc::new(Session { requests: vec![Request { sent: 1_200.0, done: 4_100.0, ..Request::default() }], ..Session::default() });
        assert_eq!((Workers::requests(&workers[0], Some(&late)).len(), Workers::requests(&workers[2], Some(&late)).len()), (0, 1));
        // The helpers of the session after that start are below the later worker, and so is a third worker.
        let started = |child: &str, time: f64| Started { child: child.into(), time, tool: "start_scout".into() };
        let with_helpers = Arc::new(Session { helpers: vec![started("a", 1_150.0), started("b", 5_000.0)], ..Session::default() });
        let mut by_id: HashMap<String, Arc<Session>> = [("w-1", &with_helpers), ("w-2", &with_helpers)].into_iter().map(|(id, s)| (id.to_string(), s.clone())).collect();
        let mut chain = vec![workers[0].clone(), workers[2].clone(), worker("w-4", 7_000.0, None, "session-1")];
        name_successors(&mut chain);
        assert_eq!(chain.iter().map(|w| w.successor.as_ref().map(|(start, _)| *start)).collect::<Vec<_>>(), [Some(4_000.0), Some(7_000.0), None]);
        add_helpers(&mut chain, &mut by_id, &HashMap::new());
        let parents: Vec<(&str, Option<&str>)> = chain.iter().filter(|w| w.helper).map(|w| (w.id.as_str(), w.parent.as_deref())).collect();
        assert_eq!(parents, [("h-a", Some("w-1")), ("h-b", Some("w-2"))]);
        assert!(!chain[0].alive() && !Worker { life: Life::Unknown, ..chain[0].clone() }.alive(), "a worker that gave its session away does not run");
        // A worker with an end keeps its own bound, and a worker that is alone in its session keeps each request.
        let mut ended = vec![worker("w-1", 1_000.0, Some(1_300.0), "session-1"), worker("w-2", 4_000.0, None, "session-1")];
        name_successors(&mut ended);
        assert!(ended.iter().all(|w| w.successor.is_none()), "an end is the bound of a worker that has one");
        let mut alone = vec![worker("w-1", 1_000.0, None, "session-1")];
        name_successors(&mut alone);
        assert_eq!(Workers::requests(&alone[0], Some(&session)).len(), 4);
    }

    #[test]
    fn the_reader_gives_a_resumed_session_to_the_worker_that_went_on_in_it() {
        let dir = Folder::new("scratchcrew-workers-resumed");
        let folder = dir.join("sessions/--w--/session-1");
        std::fs::create_dir_all(&folder).unwrap();
        let user = |time: u64, text: &str| format!(r#"{{"seq":1,"type":"user/message","time":{time},"data":{{"role":"user","content":[{{"type":"text","text":"{text}"}}]}}}}"#);
        let answer = |time: u64, output: u64| {
            format!(
                r#"{{"seq":1,"type":"step/start","time":{},"data":{{"turn":1,"step":1}}}}
{{"seq":1,"type":"assistant/message","time":{time},"data":{{"usage":{{"inputTokens":5,"outputTokens":{output}}},"message":{{"content":[{{"type":"text","text":"answer {output}"}}]}}}}}}"#,
                time - 1000
            )
        };
        let lines = [
            r#"{"type":"session","version":4,"id":"session-1","createdAt":1000000,"cwd":"/w/coder-AbC121","isSeeded":false,"delegationDepth":0,"labels":{"role":"coder"}}"#
                .to_string(),
            user(1_000_500, "the mark-of-w-1 and the task"),
            answer(1_002_000, 100),
            user(2_000_500, "go on with the task"),
            answer(2_002_000, 40),
        ];
        std::fs::write(folder.join("session.v4.jsonl"), lines.join("\n")).unwrap();
        // The first worker is found by its mark. The second one names the session at its start.
        let events = [
            r#"{"time":1000,"event":"start","id":"w-1","role":"coder","model":"m","mark":"mark-of-w-1"}"#,
            r#"{"time":2000,"event":"start","id":"w-2","role":"coder","model":"m","session":"session-1"}"#,
        ];
        std::fs::write(dir.join("events.jsonl"), events.join("\n") + "\n").unwrap();
        let reader = Workers::new(Some(dir.join("events.jsonl")), dir.join("sessions"), Some(0.0), state::QUIET);
        let (workers, sessions) = reader.workers();
        let views = Workers::views(&workers, &sessions, 2_100.0, state::QUIET);
        let (lost, later) = (&views[0], &views[1]);
        assert_eq!((lost.id.as_str(), &lost.state, lost.successor.as_deref()), ("w-1", &WorkerState::Lost, Some("w-2")));
        assert_eq!((lost.requests, lost.output, lost.last_request), (1, 100, Some(1_002.0)));
        assert_eq!((later.id.as_str(), &later.state, later.successor.as_deref()), ("w-2", &WorkerState::Running, None));
        assert_eq!((later.requests, later.output, later.last_request), (1, 40, Some(2_002.0)));
        let messages = |id: &str| reader.find(id, true).unwrap().1.to_string();
        assert!(messages("w-1").contains("answer 100") && !messages("w-1").contains("go on") && !messages("w-1").contains("answer 40"), "{}", messages("w-1"));
        assert!(messages("w-2").contains("go on") && messages("w-2").contains("answer 40") && !messages("w-2").contains("answer 100"), "{}", messages("w-2"));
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
        let gone = Worker { life: Life::Gone, ..worker("w-1", 50.0, None) };
        let silent = 105.0 + state::QUIET.as_secs_f64() + 10.0;
        // The session had its last record at 105.
        let cases = [
            ("an open turn below a parent that runs", &runs, true, false, 110.0, WorkerState::Running),
            ("an open turn below a parent that ended", &ended, true, false, 310.0, WorkerState::Lost),
            ("an open turn below a parent whose process is gone", &gone, true, false, 110.0, WorkerState::Lost),
            ("a turn that ended, while the parent still runs", &runs, false, false, 110.0, WorkerState::Done),
            ("a turn that ended with an error", &runs, false, true, 110.0, WorkerState::Failed),
            ("a turn that ended below a parent that ended", &ended, false, false, 310.0, WorkerState::Done),
            ("an open turn without a record for long, below a parent that runs", &runs, true, false, silent, WorkerState::Quiet { doing: Doing::default() }),
        ];
        for (name, parent, in_turn, failed, at, state) in cases {
            let session = agent(100.0, &[], in_turn, failed);
            let view = Workers::view(&helper(&started, parent, Some(&session)), Some(&session), at, state::QUIET, None);
            assert_eq!((view.state, view.start, view.helper), (state, 100.0, true), "{name}");
        }
        // Without a session file the start is the time in the session of the parent.
        let view = Workers::view(&helper(&started, &runs, None), None, 110.0, state::QUIET, None);
        assert_eq!((view.state, view.start, view.requests), (WorkerState::Running, 100.0, 0));
    }
}
