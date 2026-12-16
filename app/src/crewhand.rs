//! The native config of crewhand for one worker, in two files that crewhand merges: `delegate::models` writes the
//! models, the prompts and the helpers (`RunDir::crewhand_models`), and `harness::launch` writes the
//! rest (`RunDir::crewhand_config`). The fields are those of `docs/config.md` of crewhand, which refuses a
//! field that it does not know.
//!
//! The rules of scratchcrew reach the worker as hooks and a command tool: the fence is `scratchcrew sandbox call`,
//! the code index notes are `scratchcrew hook after-tool`, and ask_planner is `scratchcrew ask`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::{Value, json};

use crate::config::Config;
use crate::prompts::{Code, Files, Parts, Persona};
use crate::roles::Role;
use crate::run_dir::RunDir;
use crate::schedule::Choice;

const PROVIDER: &str = "router";
/// The time limit of one call of a tool of the web server of scratchcrew: a lookup waits up to 100
/// seconds for an index, and the call ends after this.
pub const MCP_TIMEOUT_MS: u64 = 180_000;
/// The time limit of one call of the code index notes: a build of the index and a few lookups.
const NOTES_SECONDS: u64 = 1800;
/// The time limit of the note after a run of lookups, which reads two small files.
const LOOKUP_SECONDS: u64 = 10;
/// The time after the hard limit of a worker at which crewhand stops the turn itself. The limit of
/// `scratchcrew delegate` acts first, and this one only backs it up, for a worker that it fails to stop.
pub const BACKUP_MARGIN_SECS: u64 = 60;
/// The text of the sandbox wrapper when bwrap fails, so that crewhand reports a failed sandbox as such.
const RUNNER_FAILURE: &str = "bwrap: ";

/// One file of the config. A field that is None stays out of the file, so that the other file or
/// the default of crewhand decides it.
#[derive(Debug, Default, Serialize)]
pub struct Part {
    #[serde(skip_serializing_if = "Option::is_none")]
    endpoint: Option<Endpoint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    models: Option<Vec<Model>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    endpoints: Option<Vec<Endpoint>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent: Option<Agent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    helpers: Option<Helpers>,
    #[serde(skip_serializing_if = "Option::is_none")]
    notes: Option<Notes>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompts: Option<BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    permission: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mcp: Option<Vec<Mcp>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sandbox: Option<Sandbox>,
    #[serde(skip_serializing_if = "Option::is_none")]
    skills: Option<Skills>,
    #[serde(skip_serializing_if = "Option::is_none")]
    instructions: Option<Instructions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sessions: Option<Sessions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    limits: Option<Limits>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_output: Option<ToolOutput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hooks: Option<Vec<Hook>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<Vec<Tool>>,
}

#[derive(Debug, Serialize)]
struct Endpoint {
    name: String,
    base_url: String,
    api_key_env: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    headers: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "serde_json::Map::is_empty")]
    extra_body: serde_json::Map<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_header: Option<String>,
    idle_timeout_ms: u64,
    /// The requests that the server serves at once, the setting `parallel` of the role. With fewer
    /// than the agents of a worker, crewhand lets them take turns, so that each keeps its prompt cache.
    #[serde(skip_serializing_if = "Option::is_none")]
    parallel: Option<u32>,
    retry: Retry,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking_budget: Option<ThinkingBudget>,
}

#[derive(Debug, Serialize)]
struct ToolOutput {
    inline_bytes: u32,
    read_bytes: u32,
}

#[derive(Debug, Serialize)]
struct Retry {
    max: u32,
    first_delay_ms: u64,
    max_delay_ms: u64,
}

#[derive(Debug, Serialize)]
struct ThinkingBudget {
    field: &'static str,
    by_effort: BTreeMap<String, u32>,
}

#[derive(Debug, Serialize)]
struct Model {
    id: String,
    context_window: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    efforts: Option<BTreeMap<String, Option<String>>>,
    compaction: Compaction,
    #[serde(skip_serializing_if = "Option::is_none")]
    endpoint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_history: Option<crate::roles::ReasoningHistory>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_field: Option<String>,
}

#[derive(Debug, Serialize)]
struct Compaction {
    headroom_tokens: u32,
    summary_max_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    end_above_tokens: Option<u32>,
}

#[derive(Debug, Serialize)]
struct Agent {
    model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    effort: Option<String>,
    persona: String,
    skill_dirs: Vec<PathBuf>,
    write: bool,
    edit: bool,
}

#[derive(Debug, Serialize)]
struct Helpers {
    max_active: u32,
    roles: Vec<HelperRole>,
}

#[derive(Debug, Serialize)]
struct HelperRole {
    tool: String,
    model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    effort: Option<String>,
    persona: String,
    hide_tools: Vec<&'static str>,
    skill_dirs: Vec<PathBuf>,
}

#[derive(Debug, Serialize)]
struct Notes {
    time_after_secs: u64,
    context: bool,
    /// Empty: the limits of crewhand.
    continue_after_limit: BTreeMap<String, u32>,
}

#[derive(Debug, Serialize)]
struct Mcp {
    name: &'static str,
    url: String,
    headers: BTreeMap<&'static str, String>,
    bearer_env: &'static str,
    timeout_ms: u64,
}

#[derive(Debug, Serialize)]
struct Sandbox {
    runner: Value,
    failure_signatures: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tmp_dir: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    var_tmp_dir: Option<PathBuf>,
    own_places: Vec<PathBuf>,
    /// The view of the sandbox for the file tools of crewhand, which run outside it: what it hides, and
    /// what comes back in it, as `View::visible` counts it.
    hidden: Vec<PathBuf>,
    shown: Vec<PathBuf>,
}

#[derive(Debug, Serialize)]
struct Skills {
    project: Vec<PathBuf>,
    global: Vec<PathBuf>,
}

#[derive(Debug, Serialize)]
struct Instructions {
    global: Vec<PathBuf>,
}

#[derive(Debug, Serialize)]
struct Sessions {
    dir: PathBuf,
}

#[derive(Debug, Serialize)]
struct Limits {
    #[serde(skip_serializing_if = "Option::is_none")]
    turn_timeout_secs: Option<u64>,
}

#[derive(Debug, Serialize)]
struct Hook {
    event: &'static str,
    command: Vec<String>,
    timeout_secs: u64,
    helpers: bool,
}

#[derive(Debug, Serialize)]
struct Tool {
    name: &'static str,
    description: String,
    parameters: Value,
    command: Vec<String>,
    timeout_secs: u64,
    helpers: bool,
}

pub struct Models<'a> {
    pub config: &'a Config,
    pub main: &'a Choice,
    pub helpers: &'a [Helper],
    pub most: u32,
    pub persona: &'a Persona,
    pub main_skills: Option<&'a Path>,
    pub loaded: &'a [(Persona, Option<PathBuf>)],
    pub planned_minutes: u32,
    pub worker_dir: &'a Path,
    pub resume_later: bool,
}

/// The compaction at the end of a turn (`compact_at_end_tokens` of the role) is for a session that
/// goes on after a pause, such as a worker that waits for its check or a planner that answers
/// questions. The pause takes minutes, so the server has dropped the prompt cache. A session whose
/// next turn follows at once still has it, and a compaction there saves nothing and takes away the
/// reasoning that the next step builds on. So only a caller that knows that a pause follows turns
/// it on (`resume_later`).
fn model(id: &str, limits: &Role, resume_later: bool) -> Model {
    let (headroom_tokens, summary_max_tokens) = compaction_tokens(limits);
    let end_above_tokens = limits.compact_at_end_tokens.filter(|_| resume_later);
    Model {
        id: id.to_string(),
        context_window: limits.context_window,
        max_tokens: limits.max_tokens,
        efforts: efforts(limits),
        compaction: Compaction { headroom_tokens, summary_max_tokens, end_above_tokens },
        endpoint: limits.endpoint.clone(),
        reasoning_history: limits.reasoning_history,
        reasoning_field: limits.reasoning_field.clone(),
    }
}

fn endpoint(config: &Config, parallel: Option<u32>) -> Endpoint {
    let llm = &config.llm;
    let thinking_budget = llm.thinking_budgets.map(|b| ThinkingBudget {
        field: THINKING_BUDGET_FIELD,
        by_effort: [("minimal", b.minimal), ("low", b.low), ("medium", b.medium), ("high", b.high)].into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
    });
    let server = crate::config::Server {
        base_url: llm.base_url.clone(),
        api_key_env: llm.api_key_env.clone(),
        headers: llm.headers.clone(),
        extra_body: llm.extra_body.clone(),
        session_header: llm.session_header.clone(),
        idle_timeout_secs: llm.idle_timeout_secs,
    };
    let idle_timeout_ms = crate::config::idle_secs(&llm.base_url, llm.idle_timeout_secs, !llm.scheduler.is_empty()) * 1000;
    Endpoint { parallel, thinking_budget, idle_timeout_ms, ..named(PROVIDER, &server) }
}

fn named(name: &str, server: &crate::config::Server) -> Endpoint {
    Endpoint {
        name: name.to_string(),
        base_url: server.base_url.trim_end_matches('/').to_string(),
        api_key_env: server.api_key_env.clone(),
        headers: server.headers.clone(),
        extra_body: server.extra_body.clone(),
        session_header: server.session_header.clone(),
        idle_timeout_ms: crate::config::idle_secs(&server.base_url, server.idle_timeout_secs, false) * 1000,
        parallel: None,
        retry: Retry { max: RETRIES, first_delay_ms: RETRY_FIRST_DELAY_MS, max_delay_ms: RETRY_MAX_DELAY_MS },
        thinking_budget: None,
    }
}

pub fn models(m: &Models) -> Result<Part> {
    let shared = shared_models(m.main, m.helpers);
    let models = shared.iter().map(|(id, limits)| model(id, limits, m.resume_later)).collect();
    let mut used: Vec<&str> = shared.iter().filter_map(|(_, limits)| limits.endpoint.as_deref()).collect();
    used.sort_unstable();
    used.dedup();
    let endpoints: Vec<Endpoint> = used.iter().filter_map(|name| m.config.endpoints.get(*name).map(|server| named(name, server))).collect();
    let writes = m.persona.files == Files::Write;
    let agent = Agent {
        model: m.main.model.clone(),
        effort: m.main.limits.effort.clone(),
        persona: persona_text(m.worker_dir, m.persona, m.loaded)?,
        skill_dirs: m.main_skills.map(Path::to_path_buf).into_iter().collect(),
        write: writes,
        edit: writes,
    };
    let roles: Vec<HelperRole> = m
        .helpers
        .iter()
        .zip(m.loaded)
        .map(|((role, choice), (persona, skills))| HelperRole {
            tool: start_tool(role),
            model: choice.model.clone(),
            effort: choice.limits.effort.clone(),
            persona: persona.text.clone(),
            hide_tools: hidden_from(persona.code),
            // roles[].skill_dirs of crewhand replace those of the main agent. A helper sees the folders
            // of its worker after its own, whose stubs hide skills of the worker by name.
            skill_dirs: skills.iter().cloned().chain(m.main_skills.map(Path::to_path_buf)).collect(),
        })
        .collect();
    let texts = Parts::load(m.worker_dir, "crewhand.md")?;
    // The texts of crewhand that the sandbox of scratchcrew makes untrue or incomplete, in the words of scratchcrew.
    let prompts = ["rule-facts", "rule-jobs"].map(|name| (name.to_string(), texts.get(name, &[])));
    Ok(Part {
        // scratchcrew reads a parallel of 0 as 1 (run::all_jobs), and crewhand refuses 0.
        endpoint: Some(endpoint(m.config, m.main.limits.parallel.map(|p| p.max(1)))),
        models: Some(models),
        endpoints: (!endpoints.is_empty()).then_some(endpoints),
        agent: Some(agent),
        helpers: (!roles.is_empty()).then_some(Helpers { max_active: m.most, roles }),
        notes: Some(Notes { time_after_secs: u64::from(m.planned_minutes) * 60, context: true, continue_after_limit: BTreeMap::new() }),
        prompts: Some(BTreeMap::from(prompts)),
        tool_output: Some(ToolOutput { inline_bytes: m.config.worker.inline_output_bytes, read_bytes: m.config.worker.read_bytes }),
        ..Part::default()
    })
}

/// The planned minutes of a worker, after which the time note comes, if the role names none.
pub const PLANNED_MINUTES: u32 = 45;

/// The words for the server of each effort level of a model, with `off` as no word unless the
/// settings name one. None for a model without effort levels.
pub fn efforts(limits: &Role) -> Option<BTreeMap<String, Option<String>>> {
    if limits.efforts.is_empty() {
        return None;
    }
    let mut efforts: BTreeMap<String, Option<String>> = limits.efforts.iter().map(|(k, v)| (k.clone(), Some(v.clone()))).collect();
    efforts.entry("off".into()).or_insert(None);
    Some(efforts)
}

/// When the harness shortens a long history of a model: the tokens that stay free, and the most
/// tokens of the summary. The free part grows with the window. A fixed part would never shorten
/// the history of a smaller window, and the worker would fail when the window is full.
pub fn compaction_tokens(limits: &Role) -> (u32, u32) {
    // The harness leaves 4096 tokens unused, so less than 6144 is too little.
    let spare = (limits.context_window / 8).clamp(6144, 65_536);
    // A model that reasons first needs more room for the summary than for the spare part.
    let summary = limits.max_tokens.map_or(spare, |most| most.min(limits.context_window / 4));
    (spare, summary)
}

/// The retries of a failed request. A model server that starts again needs minutes, and a worker
/// that gives up loses its work.
pub const RETRIES: u32 = 10;
pub const RETRY_FIRST_DELAY_MS: u64 = 1000;
pub const RETRY_MAX_DELAY_MS: u64 = 60_000;
/// The field of the request that carries the thinking budget, with `[llm] thinking_budgets`.
pub const THINKING_BUDGET_FIELD: &str = "thinking_token_budget";

/// One entry for each model of a worker and its helpers. Roles that share a model add their
/// effort names to it, and the first role gives the other limits.
pub fn shared_models<'a>(main: &'a Choice, helpers: &'a [Helper]) -> Vec<(&'a str, Role)> {
    let mut shared: Vec<(&str, Role)> = vec![(&main.model, main.limits.clone())];
    for (_, helper) in helpers {
        match shared.iter_mut().find(|(model, _)| *model == helper.model) {
            Some((_, limits)) => {
                for (name, word) in &helper.limits.efforts {
                    limits.efforts.entry(name.clone()).or_insert_with(|| word.clone());
                }
            }
            None => shared.push((&helper.model, helper.limits.clone())),
        }
    }
    shared
}

pub type Helper = (String, Choice);

pub fn start_tool(role: &str) -> String {
    format!("start_{}", role.replace('-', "_"))
}

/// The code tools that the connections of a worker must offer, for itself and its helpers.
/// "none", or a list of "manage" (list and build graphs) and "short" (short lookup tools).
pub fn code_tools(main: &Persona, helpers: &[(Persona, Option<PathBuf>)]) -> String {
    let all = || std::iter::once(main.code).chain(helpers.iter().map(|(p, _)| p.code));
    let mut offered = Vec::new();
    if all().any(|c| c == Code::Full) {
        offered.push("manage");
    }
    if all().any(|c| c == Code::Short) {
        offered.push("short");
    }
    if offered.is_empty() { "none".into() } else { offered.join(",") }
}

const GRAPH_TOOLS: [&str; 9] = [
    "mcp__web__search_graph",
    "mcp__web__query_graph",
    "mcp__web__trace_path",
    "mcp__web__get_code_snippet",
    "mcp__web__get_graph_schema",
    "mcp__web__get_architecture",
    "mcp__web__search_code",
    "mcp__web__list_projects",
    "mcp__web__index_status",
];

/// Starts of the tool names that a helper must not see. A helper gets the tools of its
/// parent, so the ones that its role does not have are hidden.
pub fn hidden_from(helper: Code) -> Vec<&'static str> {
    // A helper cannot start helpers.
    let mut hidden = vec!["start_"];
    let short = ["mcp__web__code_find", "mcp__web__code_show", "mcp__web__code_callers", "mcp__web__code_search"];
    let manage = ["mcp__web__code_libraries", "mcp__web__code_index"];
    match helper {
        Code::Full => hidden.extend(short),
        Code::Short => {
            hidden.extend(GRAPH_TOOLS);
            hidden.extend(manage);
        }
        Code::None => {
            hidden.extend(GRAPH_TOOLS);
            hidden.push("mcp__web__code_");
        }
    }
    hidden
}

fn helper_list(worker_dir: &Path, helpers: &[(Persona, Option<PathBuf>)]) -> Result<String> {
    let list: Vec<String> =
        helpers.iter().map(|(helper, _)| format!("- `{}`: {}", start_tool(&helper.role), helper.helper_use.as_deref().unwrap_or("work of this role"))).collect();
    Ok(crate::prompts::Parts::load(worker_dir, "helpers.md")?.get("helpers", &[("LIST", &list.join("\n"))]))
}

pub fn persona_text(worker_dir: &Path, main: &Persona, helpers: &[(Persona, Option<PathBuf>)]) -> Result<String> {
    if helpers.is_empty() { Ok(main.text.clone()) } else { Ok(format!("{}\n\n{}", main.text, helper_list(worker_dir, helpers)?)) }
}

/// The seconds of a duration of `timeout`: a number with the unit s, m, h or d, or none for
/// seconds. None for 0, which means no limit to `timeout`.
pub fn timeout_secs(text: &str) -> Result<Option<u64>> {
    let text = text.trim();
    let (number, factor) = match text.char_indices().last() {
        Some((at, 's')) => (&text[..at], 1.0),
        Some((at, 'm')) => (&text[..at], 60.0),
        Some((at, 'h')) => (&text[..at], 3600.0),
        Some((at, 'd')) => (&text[..at], 86_400.0),
        _ => (text, 1.0),
    };
    let value: f64 = number.parse().ok().filter(|v: &f64| v.is_finite() && *v >= 0.0).with_context(|| format!("the hard limit {text} is no duration of timeout"))?;
    Ok((value > 0.0).then(|| (value * factor).ceil() as u64))
}

pub struct Setup<'a> {
    pub worker: &'a crate::harness::Worker,
    pub switches: &'a crate::harness::Switches,
    pub scratchcrew: &'a Path,
    pub url: String,
    pub view: Option<&'a crate::sandbox::View>,
    pub work: &'a Path,
    /// SCRATCHCREW_SANDBOX_OWN of the worker.
    pub own: &'a str,
}

/// The folders that the file tools find at their own place: those that the sandbox shows the
/// commands at their place (SCRATCHCREW_SANDBOX_OWN), and the folders of its view.
fn own_places(own: &str, view: Option<&crate::sandbox::View>) -> Vec<PathBuf> {
    let mut places: Vec<PathBuf> = std::env::split_paths(own).filter(|p| p.is_absolute()).collect();
    places.extend(view.map(crate::sandbox::View::places).unwrap_or_default());
    places
}

fn sandbox(s: &Setup, worker_dir: &Path) -> Result<Sandbox> {
    let w = s.worker;
    // The wrapper binds the /var/tmp of the view, and makes it at each command. It is made here
    // too, for a file tool that writes before the first command.
    let var_tmp_dir = s.view.and_then(|view| view.var_tmp.clone()).filter(|_| w.sandboxed && w.tmp.is_some());
    if let Some(folder) = &var_tmp_dir {
        std::fs::create_dir_all(folder).with_context(|| format!("cannot make {}", folder.display()))?;
    }
    // Without the wrapper, bwrap does not work here, and `auto` runs no command.
    let runner = if w.sandboxed { json!([crate::harness::sandbox_wrapper(worker_dir)]) } else { json!("auto") };
    let hidden = s.view.map(|view| view.hidden.clone()).unwrap_or_default();
    // The copies of the code index grow during a run, so the file tools get the folders that hold
    // them, and the before_tool hook decides each copy with the view of that call.
    let shown = s
        .view
        .map(|view| view.readable.iter().cloned().chain(view.writable.iter().map(|w| w.folder.clone())).chain(view.copy_folders.iter().cloned()).collect())
        .unwrap_or_default();
    Ok(Sandbox {
        runner,
        failure_signatures: vec![RUNNER_FAILURE, crate::sandbox_run::FAILURE],
        tmp_dir: w.tmp.clone(),
        var_tmp_dir,
        own_places: own_places(s.own, s.view),
        hidden,
        shown,
    })
}

fn hooks(s: &Setup, worker_dir: &Path, run: &RunDir) -> Result<Vec<Hook>> {
    let scratchcrew = s.scratchcrew.display().to_string();
    let mut hooks = vec![Hook {
        event: "before_tool",
        command: vec![scratchcrew.clone(), "sandbox".into(), "call".into(), "--worker-dir".into(), worker_dir.display().to_string()],
        timeout_secs: 30,
        helpers: true,
    }];
    if crate::harness::index_notes(run, s.switches)? {
        let command = crate::harness::index_hook(s.worker, s.switches, s.scratchcrew, worker_dir);
        hooks.push(Hook { event: "after_tool", command, timeout_secs: NOTES_SECONDS, helpers: true });
    }
    // The note after a run of lookups is for the main agent alone, as lookups are the job of its
    // helpers. A worker without helpers has no one to give them to.
    if !crate::lookups::helper_tools(&run.crewhand_models()).is_empty() {
        let path = |p: &Path| p.display().to_string();
        let command = vec![scratchcrew, "hook".into(), "lookups".into(), "--worker-dir".into(), path(worker_dir), "--run".into(), path(&run.0)];
        hooks.push(Hook { event: "after_tool", command, timeout_secs: LOOKUP_SECONDS, helpers: false });
    }
    Ok(hooks)
}

fn ask_tool(s: &Setup, worker_dir: &Path) -> Result<Option<Tool>> {
    let Some(ask) = crate::harness::ask(s.worker, s.switches, s.scratchcrew, worker_dir)? else { return Ok(None) };
    Ok(Some(Tool {
        name: "ask_planner",
        description: ask.description,
        parameters: json!({"type": "object", "properties": {"question": {"type": "string", "description": ask.question}},
                           "required": ["question"], "additionalProperties": false}),
        command: ask.command,
        timeout_secs: ask.timeout_secs,
        helpers: false,
    }))
}

pub fn worker(s: &Setup) -> Result<Part> {
    let w = s.worker;
    let worker_dir = std::path::absolute(&w.worker_dir)?;
    let run = RunDir(w.run.clone());
    let home = crate::workers::worker_home().context("no home folder of the harness: set HOME or SCRATCHCREW_WORKER_HOME")?;
    let code = crate::harness::code_tools(&run)?;
    let agent = format!("crewhand-{}", run.0.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    let mcp = Mcp {
        name: "web",
        url: s.url.clone(),
        // The work folder, which the code tools of scratchcrew serve take when a call names no repo.
        headers: BTreeMap::from([("X-Scratchcrew-Code", code), ("X-Scratchcrew-Agent", agent), ("X-Scratchcrew-Work", s.work.display().to_string())]),
        bearer_env: "SCRATCHCREW_TOKEN",
        timeout_ms: MCP_TIMEOUT_MS,
    };
    let hard = match &w.hard_limit {
        Some(text) => timeout_secs(text)?,
        None => None,
    };
    let tools: Vec<Tool> = ask_tool(s, &worker_dir)?.into_iter().collect();
    Ok(Part {
        permission: Some(w.mode.word()),
        mcp: Some(vec![mcp]),
        sandbox: Some(sandbox(s, &worker_dir)?),
        skills: Some(Skills { project: vec![".scratchcrew/skills".into(), ".agents/skills".into()], global: vec![home.join("skills"), "~/.agents/skills".into()] }),
        instructions: Some(Instructions { global: vec![home.join("AGENTS.md"), "~/.agents/AGENTS.md".into()] }),
        sessions: w.sessions.clone().map(|dir| Sessions { dir }),
        limits: Some(Limits { turn_timeout_secs: hard.map(|secs| secs + BACKUP_MARGIN_SECS) }),
        hooks: Some(hooks(s, &worker_dir, &run)?),
        tools: Some(tools),
        ..Part::default()
    })
}

pub fn main_model(file: &Path) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Models {
        agent: Main,
    }
    #[derive(serde::Deserialize)]
    struct Main {
        model: String,
    }
    let part: Models = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
    Some(part.agent.model)
}

/// Writes one part as JSON, which crewhand reads as YAML.
pub fn write(file: &Path, part: &Part) -> Result<()> {
    std::fs::write(file, serde_json::to_string_pretty(part)?).with_context(|| format!("cannot write {}", file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{Mode, Switches, Worker};

    fn shipped() -> PathBuf {
        std::path::absolute(Path::new(env!("CARGO_MANIFEST_DIR")).join("../worker")).unwrap()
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
            let persona = crate::prompts::load(&shipped(), "senior").unwrap();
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
        let local = crate::config::Server { base_url: "http://127.0.0.1:8080/v1".into(), ..Default::default() };
        assert_eq!(named("local", &local).idle_timeout_ms, 1_500_000);
        let set = crate::config::Server { base_url: "https://api.example.org/v1".into(), idle_timeout_secs: Some(90), ..Default::default() };
        assert_eq!(named("set", &set).idle_timeout_ms, 90_000);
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

[roles.senior]
model = "lead-model"
endpoint = "sub"
reasoning_history = "keep"
reasoning_field = "reasoning_content"
compact_at_end_tokens = 65536

[roles.researcher]
model = "helper-model"
reasoning_history = "drop"
"#;
        let config: Config = toml::from_str(text).unwrap();
        let main = choice(&config, "senior");
        let helpers: Vec<Helper> = vec![("researcher".to_string(), choice(&config, "researcher"))];
        let persona = crate::prompts::load(&shipped(), "senior").unwrap();
        let loaded = vec![(crate::prompts::load(&shipped(), "researcher").unwrap(), None)];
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
        };
        let part = serde_json::to_value(models(&m).unwrap()).unwrap();
        assert_eq!(part["endpoint"]["extra_body"], json!({"provider": {"order": ["a"], "allow_fallbacks": false}}), "the main server gets the fields of [llm]");
        let sub = &part["endpoints"][0];
        assert_eq!((sub["name"].as_str(), sub["base_url"].as_str(), sub["api_key_env"].as_str()), (Some("sub"), Some("http://sub/v1"), Some("SUB_KEY")));
        assert_eq!((sub["headers"]["User-Agent"].as_str(), sub["session_header"].as_str()), (Some("scratchcrew-worker/1"), Some("x-session")));
        assert_eq!(part["endpoints"].as_array().unwrap().len(), 1, "only the servers that its models use");
        let by_id = |id: &str| part["models"].as_array().unwrap().iter().find(|m| m["id"] == id).unwrap().clone();
        assert_eq!((by_id("lead-model")["endpoint"].as_str(), by_id("lead-model")["reasoning_history"].as_str()), (Some("sub"), Some("keep")));
        assert_eq!(by_id("lead-model")["reasoning_field"], "reasoning_content");
        assert_eq!(by_id("lead-model")["compaction"]["end_above_tokens"], 65536);
        assert!(by_id("helper-model")["compaction"].get("end_above_tokens").is_none(), "only the role that sets it");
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
    fn a_worker_reads_a_digest_of_an_output_over_the_setting_inline_output_bytes() {
        let (inline, read) = (crate::config::INLINE_OUTPUT_BYTES, crate::config::READ_BYTES);
        for (text, written) in [
            ("", (inline, read)),
            ("[worker]\ninline_output_bytes = 64000", (64000, read)),
            ("[worker]\ninline_output_bytes = 1024\nread_bytes = 0", (1024, 0)),
            ("[worker]\nread_bytes = 32768", (inline, 32768)),
        ] {
            let config: Config = toml::from_str(text).unwrap();
            let main = choice(&config, "coder");
            let persona = crate::prompts::load(&shipped(), "coder").unwrap();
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
            };
            let part = serde_json::to_value(models(&m).unwrap()).unwrap();
            assert_eq!(part["tool_output"], serde_json::json!({"inline_bytes": written.0, "read_bytes": written.1}), "{text:?}");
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
        let persona = crate::prompts::load(&shipped(), "planner").unwrap();
        let loaded: Vec<(Persona, Option<PathBuf>)> =
            vec![(crate::prompts::load(&shipped(), "scout").unwrap(), Some("/run/helper-skills-scout".into())), (crate::prompts::load(&shipped(), "researcher").unwrap(), None)];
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
        assert_eq!(scout["hide_tools"], json!(hidden_from(crate::prompts::Code::Short)));
        assert_eq!(scout["skill_dirs"], json!(["/run/helper-skills-scout", "/run/skills"]), "its own skills first, then those of its worker");
        assert_eq!(part["helpers"]["roles"][1]["skill_dirs"], json!(["/run/skills"]), "a helper without skills of its own sees those of its worker");
        let file = std::env::temp_dir().join(format!("scratchcrew-models-{}.json", crate::config::random_hex(6)));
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

    fn run_dir(code: &str) -> PathBuf {
        let run = std::env::temp_dir().join(format!("scratchcrew-crewhand-{}", crate::config::random_hex(6)));
        std::fs::create_dir_all(&run).unwrap();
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
        let home = std::env::temp_dir().join(format!("scratchcrew-copies-{}", crate::config::random_hex(6)));
        let inputs = crate::sandbox::Inputs { home: home.clone(), cache: home.join(".cache/scratchcrew"), ..Default::default() };
        let view = crate::sandbox::View::new(&inputs);
        let w = worker(&run, "coder");
        let s = Setup {
            worker: &w,
            switches: &switches(),
            scratchcrew: Path::new("/bin/scratchcrew"),
            url: "http://o/mcp".into(),
            view: Some(&view),
            work: Path::new("/w/tree"),
            own: "",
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
        assert_eq!(crate::run_dir::RunDir(run.clone()).crewhand_models(), run.join("crewhand-models.json"), "the file of the models part");
        let w = Worker { mode: Mode::ReadOnly, ..worker(&run, "reviewer") };
        let s =
            Setup { worker: &w, switches: &switches(), scratchcrew: Path::new("/bin/scratchcrew"), url: "http://o/mcp".into(), view: None, work: Path::new("/w/tree"), own: "" };
        let part = serde_json::to_value(super::worker(&s).unwrap()).unwrap();
        let hooks = part["hooks"].as_array().unwrap();
        let last = hooks.last().unwrap();
        let command = json!(["/bin/scratchcrew", "hook", "lookups", "--worker-dir", shipped().display().to_string(), "--run", run.display().to_string()]);
        assert_eq!((&last["event"], &last["command"], &last["helpers"]), (&json!("after_tool"), &command, &json!(false)));
        assert_eq!(hooks.len(), 2, "the fence and the note, without the code index: lookups of the web count too");
    }

    #[test]
    fn the_worker_part_holds_the_hooks_and_the_command_tool() {
        let run = run_dir("manage");
        let view = crate::sandbox::View {
            hidden: vec!["/home/u".into()],
            readable: vec!["/home/u/.cargo/bin".into()],
            writable: vec![crate::sandbox::Writable { folder: "/home/u/.cache/scratchcrew/cargo/registry".into(), place: Some("/home/u/.cargo/registry".into()) }],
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
        assert_eq!(part["sandbox"]["failure_signatures"], json!(["bwrap: ", "scratchcrew-sandbox: "]), "a failure of the runner is one of the sandbox");
        assert_eq!(part["sandbox"]["hidden"], json!(["/home/u"]));
        assert_eq!(part["sandbox"]["shown"], json!(["/home/u/.cargo/bin", "/home/u/.cache/scratchcrew/cargo/registry"]));
        let hooks = part["hooks"].as_array().unwrap();
        assert_eq!(hooks[0]["command"], json!(["/bin/scratchcrew", "sandbox", "call", "--worker-dir", shipped().display().to_string()]), "the hook finds its texts");
        assert_eq!(hooks[1]["event"], "after_tool");
        let notes: Vec<&str> = hooks[1]["command"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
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

        assert_eq!(hooks.len(), 2, "a coder without helpers gets no note after a run of lookups");

        std::fs::write(run.join("code-tools"), "none").unwrap();
        let r = Worker { mode: Mode::ReadOnly, sandboxed: false, tmp: None, hard_limit: None, ..worker(&run, "reviewer") };
        let s =
            Setup { worker: &r, switches: &switches(), scratchcrew: Path::new("/bin/scratchcrew"), url: "http://o/mcp".into(), view: None, work: Path::new("/w/tree"), own: "" };
        let part = serde_json::to_value(super::worker(&s).unwrap()).unwrap();
        assert_eq!(part["permission"], "read-only");
        assert_eq!(part["hooks"].as_array().unwrap().len(), 1, "only the fence");
        assert_eq!(part["tools"], json!([]));
        assert_eq!(part["sandbox"]["runner"], "auto");
        assert!(part["sandbox"].get("var_tmp_dir").is_none() && part["limits"].get("turn_timeout_secs").is_none());
        std::fs::remove_dir_all(run).unwrap();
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
}
