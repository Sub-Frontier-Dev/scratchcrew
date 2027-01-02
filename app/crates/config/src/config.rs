//! Settings from `~/.config/scratchcrew/scratchcrew.toml` and the client token.

use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::roles::RoleSettings;
/// The settings that pass on to crewhand as they are, with the words of crewhand.
pub use crewhand_protocol::config::{OneOrMany, SessionScope};
use scratchcrew_base::paths::{home, random_hex};

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Address of the MCP server. Keep it on 127.0.0.1.
    pub listen: String,
    pub searxng_url: String,
    pub gpu: GpuChoice,
    /// Report a fixed Intel GPU to web pages.
    pub spoof_webgl: bool,
    /// Keep the sandbox of Chromium. Switching it off removes a safety wall.
    pub browser_sandbox: bool,
    pub site_isolation: bool,
    /// Private or local hosts that agents may open, as "host" or "host:port".
    pub allow_hosts: Vec<String>,
    pub browsers: Vec<BrowserSlot>,
    pub lease_idle_secs: u64,
    pub lease_wait_secs: u64,
    pub challenge_hold_secs: u64,
    pub challenge_settle_secs: u64,
    pub search_min_interval_ms: u64,
    /// Ordered SearXNG engine groups tried in sequence when earlier tiers fail with unresponsive engines.
    pub search_engine_tiers: Vec<SearchEngineTier>,
    pub notify: bool,
    pub deploy_dir: PathBuf,
    pub worker_dir: PathBuf,
    pub llm: Llm,
    pub roles: BTreeMap<String, RoleSettings>,
    pub endpoints: BTreeMap<String, Server>,
    pub web_cache: WebCache,
    pub sandbox: Sandbox,
    pub run: RunSettings,
    pub worker: WorkerSettings,
    pub plan: PlanSettings,
    pub review: ReviewSettings,
    pub docs: DocsSettings,
    pub hooks: crate::user_hooks::Hooks,
}

/// Where the documentation of a library may come from. Users: the documentation index and `scratchcrew doctor`.
/// What scratchcrew may ask context7.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Context7 {
    #[default]
    Off,
    /// Only where the documentation of a library is. scratchcrew then reads it itself.
    Sites,
    /// Also for an answer to a question, if scratchcrew has none.
    Full,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DocsSettings {
    /// What context7 is asked for a library that no other source describes. It is a service of others,
    /// which then learns the names of these libraries, so it is off by default.
    pub context7: Context7,
    /// Name of the variable that holds a key for context7. Optional: without a key, it allows few requests.
    pub context7_key_env: String,
}

impl Default for DocsSettings {
    fn default() -> Self {
        DocsSettings { context7: Context7::Off, context7_key_env: "CONTEXT7_API_KEY".into() }
    }
}

/// The default of `direct_fixes`: about as many findings as one worker holds in one session.
pub const DIRECT_FIXES: u32 = 6;

/// When a reviewer reads the merged change of an iteration. Users: `ReviewSettings::reviews_iteration`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IterationReview {
    /// Not for a small plan that the final review reads anyway, and for every other plan.
    #[default]
    Auto,
    Always,
    Never,
}

/// Which tasks start only when each task that they depend on is merged and reviewed. Each other
/// task starts when its dependencies are merged, while their reviews still run. Users:
/// `ReviewSettings::waits_for_review`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WaitForReview {
    /// A join, which proves the work of a group of tasks together.
    #[default]
    Joins,
    All,
    None,
}

/// Which reviews a run gets after its plan. A review costs mostly input tokens, because the change,
/// the ticket and the plan go into each request. Users: `scratchcrew run`, `Role::resolve`, `scratchcrew status`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReviewSettings {
    /// A task-reviewer reviews the change of each task right after its check passes, while the worker
    /// can still fix it in its own session. Turning it off saves tokens and time on a plan of small,
    /// clear tasks, and a fault then waits for the review of the iteration. On by default.
    pub task_reviews: bool,
    /// One final review runs the product after the last iteration: the acceptance tests, the commands
    /// of the checklist, and scenarios of its own. It is the longest review of a run. On by default.
    pub final_review: bool,
    /// The reviewer of each iteration also builds and runs the product, as the final review does. It
    /// finds a fault that only the running product shows one iteration earlier, but costs a full build
    /// and test run in the middle of the work. Off by default: the review then reads the merged change
    /// against the plan and the specification.
    pub iteration_runs_product: bool,
    /// When the review of an iteration runs. It and the final review read the same change of a
    /// small plan, and each brings a round of fixes, so `auto` leaves it out there.
    pub iteration_review: IterationReview,
    /// Which tasks wait for the reviews of their dependencies before they start. A fix after a
    /// review changes code that a task already built on, and a join that started before it proves
    /// an older state. Waiting costs the time of those reviews and of their fixes.
    pub wait_for_review: WaitForReview,
    /// The most `must fix` and `should fix` findings of a review that one worker fixes in one
    /// session, without a planner. A larger report goes to the planner, which cuts it into tasks.
    /// 0 sends every report to the planner.
    pub direct_fixes: u32,
}

impl Default for ReviewSettings {
    fn default() -> Self {
        ReviewSettings {
            task_reviews: true,
            final_review: true,
            iteration_runs_product: false,
            iteration_review: IterationReview::Auto,
            wait_for_review: WaitForReview::Joins,
            direct_fixes: DIRECT_FIXES,
        }
    }
}

impl ReviewSettings {
    /// True if a task starts only when each of its dependencies is merged and reviewed. `join` says
    /// whether the task is a join. Without task reviews no review comes, so no task waits for one.
    pub fn waits_for_review(&self, join: bool) -> bool {
        self.task_reviews
            && match self.wait_for_review {
                WaitForReview::Joins => join,
                WaitForReview::All => true,
                WaitForReview::None => false,
            }
    }

    /// Whether a plan of this many tasks gets a review of its iteration. With `auto`, a small plan
    /// goes to the final review alone. Without a final review, `auto` keeps the review of the
    /// iteration, so that a reviewer reads the whole change.
    pub fn reviews_iteration(&self, tasks: usize) -> bool {
        match self.iteration_review {
            IterationReview::Always => true,
            IterationReview::Never => false,
            IterationReview::Auto => !(self.final_review && tasks <= scratchcrew_plan::skeleton::SMALL_PLAN_TASKS),
        }
    }
}

/// How much automatic review a plan gets before workers start on it. Users: `Role::resolve`,
/// `scratchcrew plan revise` and `scratchcrew status`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlanSettings {
    /// A `reviewer-alternative` reviews each plan beside the `reviewer`, on a model of another family.
    /// It doubles the tokens of each plan review, so it is off by default.
    pub second_reviewer: bool,
    /// The `reviewer-alternative` also reviews each later round of a plan, not only the first. Off by
    /// default, because a later round mostly finds what the fixes broke. It needs `second_reviewer`.
    pub second_reviewer_every_round: bool,
    /// The most rounds of review and revision of one plan. 0 allows no revision.
    pub review_rounds: u32,
    /// How many tests a plan asks for and its reviewers demand.
    pub tests: Tests,
}

/// How many tests a change gets. Tests are most of what the workers of a small change write, so a
/// user who wants a fast run can ask for fewer. Users: `delegate::input` and `scratchcrew status`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tests {
    /// What the planner and the reviewers find right for the specification.
    #[default]
    Full,
    /// The tests of the changed behavior, in the form and with the helpers of the tests that the
    /// project has. No new kind of test tooling unless the specification demands it.
    Lean,
}

/// Enough rounds for a review to confirm the fixes of the must fix findings of the one before.
pub const REVIEW_ROUNDS: u32 = 5;

impl Default for PlanSettings {
    fn default() -> Self {
        PlanSettings { second_reviewer: false, second_reviewer_every_round: false, review_rounds: REVIEW_ROUNDS, tests: Tests::Full }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkerSettings {
    /// The most bytes of the output of one tool call that a worker reads whole. A longer output
    /// stays whole in a file, and the model reads a digest with its path. crewhand checks the range.
    pub inline_output_bytes: u32,
    /// The most bytes of a file that a read without a line limit gives a worker, at whole lines,
    /// with how to read on. Each later request of the worker carries all that it read, so it reads
    /// a long file in parts, and the whole file only when it asks for every line. 0 turns it off.
    pub read_bytes: u32,
    /// The most seconds that one command of a worker runs before the worker gets the control back.
    /// The command then goes on in the background. A worker asks for up to ten minutes by itself,
    /// so a test that hangs costs that long. Without the setting, the limit of crewhand holds. It
    /// needs a crewhand that knows `limits.command_wait_ms`.
    pub command_wait_secs: Option<u32>,
    /// The most bytes that one `read` call of a worker for several files gives. Not set: the limit of crewhand.
    /// It needs a crewhand that knows `tool_output.read_call_bytes`.
    pub read_call_bytes: Option<u32>,
    /// False takes the helpers away from every role, whatever `helper_roles` of a role says. Each
    /// worker then does its reading itself, in its own context and on its own model.
    pub helpers: bool,
}

/// Small enough that a large output becomes a digest, and large enough that an output a little over
/// it does not: crewhand shows a digest only when it saves half of the output.
pub const INLINE_OUTPUT_BYTES: u32 = 2048;

pub const READ_BYTES: u32 = 8192;

impl Default for WorkerSettings {
    fn default() -> Self {
        WorkerSettings { inline_output_bytes: INLINE_OUTPUT_BYTES, read_bytes: READ_BYTES, command_wait_secs: None, read_call_bytes: None, helpers: true }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RunSettings {
    /// The free memory in MB that `scratchcrew run` keeps: below it, no new job starts while another runs.
    /// Without the setting, 10% of the total memory. 0 turns it off.
    pub min_free_mb: Option<u64>,
    /// The memory in MB that one job needs, with its harness and a build: `scratchcrew run` starts new jobs
    /// only as far as the free memory above `min_free_mb` holds them. Without the setting, `scratchcrew
    /// run` measures the jobs of the run (see `free_memory`). 0 turns it off.
    pub job_memory_mb: Option<u64>,
    /// The memory in MB that a new job with a build counts with until a job of its group shows its
    /// memory. Without the setting, 256.
    pub job_start_mb: Option<u64>,
    /// The roles whose jobs `scratchcrew run` measures together for the memory of a new job. A role
    /// that no group names is a group of its own.
    pub memory_groups: Vec<Vec<String>>,
    /// The memory pressure in percent at which no new job starts: the share of the last 10
    /// seconds in which some processes waited for memory, or a third of it for all of them.
    /// Without the setting, 30. 0 turns the brake off.
    pub max_memory_pressure: Option<f64>,
    /// An answer of the planner changes a task that is merged already: `scratchcrew run` gives that
    /// task one more worker by itself, and merges and reviews its change again. Off, the
    /// orchestrator decides. It is off by default, because each such change is a whole new round
    /// of work for a task that was done.
    pub fix_merged_after_plan_change: bool,
}

impl Default for RunSettings {
    fn default() -> Self {
        RunSettings {
            min_free_mb: None,
            job_memory_mb: None,
            job_start_mb: None,
            // The roles that write code run the same builds and tests of one project.
            memory_groups: vec![scratchcrew_plan::plan::ROLES.map(String::from).to_vec()],
            max_memory_pressure: None,
            fix_merged_after_plan_change: false,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sandbox {
    /// Hide the home folder, the runtime folder and /tmp from the commands.
    pub hide_home: bool,
    /// More files and folders that the commands can read. "~/" is the home folder, and
    /// "-PATH" removes an entry of the defaults.
    pub read: Vec<String>,
    pub write: Vec<String>,
    pub hide: Vec<String>,
    /// Roles whose commands get the socket of the container service in DOCKER_HOST.
    pub containers: Vec<String>,
    /// The most memory in MB of each command of a worker, with the processes that it starts.
    /// 0 means no limit.
    pub memory_max_mb: u64,
    /// Roles whose commands share the network of the computer. The other roles get a network of
    /// their own, see `sandbox_net`.
    pub host_network: Vec<String>,
    pub host_ports: Vec<u16>,
    /// On a Podman service without root, give each container of a worker the user of scratchcrew with its
    /// own id, as a Docker service does. See `sandbox_containers/users.rs`.
    pub containers_keep_user: bool,
}

impl Default for Sandbox {
    fn default() -> Self {
        Sandbox {
            hide_home: true,
            read: Vec::new(),
            write: Vec::new(),
            hide: Vec::new(),
            containers: Vec::new(),
            memory_max_mb: 0,
            host_network: Vec::new(),
            host_ports: Vec::new(),
            containers_keep_user: true,
        }
    }
}

impl Sandbox {
    /// The settings of the commands of `role`, such as whether they get the container service. Each
    /// place that runs a command in the sandbox of a role passes them on with `delegate::sandbox::of_role`.
    pub fn json(&self, role: &str) -> String {
        serde_json::to_string(&self.of_role(role)).unwrap_or_default()
    }

    pub fn of_role(&self, role: &str) -> RoleSandbox {
        RoleSandbox {
            read: self.read.clone(),
            write: self.write.clone(),
            hide: self.hide.clone(),
            containers: self.containers.iter().any(|r| r == role),
            hide_home: Some(self.hide_home),
            memory_mb: (self.memory_max_mb > 0).then_some(self.memory_max_mb),
            host_network: self.host_network.iter().any(|r| r == role),
            host_ports: self.host_ports.clone(),
            containers_keep_user: Some(self.containers_keep_user),
        }
    }
}

/// The [sandbox] settings of one role, which `scratchcrew delegate` and `scratchcrew check` write as JSON for the
/// sandbox of the commands (`SETTINGS`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoleSandbox {
    pub read: Vec<String>,
    pub write: Vec<String>,
    pub hide: Vec<String>,
    /// The commands get the socket of the container service.
    pub containers: bool,
    /// Hide the home folder. None keeps the default, which hides it.
    pub hide_home: Option<bool>,
    /// The most memory of each command in MB. None for no limit.
    pub memory_mb: Option<u64>,
    pub host_network: bool,
    /// More TCP ports on the loopback of the computer that the commands reach.
    pub host_ports: Vec<u16>,
    /// On a Podman service without root, the user of the service keeps its id in a container. None
    /// keeps the default, which is on.
    pub containers_keep_user: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WebCache {
    /// Off by default, because the workers then trust a certificate authority of this computer.
    pub enabled: bool,
    /// Address of the proxy. Keep it on 127.0.0.1.
    pub listen: String,
    pub max_age_hours: u64,
    pub max_entry_mb: u64,
    pub max_total_mb: u64,
    /// Refuse downloads of library code by curl, wget and scripts, with a note that names the
    /// code_index call that reads it whole. Build tools and package managers pass.
    pub refuse_source_downloads: bool,
}

impl Default for WebCache {
    fn default() -> Self {
        WebCache { enabled: false, listen: "127.0.0.1:8891".into(), max_age_hours: 24, max_entry_mb: 64, max_total_mb: 2048, refuse_source_downloads: true }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Llm {
    /// One OpenAI-compatible address, for example a LiteLLM router or OpenRouter.
    pub base_url: String,
    /// Name of the variable that holds the key for that address.
    pub api_key_env: String,
    /// The model of each role that names none. Without it, the role name is the model name.
    pub model: Option<String>,
    /// Address of an external scheduler. Empty means: each role gets its own model.
    pub scheduler: String,
    /// Name of the variable that holds a token for the scheduler. Optional.
    pub scheduler_token_env: String,
    pub scheduler_wait_secs: u64,
    /// Thinking budget in tokens for each reasoning level, sent as `thinking_token_budget`.
    /// Leave it out for a server that does not know that field.
    pub thinking_budgets: Option<ThinkingBudgets>,
    pub headers: BTreeMap<String, String>,
    /// Fields of each request body, such as the order of the providers of a router.
    pub extra_body: serde_json::Map<String, serde_json::Value>,
    /// Headers that get the session of each request, for a server that routes by session. One name
    /// or a list.
    pub session_header: Option<OneOrMany<String>>,
    /// Fields of each request body that get the session, such as a cache key.
    pub session_body_fields: Vec<String>,
    /// Whose session a helper of a worker names: its own, or that of the worker that started it.
    pub session_scope: Option<SessionScope>,
    /// Headers of each answer that the session of a worker records.
    pub record_headers: Vec<String>,
    /// Whether each request says `"store": false`. Off for a server that refuses a field that it does not know.
    pub send_store: bool,
    /// How long a stream of this server may send nothing before the worker asks again. Without
    /// it, `idle_secs` decides.
    pub idle_timeout_secs: Option<u64>,
}

/// One more model server, a table `[endpoints.NAME]`, for the roles that name it in `endpoint`. Its
/// fields mean what those of `[llm]` mean.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Server {
    pub base_url: String,
    pub api_key_env: String,
    pub headers: BTreeMap<String, String>,
    pub extra_body: serde_json::Map<String, serde_json::Value>,
    pub session_header: Option<OneOrMany<String>>,
    pub session_body_fields: Vec<String>,
    pub session_scope: Option<SessionScope>,
    pub record_headers: Vec<String>,
    /// Whether each request says `"store": false`. Off for a server that refuses a field that it does not know.
    pub send_store: bool,
    pub idle_timeout_secs: Option<u64>,
}

impl Default for Server {
    fn default() -> Self {
        Server {
            base_url: String::new(),
            api_key_env: String::new(),
            headers: BTreeMap::new(),
            extra_body: serde_json::Map::new(),
            session_header: None,
            session_body_fields: Vec::new(),
            session_scope: None,
            record_headers: Vec::new(),
            send_store: true,
            idle_timeout_secs: None,
        }
    }
}

/// The keys of the orchestrator, which stay with it. A worker keeps only those that the settings of
/// its models name.
pub const ORCHESTRATOR_KEYS: [&str; 4] = ["CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "OPENAI_API_KEY"];

/// The stream limit of a hosted service behind https. Such a service answers or sends keep-alive
/// lines within seconds, so a stream that sends nothing for this long hangs.
pub const HOSTED_IDLE_SECS: u64 = 300;
/// The stream limit of a server on plain http, most often on this computer or near it. It can take
/// many minutes to read a long history, and a request can wait in the scheduler for its model.
pub const LOCAL_IDLE_SECS: u64 = 1500;

/// How long a stream of a model server may send nothing: its setting `idle_timeout_secs`, else a
/// limit by its address. `scheduled` says that a scheduler loads its models, for which a request
/// can wait at any address.
pub fn idle_secs(base_url: &str, set: Option<u64>, scheduled: bool) -> u64 {
    set.unwrap_or(if !scheduled && base_url.trim_start().to_ascii_lowercase().starts_with("https://") { HOSTED_IDLE_SECS } else { LOCAL_IDLE_SECS })
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ThinkingBudgets {
    pub minimal: u32,
    pub low: u32,
    pub medium: u32,
    pub high: u32,
}

impl Default for Llm {
    fn default() -> Self {
        Llm {
            base_url: "http://127.0.0.1:4000/v1".into(),
            api_key_env: "LLM_API_KEY".into(),
            model: None,
            scheduler: String::new(),
            scheduler_token_env: String::new(),
            scheduler_wait_secs: Llm::DEFAULT_SCHEDULER_WAIT_SECS,
            thinking_budgets: None,
            headers: BTreeMap::new(),
            extra_body: serde_json::Map::new(),
            session_header: None,
            session_body_fields: Vec::new(),
            session_scope: None,
            record_headers: Vec::new(),
            send_store: true,
            idle_timeout_secs: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowserSlot {
    pub mcp: String,
    pub viewer: String,
}

/// One validated SearXNG engine group for `search_engine_tiers`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "Vec<String>")]
pub struct SearchEngineTier {
    joined: String,
}

impl SearchEngineTier {
    /// The comma-separated engine names formatted for SearXNG's `engines` query parameter.
    pub fn joined(&self) -> &str {
        &self.joined
    }
}

impl TryFrom<Vec<String>> for SearchEngineTier {
    type Error = String;

    fn try_from(engines: Vec<String>) -> Result<SearchEngineTier, String> {
        if engines.is_empty() {
            return Err("search_engine_tiers entry cannot be empty, remove [] or add at least one engine name".into());
        }
        let mut seen = Vec::with_capacity(engines.len());
        for engine in &engines {
            let trimmed = engine.trim();
            if trimmed.is_empty() || trimmed != engine || engine.contains(',') || engine.chars().any(char::is_control) {
                return Err(format!("invalid engine \"{engine}\" in search_engine_tiers: use a non-empty name with no leading or trailing spaces, commas or control characters"));
            }
            if seen.iter().any(|existing: &&str| *existing == engine) {
                return Err(format!("duplicate engine \"{engine}\" in one search_engine_tiers entry: list each engine once per group"));
            }
            seen.push(engine.as_str());
        }
        Ok(SearchEngineTier { joined: engines.join(",") })
    }
}

/// The graphics card of the browsers, as the setting `gpu` names it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub enum GpuChoice {
    /// An AMD card first, then an Intel card.
    Auto,
    Amd,
    Intel,
    /// A render node, such as `/dev/dri/renderD128` or a stable name below `/dev/dri/by-path`.
    Node(PathBuf),
}

impl TryFrom<String> for GpuChoice {
    type Error = String;

    fn try_from(word: String) -> Result<GpuChoice, String> {
        match word.as_str() {
            "auto" => Ok(GpuChoice::Auto),
            "amd" => Ok(GpuChoice::Amd),
            "intel" => Ok(GpuChoice::Intel),
            path if path.starts_with('/') => Ok(GpuChoice::Node(PathBuf::from(path))),
            other => Err(format!("unknown gpu setting \"{other}\", use auto, amd, intel or a /dev/dri path")),
        }
    }
}

impl std::fmt::Display for GpuChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GpuChoice::Auto => f.write_str("auto"),
            GpuChoice::Amd => f.write_str("amd"),
            GpuChoice::Intel => f.write_str("intel"),
            GpuChoice::Node(node) => write!(f, "{}", node.display()),
        }
    }
}

impl Llm {
    const DEFAULT_SCHEDULER_WAIT_SECS: u64 = 900;
}

impl Config {
    const DEFAULT_LISTEN: &str = "127.0.0.1:8890";
    const DEFAULT_SEARXNG_URL: &str = "http://127.0.0.1:8888";
    /// The ports of the MCP server and of the viewer of each browser that `scratchcrew up` starts.
    const DEFAULT_BROWSER_PORTS: [(u16, u16); 2] = [(8941, 6081), (8942, 6082)];
    const DEFAULT_LEASE_IDLE_SECS: u64 = 300;
    const DEFAULT_LEASE_WAIT_SECS: u64 = 90;
    const DEFAULT_CHALLENGE_HOLD_SECS: u64 = 900;
    const DEFAULT_CHALLENGE_SETTLE_SECS: u64 = 8;
    const DEFAULT_SEARCH_MIN_INTERVAL_MS: u64 = 1500;
}

/// A file that the folder of the workers always holds, below `worker_dir`.
pub const WORKER_FILE: &str = "prompts/roles.toml";
/// A file that the folder of the containers always holds, below `deploy_dir`.
pub const DEPLOY_FILE: &str = "compose.yml";

/// The folder with the folders `worker` and `deploy` that the program ships with.
fn shipped() -> PathBuf {
    shipped_for(scratchcrew_base::procs::own_program().ok().as_deref(), &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."))
}

/// A release file and the container image hold the program in a folder `bin`, with the two
/// folders beside that folder. A build from the source has them in the source tree, where the
/// folder above the folder of the program has neither. The real place of the program counts, as a
/// user can link it into a folder of the PATH.
fn shipped_for(program: Option<&Path>, source: &Path) -> PathBuf {
    let real = program.and_then(|program| program.canonicalize().ok());
    let above = real.as_deref().and_then(Path::parent).and_then(Path::parent);
    above.filter(|folder| folder.join("worker").join(WORKER_FILE).is_file() && folder.join("deploy").join(DEPLOY_FILE).is_file()).unwrap_or(source).to_path_buf()
}

impl Default for Config {
    fn default() -> Self {
        let slot = |mcp: u16, viewer: u16| BrowserSlot { mcp: format!("http://127.0.0.1:{mcp}/mcp"), viewer: format!("http://127.0.0.1:{viewer}") };
        Config {
            listen: Config::DEFAULT_LISTEN.into(),
            searxng_url: Config::DEFAULT_SEARXNG_URL.into(),
            gpu: GpuChoice::Auto,
            spoof_webgl: false,
            browser_sandbox: true,
            site_isolation: true,
            allow_hosts: Vec::new(),
            browsers: Config::DEFAULT_BROWSER_PORTS.map(|(mcp, viewer)| slot(mcp, viewer)).to_vec(),
            lease_idle_secs: Config::DEFAULT_LEASE_IDLE_SECS,
            lease_wait_secs: Config::DEFAULT_LEASE_WAIT_SECS,
            challenge_hold_secs: Config::DEFAULT_CHALLENGE_HOLD_SECS,
            challenge_settle_secs: Config::DEFAULT_CHALLENGE_SETTLE_SECS,
            search_min_interval_ms: Config::DEFAULT_SEARCH_MIN_INTERVAL_MS,
            search_engine_tiers: Vec::new(),
            notify: true,
            deploy_dir: shipped().join("deploy"),
            worker_dir: shipped().join("worker"),
            llm: Llm::default(),
            roles: BTreeMap::new(),
            endpoints: BTreeMap::new(),
            web_cache: WebCache::default(),
            sandbox: Sandbox::default(),
            run: RunSettings::default(),
            worker: WorkerSettings::default(),
            plan: PlanSettings::default(),
            review: ReviewSettings::default(),
            docs: DocsSettings::default(),
            hooks: crate::user_hooks::Hooks::default(),
        }
    }
}

impl Config {
    /// The variables with the keys that the settings name: of each model server and of the scheduler.
    /// The harness of a worker keeps them, as a reviewer or a planner that it starts can use another
    /// server.
    pub fn key_variables(&self) -> Vec<String> {
        let servers = self.endpoints.values().map(|server| &server.api_key_env);
        let mut names: Vec<String> = servers.chain([&self.llm.api_key_env, &self.llm.scheduler_token_env]).filter(|name| !name.is_empty()).cloned().collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    /// The variables that no command of a worker, no check command and no build tool of a project
    /// gets: they run code that a model wrote.
    pub fn secret_variables(&self) -> Vec<String> {
        let keys = self.key_variables();
        let others = ORCHESTRATOR_KEYS.iter().copied().chain([self.docs.context7_key_env.as_str()]);
        let others = others.filter(|name| !name.is_empty() && !keys.iter().any(|key| key == name)).map(String::from).collect();
        [keys, others].concat()
    }

    /// The address of the MCP server that `scratchcrew serve` opens. The workers connect to it.
    pub fn mcp_url(&self) -> String {
        format!("http://{}/mcp", self.listen)
    }

    /// Read `scratchcrew.toml`. A missing file means the default settings.
    pub fn load(dir: &Path) -> Result<Config> {
        let path = dir.join("scratchcrew.toml");
        let mut config: Config = match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).with_context(|| format!("bad {}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
        };
        let roles = config.roles.clone();
        let known = |role: &str| roles.contains_key(role) || crate::roles::BUILT_IN.contains(&role);
        config.hooks.resolve(home, known).with_context(|| format!("bad {}", path.display()))?;
        Ok(config)
    }
}

/// The file of the token of the scratchcrew server in the settings folder.
pub fn token_file(dir: &Path) -> PathBuf {
    dir.join("token")
}

/// Read the client token, or create it with access for the owner only.
pub fn load_or_create_token(dir: &Path) -> Result<String> {
    let path = token_file(dir);
    if let Ok(text) = std::fs::read_to_string(&path) {
        let token = text.trim();
        anyhow::ensure!(!token.is_empty(), "{} is empty, delete it", path.display());
        return Ok(token.to_string());
    }
    std::fs::create_dir_all(dir)?;
    let token = random_hex(32);
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path).with_context(|| format!("cannot create {}", path.display()))?;
    writeln!(file, "{token}")?;
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn the_folders_of_a_release_file_lie_beside_the_folder_of_the_program_and_those_of_a_build_in_the_source() {
        let root = Folder::new("scratchcrew-config");
        let source = root.0.join("source");
        let release = root.0.canonicalize().unwrap().join("release");
        root.file("release/worker/prompts/roles.toml", "");
        root.file("release/deploy/compose.yml", "");
        let program = root.file("release/bin/scratchcrew", "");
        assert_eq!(shipped_for(Some(&program), &source), release);
        // A link in a folder of the PATH leads to the same folders.
        std::fs::create_dir_all(root.0.join("path")).unwrap();
        std::os::unix::fs::symlink(&program, root.0.join("path/scratchcrew")).unwrap();
        assert_eq!(shipped_for(Some(&root.0.join("path/scratchcrew")), &source), release);
        // The folder of a build holds no such folders, and half a set does not count.
        assert_eq!(shipped_for(Some(&root.file("build/target/release/scratchcrew", "")), &source), source);
        root.file("half/worker/prompts/roles.toml", "");
        assert_eq!(shipped_for(Some(&root.file("half/bin/scratchcrew", "")), &source), source);
        root.file("other/deploy/compose.yml", "");
        assert_eq!(shipped_for(Some(&root.file("other/bin/scratchcrew", "")), &source), source);
        // A program that lies beside the folders and not in `bin`, a copy of the program alone,
        // a program that is gone, and none.
        assert_eq!(shipped_for(Some(&root.file("release/scratchcrew", "")), &source), source);
        assert_eq!(shipped_for(Some(&root.file("alone/bin/scratchcrew", "")), &source), source);
        assert_eq!(shipped_for(Some(&root.0.join("gone/bin/scratchcrew")), &source), source);
        assert_eq!(shipped_for(None, &source), source);
        // The program of this test is a build, so its folders are those of the source.
        let config = Config::default();
        assert!(config.worker_dir.join(WORKER_FILE).is_file() && config.deploy_dir.join(DEPLOY_FILE).is_file());
    }

    #[test]
    fn a_hosted_server_gets_a_short_stream_limit_and_a_local_one_a_long_one() {
        // A hosted service that sends nothing for minutes has hung, and the local limit would hold the
        // worker until the connection breaks.
        assert_eq!(idle_secs("https://openrouter.ai/api/v1", None, false), HOSTED_IDLE_SECS);
        assert_eq!(idle_secs("HTTPS://api.example.org/v1", None, false), HOSTED_IDLE_SECS);
        assert_eq!(idle_secs("http://127.0.0.1:8080/v1", None, false), LOCAL_IDLE_SECS);
        assert_eq!(idle_secs("http://gpu.lan:8000/v1", None, false), LOCAL_IDLE_SECS);
        assert_eq!(idle_secs("https://router.example.org/v1", None, true), LOCAL_IDLE_SECS, "a request waits for the scheduler");
        assert_eq!(idle_secs("https://openrouter.ai/api/v1", Some(60), false), 60, "the setting wins");
        assert_eq!(idle_secs("http://127.0.0.1:8080/v1", Some(7200), false), 7200);
    }

    #[test]
    fn the_workers_connect_to_the_listen_address() {
        let config: Config = toml::from_str("listen = \"127.0.0.1:8893\"").unwrap();
        assert_eq!(config.mcp_url(), "http://127.0.0.1:8893/mcp");
        assert_eq!(Config::default().mcp_url(), "http://127.0.0.1:8890/mcp");
    }

    #[test]
    fn token_is_stable_and_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Folder::new("scratchcrew-token");
        let first = load_or_create_token(&dir).unwrap();
        assert_eq!(first, load_or_create_token(&dir).unwrap());
        assert_eq!(first.len(), 64);
        let mode = std::fs::metadata(dir.join("token")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn unknown_setting_is_an_error() {
        assert!(toml::from_str::<Config>("alow_hosts = []").is_err());
        // Each settings file that the repository offers to copy is read without an error.
        let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../examples");
        let offered: Vec<PathBuf> =
            std::fs::read_dir(&examples).unwrap().flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("scratchcrew-"))).collect();
        assert!(offered.len() >= 4, "{offered:?}");
        for file in offered {
            let read = toml::from_str::<Config>(&std::fs::read_to_string(&file).unwrap());
            assert!(read.is_ok(), "{}: {:?}", file.display(), read.err());
        }
        let config: Config = toml::from_str("gpu = \"intel\"").unwrap();
        assert_eq!(config.gpu, GpuChoice::Intel);
        assert_eq!(toml::from_str::<Config>("gpu = \"/dev/dri/renderD128\"").unwrap().gpu, GpuChoice::Node("/dev/dri/renderD128".into()));
        assert_eq!(Config::default().gpu, GpuChoice::Auto);
        for unknown in ["fast", "", "AMD", "renderD128"] {
            let error = toml::from_str::<Config>(&format!("gpu = \"{unknown}\"")).unwrap_err().to_string();
            assert!(error.contains("use auto, amd, intel or a /dev/dri path"), "{unknown}: {error}");
        }
        assert_eq!(config.browsers.len(), 2);
        assert!(config.search_engine_tiers.is_empty());
        let valid: Config = toml::from_str("search_engine_tiers = [[\"duckduckgo\", \"bing\"], [\"brave\"]]").unwrap();
        assert_eq!(valid.search_engine_tiers.iter().map(SearchEngineTier::joined).collect::<Vec<_>>(), ["duckduckgo,bing", "brave"]);
        for bad in [
            "search_engine_tiers = [[]]",
            "search_engine_tiers = [[\"\"]]",
            "search_engine_tiers = [[\" bing\"]]",
            "search_engine_tiers = [[\"bing \"]]",
            "search_engine_tiers = [[\"a,b\"]]",
            "search_engine_tiers = [[\"a\\nb\"]]",
            "search_engine_tiers = [[\"bing\", \"bing\"]]",
            "search_engine_tiers = [[\"bing\"], []]",
        ] {
            assert!(toml::from_str::<Config>(bad).is_err(), "{bad} should fail");
        }
        assert!(!config.web_cache.enabled);
        let config: Config = toml::from_str("[web_cache]\nenabled = true\nmax_age_hours = 2").unwrap();
        assert!(config.web_cache.enabled);
        assert_eq!((config.web_cache.max_age_hours, config.web_cache.max_entry_mb), (2, 64));
        assert!(toml::from_str::<Config>("[web_cache]\nmax_age = 2").is_err());
    }

    #[test]
    fn the_sandbox_settings_of_one_role_go_out_as_json_and_come_back() {
        let back = |json: String| serde_json::from_str::<RoleSandbox>(&json).unwrap();
        assert_eq!(back(Config::default().sandbox.json("coder")), RoleSandbox { hide_home: Some(true), containers_keep_user: Some(true), ..RoleSandbox::default() });
        let text = "[sandbox]\nread = [\"~/.m2/settings.xml\", \"-~/.local/lib\"]\nwrite = [\"/data/cache\"]\ncontainers = [\"coder\"]\nmemory_max_mb = 64";
        let config: Config = toml::from_str(text).unwrap();
        let coder = back(config.sandbox.json("coder"));
        assert_eq!((coder.read.len(), coder.write, coder.containers, coder.memory_mb), (2, vec!["/data/cache".to_string()], true, Some(64)));
        assert!(!back(config.sandbox.json("planner")).containers);
        assert!(!back(config.sandbox.json("coder")).host_network, "the own network is the default");
        let config: Config = toml::from_str("[sandbox]\nhost_network = [\"frontend\"]\nhost_ports = [5432]").unwrap();
        let (frontend, coder) = (back(config.sandbox.json("frontend")), back(config.sandbox.json("coder")));
        assert!(frontend.host_network && !coder.host_network);
        assert_eq!(coder.host_ports, vec![5432]);
        assert!(toml::from_str::<Config>("[sandbox]\nhost_ports = [70000]").is_err(), "a port out of range is an error");
        let config: Config = toml::from_str("[sandbox]\nhide_home = false").unwrap();
        assert_eq!(back(config.sandbox.json("coder")).hide_home, Some(false));
        assert!(toml::from_str::<Config>("[sandbox]\nbind = []").is_err());
        assert!(serde_json::from_str::<RoleSandbox>(r#"{"memory_mb": "4g"}"#).is_err(), "a value that does not parse is an error");
        assert!(serde_json::from_str::<RoleSandbox>(r#"{"reed": []}"#).is_err(), "an unknown key is an error");
    }

    #[test]
    fn the_key_variables_are_those_of_each_server_and_the_scheduler() {
        let text = "[llm]\napi_key_env = \"MAIN\"\nscheduler_token_env = \"SCHED\"\n[endpoints.a]\napi_key_env = \"OPENAI_API_KEY\"\n[endpoints.b]\napi_key_env = \"MAIN\"\n[endpoints.c]\nbase_url = \"http://c\"\n";
        let config: Config = toml::from_str(text).unwrap();
        assert_eq!(config.key_variables(), ["MAIN", "OPENAI_API_KEY", "SCHED"]);
        assert_eq!(config.secret_variables(), ["MAIN", "OPENAI_API_KEY", "SCHED", "CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CONTEXT7_API_KEY"]);
    }
}
