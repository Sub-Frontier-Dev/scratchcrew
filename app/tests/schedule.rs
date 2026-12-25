//! Model choice with the built-in default and with a fake external scheduler.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::{Json, Router, routing::post};
use scratchcrew_base::prompts::{Code, Files, Persona};
use scratchcrew_config::config::Config;
use scratchcrew_config::roles::Role;
use scratchcrew_config::schedule::{Choice, choose, given};
use scratchcrew_worker::crewhand;
use serde_json::{Value, json};

/// A scheduler that gives the replies one after another and records each demand.
async fn scheduler(replies: Vec<Value>) -> (String, Arc<Mutex<Vec<Value>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let record = seen.clone();
    let replies = Arc::new(Mutex::new(replies.into_iter()));
    let app = Router::new().route(
        "/v1/plan",
        post(move |Json(demand): Json<Value>| async move {
            record.lock().unwrap().push(demand);
            Json(replies.lock().unwrap().next().unwrap_or(json!({})))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (address, seen)
}

fn config(scheduler: &str) -> Config {
    toml::from_str(&format!(
        r#"
        [llm]
        scheduler = "{scheduler}"
        scheduler_wait_secs = 2
        [roles.coder]
        model = "vendor/small-coder"
        stand_ins = ["planner"]
        [roles.planner]
        model = "big"
        context_window = 262144
        effort = "max"
        efforts = {{ low = "low", max = "xhigh" }}
        "#
    ))
    .unwrap()
}

#[tokio::test]
async fn without_a_scheduler_each_role_gets_its_own_model() {
    let choice = choose(&config(""), "coder", 8, false).await.unwrap();
    assert_eq!(choice.model, "vendor/small-coder");
    // A role without settings uses its name as the model name.
    assert_eq!(choose(&Config::default(), "scout", 1, false).await.unwrap().model, "scout");
    assert!(choose(&Config::default(), "chef", 1, false).await.is_err());
}

#[tokio::test]
async fn one_model_of_llm_serves_each_role_without_its_own() {
    let config: Config = toml::from_str("[llm]\nmodel = \"one-local-model\"\n[roles.planner]\nmodel = \"big\"\n").unwrap();
    assert_eq!(choose(&config, "coder", 1, false).await.unwrap().model, "one-local-model");
    assert_eq!(choose(&config, "task-reviewer", 1, false).await.unwrap().model, "one-local-model");
    assert_eq!(choose(&config, "planner", 1, false).await.unwrap().model, "big");
}

#[tokio::test]
async fn the_scheduler_gets_the_demand_and_can_name_a_stand_in() {
    let (url, seen) = scheduler(vec![json!({"model": "big", "reason": "already loaded"})]).await;
    let choice = choose(&config(&url), "coder", 1, true).await.unwrap();
    assert_eq!(choice.model, "big");
    assert_eq!(choice.limits.context_window, 262144, "limits follow the model");
    assert_eq!(
        seen.lock().unwrap()[0],
        json!({"version": 1, "role": "coder", "model": "vendor/small-coder", "context_window": 131072,
               "jobs": 1, "can_wait": true,
               "stand_ins": [{"role": "planner", "model": "big", "context_window": 262144}]})
    );
}

#[tokio::test]
async fn the_scheduler_names_the_context_that_the_server_gives() {
    let mut settings = config("");
    settings.roles.get_mut("coder").unwrap().max_tokens = Some(16000);
    let (url, _) = scheduler(vec![json!({"model": "vendor/small-coder", "context_window": 20000})]).await;
    settings.llm.scheduler = url;
    let choice = choose(&settings, "coder", 1, false).await.unwrap();
    assert_eq!(choice.limits.context_window, 20000);
    assert_eq!(choice.limits.max_tokens, Some(10000), "the answer leaves room for the question");

    // A decided model: the scheduler is asked for the size only.
    let (url, seen) = scheduler(vec![json!({"context_window": 65536}), json!({"model": "other", "context_window": 8})]).await;
    settings.llm.scheduler = url;
    let choice = given(&settings, "coder", "big").await.unwrap();
    assert_eq!((choice.model.as_str(), choice.limits.context_window), ("big", 65536));
    assert_eq!(choice.limits.efforts["max"], "xhigh", "the limits are those of the stand-in with this model");
    assert_eq!(seen.lock().unwrap()[0]["jobs"], 0);
    // A size for another model does not count.
    assert_eq!(given(&settings, "coder", "big").await.unwrap().limits.context_window, 262144);
}

#[test]
fn a_second_try_goes_one_effort_level_up() {
    let mut role = Role::resolve(&config(""), "planner").unwrap();
    role.effort = Some("low".into());
    assert!(role.raise_effort());
    assert_eq!(role.effort.as_deref(), Some("max"), "the next level that the settings name");
    assert!(!role.raise_effort());
    role.effort = None;
    assert!(role.raise_effort());
    assert_eq!(role.effort.as_deref(), Some("max"));
    assert!(!Role::resolve(&config(""), "scout").unwrap().raise_effort(), "no effort names, no step");
}

#[tokio::test]
async fn waiting_ends_with_a_model_or_a_clear_error() {
    let (url, seen) = scheduler(vec![json!({"retry_after_secs": 1}), json!({"model": "vendor/small-coder"})]).await;
    assert_eq!(choose(&config(&url), "coder", 8, false).await.unwrap().model, "vendor/small-coder");
    assert_eq!(seen.lock().unwrap().len(), 2);

    let (url, _) = scheduler(vec![json!({"retry_after_secs": 50, "reason": "loading"})]).await;
    let error = choose(&config(&url), "coder", 8, false).await.unwrap_err().to_string();
    assert!(error.contains("loading"), "{error}");
}

#[tokio::test]
async fn a_broken_scheduler_does_not_stop_the_work() {
    let choice = choose(&config("http://127.0.0.1:9"), "coder", 1, false).await.unwrap();
    assert_eq!(choice.model, "vendor/small-coder");
    assert!(choice.note.unwrap().contains("did not answer"));
}

/// The planner with its helpers, each with the model that its own role names.
async fn helpers(config: &Config, names: &[&str]) -> Vec<crewhand::Helper> {
    let mut found = Vec::new();
    for name in names {
        found.push((name.to_string(), choose(config, name, 8, false).await.unwrap()));
    }
    found
}

fn persona(role: &str, code: Code) -> Persona {
    Persona { role: role.into(), text: format!("You are a {role}."), skills: vec![], code, files: Files::Read, helper_use: Some(format!("work of a {role}")) }
}

/// The models part of the config of crewhand of a planner, as `scratchcrew delegate` writes it.
fn part(config: &Config, main: &Choice, helpers: &[crewhand::Helper], persona: &Persona, skills: Option<&Path>, loaded: &[(Persona, Option<PathBuf>)]) -> Value {
    let worker_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../worker");
    let m = scratchcrew_worker::crewhand::Models {
        config,
        main,
        helpers,
        most: 8,
        persona,
        main_skills: skills,
        loaded,
        planned_minutes: 45,
        worker_dir: &worker_dir,
        resume_later: true,
        web: None,
    };
    serde_json::to_value(scratchcrew_worker::crewhand::models(&m).unwrap()).unwrap()
}

#[tokio::test]
async fn the_models_part_names_the_models_and_the_helpers() {
    let mut config = config("");
    let scout = config.roles.entry("scout".into()).or_default();
    scout.model = Some("big".into());
    scout.effort = Some("minimal".into());
    scout.efforts = [("minimal".to_string(), "none".to_string())].into();
    let planner = choose(&config, "planner", 1, false).await.unwrap();
    let loaded = vec![(persona("scout", Code::Short), None), (persona("code-researcher", Code::Full), None)];
    let part = part(&config, &planner, &helpers(&config, &["scout", "code-researcher"]).await, &persona("planner", Code::Full), None, &loaded);
    let endpoint = &part["endpoint"];
    assert_eq!(endpoint["retry"]["max"], 10);
    assert_eq!(endpoint["idle_timeout_ms"], 1_500_000);
    assert_eq!(endpoint["base_url"], "http://127.0.0.1:4000/v1");
    // The scout runs on the model of the planner, and each of the two has an entry with its own effort names.
    let entry = |n: usize| (part["models"][n]["name"].as_str(), part["models"][n]["id"].as_str());
    assert_eq!((entry(0), &part["models"][0]["efforts"]), ((Some("planner"), Some("big")), &json!({"low": "low", "max": "xhigh", "off": null})));
    assert_eq!((entry(1), &part["models"][1]["efforts"]["minimal"]), ((Some("scout"), Some("big")), &json!("none")));
    // Without its own settings, the code researcher uses the model of the researcher.
    assert_eq!(entry(2), (Some("code-researcher"), Some("researcher")));
    assert_eq!((part["agent"]["model"].as_str(), part["agent"]["effort"].as_str()), (Some("planner"), Some("max")));
    let roles = &part["helpers"]["roles"];
    assert_eq!((roles[0]["tool"].as_str(), roles[0]["model"].as_str(), roles[0]["effort"].as_str()), (Some("start_scout"), Some("scout"), Some("minimal")));
    assert_eq!(roles[1]["tool"], "start_code_researcher");
    assert_eq!(part["helpers"]["max_active"], 8);
    // A window below a fixed spare room of 65536 tokens still gets its history shortened.
    assert_eq!(part["models"][0]["compaction"], json!({"headroom_tokens": 32768, "summary_max_tokens": 32768}));
    assert_eq!(Role::resolve(&config, "coder").unwrap().helpers, None);
    let planner_helpers = Role::resolve(&config, "planner").unwrap().helpers.unwrap().0;
    assert_eq!(planner_helpers, ["scout", "researcher", "code-researcher"]);
    for none in ["[roles.planner]\nmax_helpers = 0", "[roles.planner]\nhelper_roles = []", "[roles.senior]\nmax_helpers = 0\n[roles.planner]\nhelper_roles = []"] {
        let config: Config = toml::from_str(none).unwrap();
        assert_eq!(Role::resolve(&config, "planner").unwrap().helpers, None, "{none}: no helper can start, so the role has none");
    }
    let senior: Config = toml::from_str("[roles.senior]\nmax_helpers = 0").unwrap();
    assert_eq!(Role::resolve(&senior, "senior").unwrap().helpers, None);
}

#[tokio::test]
async fn helpers_get_their_own_prompt_skills_and_tools() {
    let config = config("");
    let planner = choose(&config, "planner", 1, false).await.unwrap();
    let main = Persona { skills: vec!["researching".into()], ..persona("planner", Code::Full) };
    let loaded = vec![(persona("scout", Code::Short), Some(PathBuf::from("/run/helper"))), (persona("researcher", Code::None), None)];
    assert_eq!(crewhand::code_tools(&main, &loaded), "manage,short");
    let part = part(&config, &planner, &helpers(&config, &["scout", "researcher"]).await, &main, Some(Path::new("/run/skills")), &loaded);
    let prompt = part["agent"]["persona"].as_str().unwrap();
    assert!(prompt.starts_with("You are a planner."));
    assert!(prompt.contains("- `start_scout`: work of a scout"), "{prompt}");
    assert!(prompt.contains("- `start_researcher`: work of a researcher"), "{prompt}");
    assert_eq!(part["agent"]["skill_dirs"], json!(["/run/skills"]));
    let (scout, researcher) = (&part["helpers"]["roles"][0], &part["helpers"]["roles"][1]);
    assert_eq!(scout["persona"], "You are a scout.");
    assert_eq!(
        scout["hide_tools"],
        json!([
            "start_",
            "mcp__web__search_graph",
            "mcp__web__query_graph",
            "mcp__web__trace_path",
            "mcp__web__get_code_snippet",
            "mcp__web__get_graph_schema",
            "mcp__web__get_architecture",
            "mcp__web__search_code",
            "mcp__web__list_projects",
            "mcp__web__index_status",
            "mcp__web__code_libraries",
            "mcp__web__code_index"
        ])
    );
    assert_eq!(scout["skill_dirs"], json!(["/run/helper", "/run/skills"]));
    assert_eq!(
        researcher["hide_tools"],
        json!([
            "start_",
            "mcp__web__search_graph",
            "mcp__web__query_graph",
            "mcp__web__trace_path",
            "mcp__web__get_code_snippet",
            "mcp__web__get_graph_schema",
            "mcp__web__get_architecture",
            "mcp__web__search_code",
            "mcp__web__list_projects",
            "mcp__web__index_status",
            "mcp__web__code_"
        ])
    );
}

#[test]
fn a_worker_gets_the_code_tools_of_its_role() {
    for (role, code, offered) in [("scout", Code::Short, "short"), ("researcher", Code::None, "none"), ("coder", Code::Full, "manage")] {
        assert_eq!(crewhand::code_tools(&persona(role, code), &[]), offered, "{role}");
    }
}

#[tokio::test]
async fn thinking_budgets_go_into_the_endpoint_only_when_set() {
    let mut config = config("");
    let planner = choose(&config, "planner", 1, false).await.unwrap();
    let main = persona("planner", Code::Full);
    let endpoint = part(&config, &planner, &[], &main, None, &[])["endpoint"].clone();
    assert!(endpoint.get("thinking_budget").is_none());

    config.llm.thinking_budgets = Some(scratchcrew_config::config::ThinkingBudgets { minimal: 500, low: 1000, medium: 3000, high: 6000 });
    let endpoint = part(&config, &planner, &[], &main, None, &[])["endpoint"].clone();
    assert_eq!(endpoint["thinking_budget"], json!({"field": "thinking_token_budget", "by_effort": {"minimal": 500, "low": 1000, "medium": 3000, "high": 6000}}));
}

#[test]
fn parallel_tells_how_many_workers_of_a_role_run_at_once() {
    let config: Config = toml::from_str("[roles.coder]\nparallel = 32\n").unwrap();
    assert_eq!(Role::resolve(&config, "coder").unwrap().parallel, Some(32));
    assert_eq!(Role::resolve(&config, "senior").unwrap().parallel, None);
}
