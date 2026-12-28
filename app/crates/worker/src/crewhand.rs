//! The native config of crewhand for one worker, in two files that crewhand merges: `delegate::models` writes the
//! models, the prompts and the helpers (`RunDir::crewhand_models`), and `harness::launch` writes the
//! rest (`RunDir::crewhand_config`). The fields are those of `docs/config.md` of crewhand, which refuses a
//! field that it does not know.
//!
//! The rules of scratchcrew reach the worker as hooks and a command tool: the fence is `scratchcrew sandbox call`,
//! the code index notes are `scratchcrew hook after-tool`, and ask_planner is `scratchcrew ask`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use crewhand_protocol::config::{Permission, Runner, RunnerName};
use serde::Serialize;
use serde_json::{Value, json};

use scratchcrew_base::prompts::{Code, Files, Parts, Persona};
use scratchcrew_base::run_dir::RunDir;
use scratchcrew_config::config::Config;
use scratchcrew_config::roles::Role;
use scratchcrew_config::schedule::Choice;

const PROVIDER: &str = "router";

/// The name of the endpoint of `role` in the config of crewhand, which the outcome of crewhand names too.
pub fn endpoint_name(role: &Role) -> &str {
    role.endpoint.as_deref().unwrap_or(PROVIDER)
}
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
    permission: Option<Permission>,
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
    session_header: Option<scratchcrew_config::config::OneOrMany<String>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    session_body_fields: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_scope: Option<scratchcrew_config::config::SessionScope>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    record_headers: Vec<String>,
    #[serde(skip_serializing_if = "sent")]
    send_store: bool,
    idle_timeout_ms: u64,
    /// The requests that the server serves at once, the setting `parallel` of the roles that use it.
    /// With fewer than the agents of a worker on this server, crewhand lets them take turns, so that
    /// each keeps its prompt cache.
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
    #[serde(skip_serializing_if = "Option::is_none")]
    read_call_bytes: Option<u32>,
    own_limit: [&'static str; 1],
}

/// The tools whose answers `scratchcrew serve` cuts to a budget of its own, so that crewhand shows them
/// whole. The search of the documentation gives a few ranked excerpts, and a digest of their first
/// and last lines would drop the middle ones.
const OWN_LIMIT: [&str; 1] = ["mcp__web__docs_search"];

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
    /// The name that the agent or the helper role of this entry uses for it.
    name: String,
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
    reasoning_history: Option<scratchcrew_config::roles::ReasoningHistory>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_field: Option<scratchcrew_config::roles::ReasoningFields>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens_field: Option<scratchcrew_config::roles::MaxTokensField>,
}

#[derive(Debug, Serialize)]
struct Compaction {
    headroom_tokens: u32,
    summary_max_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    end_above_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    start_above_tokens: Option<u32>,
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
    runner: Runner,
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
    labels: BTreeMap<&'static str, String>,
}

/// The label of a session that holds the role of its worker. The reader of the session files takes
/// the role from it.
pub(crate) const ROLE_LABEL: &str = "role";

#[derive(Debug, Serialize)]
struct Limits {
    #[serde(skip_serializing_if = "Option::is_none")]
    turn_timeout_secs: Option<u64>,
    /// Left out without the setting, so that a crewhand that does not know the field still starts.
    #[serde(skip_serializing_if = "Option::is_none")]
    command_wait_ms: Option<u64>,
}

/// The range of the setting `command_wait_secs` of `[worker]`, as crewhand takes it.
const COMMAND_WAIT_SECS: std::ops::RangeInclusive<u32> = 1..=600;

fn command_wait_ms(secs: Option<u32>) -> Result<Option<u64>> {
    match secs {
        Some(secs) if !COMMAND_WAIT_SECS.contains(&secs) => {
            bail!("command_wait_secs of [worker] in scratchcrew.toml is {secs}, but it must be from {} to {}", COMMAND_WAIT_SECS.start(), COMMAND_WAIT_SECS.end())
        }
        secs => Ok(secs.map(|secs| u64::from(secs) * 1000)),
    }
}

/// The points of the loop of crewhand where a hook runs, with the words of crewhand.
pub use crewhand_protocol::hooks::Event as HookEvent;

#[derive(Debug, Serialize)]
struct Hook {
    event: HookEvent,
    command: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<String>,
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
    pub after_wait: bool,
    /// The section on the web tools that do not work. A helper starts with the task of its worker,
    /// not with the first message that holds it, so its persona gets it.
    pub web: Option<&'a str>,
}

/// The compaction at the end of a turn (`compact_at_end_tokens` of the role) is for a session that
/// goes on after a pause, such as a worker that waits for its check or a planner that answers
/// questions. The pause takes minutes, so the server has dropped the prompt cache. A session whose
/// next turn follows at once still has it, and a compaction there saves nothing and takes away the
/// reasoning that the next step builds on. So only a caller that knows that a pause follows turns
/// it on (`resume_later`).
///
/// A caller that cannot know of the pause in advance, such as a planner whose plan a review can
/// follow, says so at the next turn (`after_wait`). The same limit then compacts the history before
/// the message of that turn. Without it a history just below the window gets its summary in the
/// middle of the new job, and the worker thinks and reads again. crewhand applies the limit when a
/// run goes on with a session, and never to a helper. A worker that breaks off and goes on within
/// the same call has the limit too, which matters only if its history grew past it since.
#[derive(Clone, Copy)]
struct Waits {
    later: bool,
    before: bool,
}

/// crewhand sends the field by default, so the config names the setting only when it is off.
fn sent(send_store: &bool) -> bool {
    *send_store
}

fn model(name: &str, id: &str, limits: &Role, waits: Waits) -> Model {
    let (headroom_tokens, summary_max_tokens) = compaction_tokens(limits);
    let end_above_tokens = limits.compact_at_end_tokens.filter(|_| waits.later);
    let start_above_tokens = limits.compact_at_end_tokens.filter(|_| waits.before);
    Model {
        name: name.to_string(),
        id: id.to_string(),
        context_window: limits.context_window,
        max_tokens: limits.max_tokens,
        efforts: efforts(limits),
        compaction: Compaction { headroom_tokens, summary_max_tokens, end_above_tokens, start_above_tokens },
        endpoint: limits.endpoint.clone(),
        reasoning_history: limits.reasoning_history,
        reasoning_field: limits.reasoning_field.clone(),
        max_tokens_field: limits.max_tokens_field,
    }
}

fn endpoint(config: &Config, parallel: Option<u32>) -> Endpoint {
    let llm = &config.llm;
    let thinking_budget = llm.thinking_budgets.map(|b| ThinkingBudget {
        field: THINKING_BUDGET_FIELD,
        by_effort: [("minimal", b.minimal), ("low", b.low), ("medium", b.medium), ("high", b.high)].into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
    });
    let server = scratchcrew_config::config::Server {
        base_url: llm.base_url.clone(),
        api_key_env: llm.api_key_env.clone(),
        headers: llm.headers.clone(),
        extra_body: llm.extra_body.clone(),
        session_header: llm.session_header.clone(),
        session_body_fields: llm.session_body_fields.clone(),
        session_scope: llm.session_scope,
        record_headers: llm.record_headers.clone(),
        send_store: llm.send_store,
        idle_timeout_secs: llm.idle_timeout_secs,
    };
    let idle_timeout_ms = scratchcrew_config::config::idle_secs(&llm.base_url, llm.idle_timeout_secs, !llm.scheduler.is_empty()) * 1000;
    Endpoint { parallel, thinking_budget, idle_timeout_ms, ..named(PROVIDER, &server) }
}

fn named(name: &str, server: &scratchcrew_config::config::Server) -> Endpoint {
    Endpoint {
        name: name.to_string(),
        base_url: server.base_url.trim_end_matches('/').to_string(),
        api_key_env: server.api_key_env.clone(),
        headers: server.headers.clone(),
        extra_body: server.extra_body.clone(),
        session_header: server.session_header.clone(),
        session_body_fields: server.session_body_fields.clone(),
        session_scope: server.session_scope,
        record_headers: server.record_headers.clone(),
        send_store: server.send_store,
        idle_timeout_ms: scratchcrew_config::config::idle_secs(&server.base_url, server.idle_timeout_secs, false) * 1000,
        parallel: None,
        retry: Retry { max: RETRIES, first_delay_ms: RETRY_FIRST_DELAY_MS, max_delay_ms: RETRY_MAX_DELAY_MS },
        thinking_budget: None,
    }
}

pub fn models(m: &Models) -> Result<Part> {
    let entries = role_entries(&m.persona.role, m.main, m.helpers);
    let waits = Waits { later: m.resume_later, before: m.after_wait };
    let models = entries.iter().map(|(name, choice)| model(name, &choice.model, &choice.limits, waits)).collect();
    let mut used: Vec<&str> = entries.iter().filter_map(|(_, choice)| choice.limits.endpoint.as_deref()).collect();
    used.sort_unstable();
    used.dedup();
    let endpoints: Vec<Endpoint> =
        used.iter().filter_map(|name| m.config.endpoints.get(*name).map(|server| Endpoint { parallel: slots(&entries, Some(name)), ..named(name, server) })).collect();
    let writes = m.persona.files == Files::Write;
    let agent = Agent {
        model: m.persona.role.clone(),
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
        .zip(entries.iter().skip(1))
        .map(|(((role, choice), (persona, skills)), (entry, _))| HelperRole {
            tool: start_tool(role),
            model: entry.clone(),
            effort: choice.limits.effort.clone(),
            persona: m.web.map_or_else(|| persona.text.clone(), |web| format!("{}\n\n{web}", persona.text)),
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
        endpoint: Some(endpoint(m.config, slots(&entries, None))),
        models: Some(models),
        endpoints: (!endpoints.is_empty()).then_some(endpoints),
        agent: Some(agent),
        helpers: (!roles.is_empty()).then_some(Helpers { max_active: m.most, roles }),
        notes: Some(Notes { time_after_secs: u64::from(m.planned_minutes) * 60, context: true, continue_after_limit: BTreeMap::new() }),
        prompts: Some(BTreeMap::from(prompts)),
        tool_output: Some(ToolOutput {
            inline_bytes: m.config.worker.inline_output_bytes,
            read_bytes: m.config.worker.read_bytes,
            read_call_bytes: m.config.worker.read_call_bytes,
            own_limit: OWN_LIMIT,
        }),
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

/// One model entry for the worker and one for each role of its helpers, in that order, each with
/// the limits of its own role. The name of an entry is its role. A helper is an agent of its own,
/// so it does not take the window or the output limit of the worker that starts it, also when both
/// run on one model. A helper of the role of its worker gets a name of its own.
/// The requests that a server serves at once: the smallest `parallel` of the roles of this worker
/// that use it. `endpoint` is the name of the server, or None for the server of `[llm]`. None if no
/// such role sets one, so crewhand takes its own default. The agents of a worker on different
/// servers do not wait for each other, so each server gets the limit of its own roles.
fn slots(entries: &[(String, &Choice)], endpoint: Option<&str>) -> Option<u32> {
    // scratchcrew reads a parallel of 0 as 1 (run::all_jobs), and crewhand refuses 0.
    entries.iter().filter(|(_, choice)| choice.limits.endpoint.as_deref() == endpoint).filter_map(|(_, choice)| choice.limits.parallel).map(|p| p.max(1)).min()
}

pub fn role_entries<'a>(main_role: &str, main: &'a Choice, helpers: &'a [Helper]) -> Vec<(String, &'a Choice)> {
    let mut entries = vec![(main_role.to_string(), main)];
    for (role, helper) in helpers {
        let name = if role == main_role { format!("{role}-helper") } else { role.clone() };
        entries.push((name, helper));
    }
    entries
}

pub type Helper = (String, Choice);

pub fn start_tool(role: &str) -> String {
    format!("start_{}", role.replace('-', "_"))
}

/// The code tools that the connections of a worker must offer, for itself and its helpers.
/// "none", or a list of "manage" (list and build graphs), "basic" (find and read code, build
/// graphs) and "short" (short lookup tools). "manage" holds the tools of "basic".
pub fn code_tools(main: &Persona, helpers: &[(Persona, Option<PathBuf>)]) -> String {
    let all = || std::iter::once(main.code).chain(helpers.iter().map(|(p, _)| p.code));
    let mut offered = Vec::new();
    if all().any(|c| c == Code::Full) {
        offered.push("manage");
    } else if all().any(|c| c == Code::Basic) {
        offered.push("basic");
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
        Code::Basic => {
            hidden.extend(short);
            hidden.extend(GRAPH_TOOLS.iter().filter(|tool| !scratchcrew_index::index::is_basic_tool(tool)));
        }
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
    Ok(scratchcrew_base::prompts::Parts::load(worker_dir, "helpers.md")?.get("helpers", &[("LIST", &list.join("\n"))]))
}

pub fn persona_text(worker_dir: &Path, main: &Persona, helpers: &[(Persona, Option<PathBuf>)]) -> Result<String> {
    if helpers.is_empty() { Ok(main.text.clone()) } else { Ok(format!("{}\n\n{}", main.text, helper_list(worker_dir, helpers)?)) }
}

/// The seconds of a duration of `timeout`: a number with the unit s, m, h or d, or none for
/// seconds. None for 0, which means no limit to `timeout`.
pub fn timeout_secs(text: &str) -> Result<Option<u64>> {
    let text = text.trim();
    let units = [('s', 1.0), ('m', 60.0), ('h', 3600.0), ('d', 86_400.0)];
    let (number, factor) = units.iter().find_map(|(unit, factor)| Some((text.strip_suffix(*unit)?, *factor))).unwrap_or((text, 1.0));
    let value: f64 = number.parse().ok().filter(|v: &f64| v.is_finite() && *v >= 0.0).with_context(|| format!("the hard limit {text} is no duration of timeout"))?;
    Ok((value > 0.0).then(|| scratchcrew_base::whole((value * factor).ceil())))
}

pub struct Setup<'a> {
    pub worker: &'a crate::harness::Worker,
    pub switches: &'a crate::harness::Switches,
    pub scratchcrew: &'a Path,
    pub url: String,
    pub view: Option<&'a scratchcrew_sandbox::sandbox::View>,
    pub work: &'a Path,
    /// SCRATCHCREW_SANDBOX_OWN of the worker.
    pub own: &'a str,
    /// The hooks of the user in `[hooks]` of scratchcrew.toml.
    pub user_hooks: &'a [scratchcrew_config::user_hooks::WorkerHook],
    /// The setting `command_wait_secs` of `[worker]`.
    pub command_wait_secs: Option<u32>,
}

/// The folders that the file tools find at their own place: those that the sandbox shows the
/// commands at their place (SCRATCHCREW_SANDBOX_OWN), and the folders of its view.
fn own_places(own: &str, view: Option<&scratchcrew_sandbox::sandbox::View>) -> Vec<PathBuf> {
    let mut places: Vec<PathBuf> = std::env::split_paths(own).filter(|p| p.is_absolute()).collect();
    places.extend(view.map(scratchcrew_sandbox::sandbox::View::places).unwrap_or_default());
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
    let runner = if w.sandboxed {
        let wrapper = crate::harness::sandbox_wrapper(worker_dir);
        Runner::Command(vec![wrapper.to_str().with_context(|| format!("the path {} of the sandbox wrapper is not UTF-8", wrapper.display()))?.to_string()])
    } else {
        Runner::Named(RunnerName::Auto)
    };
    // The places of the main checkout that git ignores are hidden like the folders of the view.
    // crewhand reads the skills and the instruction files by this list, without the fence.
    let hidden = s.view.map(|view| view.hidden.iter().cloned().chain(view.masks.iter().map(|mask| mask.path.clone())).collect()).unwrap_or_default();
    // The copies of the code index grow during a run, so the file tools get the folders that hold
    // them, and the before_tool hook decides each copy with the view of that call.
    let shown = s
        .view
        .map(|view| view.readable.iter().cloned().chain(view.writable.iter().map(|w| w.folder.clone())).chain(view.copy_folders.iter().cloned()).collect())
        .unwrap_or_default();
    Ok(Sandbox {
        runner,
        failure_signatures: vec![RUNNER_FAILURE, scratchcrew_sandbox::sandbox_run::FAILURE],
        tmp_dir: w.tmp.clone(),
        var_tmp_dir,
        own_places: own_places(s.own, s.view),
        hidden,
        shown,
    })
}

/// The hooks of the user for the role of the worker come first. crewhand asks every `before_tool`
/// hook again after a correction, and the fence comes last, so the fence judges the arguments that run.
fn hooks(s: &Setup, worker_dir: &Path, run: &RunDir) -> Result<Vec<Hook>> {
    let scratchcrew = s.scratchcrew.display().to_string();
    let mut hooks: Vec<Hook> = s
        .user_hooks
        .iter()
        .filter(|h| h.applies_to(&s.worker.role))
        .map(|h| Hook { event: h.event, command: h.command.clone(), tools: h.tools.clone(), timeout_secs: h.timeout_secs, helpers: true })
        .collect();
    hooks.push(Hook {
        event: HookEvent::BeforeTool,
        command: vec![scratchcrew.clone(), "sandbox".into(), "call".into(), "--worker-dir".into(), worker_dir.display().to_string()],
        tools: Vec::new(),
        timeout_secs: 30,
        helpers: true,
    });
    if crate::harness::index_notes(run, s.switches)? {
        // After the fence, so that it brings no library for a command that the fence refuses.
        let before = crate::harness::index_before_hook(s.worker, s.scratchcrew, worker_dir);
        hooks.push(Hook { event: HookEvent::BeforeTool, command: before, tools: vec!["bash".into()], timeout_secs: 30, helpers: true });
        let command = crate::harness::index_hook(s.worker, s.switches, s.scratchcrew, worker_dir);
        hooks.push(Hook { event: HookEvent::AfterTool, command, tools: Vec::new(), timeout_secs: NOTES_SECONDS, helpers: true });
    }
    // A worker of a task of a plan hears of an answer of the planner that changes its task while
    // it works. Its helpers do not work on the task.
    if let (Some(answers), Some(task)) = (s.worker.answers.as_ref().filter(|_| s.worker.plan.is_some()), s.worker.task_no.as_deref().filter(|n| n.parse::<u64>().is_ok())) {
        let (worker_dir, run, answers) = (worker_dir.display().to_string(), run.0.display().to_string(), answers.display().to_string());
        let command = [scratchcrew.as_str(), "hook", "answers", "--worker-dir", &worker_dir, "--run", &run, "--answers", &answers, "--task", task, "--role", &s.worker.role]
            .map(String::from)
            .to_vec();
        hooks.push(Hook { event: HookEvent::AfterTool, command, tools: Vec::new(), timeout_secs: LOOKUP_SECONDS, helpers: false });
    }
    // A command can go to the web on its own way, past the web tools.
    let command = vec![scratchcrew.clone(), "hook".into(), "web".into(), "--worker-dir".into(), worker_dir.display().to_string()];
    hooks.push(Hook { event: HookEvent::AfterTool, command, tools: vec!["bash".into(), "job_output".into()], timeout_secs: LOOKUP_SECONDS, helpers: true });
    // The note after a run of lookups is for the main agent alone, as lookups are the job of its
    // helpers. A worker without helpers has no one to give them to.
    if !scratchcrew_index::lookups::helper_tools(&run.crewhand_models()).is_empty() {
        let path = |p: &Path| p.display().to_string();
        let command = vec![scratchcrew, "hook".into(), "lookups".into(), "--worker-dir".into(), path(worker_dir), "--run".into(), path(&run.0)];
        hooks.push(Hook { event: HookEvent::AfterTool, command, tools: Vec::new(), timeout_secs: LOOKUP_SECONDS, helpers: false });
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
        permission: Some(w.mode.permission()),
        mcp: Some(vec![mcp]),
        sandbox: Some(sandbox(s, &worker_dir)?),
        skills: Some(Skills { project: vec![".scratchcrew/skills".into(), ".agents/skills".into()], global: vec![home.join("skills"), "~/.agents/skills".into()] }),
        instructions: Some(Instructions { global: vec![home.join("AGENTS.md"), "~/.agents/AGENTS.md".into()] }),
        sessions: w.sessions.clone().map(|dir| Sessions { dir, labels: BTreeMap::from([(ROLE_LABEL, w.role.clone())]) }),
        limits: Some(Limits { turn_timeout_secs: hard.map(|secs| secs + BACKUP_MARGIN_SECS), command_wait_ms: command_wait_ms(s.command_wait_secs)? }),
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
mod tests;
