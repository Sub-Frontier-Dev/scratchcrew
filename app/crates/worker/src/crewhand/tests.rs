//! The tests of the config of crewhand that scratchcrew writes for a worker.

use super::*;
use crate::harness::{Mode, Switches, Worker};
use scratchcrew_testing::Folder;

fn shipped() -> PathBuf {
    std::path::absolute(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker")).unwrap()
}

fn choice(config: &Config, role: &str) -> Choice {
    let limits = Role::resolve(config, role).unwrap();
    Choice { model: limits.model.clone(), limits, note: None }
}

#[test]
fn the_server_of_a_role_with_the_setting_parallel_serves_that_many_requests() {
    // crewhand refuses 0, which scratchcrew reads as 1.
    for (set, written) in [(2, 2), (1, 1), (0, 1)] {
        let mut config = Config::default();
        config.llm.base_url = "http://m/v1".into();
        config.roles.entry("senior".into()).or_default().parallel = Some(set);
        let main = choice(&config, "senior");
        let persona = scratchcrew_base::prompts::load(&shipped(), "senior").unwrap();
        let m = Models {
            config: &config,
            main: &main,
            helpers: &[],
            most: 3,
            persona: &persona,
            main_skills: None,
            loaded: &[],
            planned_minutes: 20,
            worker_dir: &shipped(),
            resume_later: true,
            after_wait: false,
            web: None,
        };
        let part = serde_json::to_value(models(&m).unwrap()).unwrap();
        assert_eq!(part["endpoint"]["parallel"], written, "parallel = {set}");
    }
}

#[test]
fn each_server_gets_the_stream_limit_of_its_address_or_its_setting() {
    let mut config = Config::default();
    config.llm.base_url = "https://router.example.org/v1".into();
    assert_eq!(endpoint(&config, None).idle_timeout_ms, 300_000, "a hosted service");
    config.llm.scheduler = "http://127.0.0.1:9000".into();
    assert_eq!(endpoint(&config, None).idle_timeout_ms, 1_500_000, "a request can wait for the scheduler");
    let local = scratchcrew_config::config::Server { base_url: "http://127.0.0.1:8080/v1".into(), ..Default::default() };
    assert_eq!(named("local", &local).idle_timeout_ms, 1_500_000);
    let set = scratchcrew_config::config::Server { base_url: "https://api.example.org/v1".into(), idle_timeout_secs: Some(90), ..Default::default() };
    assert_eq!(named("set", &set).idle_timeout_ms, 90_000);
}

#[test]
fn the_cap_of_a_read_call_is_written_only_when_it_is_set() {
    let output = |cap| serde_json::to_value(ToolOutput { inline_bytes: 1, read_bytes: 2, read_call_bytes: cap, own_limit: OWN_LIMIT }).unwrap();
    assert_eq!(output(Some(24576))["read_call_bytes"], 24576);
    assert!(output(None).get("read_call_bytes").is_none());
    let config: Config = toml::from_str("[worker]\nread_call_bytes = 24576\n").unwrap();
    assert_eq!((config.worker.read_call_bytes, Config::default().worker.read_call_bytes), (Some(24576), None));
}

#[test]
fn an_endpoint_names_the_store_field_only_when_it_stays_out() {
    let strict: scratchcrew_config::config::Server = toml::from_str("base_url = \"http://strict/v1\"\nsend_store = false\n").unwrap();
    let plain: scratchcrew_config::config::Server = toml::from_str("base_url = \"http://plain/v1\"\n").unwrap();
    assert_eq!(serde_json::to_value(named("strict", &strict)).unwrap()["send_store"], false);
    assert!(serde_json::to_value(named("plain", &plain)).unwrap().get("send_store").is_none());
    let config: Config = toml::from_str("[llm]\nbase_url = \"http://strict/v1\"\nsend_store = false\n").unwrap();
    assert_eq!(serde_json::to_value(endpoint(&config, None)).unwrap()["send_store"], false);
    assert!(serde_json::to_value(endpoint(&Config::default(), None)).unwrap().get("send_store").is_none());
}

#[test]
fn a_role_can_name_its_own_server_and_whether_its_reasoning_goes_back() {
    let text = r#"
[llm]
base_url = "http://router/v1"
api_key_env = "ROUTER_KEY"
extra_body = { provider = { order = ["a"], allow_fallbacks = false } }

[endpoints.sub]
base_url = "http://sub/v1/"
api_key_env = "SUB_KEY"
headers = { "User-Agent" = "scratchcrew-worker/1" }
session_header = "x-session"
record_headers = ["x-request-id"]

[roles.senior]
model = "lead-model"
endpoint = "sub"
reasoning_history = "keep"
reasoning_field = "reasoning_content"
max_tokens_field = "max_tokens"
compact_at_end_tokens = 65536

[roles.researcher]
model = "helper-model"
reasoning_history = "drop"
"#;
    let config: Config = toml::from_str(text).unwrap();
    let main = choice(&config, "senior");
    let helpers: Vec<Helper> = vec![("researcher".to_string(), choice(&config, "researcher"))];
    let persona = scratchcrew_base::prompts::load(&shipped(), "senior").unwrap();
    let loaded = vec![(scratchcrew_base::prompts::load(&shipped(), "researcher").unwrap(), None)];
    let m = Models {
        config: &config,
        main: &main,
        helpers: &helpers,
        most: 3,
        persona: &persona,
        main_skills: None,
        loaded: &loaded,
        planned_minutes: 20,
        worker_dir: &shipped(),
        resume_later: true,
        after_wait: false,
        web: None,
    };
    let part = serde_json::to_value(models(&m).unwrap()).unwrap();
    assert_eq!(part["endpoint"]["extra_body"], json!({"provider": {"order": ["a"], "allow_fallbacks": false}}), "the main server gets the fields of [llm]");
    let sub = &part["endpoints"][0];
    assert_eq!((sub["name"].as_str(), sub["base_url"].as_str(), sub["api_key_env"].as_str()), (Some("sub"), Some("http://sub/v1"), Some("SUB_KEY")));
    assert_eq!((sub["headers"]["User-Agent"].as_str(), sub["session_header"].as_str()), (Some("scratchcrew-worker/1"), Some("x-session")));
    assert_eq!(part["endpoints"].as_array().unwrap().len(), 1, "only the servers that its models use");
    let by_id = |id: &str| part["models"].as_array().unwrap().iter().find(|m| m["id"] == id).unwrap().clone();
    assert_eq!((by_id("lead-model")["endpoint"].as_str(), by_id("lead-model")["reasoning_history"].as_str()), (Some("sub"), Some("keep")));
    assert_eq!(by_id("lead-model")["reasoning_field"], "reasoning_content", "one word stays one word");
    assert_eq!(by_id("lead-model")["max_tokens_field"], "max_tokens");
    assert_eq!(sub["record_headers"], json!(["x-request-id"]));
    assert!(sub.get("session_body_fields").is_none() && sub.get("session_scope").is_none(), "a setting that is not given is not written");
    let listed: Config = toml::from_str(
        "[llm]\nsession_header = [\"x-a\", \"x-b\"]\nsession_body_fields = [\"prompt_cache_key\"]\nsession_scope = \"root\"\n[roles.coder]\nreasoning_field = [\"reasoning_content\", \"reasoning\"]\n",
    )
    .unwrap();
    let written = serde_json::to_value(endpoint(&listed, None)).unwrap();
    assert_eq!((&written["session_header"], &written["session_body_fields"], &written["session_scope"]), (&json!(["x-a", "x-b"]), &json!(["prompt_cache_key"]), &json!("root")));
    let coder = serde_json::to_value(super::model("coder", "coder-model", &Role::resolve(&listed, "coder").unwrap(), super::Waits { later: false, before: false })).unwrap();
    assert_eq!(coder["reasoning_field"], json!(["reasoning_content", "reasoning"]), "a list stays a list");
    let wrong = toml::from_str::<Config>("[roles.coder]\nreasoning_field = [\"thoughts\"]\n").unwrap_err().to_string();
    assert!(wrong.contains("unknown variant `thoughts`"), "{wrong}");
    assert_eq!(by_id("lead-model")["compaction"]["end_above_tokens"], 65536);
    assert!(by_id("helper-model")["compaction"].get("end_above_tokens").is_none(), "only the role that sets it");
    let helper_persona = |part: &Value| part["helpers"]["roles"][0]["persona"].as_str().unwrap().to_string();
    assert_eq!(helper_persona(&part), loaded[0].0.text, "without a closed web the persona stays");
    let closed = serde_json::to_value(models(&Models { web: Some("## The web\n\nweb_search does not work."), ..m }).unwrap()).unwrap();
    assert_eq!(helper_persona(&closed), format!("{}\n\n## The web\n\nweb_search does not work.", loaded[0].0.text), "a helper reads the section of its worker");
    let at_once = serde_json::to_value(models(&Models { resume_later: false, ..m }).unwrap()).unwrap();
    let lead = at_once["models"].as_array().unwrap().iter().find(|m| m["id"] == "lead-model").unwrap();
    assert!(lead["compaction"].get("end_above_tokens").is_none(), "no compaction at the end of a turn that the next one follows at once");
    assert_eq!(lead["compaction"]["headroom_tokens"], by_id("lead-model")["compaction"]["headroom_tokens"], "the compaction of a full window stays");
    assert_eq!((by_id("helper-model").get("endpoint"), by_id("helper-model")["reasoning_history"].as_str()), (None, Some("drop")));
    let unknown: Config = toml::from_str("[roles.coder]\nendpoint = \"nowhere\"\n").unwrap();
    let error = format!("{:#}", Role::resolve(&unknown, "coder").unwrap_err());
    assert!(error.contains("nowhere") && error.contains("[endpoints"), "{error}");
}

#[test]
fn each_server_gets_the_smallest_parallel_of_the_roles_that_use_it() {
    // The lead and its helper, each with its server (`sub` or none for `[llm]`) and its `parallel`.
    let written = |lead: (Option<&str>, Option<u32>), helper: (Option<&str>, Option<u32>)| {
        let role = |name: &str, (server, parallel): (Option<&str>, Option<u32>)| {
            let server = server.map(|s| format!("endpoint = \"{s}\"\n")).unwrap_or_default();
            let parallel = parallel.map(|p| format!("parallel = {p}\n")).unwrap_or_default();
            format!("[roles.{name}]\nmodel = \"{name}-model\"\n{server}{parallel}\n")
        };
        let text = format!("[llm]\nbase_url = \"http://router/v1\"\n\n[endpoints.sub]\nbase_url = \"http://sub/v1\"\n\n{}{}", role("senior", lead), role("researcher", helper));
        let config: Config = toml::from_str(&text).unwrap();
        let main = choice(&config, "senior");
        let helpers: Vec<Helper> = vec![("researcher".to_string(), choice(&config, "researcher"))];
        let persona = scratchcrew_base::prompts::load(&shipped(), "senior").unwrap();
        let loaded = vec![(scratchcrew_base::prompts::load(&shipped(), "researcher").unwrap(), None)];
        let m = Models {
            config: &config,
            main: &main,
            helpers: &helpers,
            most: 3,
            persona: &persona,
            main_skills: None,
            loaded: &loaded,
            planned_minutes: 20,
            worker_dir: &shipped(),
            resume_later: false,
            after_wait: false,
            web: None,
        };
        let part = serde_json::to_value(models(&m).unwrap()).unwrap();
        let named = part["endpoints"].as_array().and_then(|all| all.first()).map(|sub| sub["parallel"].clone()).unwrap_or(Value::Null);
        (part["endpoint"]["parallel"].clone(), named)
    };
    let none = Value::Null;
    for (case, lead, helper, main_server, sub) in [
        ("both on the main server", (None, Some(2)), (None, Some(4)), json!(2), none.clone()),
        ("the helper on its own server, with its own limit", (None, Some(1)), (Some("sub"), Some(3)), json!(1), json!(3)),
        ("the helper on its own server, without a limit", (None, Some(1)), (Some("sub"), None), json!(1), none.clone()),
        ("the lead on its own server, and the helper on the main one", (Some("sub"), Some(2)), (None, Some(1)), json!(1), json!(2)),
        ("the lead on its own server, and the main one without a limit", (Some("sub"), Some(2)), (None, None), none.clone(), json!(2)),
        ("both on the named server", (Some("sub"), Some(4)), (Some("sub"), Some(3)), none.clone(), json!(3)),
        ("a parallel of 0 counts as 1", (None, Some(0)), (Some("sub"), Some(0)), json!(1), json!(1)),
        ("no limit at all", (None, None), (Some("sub"), None), none.clone(), none.clone()),
    ] {
        assert_eq!(written(lead, helper), (main_server, sub), "{case}");
    }
}

#[test]
fn each_role_gets_its_own_model_entry_also_on_one_model() {
    let config: Config = toml::from_str(
        "[roles.planner]\nmodel = \"big\"\nmax_tokens = 128000\ncontext_window = 500000\n\
         [roles.researcher]\nmodel = \"big\"\nmax_tokens = 16000\ncontext_window = 200000\n\
         [roles.scout]\nmodel = \"small\"\nmax_tokens = 8000\n",
    )
    .unwrap();
    let main = choice(&config, "planner");
    let helpers: Vec<Helper> = ["researcher", "scout", "planner"].iter().map(|role| (role.to_string(), choice(&config, role))).collect();
    let entries = role_entries("planner", &main, &helpers);
    let written: Vec<Value> = entries
        .iter()
        .map(|(name, choice)| serde_json::to_value(super::model(name, &choice.model, &choice.limits, super::Waits { later: false, before: false })).unwrap())
        .collect();
    let short = |m: &Value| (m["name"].as_str().unwrap().to_string(), m["id"].as_str().unwrap().to_string(), m["max_tokens"].as_u64(), m["context_window"].as_u64());
    assert_eq!(
        written.iter().map(short).collect::<Vec<_>>(),
        [
            ("planner".to_string(), "big".to_string(), Some(128_000), Some(500_000)),
            ("researcher".to_string(), "big".to_string(), Some(16_000), Some(200_000)),
            ("scout".to_string(), "small".to_string(), Some(8000), written[2]["context_window"].as_u64()),
            ("planner-helper".to_string(), "big".to_string(), Some(128_000), Some(500_000)),
        ],
        "a helper keeps the limits of its role, and a helper of the role of its worker has a name of its own"
    );
}

#[test]
fn a_worker_reads_a_digest_of_an_output_over_the_setting_inline_output_bytes() {
    let (inline, read) = (scratchcrew_config::config::INLINE_OUTPUT_BYTES, scratchcrew_config::config::READ_BYTES);
    for (text, written) in [
        ("", (inline, read)),
        ("[worker]\ninline_output_bytes = 64000", (64000, read)),
        ("[worker]\ninline_output_bytes = 1024\nread_bytes = 0", (1024, 0)),
        ("[worker]\nread_bytes = 32768", (inline, 32768)),
    ] {
        let config: Config = toml::from_str(text).unwrap();
        let main = choice(&config, "coder");
        let persona = scratchcrew_base::prompts::load(&shipped(), "coder").unwrap();
        let m = Models {
            config: &config,
            main: &main,
            helpers: &[],
            most: 3,
            persona: &persona,
            main_skills: None,
            loaded: &[],
            planned_minutes: 20,
            worker_dir: &shipped(),
            resume_later: true,
            after_wait: false,
            web: None,
        };
        let part = serde_json::to_value(models(&m).unwrap()).unwrap();
        assert_eq!(part["tool_output"], serde_json::json!({"inline_bytes": written.0, "read_bytes": written.1, "own_limit": ["mcp__web__docs_search"]}), "{text:?}");
    }
}

#[test]
fn the_models_part_names_the_models_the_prompts_and_the_helpers() {
    let mut config = Config::default();
    config.llm.base_url = "http://m/v1/".into();
    config.llm.api_key_env = "KEY".into();
    config.roles.entry("scout".into()).or_default().efforts = [("low".to_string(), "low".to_string())].into();
    let main = choice(&config, "planner");
    let helpers: Vec<Helper> = ["scout", "researcher"].iter().map(|r| (r.to_string(), choice(&config, r))).collect();
    let persona = scratchcrew_base::prompts::load(&shipped(), "planner").unwrap();
    let loaded: Vec<(Persona, Option<PathBuf>)> = vec![
        (scratchcrew_base::prompts::load(&shipped(), "scout").unwrap(), Some("/run/helper-skills-scout".into())),
        (scratchcrew_base::prompts::load(&shipped(), "researcher").unwrap(), None),
    ];
    let m = Models {
        config: &config,
        main: &main,
        helpers: &helpers,
        most: 3,
        persona: &persona,
        main_skills: Some(Path::new("/run/skills")),
        loaded: &loaded,
        planned_minutes: 20,
        worker_dir: &shipped(),
        resume_later: true,
        after_wait: false,
        web: None,
    };
    let part = serde_json::to_value(models(&m).unwrap()).unwrap();
    assert_eq!(part["endpoint"]["base_url"], "http://m/v1", "the slash at the end goes");
    assert_eq!(part["endpoint"]["retry"], json!({"max": 10, "first_delay_ms": 1000, "max_delay_ms": 60000}));
    assert_eq!((part["endpoint"]["name"].as_str(), part["endpoint"]["idle_timeout_ms"].as_u64()), (Some("router"), Some(1_500_000)));
    assert!(part["endpoint"].get("parallel").is_none(), "a role without the setting parallel leaves the default of crewhand");
    let planner_model = &part["models"][0];
    assert_eq!(planner_model["compaction"], json!({"headroom_tokens": 16384, "summary_max_tokens": 16384}));
    assert_eq!(part["models"].as_array().unwrap().len(), 3, "planner, scout and researcher each name their own model");
    assert_eq!(part["models"][1]["efforts"], json!({"low": "low", "off": null}));
    assert_eq!((part["agent"]["write"].as_bool(), part["agent"]["edit"].as_bool()), (Some(false), Some(false)), "a planner only reads");
    assert_eq!(part["agent"]["persona"], persona_text(&shipped(), &persona, &loaded).unwrap());
    assert_eq!(part["agent"]["skill_dirs"], json!(["/run/skills"]));
    assert_eq!(part["helpers"]["max_active"], 3);
    let scout = &part["helpers"]["roles"][0];
    assert_eq!((scout["tool"].as_str(), scout["model"].as_str()), (Some("start_scout"), Some("scout")));
    assert_eq!(scout["hide_tools"], json!(hidden_from(scratchcrew_base::prompts::Code::Short)));
    assert_eq!(scout["skill_dirs"], json!(["/run/helper-skills-scout", "/run/skills"]), "its own skills first, then those of its worker");
    assert_eq!(part["helpers"]["roles"][1]["skill_dirs"], json!(["/run/skills"]), "a helper without skills of its own sees those of its worker");
    let folder = Folder::new("scratchcrew-models");
    let file = folder.join("models.json");
    write(&file, &models(&m).unwrap()).unwrap();
    assert_eq!(main_model(&file), Some(main.model.clone()), "the dashboard names the model of the worker");
    std::fs::remove_file(&file).unwrap();
    assert_eq!(main_model(&file), None);
    let alone = Models { main_skills: None, ..m };
    let part = serde_json::to_value(models(&alone).unwrap()).unwrap();
    assert_eq!(part["helpers"]["roles"][1]["skill_dirs"], json!([]), "a worker without skills gives none");
    assert_eq!(part["notes"], json!({"time_after_secs": 1200, "context": true, "continue_after_limit": {}}));
    assert!(part["prompts"]["rule-facts"].as_str().unwrap().contains("the code index"));
    // Each command of the sandbox has processes of its own, so a job is stopped by its tool.
    let jobs = part["prompts"]["rule-jobs"].as_str().unwrap();
    assert!(jobs.contains("job_kill") && jobs.contains("processes of its own") && jobs.contains("wait_for"), "{jobs}");
    assert!(part.get("hooks").is_none() && part.get("permission").is_none(), "the other part holds these");
}

fn run_dir(code: &str) -> Folder {
    let run = Folder::new("scratchcrew-crewhand");
    std::fs::write(run.join("code-tools"), code).unwrap();
    run
}

fn worker(run: &Path, role: &str) -> Worker {
    Worker {
        role: role.into(),
        worker_dir: shipped(),
        run: run.to_path_buf(),
        mode: Mode::WorkspaceWrite,
        repo: "/r".into(),
        task: "/t.md".into(),
        plan: Some("/p.md".into()),
        answers: Some("/p.answers.md".into()),
        task_no: Some("".into()),
        sandboxed: true,
        tmp: Some(run.join("tmp")),
        sessions: Some("/h/.scratchcrew/sessions/--w--".into()),
        hard_limit: Some("15m".into()),
    }
}

fn switches() -> Switches {
    Switches { index: true, build: true, ask: true, ask_seconds: Some("900".into()), crewhand_bin: "crewhand".into() }
}

#[test]
fn the_file_tools_show_the_folders_of_the_index_copies_so_that_a_later_copy_opens() {
    let run = run_dir("manage");
    let home = Folder::new("scratchcrew-copies");
    let inputs = scratchcrew_sandbox::sandbox::Inputs { home: home.to_path_buf(), cache: home.join(".cache/scratchcrew"), ..Default::default() };
    let view = scratchcrew_sandbox::sandbox::View::new(&inputs);
    let w = worker(&run, "coder");
    let s = Setup {
        worker: &w,
        switches: &switches(),
        scratchcrew: Path::new("/bin/scratchcrew"),
        url: "http://o/mcp".into(),
        view: Some(&view),
        work: Path::new("/w/tree"),
        own: "",
        user_hooks: &[],
        command_wait_secs: None,
    };
    let part = serde_json::to_value(super::worker(&s).unwrap()).unwrap();
    let shown: Vec<PathBuf> = serde_json::from_value(part["sandbox"]["shown"].clone()).unwrap();
    // Copies that the code index makes after the start of the worker, of a library and of a
    // source repository, lie in a folder that the file tools show. The before_tool hook then
    // judges each one with the view of that moment, as the runner of the commands does.
    for later in [".cache/scratchcrew/lib/lib-maven-made-later-1.0", ".cache/scratchcrew/src/src-github.com-o-r-v2"] {
        let file = home.join(later).join("action.yaml");
        assert!(shown.iter().any(|f| file.starts_with(f)), "{} in none of {shown:?}", file.display());
    }
    assert!(!shown.iter().any(|f| home.join(".cache/scratchcrew/repos/x.json").starts_with(f)), "only the folders of the copies");
}

#[test]
fn a_worker_with_helpers_gets_the_note_after_a_run_of_lookups_for_its_main_agent_only() {
    let run = run_dir("none");
    std::fs::write(run.join("crewhand-models.json"), r#"{"agent": {"model": "m"}, "helpers": {"max_active": 2, "roles": [{"tool": "start_scout"}]}}"#).unwrap();
    assert_eq!(scratchcrew_base::run_dir::RunDir(run.to_path_buf()).crewhand_models(), run.join("crewhand-models.json"), "the file of the models part");
    let w = Worker { mode: Mode::ReadOnly, ..worker(&run, "reviewer") };
    let s = Setup {
        worker: &w,
        switches: &switches(),
        scratchcrew: Path::new("/bin/scratchcrew"),
        url: "http://o/mcp".into(),
        view: None,
        work: Path::new("/w/tree"),
        own: "",
        user_hooks: &[],
        command_wait_secs: None,
    };
    let part = serde_json::to_value(super::worker(&s).unwrap()).unwrap();
    let hooks = part["hooks"].as_array().unwrap();
    let last = hooks.last().unwrap();
    let command = json!(["/bin/scratchcrew", "hook", "lookups", "--worker-dir", shipped().display().to_string(), "--run", run.display().to_string()]);
    assert_eq!((&last["event"], &last["command"], &last["helpers"]), (&json!("after_tool"), &command, &json!(false)));
    assert_eq!(hooks.len(), 3, "the fence, the note on the closed web and the note on lookups, without the code index: lookups of the web count too");
}

#[test]
fn the_hooks_of_the_user_for_the_role_come_before_the_fence() {
    let run = run_dir("none");
    let text = "[[hooks.worker]]\nevent = \"before_tool\"\ncommand = [\"/opt/fix\", \"-q\"]\nroles = [\"coder\"]\ntools = [\"read\"]\n\
                [[hooks.worker]]\nevent = \"run_end\"\ncommand = [\"/opt/log\"]\ntimeout_secs = 5\n\
                [[hooks.worker]]\nevent = \"after_tool\"\ncommand = [\"/opt/senior\"]\nroles = [\"senior\"]\n";
    let user = toml::from_str::<Config>(text).unwrap().hooks.worker;
    let hooks_of = |role: &str| {
        let w = worker(&run, role);
        let s = Setup {
            worker: &w,
            switches: &switches(),
            scratchcrew: Path::new("/bin/scratchcrew"),
            url: "http://o/mcp".into(),
            view: None,
            work: Path::new("/w/tree"),
            own: "",
            user_hooks: &user,
            command_wait_secs: None,
        };
        serde_json::to_value(super::worker(&s).unwrap()).unwrap()["hooks"].as_array().unwrap().clone()
    };
    let coder = hooks_of("coder");
    assert_eq!(coder[0], json!({"event": "before_tool", "command": ["/opt/fix", "-q"], "tools": ["read"], "timeout_secs": 30, "helpers": true}));
    assert_eq!(coder[1], json!({"event": "run_end", "command": ["/opt/log"], "timeout_secs": 5, "helpers": true}));
    assert_eq!((&coder[2]["command"][1], &coder[2]["command"][2]), (&json!("sandbox"), &json!("call")), "the fence comes after the hooks of the user");
    assert!(!coder.iter().any(|h| h["command"][0] == "/opt/senior"), "a hook of another role");
    let senior = hooks_of("senior");
    assert_eq!(senior.iter().map(|h| h["command"][0].clone()).take(2).collect::<Vec<_>>(), [json!("/opt/log"), json!("/opt/senior")]);
}

#[test]
fn the_worker_part_holds_the_hooks_and_the_command_tool() {
    let run = run_dir("manage");
    let view = scratchcrew_sandbox::sandbox::View {
        hidden: vec!["/home/u".into()],
        readable: vec!["/home/u/.cargo/bin".into()],
        writable: vec![scratchcrew_sandbox::sandbox::Writable { folder: "/home/u/.cache/scratchcrew/cargo/registry".into(), place: Some("/home/u/.cargo/registry".into()) }],
        masks: vec![
            scratchcrew_sandbox::sandbox::Mask { path: "/home/u/repo/.env".into(), folder: false },
            scratchcrew_sandbox::sandbox::Mask { path: "/home/u/repo/build".into(), folder: true },
        ],
        var_tmp: Some(run.join("tmp/.var-tmp")),
        ..Default::default()
    };
    let w = worker(&run, "coder");
    let s = Setup {
        worker: &w,
        switches: &switches(),
        scratchcrew: Path::new("/bin/scratchcrew"),
        url: "http://o/mcp".into(),
        view: Some(&view),
        work: Path::new("/w/tree"),
        own: "",
        user_hooks: &[],
        command_wait_secs: None,
    };
    let part = serde_json::to_value(super::worker(&s).unwrap()).unwrap();
    assert_eq!(part["permission"], "workspace-write");
    let mcp = &part["mcp"][0];
    assert_eq!((mcp["url"].as_str(), mcp["bearer_env"].as_str(), mcp["timeout_ms"].as_u64()), (Some("http://o/mcp"), Some("SCRATCHCREW_TOKEN"), Some(MCP_TIMEOUT_MS)));
    assert_eq!(mcp["headers"]["X-Scratchcrew-Code"], "manage");
    assert!(mcp["headers"]["X-Scratchcrew-Agent"].as_str().unwrap().starts_with("crewhand-scratchcrew-crewhand-"));
    assert_eq!(mcp["headers"]["X-Scratchcrew-Work"], "/w/tree");
    assert_eq!(part["limits"]["turn_timeout_secs"], 900 + BACKUP_MARGIN_SECS);
    assert_eq!(part["sessions"]["dir"], "/h/.scratchcrew/sessions/--w--");
    assert_eq!(part["sessions"]["labels"], json!({"role": "coder"}), "the session of a worker carries its role");
    assert_eq!(part["sandbox"]["failure_signatures"], json!(["bwrap: ", "scratchcrew-sandbox: "]), "a failure of the runner is one of the sandbox");
    assert_eq!(part["sandbox"]["hidden"], json!(["/home/u", "/home/u/repo/.env", "/home/u/repo/build"]), "also what git ignores in the main checkout");
    assert_eq!(part["sandbox"]["shown"], json!(["/home/u/.cargo/bin", "/home/u/.cache/scratchcrew/cargo/registry"]));
    let hooks = part["hooks"].as_array().unwrap();
    assert_eq!(hooks[0]["command"], json!(["/bin/scratchcrew", "sandbox", "call", "--worker-dir", shipped().display().to_string()]), "the hook finds its texts");
    assert_eq!(hooks[0].as_object().unwrap().keys().collect::<Vec<_>>(), ["command", "event", "helpers", "timeout_secs"], "no empty list of tools");
    assert_eq!((hooks[1]["event"].as_str(), &hooks[1]["tools"]), (Some("before_tool"), &json!(["bash"])), "the code index judges only commands, after the fence");
    assert_eq!(hooks[1]["command"].as_array().unwrap()[..3], [json!("/bin/scratchcrew"), json!("hook"), json!("before-tool")]);
    assert_eq!(hooks[2]["event"], "after_tool");
    let notes: Vec<&str> = hooks[2]["command"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(notes.windows(2).any(|p| p == ["--runner", shipped().join("sandbox/bwrap-keep-tmp").to_str().unwrap()]), "{notes:?}");
    let ask = &part["tools"][0];
    assert_eq!((ask["name"].as_str(), ask["helpers"].as_bool()), (Some("ask_planner"), Some(false)));
    let command: Vec<&str> = ask["command"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(!command.contains(&"--task-no"), "an empty task number is none: {command:?}");
    assert!(ask["timeout_secs"].as_u64().unwrap() > 900);
    assert_eq!(part["sandbox"]["runner"], json!([shipped().join("sandbox/bwrap-keep-tmp")]));
    assert_eq!(part["sandbox"]["var_tmp_dir"], json!(run.join("tmp/.var-tmp")), "a view that hides a folder gets its own /var/tmp");
    assert!(run.join("tmp/.var-tmp").is_dir());
    assert!(part["sandbox"]["own_places"].as_array().unwrap().contains(&json!("/home/u")));

    assert_eq!(hooks.len(), 4, "a coder without helpers gets no note after a run of lookups");

    std::fs::write(run.join("code-tools"), "none").unwrap();
    let r = Worker { mode: Mode::ReadOnly, sandboxed: false, tmp: None, hard_limit: None, ..worker(&run, "reviewer") };
    let s = Setup {
        worker: &r,
        switches: &switches(),
        scratchcrew: Path::new("/bin/scratchcrew"),
        url: "http://o/mcp".into(),
        view: None,
        work: Path::new("/w/tree"),
        own: "",
        user_hooks: &[],
        command_wait_secs: None,
    };
    let part = serde_json::to_value(super::worker(&s).unwrap()).unwrap();
    assert_eq!(part["permission"], "read-only");
    let hooks: Vec<&Value> = part["hooks"].as_array().unwrap().iter().map(|h| &h["command"][2]).collect();
    assert_eq!(hooks, [&json!("call"), &json!("web")], "only the fence and the note on the closed web");
    assert_eq!(part["tools"], json!([]));
    assert_eq!(part["sandbox"]["runner"], "auto");
    assert!(part["sandbox"].get("var_tmp_dir").is_none() && part["limits"].get("turn_timeout_secs").is_none());
}

#[test]
fn a_hard_limit_of_timeout_in_seconds() {
    for (text, secs) in [("900s", Some(900)), ("15m", Some(900)), (" 8 ", Some(8)), ("1.5h", Some(5400)), ("1d", Some(86_400)), ("0", None), ("0m", None)] {
        assert_eq!(timeout_secs(text).unwrap(), secs, "{text}");
    }
    for wrong in ["", "m", "5x", "-3s", "abc", "inf"] {
        assert!(timeout_secs(wrong).is_err(), "{wrong}");
    }
}

#[test]
fn the_wait_of_a_command_reaches_crewhand_only_when_the_setting_names_it() {
    let cases = [(None, Ok(None)), (Some(1), Ok(Some(1000))), (Some(180), Ok(Some(180_000))), (Some(600), Ok(Some(600_000))), (Some(0), Err(())), (Some(601), Err(()))];
    for (secs, expected) in cases {
        let found = super::command_wait_ms(secs).map_err(|error| assert!(error.to_string().contains("command_wait_secs of [worker]"), "{error}"));
        assert_eq!(found, expected, "{secs:?}");
    }
    let without = serde_json::to_value(super::Limits { turn_timeout_secs: None, command_wait_ms: None }).unwrap();
    assert_eq!(without, json!({}), "a crewhand that does not know the field gets no such key");
    let with = serde_json::to_value(super::Limits { turn_timeout_secs: None, command_wait_ms: Some(180_000) }).unwrap();
    assert_eq!(with, json!({"command_wait_ms": 180_000}));
    let config: scratchcrew_config::config::Config = toml::from_str("[worker]\ncommand_wait_secs = 180\n").unwrap();
    assert_eq!(config.worker.command_wait_secs, Some(180), "the table of scratchcrew.toml sets it");
    assert_eq!(scratchcrew_config::config::Config::default().worker.command_wait_secs, None);
}

/// The models part of a planner with two helpers, for a turn that a wait follows and that follows one.
fn models_part() -> Part {
    models_part_with(true, true)
}

fn models_part_with(resume_later: bool, after_wait: bool) -> Part {
    let mut config = Config::default();
    config.llm.base_url = "http://m/v1/".into();
    config.llm.api_key_env = "KEY".into();
    // Each setting that passes on to crewhand, so that the test below sees that crewhand has it.
    config.llm.session_header = Some(scratchcrew_config::config::OneOrMany::Several(vec!["x-session-affinity".into(), "x-session-id".into()]));
    config.llm.session_body_fields = vec!["prompt_cache_key".into()];
    config.llm.session_scope = Some(scratchcrew_config::config::SessionScope::Root);
    config.llm.record_headers = vec!["x-request-id".into()];
    config.roles.entry("scout".into()).or_default().efforts = [("low".to_string(), "low".to_string())].into();
    let planner = config.roles.entry("planner".into()).or_default();
    planner.reasoning_field = Some(scratchcrew_config::roles::ReasoningFields::Several(vec![
        crewhand_protocol::config::ReasoningForm::ReasoningContent,
        crewhand_protocol::config::ReasoningForm::Reasoning,
    ]));
    planner.max_tokens_field = Some(scratchcrew_config::roles::MaxTokensField::MaxTokens);
    planner.model = Some("planner-model".into());
    planner.compact_at_end_tokens = Some(65536);
    let main = choice(&config, "planner");
    let helpers: Vec<Helper> = ["scout", "researcher"].iter().map(|r| (r.to_string(), choice(&config, r))).collect();
    let persona = scratchcrew_base::prompts::load(&shipped(), "planner").unwrap();
    let loaded: Vec<(Persona, Option<PathBuf>)> = vec![
        (scratchcrew_base::prompts::load(&shipped(), "scout").unwrap(), Some("/run/helper-skills-scout".into())),
        (scratchcrew_base::prompts::load(&shipped(), "researcher").unwrap(), None),
    ];
    models(&Models {
        config: &config,
        main: &main,
        helpers: &helpers,
        most: 3,
        persona: &persona,
        main_skills: Some(Path::new("/run/skills")),
        loaded: &loaded,
        planned_minutes: 20,
        worker_dir: &shipped(),
        resume_later,
        after_wait,
        web: None,
    })
    .unwrap()
}

#[test]
fn the_limit_of_a_role_holds_at_the_end_or_the_start_of_a_turn_by_the_wait_that_its_caller_names() {
    for (resume_later, after_wait) in [(false, false), (true, false), (false, true), (true, true)] {
        let part = serde_json::to_value(models_part_with(resume_later, after_wait)).unwrap();
        let models = part["models"].as_array().unwrap();
        let limits = |m: &Value| (m["compaction"]["end_above_tokens"].as_u64(), m["compaction"]["start_above_tokens"].as_u64());
        let planner = models.iter().find(|m| m["id"] == "planner-model").expect("the model of the planner");
        assert_eq!(limits(planner), (resume_later.then_some(65536), after_wait.then_some(65536)), "a wait after the turn {resume_later}, before it {after_wait}");
        let others: Vec<_> = models.iter().filter(|m| m["id"] != "planner-model").map(limits).collect();
        assert!(!others.is_empty() && others.iter().all(|l| *l == (None, None)), "a role without the setting gets no limit: {others:?}");
    }
}

/// The worker part of a worker in `run`: one that writes in the sandbox, or one that only reads without it.
fn worker_part(run: &Path, writes: bool) -> Part {
    let view = scratchcrew_sandbox::sandbox::View {
        hidden: vec!["/home/u".into()],
        readable: vec!["/home/u/.cargo/bin".into()],
        var_tmp: Some(run.join("tmp/.var-tmp")),
        ..Default::default()
    };
    let w = if writes { worker(run, "coder") } else { Worker { mode: Mode::ReadOnly, sandboxed: false, tmp: None, hard_limit: None, ..worker(run, "reviewer") } };
    let hook =
        scratchcrew_config::user_hooks::WorkerHook { event: HookEvent::AfterAnswer, command: vec!["/opt/log".into()], tools: Vec::new(), timeout_secs: 30, roles: Vec::new() };
    let s = Setup {
        worker: &w,
        switches: &switches(),
        scratchcrew: Path::new("/bin/scratchcrew"),
        url: "http://o/mcp".into(),
        view: writes.then_some(&view),
        work: Path::new("/w/tree"),
        own: "",
        user_hooks: &[hook],
        command_wait_secs: Some(120),
    };
    super::worker(&s).unwrap()
}

fn settings_of(what: &str, part: &Value) -> crewhand_protocol::config::Config {
    serde_json::from_value(part.clone()).unwrap_or_else(|error| panic!("crewhand refuses {what}: {error}"))
}

/// The settings in `written` that `known`, the same config as crewhand holds it, does not have.
fn unknown_settings(written: &Value, known: &Value, at: &str, found: &mut Vec<String>) {
    match (written, known) {
        (Value::Object(written), Value::Object(known)) => {
            for (name, value) in written {
                let place = if at.is_empty() { name.clone() } else { format!("{at}.{name}") };
                match known.get(name) {
                    Some(known) => unknown_settings(value, known, &place, found),
                    None => found.push(place),
                }
            }
        }
        (Value::Array(written), Value::Array(known)) => {
            written.iter().zip(known).enumerate().for_each(|(n, (value, known))| unknown_settings(value, known, &format!("{at}[{n}]"), found))
        }
        _ => {}
    }
}

#[test]
fn each_part_reads_as_a_config_of_crewhand_alone_and_merged() {
    let run = run_dir("manage");
    let parts =
        [("the models part", models_part()), ("the part of a worker that writes", worker_part(&run, true)), ("the part of a worker that only reads", worker_part(&run, false))];
    let parts: Vec<(&str, Value)> = parts.into_iter().map(|(what, part)| (what, serde_json::to_value(part).unwrap())).collect();
    let [(_, models), (_, writes), (_, reads)] = parts.as_slice() else { panic!("three parts") };
    for (what, part) in &parts {
        let config = settings_of(what, part);
        let mut unknown = Vec::new();
        unknown_settings(part, &serde_json::to_value(&config).unwrap(), "", &mut unknown);
        assert!(unknown.is_empty(), "{what} writes settings that crewhand does not have: {unknown:?}");
    }
    for (what, worker) in [("a worker that writes", writes), ("a worker that only reads", reads)] {
        let mut whole = models.clone();
        crewhand_protocol::config::merge(&mut whole, worker.clone());
        let config = settings_of(&format!("the two parts of {what}, merged"), &whole);
        assert_eq!(config.hooks.len(), worker["hooks"].as_array().unwrap().len(), "{what}");
        assert!(!config.models.is_empty() && !config.mcp.is_empty(), "{what}: the merged config holds the models of one part and the tools of the other");
    }
    let wrong = serde_json::json!({"limits": {"turn_timeout_secs": 5, "no_such_setting": 1}, "sessions": {"dir": "/s"}});
    let error = serde_json::from_value::<crewhand_protocol::config::Config>(wrong.clone()).unwrap_err().to_string();
    assert!(error.contains("no_such_setting"), "the type of crewhand names a setting that it does not have: {error}");
    let (mut unknown, known) = (Vec::new(), serde_json::json!({"limits": {"turn_timeout_secs": 5}, "sessions": {"dir": "/s"}}));
    unknown_settings(&wrong, &known, "", &mut unknown);
    assert_eq!(unknown, ["limits.no_such_setting"], "the guard names the section and the field");
}

/// The text of the worker part with the folders of this computer and of this test taken out.
fn neutral(part: &Part, run: &Path) -> String {
    let home = crate::workers::worker_home().unwrap();
    let text = serde_json::to_string_pretty(part).unwrap() + "\n";
    // The name of the run folder is random, and the name of the agent holds it.
    let run_name = PathBuf::from(run.file_name().unwrap());
    [(shipped(), "/WORKER-FILES"), (run.to_path_buf(), "/RUN"), (home, "/WORKER-HOME"), (run_name, "RUN")]
        .iter()
        .fold(text, |text, (folder, name)| text.replace(&folder.display().to_string(), name))
}

/// The worker part must stay byte for byte. After a change on purpose, write the new text with
/// `SCRATCHCREW_WRITE_EXPECTED=1 cargo test the_worker_part_is_written_as_the_stored_text` and read its diff.
#[test]
fn the_worker_part_is_written_as_the_stored_text() {
    let run = run_dir("manage");
    let text = neutral(&worker_part(&run, true), &run);
    let stored = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/data/crewhand-worker-part.json");
    if std::env::var_os("SCRATCHCREW_WRITE_EXPECTED").is_some() {
        std::fs::write(&stored, &text).unwrap();
    }
    assert_eq!(text, std::fs::read_to_string(&stored).unwrap(), "the worker part differs from {}", stored.display());
}
