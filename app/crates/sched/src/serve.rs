//! The network side of the scheduler: the proxy, the planning address and the
//! work on the nodes.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use super::brain::{Brain, Demand, Swap, Take};
use super::config::{Kind, SchedConfig};

const MAX_REQUEST: usize = 32 * 1024 * 1024;
const KEEPALIVE: Duration = Duration::from_secs(10);

pub struct Scheduler {
    config: SchedConfig,
    token: Option<String>,
    brain: Mutex<Brain>,
    changed: watch::Sender<u64>,
    client: reqwest::Client,
}

impl Scheduler {
    pub fn new(config: SchedConfig) -> Result<Arc<Scheduler>> {
        let token = match config.token_env.as_str() {
            "" => None,
            name => Some(std::env::var(name).with_context(|| format!("the variable {name} is not set"))?),
        };
        ensure!(token.as_ref().is_none_or(|t| !t.is_empty()), "the scheduler token is empty");
        let client = reqwest::Client::builder().no_proxy().connect_timeout(Duration::from_secs(10)).build()?;
        let brain = Mutex::new(Brain::new(&config, Instant::now()));
        Ok(Arc::new(Scheduler { config, token, brain, changed: watch::Sender::new(0), client }))
    }

    fn brain(&self) -> MutexGuard<'_, Brain> {
        // A panic in another task must not stop all requests.
        self.brain.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn pump(self: &Arc<Self>) {
        let swaps = self.brain().pump(Instant::now());
        for swap in swaps {
            let me = self.clone();
            tokio::spawn(async move { me.run(swap).await });
        }
        self.changed.send_modify(|n| *n += 1);
    }

    fn node_request(&self, node: &str, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let node = self.config.node(node);
        let url = format!("{}{path}", node.url.trim_end_matches('/'));
        let request = self.client.request(method, url);
        match std::env::var(&node.api_key_env) {
            Ok(key) if !node.api_key_env.is_empty() => request.bearer_auth(key),
            _ => request,
        }
    }

    fn name_of(&self, spot: usize) -> (String, String) {
        let brain = self.brain();
        let spot = brain.spot(spot);
        (spot.node.clone(), spot.id.clone())
    }

    async fn run(self: Arc<Self>, swap: Swap) {
        let mut room = true;
        for &victim in &swap.unload {
            let (node, id) = self.name_of(victim);
            tracing::info!("unload {id} on {node}");
            let result = self
                .node_request(&node, reqwest::Method::POST, &format!("/api/models/unload/{id}"))
                .timeout(Duration::from_secs(120))
                .send()
                .await
                .and_then(|r| r.error_for_status());
            if let Err(e) = &result {
                tracing::warn!("could not unload {id} on {node}: {e}");
                room = false;
            }
            self.brain().unloaded(victim, result.is_ok(), Instant::now());
        }
        let (node, id) = self.name_of(swap.load);
        let result = if room {
            tracing::info!("load {id} on {node}");
            self.load(&node, &id).await
        } else {
            Err("there is no room, because an unload failed".into())
        };
        match &result {
            Ok(took) => tracing::info!("{id} on {node} is ready after {:.1} s", took.as_secs_f64()),
            Err(e) => tracing::warn!("{id} on {node} did not load: {e}"),
        }
        self.brain().loaded(swap.load, result, Instant::now());
        self.pump();
    }

    /// llama-swap loads a model for the first request to it, and answers after the load.
    async fn load(&self, node: &str, id: &str) -> Result<Duration, String> {
        let started = Instant::now();
        let response = self
            .node_request(node, reqwest::Method::GET, &format!("/upstream/{id}/health"))
            .timeout(Duration::from_secs(self.config.rules.load_timeout_secs))
            .send()
            .await
            .map_err(|e| format!("cannot reach the node: {e}"))?;
        let status = response.status();
        // Some model servers have no health page. Then the list of the node decides.
        if status.is_success() || self.ready_on(node).await.is_ok_and(|r| r.contains(id)) {
            return Ok(started.elapsed());
        }
        let body: String = response.text().await.unwrap_or_default().chars().take(300).collect();
        Err(format!("the node answered {status}: {body}"))
    }

    async fn ready_on(&self, node: &str) -> Result<BTreeSet<String>, reqwest::Error> {
        #[derive(Deserialize)]
        struct Running {
            model: String,
            state: String,
        }
        #[derive(Deserialize)]
        struct List {
            running: Vec<Running>,
        }
        let list: List = self.node_request(node, reqwest::Method::GET, "/running").timeout(Duration::from_secs(10)).send().await?.error_for_status()?.json().await?;
        Ok(list.running.into_iter().filter(|r| r.state == "ready").map(|r| r.model).collect())
    }

    pub async fn look(&self) {
        for (name, node) in &self.config.nodes {
            if node.kind != Kind::LlamaSwap {
                continue;
            }
            // A node that does not answer runs nothing that we can use.
            let asked = Instant::now();
            let ready = self.ready_on(name).await.unwrap_or_default();
            self.brain().observe(name, &ready, asked, Instant::now());
        }
    }
}

/// A queued request. It leaves the queue when dropped.
struct Ticket {
    scheduler: Arc<Scheduler>,
    number: u64,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.scheduler.brain().leave(self.number, Instant::now());
    }
}

/// A running request on one spot. The spot becomes free when this is dropped.
struct Slot {
    scheduler: Arc<Scheduler>,
    spot: usize,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.scheduler.brain().finished(self.spot, Instant::now());
        self.scheduler.changed.send_modify(|n| *n += 1);
    }
}

async fn acquire(ticket: Ticket) -> Result<Slot, String> {
    let scheduler = ticket.scheduler.clone();
    let mut changed = scheduler.changed.subscribe();
    let end = tokio::time::Instant::now() + Duration::from_secs(scheduler.config.rules.queue_timeout_secs);
    loop {
        let take = scheduler.brain().take(ticket.number, Instant::now());
        match take {
            Take::Go(spot) => return Ok(Slot { scheduler: scheduler.clone(), spot }),
            Take::Failed(reason) => return Err(reason),
            Take::Wait => {}
        }
        // A load that runs has its own time limit, so the request stays for its end.
        let loading = {
            let brain = scheduler.brain();
            brain.wanted(ticket.number).is_some_and(|model| brain.loading(model))
        };
        if tokio::time::Instant::now() >= end && !loading {
            return Err("the request waited too long for its model".into());
        }
        tokio::select! {
            _ = changed.changed() => {}
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
    }
}

fn problem(status: StatusCode, text: &str) -> Response {
    (status, Json(json!({"error": {"message": text, "type": "scheduler_error"}}))).into_response()
}

async fn send(slot: &Slot, path: &str, mut body: Map<String, Value>) -> Result<reqwest::Response, String> {
    let (node, id) = slot.scheduler.name_of(slot.spot);
    body.insert("model".into(), Value::String(id));
    slot.scheduler.node_request(&node, reqwest::Method::POST, &format!("/v1/{path}")).json(&body).send().await.map_err(|e| format!("the node {node} did not answer: {e}"))
}

/// Pass the answer of the node on, and keep the slot until the last byte.
fn relay(slot: Slot, response: reqwest::Response) -> Response {
    let status = response.status();
    let mut headers = HeaderMap::new();
    if let Some(kind) = response.headers().get(header::CONTENT_TYPE) {
        headers.insert(header::CONTENT_TYPE, kind.clone());
    }
    let stream = response.bytes_stream().map(move |chunk| {
        let _held = &slot;
        chunk
    });
    (status, headers, Body::from_stream(stream)).into_response()
}

/// A streamed request that has to wait: answer at once and send comment lines,
/// so that the client does not give up during a long load.
fn wait_in_stream(ticket: Ticket, path: String, body: Map<String, Value>) -> Response {
    let (out, input) = mpsc::channel::<Result<Bytes, std::io::Error>>(16);
    tokio::spawn(async move {
        let work = async {
            let waiting = acquire(ticket);
            tokio::pin!(waiting);
            let slot = loop {
                tokio::select! {
                    slot = &mut waiting => break slot?,
                    _ = tokio::time::sleep(KEEPALIVE) => {
                        let line = Bytes::from_static(b": waiting for the model\n\n");
                        out.send(Ok(line)).await.map_err(|_closed| String::new())?;
                    }
                }
            };
            let response = send(&slot, &path, body).await?;
            if !response.status().is_success() {
                let status = response.status();
                return Err(format!("the model server answered {status}: {}", response.text().await.unwrap_or_default()));
            }
            let mut stream = response.bytes_stream();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|e| format!("the answer broke off: {e}"))?;
                out.send(Ok(chunk)).await.map_err(|_closed| String::new())?;
            }
            Ok::<(), String>(())
        };
        tokio::select! {
            _ = out.closed() => {}
            result = work => {
                if let Err(reason) = result && !reason.is_empty() {
                    let event = json!({"error": {"message": reason, "type": "scheduler_error"}});
                    #[expect(clippy::let_underscore_must_use, reason = "a client that left does not read the error")]
                    let _ = out.send(Ok(Bytes::from(format!("data: {event}\n\n")))).await;
                }
            }
        }
    });
    let stream = futures_util::stream::unfold(input, |mut input| async move { input.recv().await.map(|c| (c, input)) });
    ([(header::CONTENT_TYPE, "text/event-stream"), (header::CACHE_CONTROL, "no-cache")], Body::from_stream(stream)).into_response()
}

async fn forward(State(me): State<Arc<Scheduler>>, Path(path): Path<String>, Json(body): Json<Value>) -> Response {
    // The body of a request for a model is a JSON object that names the model. The scheduler passes the rest on as it came.
    let (Value::Object(body), Some(model)) = (body.clone(), body.get("model").and_then(Value::as_str).map(str::to_string)) else {
        return problem(StatusCode::BAD_REQUEST, "the request names no model");
    };
    if !me.brain().knows(&model) {
        return problem(StatusCode::NOT_FOUND, &format!("unknown model {model}"));
    }
    let number = me.brain().arrive(&model, Instant::now());
    let ticket = Ticket { scheduler: me.clone(), number };
    me.pump();
    let streamed = body.get("stream").and_then(Value::as_bool).unwrap_or(false);
    let first = me.brain().take(number, Instant::now());
    let slot = match first {
        Take::Go(spot) => Slot { scheduler: me.clone(), spot },
        Take::Failed(reason) => return problem(StatusCode::SERVICE_UNAVAILABLE, &reason),
        Take::Wait if streamed => return wait_in_stream(ticket, path, body),
        Take::Wait => match acquire(ticket).await {
            Ok(slot) => slot,
            Err(reason) => return problem(StatusCode::SERVICE_UNAVAILABLE, &reason),
        },
    };
    match send(&slot, &path, body).await {
        Ok(response) => relay(slot, response),
        Err(reason) => problem(StatusCode::BAD_GATEWAY, &reason),
    }
}

/// The answer to an announced demand. A field without a value stays out. The fields stand in the
/// order of the alphabet, as a JSON object of this program writes them.
#[derive(serde::Serialize)]
struct Planned {
    #[serde(skip_serializing_if = "Option::is_none")]
    context_window: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    reason: String,
}

async fn plan(State(me): State<Arc<Scheduler>>, Json(demand): Json<Demand>) -> Json<Planned> {
    let answer = me.brain().announce(&demand, Instant::now());
    if demand.jobs > 0 {
        tracing::info!("plan {} x{}: {} ({})", demand.model, demand.jobs, answer.model.as_deref().unwrap_or("-"), answer.reason);
    }
    let size = answer.model.as_deref().and_then(|model| me.brain().context_window(model));
    me.pump();
    Json(Planned { reason: answer.reason, model: answer.model, context_window: size })
}

async fn models(State(me): State<Arc<Scheduler>>) -> Json<Value> {
    let data: Vec<Value> = me.config.models.keys().map(|m| json!({"id": m, "object": "model", "owned_by": "scratchcrew"})).collect();
    Json(json!({"object": "list", "data": data}))
}

async fn status(State(me): State<Arc<Scheduler>>) -> Json<Value> {
    Json(me.brain().status(Instant::now()))
}

async fn authorize(State(me): State<Arc<Scheduler>>, request: Request, next: Next) -> Response {
    if let Some(token) = &me.token {
        let sent = request.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok());
        let given = sent.and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
        if !scratchcrew_base::scope::same(given.as_bytes(), token.as_bytes()) {
            return problem(StatusCode::UNAUTHORIZED, "missing or wrong token");
        }
    }
    next.run(request).await
}

pub fn router(scheduler: Arc<Scheduler>) -> Router {
    Router::new()
        .route("/v1/plan", post(plan))
        .route("/v1/models", get(models))
        .route("/v1/{*path}", post(forward))
        .route("/status", get(status))
        .layer(middleware::from_fn_with_state(scheduler.clone(), authorize))
        .route("/health", get(|| async { "ok" }))
        .layer(DefaultBodyLimit::max(MAX_REQUEST))
        .with_state(scheduler)
}

pub async fn serve(scheduler: Arc<Scheduler>, listener: tokio::net::TcpListener, cancel: CancellationToken) -> Result<()> {
    // Without a token, only this computer may talk to the scheduler.
    ensure!(scheduler.token.is_some() || listener.local_addr()?.ip().is_loopback(), "set token_env before you let the scheduler listen on {}", listener.local_addr()?);
    scheduler.look().await;
    let ticker = scheduler.clone();
    let stop = cancel.clone();
    tokio::spawn(async move {
        let mut seconds = 0u64;
        loop {
            tokio::select! {
                _ = stop.cancelled() => break,
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
            seconds += 1;
            if seconds.is_multiple_of(ticker.config.rules.poll_secs.max(1)) {
                ticker.look().await;
            }
            ticker.pump();
        }
    });
    // A streamed answer can take minutes. After a stop, running requests get a short time
    // and then end, so that a new scheduler can take the port. Workers ask again.
    let late = cancel.clone();
    let server = axum::serve(listener, router(scheduler)).with_graceful_shutdown(async move { cancel.cancelled().await });
    tokio::select! {
        done = server => done?,
        _ = async { late.cancelled().await; tokio::time::sleep(Duration::from_secs(5)).await } => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_to_a_demand_is_written_as_before_with_and_without_a_model() {
        // The object as it was built before: a JSON object with the fields put into it.
        let mut want = json!({"reason": "it fits"});
        assert_eq!(serde_json::to_string(&Planned { reason: "it fits".into(), model: None, context_window: None }).unwrap(), want.to_string());
        want.as_object_mut().unwrap().insert("model".into(), json!("small"));
        assert_eq!(serde_json::to_string(&Planned { reason: "it fits".into(), model: Some("small".into()), context_window: None }).unwrap(), want.to_string());
        want.as_object_mut().unwrap().insert("context_window".into(), json!(8192));
        assert_eq!(serde_json::to_string(&Planned { reason: "it fits".into(), model: Some("small".into()), context_window: Some(8192) }).unwrap(), want.to_string());
    }
}
