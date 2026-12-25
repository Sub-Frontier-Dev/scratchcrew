//! The dashboard: one web page about the workers of a run. The state of the workers comes from
//! `workers.rs`, and this module adds the totals, the helpers below each worker, the plan, the
//! orchestrator and the models.
//! It changes nothing. See docs/monitoring.md.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crewhand_protocol::Lenient;
use scratchcrew_base::thinking::{Lengths, Split, Thinking};
use scratchcrew_worker::workers::{INDEX_COUNTS, Worker, WorkerState, WorkerView, Workers, name_of, now};
use tokio_util::sync::CancellationToken;

use scratchcrew_plan::plan::parse_plan;
use scratchcrew_run::folder::RunFolder;
use scratchcrew_run::state::RunState;

const PAGE: &str = include_str!("dash.html");
/// The window for the tokens per second of the whole run.
const RECENT: f64 = 30.0;
pub struct Sources {
    pub events: Option<PathBuf>,
    pub sessions: PathBuf,
    pub scheduler: Option<String>,
    pub orchestrator: Option<PathBuf>,
    pub since: Option<f64>,
    pub web_cache: Option<PathBuf>,
    /// See [`scratchcrew_worker::workers::quiet_after`].
    pub quiet: Duration,
}

/// One line of the session file of the orchestrator's own assistant, as far as the dashboard reads
/// it. Another program owns the format, so each field may be missing or have another shape.
#[derive(Deserialize)]
struct OwnRecord {
    #[serde(default, rename = "type")]
    kind: Lenient<String>,
    #[serde(default)]
    message: Lenient<OwnMessage>,
}

#[derive(Default, Deserialize)]
struct OwnMessage {
    #[serde(default)]
    id: Lenient<String>,
    #[serde(default)]
    content: Value,
    #[serde(default)]
    usage: Lenient<OwnUsage>,
}

#[derive(Default, Deserialize)]
struct OwnUsage {
    #[serde(default)]
    input_tokens: Lenient<u64>,
    #[serde(default)]
    cache_read_input_tokens: Lenient<u64>,
    #[serde(default)]
    cache_creation_input_tokens: Lenient<u64>,
    #[serde(default)]
    output_tokens: Lenient<u64>,
}

pub struct Dash {
    sources: Sources,
    workers: Workers,
    client: reqwest::Client,
}

impl Dash {
    pub fn new(sources: Sources) -> Arc<Dash> {
        let workers = Workers::new(sources.events.clone(), sources.sessions.clone(), sources.since, sources.quiet);
        Arc::new(Dash { sources, workers, client: reqwest::Client::new() })
    }

    pub fn snapshot(&self) -> Value {
        let at = now();
        let (workers, sessions) = self.workers.workers();
        let views = Workers::views(&workers, &sessions, at, self.workers.quiet());
        // A helper works inside the time of its parent, so only the other workers count as running.
        let (peak, series) = at_once(views.iter().filter(|w| !w.helper));
        let (helpers, below) = Helpers::of(&views);
        let mut by_role: Map<String, Value> = Map::new();
        let mut by_model: Map<String, Value> = Map::new();
        let mut zero =
            json!({"workers": 0, "requests": 0, "compactions": 0, "input": 0, "output": 0, "cached": 0, "thinking": 0, "thinking_estimated": 0, "output_split": 0, "seconds": 0.0});
        if let Value::Object(counts) = &mut zero {
            counts.extend(INDEX_COUNTS.iter().map(|key| (key.to_string(), json!(0))));
        }
        let (mut recent, mut total) = (0u64, zero.clone());
        for (w, worker) in views.iter().zip(&workers) {
            for (map, key) in [(&mut by_role, &w.role), (&mut by_model, &w.model)] {
                let entry = map.entry(key.clone()).or_insert_with(|| zero.clone());
                add(entry, w);
            }
            add(&mut total, w);
            if let Some(session) = sessions.get(&worker.id) {
                recent += Workers::requests(worker, Some(session)).iter().filter(|r| at - r.done <= RECENT).map(|r| r.output).sum::<u64>();
            }
        }
        let start = views.iter().map(|w| w.start).reduce(f64::min);
        let end = views.iter().map(|w| w.start + w.seconds).reduce(f64::max);
        let (running, quiet, waiting) = counts(&views);
        let plan = Self::plan(&workers, &views);
        let mut list: Vec<Value> = views.iter().filter_map(|w| serde_json::to_value(w).ok()).collect();
        for (w, view) in list.iter_mut().zip(&views) {
            w["helpers"] = json!(below.get(&view.id));
        }
        let web_cache = self.web_cache(&mut list);
        json!({
            "now": at,
            "start": start,
            "end": end,
            "running": running,
            "quiet": quiet,
            "waiting": waiting,
            "peak": peak,
            "output_per_second": recent as f64 / RECENT,
            "total": total,
            "helpers": helpers,
            "by_role": by_role,
            "by_model": by_model,
            "series": series,
            "workers": list,
            "orchestrator": self.orchestrator(),
            "plan": plan,
            "web_cache": web_cache,
        })
    }

    fn web_cache(&self, list: &mut [Value]) -> Value {
        let Some(counts) = self.sources.web_cache.as_deref().and_then(scratchcrew_webcache::webcache::stats::read) else { return Value::Null };
        let mut run = scratchcrew_webcache::webcache::stats::Counts::default();
        for w in list.iter_mut() {
            let Some(mine) = w["id"].as_str().and_then(|id| counts.workers.get(id)) else { continue };
            let c = mine.counts;
            (run.hits, run.misses, run.passed, run.stored) = (run.hits + c.hits, run.misses + c.misses, run.passed + c.passed, run.stored + c.stored);
            (run.hit_bytes, run.miss_bytes) = (run.hit_bytes + c.hit_bytes, run.miss_bytes + c.miss_bytes);
            w["web"] = json!(c);
        }
        json!({"run": run, "all": counts.total, "entries": counts.entries, "bytes": counts.bytes, "updated": counts.updated})
    }

    /// The tasks of the newest plan that workers got a task of, with their links and states. The
    /// state of a task is the one that `scratchcrew run` keeps for it. A plan without a run of `scratchcrew run`
    /// gets a state from its last worker.
    fn plan(workers: &[Worker], list: &[WorkerView]) -> Value {
        let Some(file) = workers.iter().rev().find(|w| w.task_no.is_some()).and_then(|w| w.plan.clone()) else { return Value::Null };
        let Ok(text) = std::fs::read_to_string(&file) else { return Value::Null };
        let tasks = parse_plan(&text);
        let run = RunState::load(&RunFolder::of(std::path::Path::new(&file)).state()).ok();
        let mut out = Vec::new();
        for task in tasks {
            let mine: Vec<&WorkerView> = list
                .iter()
                .zip(workers)
                .filter(|(_, w)| w.task_no == Some(task.number) && w.plan.as_deref() == Some(file.as_str()) && !w.role.contains("review"))
                .map(|(v, _)| v)
                .collect();
            let guessed = match mine.last() {
                None => "waiting",
                Some(w) if w.state.lives() => "running",
                Some(w) if w.state == WorkerState::Done && w.report.as_deref().unwrap_or("done").contains("done") => "done",
                Some(w) if w.state == WorkerState::Done => "blocked",
                Some(_) => "failed",
            };
            let state = match &run {
                Some(run) => run.tasks.get(&task.number).map_or_else(|| "waiting".to_string(), |t| t.state.name()),
                None => guessed.to_string(),
            };
            out.push(json!({"number": task.number, "title": task.title, "role": task.role, "depends": task.depends, "joins": task.joins,
                            "state": state, "workers": mine.iter().map(|w| w.id.clone()).collect::<Vec<_>>(),
                            "seconds": mine.iter().map(|w| w.seconds).sum::<f64>()}));
        }
        json!({"file": name_of(&file), "tasks": out})
    }

    fn orchestrator(&self) -> Value {
        let Some(path) = &self.sources.orchestrator else { return Value::Null };
        let Ok(text) = std::fs::read_to_string(path) else { return Value::Null };
        let (mut turns, mut input, mut cached, mut written) = (0u64, 0u64, 0u64, 0u64);
        // The blocks of one answer come in several lines with the same id and the same usage. The
        // lengths of all its lines count for the estimate of its thinking.
        let mut answers: Vec<(u64, Lengths)> = Vec::new();
        let mut by_id: HashMap<String, usize> = HashMap::new();
        for line in text.lines() {
            let Ok(record) = serde_json::from_str::<OwnRecord>(line) else { continue };
            if record.kind.0.as_deref() != Some("assistant") {
                continue;
            }
            let message = record.message.0.unwrap_or_default();
            let id = message.id.0.unwrap_or_default();
            let lengths = Lengths::of_claude(&message.content);
            if !id.is_empty()
                && let Some(answer) = by_id.get(&id).and_then(|&at| answers.get_mut(at))
            {
                answer.1 = answer.1.plus(lengths);
                continue;
            }
            let usage = message.usage.0.unwrap_or_default();
            turns += 1;
            input += usage.input_tokens.0.unwrap_or(0);
            cached += usage.cache_read_input_tokens.0.unwrap_or(0);
            written += usage.cache_creation_input_tokens.0.unwrap_or(0);
            by_id.insert(id, answers.len());
            answers.push((usage.output_tokens.0.unwrap_or(0), lengths));
        }
        let mut split = Split::default();
        for (output, lengths) in &answers {
            split.add(*output, Thinking::estimate(*output, *lengths));
        }
        json!({"turns": turns, "input": input, "output": split.output_split, "cached": cached, "cache_written": written,
               "thinking": split.thinking, "thinking_estimated": split.thinking_estimated, "output_split": split.output_split})
    }

    pub fn detail(&self, id: &str, messages: bool) -> Option<Value> {
        self.workers.detail(id, messages)
    }

    async fn models(&self) -> Value {
        let Some(address) = &self.sources.scheduler else { return Value::Null };
        let url = format!("{}/status", address.trim_end_matches('/').trim_end_matches("/v1"));
        match self.client.get(&url).timeout(Duration::from_secs(3)).send().await {
            Ok(answer) => answer.json::<Value>().await.unwrap_or(Value::Null),
            Err(error) => json!({"error": error.to_string()}),
        }
    }
}

/// The workers that run at each moment, as steps of time and count, and the highest count: +1 at
/// each start and -1 at each end.
fn at_once<'a>(views: impl Iterator<Item = &'a WorkerView>) -> (i64, Vec<Value>) {
    let mut steps: Vec<(f64, i64)> = Vec::new();
    for w in views {
        steps.push((w.start, 1));
        steps.push((w.start + w.seconds, -1));
    }
    steps.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let (mut running, mut peak, mut series) = (0i64, 0i64, Vec::new());
    for (time, change) in steps {
        running += change;
        peak = peak.max(running);
        series.push(json!([time, running]));
    }
    (peak, series)
}

/// The workers that run now, the quiet ones among them, and the ones that wait. A helper works inside
/// the time of its parent, so it does not count.
fn counts(views: &[WorkerView]) -> (usize, usize, usize) {
    let (mut running, mut quiet, mut waiting) = (0, 0, 0);
    for view in views.iter().filter(|w| !w.helper) {
        match &view.state {
            WorkerState::Running => running += 1,
            WorkerState::Quiet { .. } => (running, quiet) = (running + 1, quiet + 1),
            WorkerState::Waiting => waiting += 1,
            WorkerState::Lost | WorkerState::Done | WorkerState::Failed => {}
        }
    }
    (running, quiet, waiting)
}

/// The helpers of the run, or the ones below one worker at any depth: how many, on which roles and
/// models, and their requests and tokens. The totals of the run hold these numbers too. The numbers
/// of the worker above do not.
#[derive(Default, Serialize)]
struct Helpers {
    count: u64,
    running: u64,
    requests: u64,
    input: u64,
    output: u64,
    cached: u64,
    by: Vec<Group>,
}

#[derive(Serialize)]
struct Group {
    role: String,
    model: String,
    count: u64,
    output: u64,
}

impl Helpers {
    /// The helpers of the whole run, and the ones below each worker by the id of that worker.
    fn of(views: &[WorkerView]) -> (Helpers, HashMap<String, Helpers>) {
        let parents: HashMap<&str, &str> = views.iter().filter(|w| w.helper).filter_map(|w| Some((w.id.as_str(), w.parent.as_deref()?))).collect();
        let (mut all, mut below) = (Helpers::default(), HashMap::<String, Helpers>::new());
        for helper in views.iter().filter(|w| w.helper) {
            all.add(helper);
            // The list of the workers holds a parent before its helpers, so this walk ends.
            let mut above = helper.parent.as_deref();
            while let Some(id) = above {
                below.entry(id.to_string()).or_default().add(helper);
                above = parents.get(id).copied();
            }
        }
        for helpers in below.values_mut().chain([&mut all]) {
            helpers.by.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| (&a.role, &a.model).cmp(&(&b.role, &b.model))));
        }
        (all, below)
    }

    fn add(&mut self, helper: &WorkerView) {
        self.count += 1;
        self.running += u64::from(helper.state.lives());
        self.requests += helper.requests;
        self.input += helper.input;
        self.output += helper.output;
        self.cached += helper.cached;
        match self.by.iter_mut().find(|g| g.role == helper.role && g.model == helper.model) {
            Some(group) => (group.count, group.output) = (group.count + 1, group.output + helper.output),
            None => self.by.push(Group { role: helper.role.clone(), model: helper.model.clone(), count: 1, output: helper.output }),
        }
    }
}

fn add(entry: &mut Value, worker: &WorkerView) {
    let mut plus = |key: &str, n: u64| entry[key] = json!(entry[key].as_u64().unwrap_or(0) + n);
    plus("workers", 1);
    for (key, n) in [
        ("requests", worker.requests),
        ("compactions", worker.compactions as u64),
        ("input", worker.input),
        ("output", worker.output),
        ("cached", worker.cached),
        ("thinking", worker.split.thinking),
        ("thinking_estimated", worker.split.thinking_estimated),
        ("output_split", worker.split.output_split),
    ] {
        plus(key, n);
    }
    for key in INDEX_COUNTS {
        plus(key, worker.index.as_ref().and_then(|i| i[key].as_u64()).unwrap_or(0));
    }
    entry["seconds"] = json!(entry["seconds"].as_f64().unwrap_or(0.0) + worker.seconds);
}

#[derive(Deserialize)]
struct DetailQuery {
    messages: Option<u8>,
}

async fn page() -> Response {
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], PAGE).into_response()
}

async fn snapshot(State(dash): State<Arc<Dash>>) -> Response {
    match tokio::task::spawn_blocking(move || dash.snapshot()).await {
        Ok(value) => Json(value).into_response(),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}

async fn detail(State(dash): State<Arc<Dash>>, UrlPath(id): UrlPath<String>, Query(query): Query<DetailQuery>) -> Response {
    let messages = query.messages.unwrap_or(0) != 0;
    match tokio::task::spawn_blocking(move || dash.detail(&id, messages)).await {
        Ok(Some(value)) => Json(value).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, "no such worker").into_response(),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}

async fn models(State(dash): State<Arc<Dash>>) -> Json<Value> {
    Json(dash.models().await)
}

pub fn router(dash: Arc<Dash>) -> Router {
    Router::new()
        .route("/", get(page))
        .route("/favicon.ico", get(|| async { StatusCode::NO_CONTENT }))
        .route("/api/run", get(snapshot))
        .route("/api/workers/{id}", get(detail))
        .route("/api/models", get(models))
        .with_state(dash)
}

pub async fn serve(dash: Arc<Dash>, listener: tokio::net::TcpListener, cancel: CancellationToken) -> Result<()> {
    axum::serve(listener, router(dash)).with_graceful_shutdown(cancel.cancelled_owned()).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_of_the_own_session_reads_as_far_as_it_has_the_form_that_the_dashboard_knows() {
        // A line as the assistant of the orchestrator writes it, with fields that the dashboard does not read.
        let line = r#"{"parentUuid":"p","type":"assistant","timestamp":"2026-01-01T00:00:00Z","message":{"id":"msg_1","model":"m","role":"assistant","content":[{"type":"thinking","thinking":"hm"},{"type":"text","text":"ok"}],"usage":{"input_tokens":3,"cache_creation_input_tokens":5,"cache_read_input_tokens":7,"output_tokens":11,"service_tier":"standard"}}}"#;
        let record: OwnRecord = serde_json::from_str(line).unwrap();
        let message = record.message.0.unwrap();
        let usage = message.usage.0.unwrap();
        assert_eq!((record.kind.0.as_deref(), message.id.0.as_deref()), (Some("assistant"), Some("msg_1")));
        assert_eq!((usage.input_tokens.0, usage.cache_creation_input_tokens.0, usage.cache_read_input_tokens.0, usage.output_tokens.0), (Some(3), Some(5), Some(7), Some(11)));
        assert_eq!(Lengths::of_claude(&message.content), Lengths { reasoning: 2, other: 2 });
        // A field of another shape loses only itself, and a line of another kind has no message to read.
        let odd: OwnRecord = serde_json::from_str(r#"{"type":"assistant","message":{"id":7,"usage":{"input_tokens":"many","output_tokens":2}}}"#).unwrap();
        let message = odd.message.0.unwrap();
        assert_eq!((message.id.0, message.usage.0.unwrap().output_tokens.0), (None, Some(2)));
        let other: OwnRecord = serde_json::from_str(r#"{"type":"user","message":"plain text"}"#).unwrap();
        assert!(other.kind.0.as_deref() == Some("user") && other.message.0.is_none());
        assert!(serde_json::from_str::<OwnRecord>("{}").unwrap().kind.0.is_none());
    }
    use scratchcrew_run::state::State;
    use scratchcrew_worker::workers::QUIET;

    #[test]
    fn a_task_of_the_plan_shows_the_state_that_scratchcrew_run_gave_it() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-dash-plan-{}", std::process::id()));
        #[expect(clippy::let_underscore_must_use, reason = "the folder is only there after a test that broke")]
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("plan.run")).unwrap();
        let plan = dir.join("plan.md");
        let section = |n: u64, depends: &str| format!("## Task {n}: Part {n}\n\nRole: coder.\nGoal: g.\nDepends on: {depends}\n\n");
        std::fs::write(&plan, format!("# Plan\n\n{}{}{}{}", section(1, "none"), section(2, "1"), section(3, "1"), section(4, "1"))).unwrap();
        // The workers of tasks 1 to 3 ended well. The run merged 1, sent 2 back for a fix after its
        // review, and still reviews 3. Task 4 had no worker yet.
        let mut events = String::new();
        for n in 1..=3 {
            events
                .push_str(&format!("{{\"time\":1000,\"event\":\"start\",\"id\":\"w-{n}\",\"role\":\"coder\",\"model\":\"m\",\"task_no\":{n},\"plan\":\"{}\"}}\n", plan.display()));
            events.push_str(&format!("{{\"time\":1003,\"event\":\"end\",\"id\":\"w-{n}\",\"status\":0,\"report\":\"done\"}}\n"));
        }
        std::fs::write(dir.join("events.jsonl"), events).unwrap();
        let mut state = scratchcrew_run::state::RunState::default();
        for (n, task_state) in [(1, State::Merged), (2, State::Fix), (3, State::Reviewing)] {
            state.tasks.insert(n, scratchcrew_run::state::Task { state: task_state, ..scratchcrew_run::state::Task::new("coder") });
        }
        state.save(&scratchcrew_run::folder::RunFolder::of(&plan).state()).unwrap();
        let dash = Dash::new(Sources {
            events: Some(dir.join("events.jsonl")),
            sessions: dir.join("sessions"),
            scheduler: None,
            orchestrator: None,
            since: Some(0.0),
            web_cache: None,
            quiet: QUIET,
        });
        let run = dash.snapshot();
        let shown: Vec<(u64, String)> =
            run["plan"]["tasks"].as_array().unwrap().iter().map(|t| (t["number"].as_u64().unwrap(), t["state"].as_str().unwrap().to_string())).collect();
        // Without the state of the run, the plan guesses from the workers.
        std::fs::remove_file(scratchcrew_run::folder::RunFolder::of(&plan).state()).unwrap();
        let guessed = dash.snapshot()["plan"]["tasks"][1]["state"].clone();
        #[expect(clippy::let_underscore_must_use, reason = "a folder that stays behind does not change the result of the test")]
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(shown, [(1, "merged".into()), (2, "fix".into()), (3, "reviewing".into()), (4, "waiting".into())]);
        assert_eq!(guessed, "done");
    }

    #[test]
    fn totals_by_role_count_each_role_on_its_own() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-dash-test-{}", std::process::id()));
        #[expect(clippy::let_underscore_must_use, reason = "the folder is only there after a test that broke")]
        let _ = std::fs::remove_dir_all(&dir);
        let mut events = String::new();
        for (n, role, output) in [(1, "coder", 100), (2, "senior", 40), (3, "coder", 10)] {
            let folder = dir.join("sessions").join(format!("--w{n}--")).join(format!("session-{n}"));
            std::fs::create_dir_all(&folder).unwrap();
            let lines = [
                format!(
                    r#"{{"type":"session","version":4,"id":"session-{n}","createdAt":1000000,"cwd":"/w/{role}-AbC12{n}","isSeeded":false,"delegationDepth":0,"labels":{{"role":"{role}"}}}}"#
                ),
                r#"{"seq":1,"type":"step/start","time":1001000,"data":{"turn":1,"step":1}}"#.to_string(),
                format!(r#"{{"seq":1,"type":"assistant/message","time":1002000,"data":{{"usage":{{"inputTokens":5,"outputTokens":{output}}},"message":{{"content":[]}}}}}}"#),
            ];
            std::fs::write(folder.join("session.v4.jsonl"), lines.join("\n")).unwrap();
            events.push_str(&format!(r#"{{"time":1000,"event":"start","id":"w-{n}","role":"{role}","model":"m"}}"#));
            events.push('\n');
            let counts = if n == 1 { r#","index_lookups":5,"hand_reads":2,"index_notes":3,"notes_followed":2,"notes_ignored":1"# } else { "" };
            events.push_str(&format!(r#"{{"time":1003,"event":"end","id":"w-{n}","status":0,"session":"session-{n}"{counts}}}"#));
            events.push('\n');
        }
        std::fs::write(dir.join("events.jsonl"), events).unwrap();
        let dash = Dash::new(Sources {
            events: Some(dir.join("events.jsonl")),
            sessions: dir.join("sessions"),
            scheduler: None,
            orchestrator: None,
            since: Some(0.0),
            web_cache: Some(dir.join("web-cache.json")),
            quiet: QUIET,
        });
        std::fs::write(dir.join("web-cache.json"), r#"{"total":{"hits":9},"workers":{"w-1":{"hits":2,"misses":1,"hit_bytes":10},"w-x":{"hits":7}},"entries":3}"#).unwrap();
        let run = dash.snapshot();
        #[expect(clippy::let_underscore_must_use, reason = "a folder that stays behind does not change the result of the test")]
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(run["by_role"]["coder"]["workers"], 2);
        assert_eq!(run["by_role"]["coder"]["output"], 110);
        assert_eq!(run["by_role"]["senior"]["workers"], 1);
        assert_eq!(run["by_role"]["senior"]["output"], 40);
        assert_eq!(run["total"]["output"], 150);
        assert_eq!(run["web_cache"]["run"]["hits"], 2);
        assert_eq!(run["web_cache"]["all"]["hits"], 9);
        assert_eq!(run["web_cache"]["entries"], 3);
        let first = run["workers"].as_array().unwrap().iter().find(|w| w["id"] == "w-1").unwrap();
        assert_eq!(first["index"]["hand_reads"], 2);
        assert!(run["workers"].as_array().unwrap().iter().find(|w| w["id"] == "w-2").unwrap()["index"].is_null());
        assert_eq!((&run["by_role"]["coder"]["index_lookups"], &run["total"]["notes_followed"]), (&json!(5), &json!(2)));
        assert_eq!(run["workers"][0]["web"]["hit_bytes"], 10);
    }

    #[test]
    fn a_worker_that_waits_for_its_review_does_not_count_as_running_and_a_quiet_one_does() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-dash-wait-{}", scratchcrew_base::paths::random_hex(4)));
        // The session of w-3 ends in a call of a build that has no result yet.
        let quiet = dir.join("sessions/--w3--/session-3");
        std::fs::create_dir_all(&quiet).unwrap();
        let lines = [
            r#"{"type":"session","version":4,"id":"session-3","createdAt":1000000,"cwd":"/w/coder-AbC123","isSeeded":false,"delegationDepth":0,"labels":{"role":"coder"}}"#,
            r#"{"seq":1,"type":"tool/call","time":1001000,"data":{"turn":1,"step":1,"callId":"c1","name":"bash","arguments":"{\"command\": \"make test\"}"}}"#,
        ];
        std::fs::write(quiet.join("session.v4.jsonl"), lines.join("\n")).unwrap();
        let events = [
            r#"{"time":1000,"event":"start","id":"w-1","role":"coder","model":"m"}"#,
            r#"{"time":1100,"event":"start","id":"w-2","role":"task-reviewer","model":"m","parent":"w-1"}"#,
            r#"{"time":1000,"event":"start","id":"w-3","role":"coder","model":"m","session":"session-3"}"#,
        ];
        std::fs::write(dir.join("events.jsonl"), events.join("\n") + "\n").unwrap();
        let sources = Sources {
            events: Some(dir.join("events.jsonl")),
            sessions: dir.join("sessions"),
            scheduler: None,
            orchestrator: None,
            since: Some(0.0),
            web_cache: None,
            quiet: QUIET,
        };
        let run = Dash::new(sources).snapshot();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!((&run["running"], &run["quiet"], &run["waiting"]), (&json!(2), &json!(1), &json!(1)));
        let worker = |id: &str| run["workers"].as_array().unwrap().iter().find(|w| w["id"] == id).unwrap().clone();
        let (coder, reviewer, quiet) = (worker("w-1"), worker("w-2"), worker("w-3"));
        assert_eq!((&coder["state"], &coder["waits_for"]), (&json!("waiting"), &json!({"id": "w-2", "role": "task-reviewer", "since": 1100.0})));
        assert_eq!((&reviewer["state"], &reviewer["waits_for"]), (&json!("running"), &Value::Null));
        assert_eq!((&quiet["state"], &quiet["doing"]), (&json!("quiet"), &json!({"kind": "tools", "since": 1001.0, "calls": [{"id": "c1", "tool": "bash", "call": "make test"}]})));
    }

    fn write_session(dir: &std::path::Path, n: u32, role: &str, content: &str, usage: &str) {
        let folder = dir.join("sessions").join(format!("--w{n}--")).join(format!("session-{n}"));
        std::fs::create_dir_all(&folder).unwrap();
        let lines = [
            format!(
                r#"{{"type":"session","version":4,"id":"session-{n}","createdAt":1000000,"cwd":"/w/{role}-AbC12{n}","isSeeded":false,"delegationDepth":0,"labels":{{"role":"{role}"}}}}"#
            ),
            r#"{"seq":1,"type":"step/start","time":1001000,"data":{"turn":1,"step":1}}"#.to_string(),
            format!(r#"{{"seq":1,"type":"assistant/message","time":1002000,"data":{{"usage":{usage},"message":{{"content":{content}}}}}}}"#),
        ];
        std::fs::write(folder.join("session.v4.jsonl"), lines.join("\n")).unwrap();
    }

    #[test]
    fn the_output_is_split_into_thinking_by_the_reported_count_or_an_estimate() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-dash-thinking-{}", std::process::id()));
        #[expect(clippy::let_underscore_must_use, reason = "the folder is only there after a test that broke")]
        let _ = std::fs::remove_dir_all(&dir);
        let think = format!(r#"{{"type":"reasoning","text":"{}"}}"#, "t".repeat(300));
        let text = format!(r#"{{"type":"text","text":"{}"}}"#, "o".repeat(100));
        // A count of the server, which beats the lengths of the parts.
        write_session(&dir, 1, "coder", &format!("[{think},{text}]"), r#"{"inputTokens":5,"outputTokens":1000,"reasoningTokens":900}"#);
        // The same message of a crewhand without the field: an estimate from the lengths.
        write_session(&dir, 2, "senior", &format!("[{think},{text}]"), r#"{"inputTokens":5,"outputTokens":1000,"cacheReadTokens":0}"#);
        // No thinking at all.
        write_session(&dir, 3, "researcher", &format!("[{text}]"), r#"{"inputTokens":5,"outputTokens":400}"#);
        let claude = [
            format!(r#"{{"type":"assistant","message":{{"id":"m1","usage":{{"output_tokens":100}},"content":[{{"type":"thinking","thinking":"{}"}}]}}}}"#, "a".repeat(30)),
            format!(r#"{{"type":"assistant","message":{{"id":"m1","usage":{{"output_tokens":100}},"content":[{{"type":"text","text":"{}"}}]}}}}"#, "b".repeat(70)),
        ];
        std::fs::write(dir.join("claude.jsonl"), claude.join("\n")).unwrap();
        let mut events = String::new();
        for (n, role) in [(1, "coder"), (2, "senior"), (3, "researcher")] {
            events.push_str(&format!("{{\"time\":1000,\"event\":\"start\",\"id\":\"w-{n}\",\"role\":\"{role}\",\"model\":\"m\"}}\n"));
            events.push_str(&format!("{{\"time\":1003,\"event\":\"end\",\"id\":\"w-{n}\",\"status\":0,\"session\":\"session-{n}\"}}\n"));
        }
        std::fs::write(dir.join("events.jsonl"), events).unwrap();
        let dash = Dash::new(Sources {
            events: Some(dir.join("events.jsonl")),
            sessions: dir.join("sessions"),
            scheduler: None,
            orchestrator: Some(dir.join("claude.jsonl")),
            since: Some(0.0),
            web_cache: None,
            quiet: QUIET,
        });
        let run = dash.snapshot();
        let detail = dash.detail("w-2", false).unwrap();
        #[expect(clippy::let_underscore_must_use, reason = "a folder that stays behind does not change the result of the test")]
        let _ = std::fs::remove_dir_all(&dir);
        let role =
            |name: &str| (&run["by_role"][name]["output"], &run["by_role"][name]["thinking"], &run["by_role"][name]["thinking_estimated"], &run["by_role"][name]["output_split"]);
        assert_eq!(role("coder"), (&json!(1000), &json!(900), &json!(0), &json!(1000)), "the count of the server is used and is no estimate");
        assert_eq!(role("senior"), (&json!(1000), &json!(750), &json!(750), &json!(1000)), "without the field the output is shared by the lengths");
        assert_eq!(role("researcher"), (&json!(400), &json!(0), &json!(0), &json!(400)), "no thinking text and no count: none, and no estimate");
        assert_eq!((&run["total"]["output"], &run["total"]["thinking"], &run["total"]["thinking_estimated"]), (&json!(2400), &json!(1650), &json!(750)));
        let worker = run["workers"].as_array().unwrap().iter().find(|w| w["id"] == "w-2").unwrap();
        assert_eq!((&worker["thinking"], &worker["thinking_estimated"], &worker["output_split"]), (&json!(750), &json!(750), &json!(1000)));
        assert_eq!((&detail["request_list"][0]["thinking"], &detail["request_list"][0]["thinking_estimated"]), (&json!(750), &json!(true)));
        // One answer in two lines: the lengths of both count, and its usage counts once.
        assert_eq!(
            (&run["orchestrator"]["turns"], &run["orchestrator"]["output"], &run["orchestrator"]["thinking"], &run["orchestrator"]["thinking_estimated"]),
            (&json!(1), &json!(100), &json!(30), &json!(30))
        );
    }

    /// One session in the project folder `group`. The session of a helper has a plain id as its name.
    fn write_agent(dir: &std::path::Path, group: &str, name: &str, created: u64, model: &str, output: u64, more: &[String]) {
        let folder = dir.join("sessions").join(group).join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let mut lines = vec![
            format!(
                r#"{{"type":"session","version":4,"id":"{name}","createdAt":{created}000,"cwd":"/w/senior-AbC123","isSeeded":false,"delegationDepth":0,"labels":{{"role":"senior"}}}}"#
            ),
            format!(r#"{{"seq":1,"type":"turn/start","time":{created}000,"data":{{"turn":1}}}}"#),
            format!(r#"{{"seq":1,"type":"request/header","time":{created}000,"data":{{"header":{{"config":{{"provider":"p","model":"{model}"}}}}}}}}"#),
            format!(r#"{{"seq":1,"type":"step/start","time":{created}000,"data":{{"turn":1,"step":1}}}}"#),
            format!(
                r#"{{"seq":1,"type":"assistant/message","time":{}000,"data":{{"usage":{{"inputTokens":7,"outputTokens":{output}}},"message":{{"content":[]}}}}}}"#,
                created + 1
            ),
        ];
        lines.extend(more.iter().cloned());
        lines.push(format!(r#"{{"seq":1,"type":"turn/end","time":{}000,"data":{{"reason":{{"kind":"completed"}},"turn":1}}}}"#, created + 2));
        std::fs::write(folder.join("session.v4.jsonl"), lines.join("\n")).unwrap();
    }

    fn catalog(child: &str, time: u64, tool: &str) -> String {
        format!(r#"{{"seq":1,"type":"subagent/catalog","time":{time}000,"data":{{"childId":"{child}","tool":"{tool}","name":"n","label":"l","mode":"continuable","version":3}}}}"#)
    }

    /// A planner starts a helper at once. A senior in its own work tree starts two later, and one of
    /// them starts a helper of its own. A second worker continues the session of the planner late in
    /// the run and starts one more.
    fn run_with_helpers(dir: &std::path::Path) -> Arc<Dash> {
        let late = "{\"seq\":1,\"type\":\"turn/start\",\"time\":1500000,\"data\":{\"turn\":2}}\n".to_string() + &catalog("0e-late", 1501, "start_researcher");
        write_agent(dir, "--w-main--", "session-plan", 1000, "big", 100, &[catalog("0a-first", 1001, "start_researcher"), late]);
        write_agent(dir, "--w-main--", "0a-first", 1001, "small", 10, &[]);
        write_agent(dir, "--w-main--", "0e-late", 1501, "small", 50, &[]);
        write_agent(dir, "--w-senior-AbC123--", "session-senior", 1100, "big", 200, &[catalog("0b-code", 1101, "start_code_researcher"), catalog("0c-scout", 1101, "start_scout")]);
        write_agent(dir, "--w-senior-AbC123--", "0b-code", 1101, "small", 20, &[catalog("0d-deep", 1102, "start_code_researcher")]);
        write_agent(dir, "--w-senior-AbC123--", "0c-scout", 1101, "tiny", 30, &[]);
        write_agent(dir, "--w-senior-AbC123--", "0d-deep", 1102, "small", 40, &[]);
        // Another run keeps its sessions in the same folder: a worker of no event here, and its helper.
        write_agent(dir, "--w-other--", "0f-other", 1103, "small", 1000, &[catalog("0g-below", 1104, "start_scout")]);
        write_agent(dir, "--w-other--", "0g-below", 1104, "small", 1000, &[]);
        let mut events = String::new();
        for (id, role, session, start, end) in [("w-1", "planner", "plan", 1000, 1010), ("w-2", "senior", "senior", 1100, 1110), ("w-3", "planner", "plan", 1500, 1510)] {
            events.push_str(&format!("{{\"time\":{start},\"event\":\"start\",\"id\":\"{id}\",\"role\":\"{role}\",\"model\":\"big\",\"session\":\"session-{session}\"}}\n"));
            events.push_str(&format!("{{\"time\":{end},\"event\":\"end\",\"id\":\"{id}\",\"status\":0}}\n"));
        }
        std::fs::write(dir.join("events.jsonl"), events).unwrap();
        Dash::new(Sources {
            events: Some(dir.join("events.jsonl")),
            sessions: dir.join("sessions"),
            scheduler: None,
            orchestrator: None,
            since: Some(0.0),
            web_cache: None,
            quiet: QUIET,
        })
    }

    #[test]
    fn the_helpers_of_a_worker_show_below_it_and_count_in_the_totals() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-dash-helpers-{}", std::process::id()));
        #[expect(clippy::let_underscore_must_use, reason = "the folder is only there after a test that broke")]
        let _ = std::fs::remove_dir_all(&dir);
        let dash = run_with_helpers(&dir);
        let run = dash.snapshot();
        let detail = dash.detail("h-0d-deep", true).unwrap();
        #[expect(clippy::let_underscore_must_use, reason = "a folder that stays behind does not change the result of the test")]
        let _ = std::fs::remove_dir_all(&dir);
        let list = run["workers"].as_array().unwrap();
        let shown = |id: &str| list.iter().find(|w| w["id"] == id).unwrap_or_else(|| panic!("the worker {id} is not shown"));
        let helper = |id: &str| {
            let w = shown(id);
            assert_eq!((&w["helper"], &w["state"]), (&json!(true), &json!("done")), "{id}");
            (w["parent"].as_str().unwrap().to_string(), w["role"].as_str().unwrap().to_string(), w["model"].as_str().unwrap().to_string(), w["output"].as_u64().unwrap())
        };
        assert_eq!(helper("h-0a-first"), ("w-1".into(), "researcher".into(), "small".into(), 10));
        assert_eq!(helper("h-0e-late"), ("w-3".into(), "researcher".into(), "small".into(), 50));
        assert_eq!(helper("h-0b-code"), ("w-2".into(), "code-researcher".into(), "small".into(), 20));
        assert_eq!(helper("h-0c-scout"), ("w-2".into(), "scout".into(), "tiny".into(), 30));
        assert_eq!(helper("h-0d-deep"), ("h-0b-code".into(), "code-researcher".into(), "small".into(), 40));
        assert_eq!(list.len(), 8, "the helpers of another run in the same sessions folder are not shown");
        assert!(list.iter().all(|w| w["session"] != "0f-other" && w["session"] != "0g-below"));
        // The numbers of a worker are its own. Its helpers at any depth stand beside them.
        assert_eq!((&shown("w-2")["output"], &shown("w-2")["helper"]), (&json!(200), &json!(false)));
        assert_eq!(
            shown("w-2")["helpers"],
            json!({"count": 3, "running": 0, "requests": 3, "input": 21, "output": 90, "cached": 0, "by": [
            {"role": "code-researcher", "model": "small", "count": 2, "output": 60}, {"role": "scout", "model": "tiny", "count": 1, "output": 30}]})
        );
        assert_eq!((&shown("h-0b-code")["helpers"]["count"], &shown("w-1")["helpers"]["count"], &shown("w-3")["helpers"]["output"]), (&json!(1), &json!(1), &json!(50)));
        assert!(shown("h-0c-scout")["helpers"].is_null());
        // The run counts each helper once, and its totals hold them.
        assert_eq!((&run["helpers"]["count"], &run["helpers"]["output"], &run["helpers"]["requests"]), (&json!(5), &json!(150), &json!(5)));
        assert_eq!(run["helpers"]["by"][0], json!({"role": "code-researcher", "model": "small", "count": 2, "output": 60}));
        assert_eq!((&run["total"]["workers"], &run["total"]["output"]), (&json!(8), &json!(100 + 200 + 150)));
        assert_eq!((&run["by_role"]["researcher"]["workers"], &run["by_model"]["small"]["output"]), (&json!(2), &json!(120)));
        // A helper works inside the time of its parent: it is no further worker at once.
        assert_eq!(run["peak"], 1);
        assert_eq!((&detail["parent"], &detail["request_list"][0]["output"], detail["messages"].as_array().map(Vec::len)), (&json!("h-0b-code"), &json!(40), Some(1)));
    }
}
