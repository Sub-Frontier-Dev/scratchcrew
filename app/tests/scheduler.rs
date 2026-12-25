//! The scheduler: first its decisions with a made-up clock, then the whole proxy
//! in front of a fake llama-swap.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Path, State as AxState};
use axum::routing::{get, post};
use axum::{Json, Router};
use scratchcrew::sched::brain::{Brain, Demand, StandIn, State, Swap, Take};
use scratchcrew::sched::config::SchedConfig;
use scratchcrew::sched::serve::{Scheduler, serve};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// A server with 8 cards, like a planner that cannot sit beside the coder.
const RIG: &str = r#"
[rules]
idle_grace_secs = 20
min_stay_secs = 60
max_wait_secs = 300

[nodes.rig]
kind = "llama-swap"
url = "http://127.0.0.1:1"
capacity = { cards = 3 }

[nodes.mini]
kind = "llama-swap"
url = "http://127.0.0.1:2"
capacity = { slots = 1 }

[models.planner]
load_secs = 600
job_secs = 120
parallel = 2
at = [{ node = "rig", needs = { cards = 2 } }]

[models.coder]
load_secs = 200
job_secs = 120
parallel = 8
at = [{ node = "rig", needs = { cards = 2 } }]

[models.helper]
load_secs = 30
at = [{ node = "rig", needs = { cards = 1 } }]

[models.scout]
load_secs = 10
at = [{ node = "mini", needs = { slots = 1 } }]
"#;

fn brain() -> (Brain, Instant) {
    let start = Instant::now();
    (Brain::new(&SchedConfig::parse(RIG).unwrap(), start), start)
}

fn at(start: Instant, secs: u64) -> Instant {
    start + Duration::from_secs(secs)
}

fn spot(brain: &Brain, model: &str) -> usize {
    brain.spots.iter().position(|s| s.model == model).unwrap()
}

/// Load a model through a request, and finish that request.
fn use_once(brain: &mut Brain, model: &str, now: Instant) -> usize {
    let ticket = brain.arrive(model, now);
    for swap in brain.pump(now) {
        for v in swap.unload {
            brain.unloaded(v, true, now);
        }
        brain.loaded(swap.load, Ok(Duration::from_secs(1)), now);
    }
    let Take::Go(i) = brain.take(ticket, now) else { panic!("{model} is not ready") };
    brain.finished(i, now);
    i
}

fn demand(model: &str, jobs: u32, stand_in: &str) -> Demand {
    Demand { model: model.into(), jobs, can_wait: false, stand_ins: vec![StandIn { model: stand_in.into() }] }
}

#[test]
fn many_jobs_justify_a_swap_and_one_job_does_not() {
    let (mut b, t) = brain();
    use_once(&mut b, "planner", t);
    let one = b.announce(&demand("coder", 1, "planner"), at(t, 100));
    assert_eq!(one.model.as_deref(), Some("planner"), "{}", one.reason);

    let (mut b, t) = brain();
    use_once(&mut b, "planner", t);
    // 24 jobs save more time than the load of the coder and the load of the planner afterwards.
    let many = b.announce(&demand("coder", 24, "planner"), at(t, 100));
    assert_eq!(many.model.as_deref(), Some("coder"), "{}", many.reason);
}

fn brain_with(changes: &[(&str, &str)]) -> (Brain, Instant) {
    let mut text = RIG.to_string();
    for (model, lines) in changes {
        text = text.replace(&format!("[models.{model}]\n"), &format!("[models.{model}]\n{lines}\n"));
    }
    let start = Instant::now();
    (Brain::new(&SchedConfig::parse(&text).unwrap(), start), start)
}

#[test]
fn the_load_back_of_an_unloaded_model_counts() {
    // The helper loads in 30 s, but it can only push out the coder or the planner here.
    let (mut b, t) = brain();
    use_once(&mut b, "planner", t);
    use_once(&mut b, "helper", t);
    let one = b.announce(&demand("coder", 1, "helper"), at(t, 100));
    assert_eq!(one.model.as_deref(), Some("helper"), "{}", one.reason);
    assert!(one.reason.contains("and back"), "{}", one.reason);
}

#[test]
fn hot_models_swap_for_one_job_but_not_over_a_costly_model() {
    let hot = "swap = \"hot\"";
    let (mut b, t) = brain_with(&[("planner", hot), ("coder", hot)]);
    use_once(&mut b, "planner", t);
    let one = b.announce(&demand("coder", 1, "planner"), at(t, 100));
    assert_eq!(one.model.as_deref(), Some("coder"), "{}", one.reason);

    let (mut b, t) = brain_with(&[("planner", "swap = \"heavy\""), ("coder", hot)]);
    use_once(&mut b, "planner", t);
    let one = b.announce(&demand("coder", 1, "planner"), at(t, 100));
    assert_eq!(one.model.as_deref(), Some("planner"), "{}", one.reason);
}

#[test]
fn a_heavy_model_stays_while_it_has_announced_work() {
    let heavy = [("planner", "swap = \"heavy\"")];
    // No announced work: it makes room after the usual rest.
    let (mut b, t) = brain_with(&heavy);
    let planner = use_once(&mut b, "planner", t);
    b.arrive("coder", at(t, 10));
    assert_eq!(b.pump(at(t, 61)), vec![Swap { unload: vec![planner], load: spot(&b, "coder") }]);

    // With announced work it stays, until the longer wait of a heavy swap ends.
    let (mut b, t) = brain_with(&heavy);
    let planner = use_once(&mut b, "planner", t);
    b.announce(&demand("planner", 4, "coder"), at(t, 1));
    b.arrive("coder", at(t, 10));
    assert!(b.pump(at(t, 400)).is_empty(), "the wait of a normal swap is not enough");
    b.announce(&demand("planner", 4, "coder"), at(t, 800));
    assert!(b.pump(at(t, 909)).is_empty());
    assert_eq!(b.pump(at(t, 910)), vec![Swap { unload: vec![planner], load: spot(&b, "coder") }]);
}

#[test]
fn the_longest_wait_can_be_set_per_model_and_ends_before_the_request_gives_up() {
    let (mut b, t) = brain_with(&[("planner", "swap = \"heavy\"\nmax_wait_secs = 600")]);
    let planner = use_once(&mut b, "planner", t);
    b.announce(&demand("planner", 4, "coder"), at(t, 1));
    b.arrive("coder", at(t, 10));
    assert!(b.pump(at(t, 609)).is_empty());
    assert_eq!(b.pump(at(t, 610)), vec![Swap { unload: vec![planner], load: spot(&b, "coder") }]);

    // Work that can wait: four times 900 s is past the limit of the request, 1800 s.
    let (mut b, t) = brain_with(&[("planner", "swap = \"heavy\"")]);
    let planner = use_once(&mut b, "planner", t);
    b.announce(&demand("planner", 4, "coder"), at(t, 1));
    b.announce(&Demand { can_wait: true, ..demand("coder", 1, "planner") }, at(t, 10));
    b.arrive("coder", at(t, 10));
    b.announce(&demand("planner", 4, "coder"), at(t, 1300));
    assert!(b.pump(at(t, 1359)).is_empty());
    assert_eq!(b.pump(at(t, 1360)), vec![Swap { unload: vec![planner], load: spot(&b, "coder") }]);
}

#[test]
fn an_unknown_model_gets_no_answer_and_waiting_work_keeps_its_model() {
    let (mut b, t) = brain();
    assert_eq!(b.announce(&demand("nobody", 1, "planner"), t).model, None);
    use_once(&mut b, "planner", t);
    let night = Demand { can_wait: true, ..demand("coder", 1, "planner") };
    assert_eq!(b.announce(&night, at(t, 1)).model.as_deref(), Some("coder"));
    // Work that can wait does not push out a model that has announced work.
    b.announce(&demand("planner", 4, "coder"), at(t, 2));
    let ticket = b.arrive("coder", at(t, 100));
    assert!(b.pump(at(t, 100)).is_empty());
    assert_eq!(b.take(ticket, at(t, 100)), Take::Wait);
}

#[test]
fn a_resting_model_is_unloaded_after_the_grace_time() {
    let (mut b, t) = brain();
    let planner = use_once(&mut b, "planner", t);
    b.arrive("coder", at(t, 10));
    assert!(b.pump(at(t, 10)).is_empty(), "an agent pauses between requests");
    assert!(b.pump(at(t, 59)).is_empty(), "the model has not stayed long enough");
    assert_eq!(b.pump(at(t, 61)), vec![Swap { unload: vec![planner], load: spot(&b, "coder") }]);
}

#[test]
fn a_request_that_waits_too_long_goes_first() {
    let (mut b, t) = brain();
    let ticket = b.arrive("planner", t);
    b.pump(t);
    let planner = spot(&b, "planner");
    b.loaded(planner, Ok(Duration::from_secs(1)), t);
    assert_eq!(b.take(ticket, t), Take::Go(planner));
    b.arrive("coder", t);
    assert!(b.pump(at(t, 299)).is_empty(), "a busy model is never unloaded");
    assert!(b.pump(at(t, 301)).is_empty());
    // The planner takes no new requests now, so it runs empty.
    let late = b.arrive("planner", at(t, 302));
    assert_eq!(b.take(late, at(t, 302)), Take::Wait);
    b.finished(planner, at(t, 303));
    assert_eq!(b.pump(at(t, 303)), vec![Swap { unload: vec![planner], load: spot(&b, "coder") }]);
}

#[test]
fn a_client_that_gives_up_and_asks_again_keeps_its_waiting_time() {
    let (mut b, t) = brain();
    let ticket = b.arrive("planner", t);
    b.pump(t);
    let planner = spot(&b, "planner");
    b.loaded(planner, Ok(Duration::from_secs(1)), t);
    assert_eq!(b.take(ticket, t), Take::Go(planner));
    // The client gives up after 200 s, and asks again.
    let first = b.arrive("coder", t);
    b.leave(first, at(t, 200));
    b.arrive("coder", at(t, 230));
    assert!(b.pump(at(t, 301)).is_empty(), "a busy model is never unloaded");
    let late = b.arrive("planner", at(t, 302));
    assert_eq!(b.take(late, at(t, 302)), Take::Wait, "the planner takes no new requests");
    b.finished(planner, at(t, 303));
    assert_eq!(b.pump(at(t, 303)), vec![Swap { unload: vec![planner], load: spot(&b, "coder") }]);
}

#[test]
fn the_report_of_a_node_counts_only_if_it_is_new_enough() {
    let (mut b, t) = brain();
    let planner = use_once(&mut b, "planner", at(t, 10));
    b.observe("rig", &BTreeSet::new(), at(t, 5), at(t, 11));
    assert_eq!(b.spots[planner].state, State::Ready, "the list was older than the load");
    b.observe("rig", &BTreeSet::new(), at(t, 20), at(t, 20));
    assert_eq!(b.spots[planner].state, State::Off, "someone else unloaded it");
    b.observe("rig", &BTreeSet::from(["coder".to_string()]), at(t, 30), at(t, 30));
    assert_eq!(b.spots[spot(&b, "coder")].state, State::Ready);
}

#[test]
fn announced_work_loads_early_only_into_free_room() {
    let (mut b, t) = brain();
    use_once(&mut b, "planner", t);
    // One card is free: the helper loads before its first request.
    b.announce(&demand("helper", 4, "planner"), at(t, 1));
    b.announce(&demand("scout", 4, "helper"), at(t, 1));
    let swaps = b.pump(at(t, 500));
    assert!(swaps.iter().all(|s| s.unload.is_empty()), "{swaps:?}");
    let loads: BTreeSet<usize> = swaps.iter().map(|s| s.load).collect();
    assert!(loads.contains(&spot(&b, "scout")), "another node has room");
    // The coder only loads early if nothing has to go.
    let (mut b, t) = brain();
    use_once(&mut b, "planner", t);
    b.announce(&Demand { stand_ins: vec![], ..demand("coder", 8, "planner") }, at(t, 500));
    assert!(b.pump(at(t, 500)).is_empty());
}

#[test]
fn only_what_is_necessary_is_unloaded() {
    let (mut b, t) = brain();
    use_once(&mut b, "planner", t);
    let helper = use_once(&mut b, "helper", t);
    b.arrive("coder", at(t, 100));
    let swaps = b.pump(at(t, 100));
    assert_eq!(swaps.len(), 1);
    assert_eq!(swaps[0].unload, vec![spot(&b, "planner")]);
    assert_eq!(b.spots[helper].state, State::Ready);
}

#[test]
fn a_failed_load_fails_the_request_and_is_tried_again_later() {
    let (mut b, t) = brain();
    let ticket = b.arrive("scout", t);
    b.pump(t);
    b.loaded(spot(&b, "scout"), Err("out of memory".into()), t);
    assert!(matches!(b.take(ticket, t), Take::Failed(text) if text.contains("out of memory")));
    b.arrive("scout", at(t, 5));
    assert!(b.pump(at(t, 5)).is_empty());
    assert_eq!(b.pump(at(t, 40)).len(), 1);
}

#[test]
fn settings_that_can_never_work_are_refused() {
    let too_big = RIG.replace("needs = { cards = 1 } }]", "needs = { cards = 4 } }]");
    assert!(SchedConfig::parse(&too_big).unwrap_err().to_string().contains("never load"));
    let blocked = RIG.replace("needs = { cards = 1 } }]", "needs = { cards = 2 }, keep = true }]");
    assert!(SchedConfig::parse(&blocked).is_err());
    assert!(SchedConfig::parse(&RIG.replace("node = \"mini\"", "node = \"gone\"")).is_err());
}

// ----- the whole proxy -----

#[derive(Default)]
struct Swapper {
    loaded: BTreeSet<String>,
    log: Vec<String>,
}

type Shared = Arc<Mutex<Swapper>>;

/// A llama-swap that only remembers what was asked of it.
async fn fake_llama_swap() -> (String, Shared) {
    let shared = Shared::default();
    let app = Router::new()
        .route(
            "/running",
            get(|AxState(s): AxState<Shared>| async move {
                let list: Vec<Value> = s.lock().unwrap().loaded.iter().map(|m| json!({"model": m, "state": "ready"})).collect();
                Json(json!({"running": list}))
            }),
        )
        .route(
            "/upstream/{model}/health",
            get(|AxState(s): AxState<Shared>, Path(m): Path<String>| async move {
                let millis = if m.starts_with("slow") { 2500 } else { 200 };
                tokio::time::sleep(Duration::from_millis(millis)).await;
                let mut s = s.lock().unwrap();
                s.log.push(format!("load {m}"));
                s.loaded.insert(m);
                "ok"
            }),
        )
        .route(
            "/api/models/unload/{model}",
            post(|AxState(s): AxState<Shared>, Path(m): Path<String>| async move {
                let mut s = s.lock().unwrap();
                s.log.push(format!("unload {m}"));
                s.loaded.remove(&m);
                "OK"
            }),
        )
        .route(
            "/v1/chat/completions",
            post(|AxState(s): AxState<Shared>, Json(body): Json<Value>| async move {
                let model = body["model"].as_str().unwrap().to_string();
                assert!(s.lock().unwrap().loaded.contains(&model), "request for a model that is not loaded");
                if body["stream"] == json!(true) {
                    ([("content-type", "text/event-stream")], format!("data: {{\"model\":\"{model}\"}}\n\ndata: [DONE]\n\n"))
                } else {
                    ([("content-type", "application/json")], json!({"model": model}).to_string())
                }
            }),
        )
        .with_state(shared.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, shared)
}

async fn start(node: &str, extra: &str) -> (String, CancellationToken) {
    let config = SchedConfig::parse(&format!(
        r#"
        {extra}
        [rules]
        idle_grace_secs = 0
        min_stay_secs = 0
        poll_secs = 1
        [nodes.box]
        kind = "llama-swap"
        url = "{node}"
        capacity = {{ gpu = 1 }}
        [models.coder]
        at = [{{ node = "box", id = "small-coder", needs = {{ gpu = 1 }} }}]
        [models.planner]
        at = [{{ node = "box", id = "big-planner", needs = {{ gpu = 1 }} }}]
        "#
    ))
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let cancel = CancellationToken::new();
    tokio::spawn(serve(Scheduler::new(config).unwrap(), listener, cancel.clone()));
    (url, cancel)
}

fn client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(20)).build().unwrap()
}

async fn chat(url: &str, model: &str, stream: bool) -> (u16, String) {
    let reply = client().post(format!("{url}/v1/chat/completions")).json(&json!({"model": model, "stream": stream, "messages": []})).send().await.unwrap();
    (reply.status().as_u16(), reply.text().await.unwrap())
}

#[tokio::test]
async fn the_proxy_loads_swaps_and_forwards() {
    let (node, fake) = fake_llama_swap().await;
    let (url, _stop) = start(&node, "").await;
    assert_eq!(chat(&url, "coder", false).await, (200, r#"{"model":"small-coder"}"#.into()));
    let (status, text) = chat(&url, "planner", true).await;
    assert_eq!(status, 200);
    assert!(text.contains("big-planner") && text.contains("[DONE]"), "{text}");
    assert_eq!(fake.lock().unwrap().log, ["load small-coder", "unload small-coder", "load big-planner"]);
    assert_eq!(chat(&url, "unknown", false).await.0, 404);

    // Many requests for both models at once: each one gets its answer.
    let all = futures_util::future::join_all((0..12).map(|i| {
        let url = url.clone();
        async move { chat(&url, if i % 2 == 0 { "coder" } else { "planner" }, i % 3 == 0).await }
    }))
    .await;
    assert!(all.iter().all(|(s, t)| *s == 200 && (t.contains("small-coder") || t.contains("big-planner"))), "{all:?}");
    let swaps = fake.lock().unwrap().log.len();
    assert!(swaps < 12, "requests for one model share a load, {swaps} steps");

    let status: Value = client().get(format!("{url}/status")).send().await.unwrap().json().await.unwrap();
    assert_eq!(status["spots"].as_array().unwrap().len(), 2);
    assert!(status["spots"].as_array().unwrap().iter().all(|s| s["in_flight"] == 0 && s["queued"] == 0), "{status}");
}

#[tokio::test]
async fn a_request_does_not_give_up_while_its_model_loads() {
    let (node, _fake) = fake_llama_swap().await;
    let config =
        SchedConfig::parse(&format!("[rules]\nqueue_timeout_secs = 1\n[nodes.box]\nkind = \"llama-swap\"\nurl = \"{node}\"\n[models.slow]\nat = [{{ node = \"box\" }}]\n"))
            .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let cancel = CancellationToken::new();
    tokio::spawn(serve(Scheduler::new(config).unwrap(), listener, cancel.clone()));
    assert_eq!(chat(&url, "slow", false).await, (200, r#"{"model":"slow"}"#.into()));
}

#[tokio::test]
async fn scratchcrew_asks_the_scheduler_which_model_to_use() {
    let (node, _fake) = fake_llama_swap().await;
    let (url, _stop) = start(&node, "").await;
    chat(&url, "planner", false).await;
    let scratchcrew: scratchcrew_config::config::Config = toml::from_str(&format!("[llm]\nscheduler = \"{url}\"\n[roles.coder]\nstand_ins = [\"planner\"]\n")).unwrap();
    // One job: the loaded planner does it. The load of the coder would take longer.
    let one = scratchcrew_config::schedule::choose(&scratchcrew, "coder", 1, false).await.unwrap();
    assert_eq!(one.model, "planner", "{:?}", one.note);
}

#[tokio::test]
async fn the_scheduler_names_the_smallest_context_of_a_model() {
    let (node, fake) = fake_llama_swap().await;
    let extra = format!(
        "[nodes.mini]\nkind = \"always\"\nurl = \"{node}\"\n\
         [models.wide]\ncontext_window = 100000\n\
         at = [{{ node = \"mini\" }}, {{ node = \"mini\", id = \"narrow\", context_window = 30000 }}]\n"
    );
    let (url, _stop) = start(&node, &extra).await;
    let scratchcrew: scratchcrew_config::config::Config = toml::from_str(&format!("[llm]\nscheduler = \"{url}\"\n[roles.coder]\nmodel = \"wide\"\n")).unwrap();
    // The server may need a moment before it answers.
    chat(&url, "wide", false).await;
    let asked = scratchcrew_config::schedule::choose(&scratchcrew, "coder", 1, false).await.unwrap();
    assert_eq!(asked.limits.context_window, 30000, "{:?}", asked.note);
    let sized = scratchcrew_config::schedule::given(&scratchcrew, "coder", "wide").await.unwrap();
    assert_eq!(sized.limits.context_window, 30000);
    // A question for the size only loads nothing.
    scratchcrew_config::schedule::given(&scratchcrew, "coder", "planner").await.unwrap();
    assert!(fake.lock().unwrap().log.is_empty(), "{:?}", fake.lock().unwrap().log);
}

#[tokio::test]
async fn a_token_closes_the_scheduler() {
    let (node, _fake) = fake_llama_swap().await;
    // PATH is always set, so it serves as a token for this test.
    let (url, _stop) = start(&node, "token_env = \"PATH\"").await;
    assert_eq!(chat(&url, "coder", false).await.0, 401);
    assert_eq!(client().get(format!("{url}/health")).send().await.unwrap().status(), 200);
    let reply = client().get(format!("{url}/v1/models")).bearer_auth(std::env::var("PATH").unwrap()).send().await.unwrap();
    assert_eq!(reply.status(), 200);
}
