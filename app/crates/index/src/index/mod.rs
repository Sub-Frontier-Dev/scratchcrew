//! The code index: code graphs of a repository and of the libraries that it uses.
//!
//! [codebase-memory-mcp](https://github.com/DeusData/codebase-memory-mcp) builds and answers the
//! graphs. Providers, one for each language, say which libraries a repository uses and where their
//! sources are. `scratchcrew` gives the graph tool a clean copy of each library and keeps a list of the
//! project names for the agents. It knows no language.

mod answer;
pub mod asked;
mod awaited;
mod bring;
mod brought;
pub mod build_files;
pub mod build_folder;
mod catalog;
pub mod clean;
pub mod commands;
mod comments;
pub mod copy;
pub mod failed;
pub mod gaps;
pub mod hand_first;
mod known;
mod later;
mod linked_folders;
pub mod links;
pub mod lookup;
pub mod made_from;
mod marked;
pub mod memory;
mod names;
pub mod notes;
pub mod program;
pub mod project_names;
pub mod provider;
pub mod registry;
pub mod related;
pub mod session;
pub mod source;
pub mod spelled;
pub mod takeover;
mod types_in;
mod word;
mod written_names;

use answer::{Made, Named, ToolAnswer};
pub use catalog::{Catalog, Entry};
use copy::{ALWAYS_OUT, copy_within};
pub use copy::{big_slot, copy, is_large};

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use scratchcrew_base::child_text;
use scratchcrew_base::paths::hash;
use scratchcrew_sandbox::cache_layout as cache;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use known::Known;
use made_from::MadeFrom;
use provider::{Call, Library, Program, Providers};

const MOST_BYTES: u64 = 4 * 1024 * 1024;
const AT_ONCE: usize = 3;

/// A library to index: its place in a list, and whether it is built again.
struct Job {
    at: usize,
    library: Library,
    again: bool,
}
/// Projects that one call of `list_projects` asks for: the most that the graph program gives.
const PROJECT_PAGE: usize = 500;

#[derive(Debug, Deserialize)]
pub(crate) struct Listed {
    pub name: String,
    #[serde(default)]
    pub root_path: PathBuf,
    /// Only with the detail "stats".
    #[serde(default)]
    pub size_bytes: u64,
}

/// One page of `list_projects`. A version without pages gives all projects and no has_more.
#[derive(Debug, Deserialize)]
struct ProjectPage {
    #[serde(default)]
    projects: Vec<Listed>,
    #[serde(default)]
    has_more: bool,
}

/// The libraries of a build after their index.
struct Indexed {
    entries: Vec<Entry>,
    /// For each wanted name, the places of its libraries in `entries`.
    hits: Vec<Vec<usize>>,
    /// For each entry, whether the sources of its library lie on this computer.
    here: Vec<bool>,
}

/// The libraries that a caller names for a build, besides the direct ones.
#[derive(Clone, Copy, Default)]
struct Extra<'a> {
    names: &'a [String],
    /// The one provider to ask for a library from its registry.
    only: Option<&'a str>,
}

/// What a build of the index is asked for besides the direct libraries.
struct Asks<'a> {
    wanted: Extra<'a>,
    /// For each wanted name, the projects that came from a registry for it.
    fetched: &'a [BTreeSet<String>],
    /// The projects of the last index.
    before: &'a BTreeSet<String>,
    known: Known,
}

/// A graph project name from any text: only letters, digits, dots and dashes, and not
/// too long for a file name.
pub fn project_name(raw: &str) -> String {
    let mut clean: String = raw.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '-' }).collect();
    while clean.contains("..") {
        clean = clean.replace("..", ".");
    }
    while clean.contains("--") {
        clean = clean.replace("--", "-");
    }
    let clean = clean.trim_matches(['-', '.']);
    // Long file names fail.
    if clean.len() <= 120 { clean.to_string() } else { format!("{}-{:016x}", clean.get(..100).unwrap_or(clean), hash(clean.as_bytes())) }
}

pub fn work_tree(path: &Path) -> Result<PathBuf> {
    let path = path.canonicalize().with_context(|| format!("no folder {}", path.display()))?;
    path.ancestors().find(|a| a.join(".git").exists()).map(Path::to_path_buf).with_context(|| format!("{} is not in a git repository", path.display()))
}

/// The git folder that all work trees of a repository share. Only reads files.
fn shared_git_folder(tree: &Path) -> PathBuf {
    let dot = tree.join(".git");
    let Ok(text) = std::fs::read_to_string(&dot) else { return dot };
    let Some(own) = text.trim().strip_prefix("gitdir:").map(|p| tree.join(p.trim())) else { return dot };
    match std::fs::read_to_string(own.join("commondir")) {
        Ok(common) => own.join(common.trim()).canonicalize().unwrap_or(own),
        Err(_) => own,
    }
}

/// True if the value of a switch, such as SCRATCHCREW_INDEX, turns it off: 0, also with spaces around.
/// An unset or empty switch is on.
fn off(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "0")
}

/// False if SCRATCHCREW_INDEX=0 turns the code index off.
pub fn enabled() -> bool {
    !off(std::env::var("SCRATCHCREW_INDEX").ok().as_deref())
}

/// False if SCRATCHCREW_BUILD=0 keeps the providers of the index from running a build tool.
pub fn build_allowed() -> bool {
    !off(std::env::var("SCRATCHCREW_BUILD").ok().as_deref())
}

/// The git folder that all work trees of the repository of `path` share, as a full path.
pub fn git_home(path: &Path) -> Result<PathBuf> {
    let tree = work_tree(path)?;
    let folder = shared_git_folder(&tree);
    folder.canonicalize().with_context(|| format!("no git folder {}", folder.display()))
}

/// The folders of packages that each provider names, by the name of the provider.
pub type ProviderCaches = Vec<(String, Option<Vec<PathBuf>>)>;

#[derive(Debug, Clone)]
pub struct Indexer {
    pub tool: PathBuf,
    pub cache: PathBuf,
    /// Folders with providers. A later folder wins.
    pub providers: Providers,
    /// The scratchcrew program that indexes the brought and the related libraries in the background. None: no
    /// job starts, and a lookup indexes the brought libraries itself.
    pub background: Option<PathBuf>,
    /// How long a lookup waits for all indexes that it needs before it answers. None: wait until they are
    /// done. An index goes on after an answer only in a process that keeps running, such as
    /// `scratchcrew serve`.
    pub answer_within: Option<std::time::Duration>,
    /// The end of `answer_within` for the lookup that has this copy of the indexer (`for_one_answer`).
    pub answer_by: Option<tokio::time::Instant>,
    pub graph: std::sync::Arc<session::Pool>,
    /// The sandbox settings of scratchcrew.toml, which the reach of the copies adds to those of the
    /// process (`copy::Reach`). None without a config.
    pub sandbox: Option<scratchcrew_config::config::RoleSandbox>,
    /// The folder where scratchcrew makes the work trees of workers (`git::worktrees_folder`). A build for
    /// workers runs only in a work tree there. None: in none.
    pub worktrees: Option<PathBuf>,
    pub caches: Arc<tokio::sync::OnceCell<ProviderCaches>>,
    /// The variables that a provider does not get when it runs for workers, as it can run project files.
    pub secrets: Vec<String>,
    /// The providers run for workers, outside their sandbox, in a sandbox that writes only the folders
    /// of the workers and the build folder, so no link that a command left there leads a write
    /// elsewhere. False in the sandbox of a worker and for `scratchcrew index` by hand.
    pub providers_for_workers: bool,
    /// A person asked for a build of the index with `--build`: see [`Call::at_once`].
    pub builds_at_once: bool,
    /// What the documentation index may reach.
    pub online: Online,
    /// The store of documentation. None: an index without documentation.
    pub docs: Option<Arc<dyn DocStore>>,
}

/// A documentation on this computer, as the docs report it for the list and the cleaning of the cache.
pub struct OnDisk {
    pub id: String,
    pub bytes: u64,
    pub is_used: bool,
}

/// What the code index may ask of a store of documentation. The docs stand above the index and
/// implement this, and the code that builds the index of the settings gives it. A new need of the
/// index is a new method here.
pub trait DocStore: std::fmt::Debug + Send + Sync {
    /// True if the documentation of the repository of `catalog` needs no job now: it is complete
    /// for these libraries, or a job fetches it.
    fn needs_no_job(&self, index: &Arc<Indexer>, catalog: &Catalog) -> bool;
    /// The documentations on this computer, with their size and whether one of `catalogs` uses them.
    fn on_disk(&self, index: &Arc<Indexer>, catalogs: &[Catalog]) -> Vec<OnDisk>;
    /// Remove a documentation. False if a job uses it now.
    fn remove(&self, index: &Arc<Indexer>, id: &str) -> Result<bool>;
}

/// How many documentations a repository gets at most. `SCRATCHCREW_INDEX_DOCS` sets another number,
/// and 0 switches them off. The index starts the job of the docs in the background, so it reads
/// the number too.
pub fn most_docs() -> usize {
    std::env::var("SCRATCHCREW_INDEX_DOCS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(100)
}

/// The tools of the graph program in the set "basic", which a worker gets when its role names no
/// larger set.
pub const BASIC_GRAPH_TOOLS: [&str; 3] = ["search_graph", "get_code_snippet", "search_code"];

/// True for a tool of the graph program in the set "basic", with or without the start `mcp__web__`.
pub fn is_basic_tool(tool: &str) -> bool {
    BASIC_GRAPH_TOOLS.contains(&tool.trim_start_matches("mcp__web__"))
}

/// What the index of the documentation may reach, from the settings. An `Indexer` carries it
/// for the docs, which stand above the code index.
#[derive(Debug, Clone, Default)]
pub struct Online {
    /// Private hosts that agents may open.
    pub allow_hosts: Vec<String>,
    pub context7: scratchcrew_config::config::Context7,
    pub context7_key: Option<String>,
}

impl Online {
    pub fn of(config: &scratchcrew_config::config::Config) -> Online {
        let key = std::env::var(&config.docs.context7_key_env).ok().filter(|key| !key.trim().is_empty());
        Online { allow_hosts: config.allow_hosts.clone(), context7: config.docs.context7, context7_key: key }
    }
}

/// The copies in the cache `cache` that the repositories of `own` use, as `sandbox::Copies` asks
/// for them. It needs no graph program and no settings: it reads the catalogs of the cache.
pub fn copies_of(cache: &Path, own: &[PathBuf]) -> Vec<PathBuf> {
    let index = Indexer::plain(PathBuf::new(), cache.to_path_buf());
    index.copies_for(own)
}

impl Indexer {
    /// An indexer of the graph program `tool` and the cache `cache`, without providers, a sandbox
    /// or limits. A caller names only what it needs more.
    pub fn plain(tool: PathBuf, cache: PathBuf) -> Indexer {
        Indexer {
            tool,
            cache,
            providers: Default::default(),
            background: None,
            answer_within: None,
            answer_by: None,
            graph: Default::default(),
            providers_for_workers: false,
            builds_at_once: false,
            sandbox: None,
            worktrees: None,
            caches: Default::default(),
            secrets: Vec::new(),
            online: Default::default(),
            docs: None,
        }
    }

    pub fn from_env(providers: Providers) -> Result<Indexer> {
        let home = scratchcrew_base::paths::home()?;
        let cache = scratchcrew_base::paths::cache_dir()?;
        let tool = program::locate(&home);
        // Only the real program, never a test program that links this library.
        let background = scratchcrew_base::procs::own_program().ok().filter(|p| p.file_name().is_some_and(|n| n == "scratchcrew"));
        // In the sandbox the providers are in it already. The runner says so, not a variable of the
        // room, which processes outside the sandbox get too.
        let providers_for_workers = std::env::var_os(scratchcrew_sandbox::sandbox_run::IN_SANDBOX).is_none();
        let worktrees = scratchcrew_base::git::worktrees_folder().ok();
        Ok(Indexer { providers, background, providers_for_workers, worktrees, ..Indexer::plain(tool, cache) })
    }

    /// The index of the settings, with the providers `providers` and what it asks the docs.
    /// `setup::index` is the one caller: it adds the providers that come with scratchcrew and the docs.
    pub fn of(config: &scratchcrew_config::config::Config, providers: provider::Providers, docs: Option<Arc<dyn DocStore>>) -> Result<Indexer> {
        // The lists of the sandbox are the same for each role.
        Ok(Indexer { sandbox: Some(config.sandbox.of_role("")), secrets: config.secret_variables(), online: Online::of(config), docs, ..Indexer::from_env(providers)? })
    }

    /// An error that names the fix if the graph program cannot serve the code index. Work that
    /// needs the index calls it first, so that it does not go on without one.
    pub fn require(&self) -> Result<()> {
        match program::problem(&self.tool, &program::check(&self.tool)) {
            Some(problem) => bail!(problem),
            None => Ok(()),
        }
    }

    /// Run one tool of the graph program and give its answer as data. A tool that reads a graph
    /// is asked for JSON: its other forms are text for people, which changes between versions.
    pub async fn graph(&self, name: &str, mut input: Value) -> Result<Value> {
        if session::READ_TOOLS.contains(&name) {
            match &mut input {
                Value::Object(fields) => drop(fields.insert("format".into(), json!("json"))),
                Value::Null => input = json!({"format": "json"}),
                Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => bail!("the input of the graph tool {name} is no JSON object"),
            }
        }
        let answer = self.run(name, input).await?;
        match answer.structured {
            Some(content) => Ok(content),
            None => serde_json::from_str(answer.text()).context("the graph tool gave an unknown answer"),
        }
    }

    pub async fn graph_tools(&self) -> Vec<Value> {
        self.graph.tools(&self.tool).await
    }

    pub async fn graph_text(&self, name: &str, input: Value) -> Result<String> {
        let text = self.run(name, input).await?.text().to_string();
        Self::shown(name, text).await
    }

    /// The text of an answer as an agent reads it: a snippet gets the comment above its definition.
    async fn shown(name: &str, text: String) -> Result<String> {
        if name != "get_code_snippet" {
            return Ok(text);
        }
        Ok(tokio::task::spawn_blocking(move || comments::added(text)).await?)
    }

    async fn run(&self, name: &str, input: Value) -> Result<ToolAnswer> {
        // A job that builds a graph runs in the daemon of the graph program, which has a memory limit, so
        // that a job that does not fit fails alone.
        let building = name == "index_repository";
        // The daemon check takes a file lock and can wait some seconds, so it leaves the runtime.
        let daemon = if building {
            let (tool, state) = (self.tool.clone(), self.layout().state());
            tokio::task::spawn_blocking(move || memory::ensure_daemon(&tool, &state)).await?
        } else {
            memory::Daemon::Unlimited
        };
        if let Some(refusal) = memory::refusal(&daemon) {
            return Err(memory::Refused(refusal).into());
        }
        if let Some(answer) = self.graph.call(&self.tool, name, &input).await {
            let answer = ToolAnswer::of(marked::cut(answer));
            if answer.refused() {
                bail!("the graph tool refused {name}: {}", answer.text());
            }
            return Ok(answer);
        }
        let stops_before = memory::stops(&daemon);
        let what = Named::deserialize(&input).unwrap_or_default().repo_path.0.unwrap_or_else(|| name.to_string());
        let mut child = tokio::process::Command::new(&self.tool)
            .args(["cli", "--json", name])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("cannot run {}. Install codebase-memory-mcp or set SCRATCHCREW_GRAPH_BIN.", self.tool.display()))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(input.to_string().as_bytes()).await?;
        }
        let output = tokio::time::timeout(Duration::from_secs(1800), child.wait_with_output()).await.context("the graph tool took longer than 30 minutes")??;
        if let Some(stopped) = memory::stopped(stops_before, memory::stops(&daemon), &what) {
            bail!("{stopped}");
        }
        let answer: Value = serde_json::from_slice(&output.stdout).with_context(|| {
            let said = child_text::last_lines(&child_text::plain(&output.stderr), 1);
            format!("the graph tool gave no answer for {name}: {}", if said.is_empty() { "no message" } else { said.as_str() })
        })?;
        let answer = ToolAnswer::of(marked::cut(answer));
        if answer.refused() {
            bail!("the graph tool refused {name}: {}", answer.text());
        }
        Ok(answer)
    }

    pub fn layout(&self) -> cache::Layout {
        cache::Layout::new(&self.cache)
    }

    async fn projects(&self) -> Result<HashSet<String>> {
        Ok(self.all_projects(false).await?.into_iter().map(|p| p.name).collect())
    }

    pub(crate) async fn all_projects(&self, sizes: bool) -> Result<Vec<Listed>> {
        let mut all: Vec<Listed> = Vec::new();
        loop {
            let input = if sizes { json!({"limit": PROJECT_PAGE, "offset": all.len(), "detail": "stats"}) } else { json!({"limit": PROJECT_PAGE, "offset": all.len()}) };
            let page: ProjectPage = serde_json::from_value(self.graph("list_projects", input).await?).context("the graph program listed its projects in an unknown form")?;
            // A program that ignores the offset gives the same page again: the list ends there.
            let before = all.len();
            for project in page.projects {
                if !all.iter().any(|known: &Listed| known.name == project.name) {
                    all.push(project);
                }
            }
            if !page.has_more || all.len() == before {
                return Ok(all);
            }
        }
    }

    async fn index_folder(&self, folder: &Path, name: Option<&str>) -> Result<String> {
        let input = match name {
            Some(name) => json!({"repo_path": folder, "mode": "full", "name": name}),
            None => json!({"repo_path": folder, "mode": "full"}),
        };
        // The graph program needs many GB for a large folder, such as a standard library. Several of them
        // at once can fill the memory, also from several scratchcrew processes, so a large folder waits for a
        // free slot.
        let _slot = if is_large(folder) { Some(big_slot(&self.layout().state()).await?) } else { None };
        let answer = self.graph("index_repository", input).await?;
        let made = Made::deserialize(&answer).ok().and_then(|made| made.project.0);
        made.with_context(|| format!("indexing {} failed: {answer}", folder.display()))
    }

    /// The file of the catalog of a work tree.
    pub fn list_file(&self, tree: &Path) -> PathBuf {
        self.layout().catalog(tree)
    }

    /// The lock of the builds of one work tree, between processes too. Two builds at once would drop
    /// the libraries of each other or fail on a folder that the other just made.
    async fn hold_tree(&self, tree: &Path) -> Result<scratchcrew_base::flock::Held> {
        let lock = scratchcrew_base::flock::open(&self.layout().build_lock(tree))?;
        Ok(tokio::task::spawn_blocking(move || scratchcrew_base::flock::Held::wait(lock)).await??)
    }

    /// This indexer for one lookup. Several waits of it share one limit, because the tool call that waits has one.
    fn for_one_answer(&self) -> Arc<Self> {
        Arc::new(Indexer { answer_by: self.answer_within.map(|limit| tokio::time::Instant::now() + limit), ..self.clone() })
    }

    /// How long the caller can still wait. None: without a limit.
    fn time_left(&self) -> Option<std::time::Duration> {
        self.answer_by.map(|end| end.saturating_duration_since(tokio::time::Instant::now())).or(self.answer_within)
    }

    pub fn catalog(&self, tree: &Path) -> Option<Catalog> {
        read_json(&self.list_file(tree)).map(|c| self.with_related(c))
    }

    /// The graph projects that a worker of one repository may read: those of its work trees
    /// and of their libraries, and the public source repositories that `scratchcrew` indexed.
    /// `home` is the shared git folder of the repository, as [`git_home`] gives it.
    pub fn projects_of(&self, home: &Path) -> BTreeSet<String> {
        let mut projects = BTreeSet::new();
        for entry in std::fs::read_dir(self.layout().repos()).into_iter().flatten().flatten() {
            let Some(catalog) = read_json::<Catalog>(&entry.path()) else { continue };
            if git_home(&catalog.root).is_ok_and(|h| h == home) {
                let catalog = self.with_related(catalog);
                projects.extend(catalog.libraries.iter().chain(&catalog.related).filter_map(|e| e.project.clone()));
                projects.insert(catalog.project);
            }
        }
        // Only public addresses become a source project. See source::check.
        for entry in std::fs::read_dir(self.layout().src()).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(project) = name.strip_suffix(".done") {
                projects.insert(project.to_string());
            }
        }
        projects
    }

    /// The copies in the cache of the projects of `projects_of`, for the repositories whose shared git
    /// folder is in `own`. The graph tools name files in these copies, so the sandbox shows them.
    pub fn copies_for(&self, own: &[PathBuf]) -> Vec<PathBuf> {
        let own: Vec<PathBuf> = own.iter().filter_map(|p| p.canonicalize().ok()).collect();
        let mut homes = BTreeSet::new();
        for entry in std::fs::read_dir(self.layout().repos()).into_iter().flatten().flatten() {
            let Some(catalog) = read_json::<Catalog>(&entry.path()) else { continue };
            homes.extend(git_home(&catalog.root).ok().filter(|home| own.contains(home)));
        }
        let layout = self.layout();
        let mut copies = Vec::new();
        for project in homes.iter().flat_map(|home| self.projects_of(home)) {
            let folder = layout.copy(cache::Copy::Library, &project);
            let folder = if folder.is_dir() { folder } else { layout.copy(cache::Copy::Source, &project) };
            if folder.is_dir() && !copies.contains(&folder) {
                copies.push(folder);
            }
        }
        copies
    }

    /// Whether the providers may run the build tool in `folder`. For workers only in a work tree of a
    /// worker, which lies in the folder of the work trees of scratchcrew and which git knows as a linked work
    /// tree. The build writes the build folder, so a link that a worker left elsewhere could lead a
    /// write into a checkout of the user.
    fn may_build_in(&self, folder: &Path) -> bool {
        if !self.providers_for_workers {
            return true;
        }
        let Ok(real) = folder.canonicalize() else { return false };
        let in_worktrees = self.worktrees.as_ref().and_then(|w| w.canonicalize().ok()).is_some_and(|w| real.starts_with(w));
        let worker_tree = in_worktrees && scratchcrew_base::git::main_checkout(folder).is_ok_and(|main| main != real);
        if !worker_tree {
            eprintln!("note: the build tool runs for workers only in a work tree of a worker, so not in {}", folder.display());
        }
        worker_tree
    }

    pub async fn call<'a>(&self, provider: &Program, tree: &'a Path, build_in: Option<&'a Path>) -> Call<'a> {
        let named = if self.providers_for_workers { self.caches(tree).await } else { Vec::new() };
        // Only the provider that names an own cache of a room among its folders opens it.
        // A provider that gave no answer could open one, so it gets them all.
        let opens = |found: &Option<Vec<PathBuf>>| found.as_ref().is_none_or(|folders| folders.iter().any(|c| scratchcrew_sandbox::room::in_own_cache(c)));
        let own_caches = named.iter().any(|(name, found)| *name == provider.name() && opens(found));
        let caches = named.into_iter().flat_map(|(_, found)| found.unwrap_or_default()).collect();
        Call { caches, own_caches, ..self.plain_call(provider, tree, build_in) }
    }

    fn plain_call<'a>(&self, provider: &Program, tree: &'a Path, build_in: Option<&'a Path>) -> Call<'a> {
        let name = provider.name();
        let repository = format!("{:016x}", hash(shared_git_folder(tree).as_os_str().as_encoded_bytes()));
        let (state, cache) = (self.layout().state().join(&name).join(repository), self.layout().shared().join(&name));
        let for_workers = self.providers_for_workers.then_some(tree);
        Call {
            state,
            cache,
            build_in,
            at_once: self.builds_at_once,
            for_workers,
            root: self.cache.clone(),
            caches: Vec::new(),
            own_caches: false,
            secrets: self.secrets.clone(),
            allow_hosts: self.online.allow_hosts.clone(),
        }
    }

    /// The folders of packages that each provider names, asked once. For workers the call runs in their
    /// sandbox too, with no folder of packages shown yet.
    async fn caches(&self, tree: &Path) -> ProviderCaches {
        let ask = || async {
            let mut caches = Vec::new();
            for program in self.providers.find() {
                let call = self.plain_call(&program, tree, None);
                match provider::caches(&program, &call).await {
                    Ok(found) => caches.push((program.name(), Some(found))),
                    Err(e) => {
                        tracing::debug!("provider {} names no folders of packages: {e:#}", program.name());
                        caches.push((program.name(), None));
                    }
                }
            }
            caches
        };
        self.caches.get_or_init(ask).await.clone()
    }

    /// All libraries of a repository, as the providers see them. The second list holds
    /// the providers that failed. One that failed with the build tool is asked again without it, so its
    /// libraries can be in the first list too.
    pub async fn libraries(&self, tree: &Path, build_in: Option<&Path>) -> (Vec<Library>, Vec<String>) {
        let build_in = build_in.filter(|folder| self.may_build_in(folder));
        let (mut all, mut problems) = (Vec::new(), Vec::new());
        for program in self.providers.find() {
            let mut listed = provider::list(&program, tree, &self.call(&program, tree, build_in).await).await;
            if let Err(e) = &listed {
                problems.push(format!("provider {}: {e:#}", program.name()));
                // The build tool can be what failed, for example because of a download. What the computer
                // has already is still a list.
                if build_in.is_some() {
                    listed = provider::list(&program, tree, &self.call(&program, tree, None).await).await;
                }
            }
            // The first failure is the cause, so a second one says nothing new.
            all.extend(listed.unwrap_or_default());
        }
        // Two parts of a repository can name the same library.
        all.sort_by_key(|l| (l.project(), !l.direct, l.missing.is_some()));
        all.dedup_by_key(|l| l.project());
        (all, problems)
    }

    async fn index_library(&self, tree: &Path, library: &Library, known: &Known, again: bool, reach: &copy::Reach) -> Result<String> {
        let name = library.project();
        let layout = self.layout();
        let folder = layout.copy(cache::Copy::Library, &name);
        // Two workers can start at the same time.
        let lock = scratchcrew_base::flock::open(&layout.lock(cache::Copy::Library, &name))?;
        let lock = tokio::task::spawn_blocking(move || scratchcrew_base::flock::Held::wait(lock)).await??;
        let done = layout.done(cache::Copy::Library, &name);
        let stamp = copy::stamp(library);
        let same = std::fs::read_to_string(&done).is_ok_and(|text| text == stamp);
        if !again && same && known.has(self, &name).await? {
            return Ok(name);
        }
        scratchcrew_base::shared_files::remove_mark(&done)?;
        let made = layout.made(&name);
        let mut from = library.clone();
        if let Some(key) = &library.fetch {
            #[expect(clippy::let_underscore_must_use, reason = "the folder is usually not there, and create_dir_all below fails if it cannot be used")]
            let _ = std::fs::remove_dir_all(&made);
            std::fs::create_dir_all(&made)?;
            let provider = library.provider.as_ref().with_context(|| format!("no provider reported {}", library.name))?;
            provider::fetch(provider, key, &made, &self.call(provider, tree, None).await).await?;
            from.source = Some(made.clone());
        }
        let target = folder.clone();
        // The sources that the provider fetched lie in the folder of the copies, which no worker sees.
        let reach = if library.fetch.is_some() { reach.with(&made) } else { reach.clone() };
        let files = tokio::task::spawn_blocking(move || copy(&from, &target, &reach)).await??;
        #[expect(clippy::let_underscore_must_use, reason = "a fetched folder that stays is removed before the next fetch")]
        let _ = std::fs::remove_dir_all(&made);
        if files == 0 {
            return Err(brought::NoSources.into());
        }
        let project = self.index_folder(&folder, Some(&name)).await?;
        std::fs::write(&done, stamp)?;
        drop(lock);
        Ok(project)
    }

    async fn forget_removed(&self) {
        let Ok(entries) = std::fs::read_dir(self.layout().repos()) else { return };
        for entry in entries.flatten() {
            let Some(old) = read_json::<Catalog>(&entry.path()) else { continue };
            if !old.root.exists() {
                // A work tree that read the graph of the checkout owns no project.
                if old.lender.is_none()
                    && let Err(e) = self.graph("delete_project", json!({"project": old.project})).await
                {
                    tracing::debug!("cannot remove {}: {e:#}", old.project);
                }
                #[expect(clippy::let_underscore_must_use, reason = "a note that stays is read again by the next run of this function")]
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    pub fn artifacts(&self, tree: &Path, words: &[String]) -> Result<String> {
        let catalog = self.catalog(tree).context("this repository has no index yet. Run: scratchcrew index")?;
        Ok(matching(&catalog, words))
    }

    /// Run only the providers, and with them the build tool in `build_in`. They save what they find for
    /// the next build of the index. This is for the sandbox of a worker, where the graph program cannot
    /// start.
    pub async fn resolve(&self, tree: &Path, build_in: Option<&Path>) -> String {
        let (libraries, problems) = self.libraries(tree, build_in).await;
        let mut out = String::new();
        for problem in problems {
            out += &format!("Problem: {problem}\n");
        }
        for library in libraries.iter().filter(|l| l.direct || l.standard) {
            if let Some(why) = missing_note(library, scratchcrew_web::reach::for_child().is_some()) {
                out += &format!("Not found: {} {} ({why})\n", library.name, library.version);
            }
        }
        out + &format!("No graphs are made in this sandbox. Now call the code_index tool of the web server with this folder as repo: {}\n", tree.display())
    }

    /// Build or refresh the index of a repository and of the libraries that it names. `wanted` names
    /// more libraries, which are built again if they exist.
    pub async fn build(self: &Arc<Self>, tree: &Path, wanted: &[String], build_in: Option<&Path>) -> Result<Catalog> {
        self.build_from(tree, wanted, None, build_in).await
    }

    /// As `build`, with only the provider named `only` asked for a library from its registry.
    pub async fn build_from(self: &Arc<Self>, tree: &Path, wanted: &[String], only: Option<&str>, build_in: Option<&Path>) -> Result<Catalog> {
        let _alone = self.hold_tree(tree).await?;
        self.build_held(tree, Extra { names: wanted, only }, build_in).await
    }

    /// As `build_from`, for a caller that holds the build lock of the work tree.
    async fn build_held(self: &Arc<Self>, tree: &Path, wanted: Extra<'_>, build_in: Option<&Path>) -> Result<Catalog> {
        self.forget_removed().await;
        let graph = self.build_graph(tree).await?;
        self.finish(tree, takeover::Taken { graph, lent: Vec::new() }, wanted, build_in).await
    }

    /// The list of libraries of a work tree, built and written as its catalog with what it took over.
    async fn finish(self: &Arc<Self>, tree: &Path, taken: takeover::Taken, wanted: Extra<'_>, build_in: Option<&Path>) -> Result<Catalog> {
        let build_in = build_in.filter(|folder| self.may_build_in(folder));
        let takeover::Taken { graph, lent } = taken;
        let build_files = self.list_key(tree).await;
        let uses = self.uses(tree).await;
        let (mut libraries, problems) = self.libraries(tree, build_in).await;
        let made_from = MadeFrom::of(tree, &libraries, uses);
        let (managed, names) = (managed(&libraries), unlisted(&libraries));
        let (fetched, registry) = self.fetch_wanted(tree, &mut libraries, wanted.names, wanted.only, &managed).await?;
        let old = self.recorded(tree);
        let first_project = takeover::first_project(old.as_ref(), &graph);
        let old = old.map(|c| c.libraries).unwrap_or_default();
        let before: BTreeSet<String> = old.iter().filter_map(|e| e.project.clone()).collect();
        let known = Known::with(lent.iter().flatten().filter_map(|entry| entry.project.clone()).collect());
        let asks = Asks { wanted, fetched: &fetched, before: &before, known };
        let Indexed { entries, hits, here } = self.index_libraries(tree, libraries, asks).await?;
        let asked = asked::outcomes(wanted.names, &hits, &fetched, &entries, &here, registry);
        let mut entries = lent.into_iter().fold(entries, takeover::completed);
        // Libraries from a registry stay in the list until the build uses them.
        let now: BTreeSet<String> = entries.iter().filter_map(|e| e.project.clone()).collect();
        entries.extend(old.into_iter().filter(|e| e.resolved && e.project.as_ref().is_some_and(|p| !now.contains(p))));
        let fresh = self.fresh(tree, self.recorded(tree).map(|c| c.libraries).as_deref(), &entries);
        let catalog = Catalog {
            root: tree.to_path_buf(),
            project: graph.project,
            files: graph.files,
            lender: graph.lender,
            first_project,
            libraries: entries,
            problems,
            managed: managed.into_iter().collect(),
            names,
            build_files,
            made_from,
            rules: *provider::RULES,
            build_tool: build_in.is_some(),
            web_closed: scratchcrew_web::reach::for_child().is_some(),
            asked,
            fresh,
            ..Default::default()
        };
        write_json(&self.list_file(tree), &catalog)?;
        let catalog = self.with_related(catalog);
        self.start_jobs(&catalog);
        // The job above has the direct libraries only.
        for (name, at) in wanted.names.iter().zip(&hits) {
            if !at.iter().any(|at| catalog.libraries.get(*at).is_some_and(|e| e.direct)) {
                self.start_asked(tree, name);
            }
        }
        Ok(catalog)
    }

    /// Index the libraries of a build that count: the direct and the standard ones, those that the last
    /// index had, and those that `wanted` names. The job in the background adds more.
    async fn index_libraries(self: &Arc<Self>, tree: &Path, libraries: Vec<Library>, asks: Asks<'_>) -> Result<Indexed> {
        let fetched_any: BTreeSet<&String> = asks.fetched.iter().flatten().collect();
        let libraries: Vec<Library> = libraries.into_iter().filter(Library::is_library).collect();
        let mut hits: Vec<Vec<usize>> = vec![Vec::new(); asks.wanted.names.len()];
        let mut jobs = Vec::new();
        for (at, library) in libraries.iter().enumerate() {
            let project = library.project();
            let mut asked = false;
            for ((name, fetched), hits) in asks.wanted.names.iter().zip(asks.fetched).zip(hits.iter_mut()) {
                if library.matches(name) || fetched.contains(&project) {
                    hits.push(at);
                    asked = true;
                }
            }
            if (asked || library.direct || library.standard || asks.before.contains(&project)) && entry_of(library).note.is_none() {
                // A library from a registry does not change, so a done copy stays.
                jobs.push(Job { at, library: library.clone(), again: asked && !fetched_any.contains(&project) });
            }
        }
        let mut entries: Vec<Entry> = libraries.iter().map(entry_of).collect();
        for (at, indexed) in self.index_each(tree, jobs, asks.known, |_, _| Ok(())).await? {
            if let Some(entry) = entries.get_mut(at) {
                related::note_result(entry, &indexed);
            }
        }
        let here = libraries.iter().map(|library| library.source.as_ref().is_some_and(|source| source.exists())).collect();
        Ok(Indexed { entries, hits, here })
    }

    /// Index these libraries in their order, several at once. `done` gets each result at once.
    async fn index_each(
        self: &Arc<Self>,
        tree: &Path,
        jobs: Vec<Job>,
        known: Known,
        done: impl Fn(&Library, &Result<String>) -> Result<()>,
    ) -> Result<Vec<(usize, Result<String>)>> {
        let (known, reach) = (Arc::new(known), Arc::new(self.reach_for(tree).await?));
        let mut running = tokio::task::JoinSet::new();
        let mut results = Vec::new();
        let mut jobs = jobs.into_iter();
        loop {
            for Job { at, library, again } in jobs.by_ref().take(AT_ONCE - running.len()) {
                let (me, known, tree, reach) = (self.clone(), known.clone(), tree.to_path_buf(), reach.clone());
                running.spawn(async move {
                    let indexed = me.index_library(&tree, &library, &known, again, &reach).await;
                    (at, library, indexed)
                });
            }
            let Some(finished) = running.join_next().await else { break };
            let (at, library, indexed) = finished?;
            done(&library, &indexed)?;
            results.push((at, indexed));
        }
        results.sort_by_key(|(at, _)| *at);
        Ok(results)
    }

    /// The library projects of `now` that are new. With an earlier list of the same work tree, these
    /// are the projects that it did not have. A new work tree, such as that of a worker, has no earlier
    /// list, so these are the projects that the repository first had after its last commit. A worker
    /// then learns of the libraries of a change to a build file, also when it is staged and not
    /// committed.
    fn fresh(&self, tree: &Path, before: Option<&[Entry]>, now: &[Entry]) -> Vec<String> {
        let projects: Vec<&String> = now.iter().filter(|e| !e.standard).filter_map(|e| e.project.as_ref()).collect();
        let Ok(home) = git_home(tree) else { return Vec::new() };
        let file = self.layout().state().join(format!("seen-{:016x}.json", hash(home.as_os_str().as_encoded_bytes())));
        let seen = (|| -> Result<std::collections::BTreeMap<String, u64>> {
            std::fs::create_dir_all(self.layout().state())?;
            let _lock = scratchcrew_base::flock::Held::wait(scratchcrew_base::flock::open(&file.with_extension("lock"))?)?;
            let mut seen: std::collections::BTreeMap<String, u64> = read_json(&file).unwrap_or_default();
            // The first index of a repository has no new libraries.
            let now_time = if seen.is_empty() { 0 } else { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs() };
            for project in &projects {
                seen.entry((*project).clone()).or_insert(now_time);
            }
            write_json(&file, &seen)?;
            Ok(seen)
        })();
        let mut fresh: Vec<String> = match (before, seen) {
            (Some(before), _) => {
                let old: BTreeSet<&String> = before.iter().filter_map(|e| e.project.as_ref()).collect();
                projects.into_iter().filter(|p| !old.contains(p)).cloned().collect()
            }
            (None, Ok(seen)) => match last_commit(&home) {
                // The same second counts, because a commit and the index can follow each other at once.
                Some(time) => projects.into_iter().filter(|p| seen.get(*p).is_some_and(|t| *t >= time)).cloned().collect(),
                None => Vec::new(),
            },
            (None, Err(e)) => {
                tracing::debug!("cannot read the libraries seen before: {e:#}");
                Vec::new()
            }
        };
        fresh.sort();
        fresh.dedup();
        fresh
    }

    pub(crate) async fn reach_for(&self, tree: &Path) -> Result<copy::Reach> {
        let caches: Vec<PathBuf> = self.caches(tree).await.into_iter().flat_map(|(_, found)| found.unwrap_or_default()).collect();
        let inputs = scratchcrew_sandbox::sandbox::Inputs::reader_of(&self.cache, tree, self.sandbox.as_ref(), copies_of)?;
        let view = scratchcrew_sandbox::sandbox::View::new(&inputs);
        let covered: Vec<PathBuf> = scratchcrew_sandbox::sandbox::COVERED.iter().map(PathBuf::from).collect();
        Ok(copy::Reach::workers(view, &self.cache, tree, &inputs.written(), &caches, &covered))
    }
}

fn last_commit(home: &Path) -> Option<u64> {
    let output = std::process::Command::new("git").arg("--git-dir").arg(home).args(["log", "-1", "--format=%ct", "HEAD"]).stderr(Stdio::null()).output().ok()?;
    String::from_utf8_lossy(&output.stdout).trim().parse().ok()
}

/// Why a library has no sources, with what brings them unless the way to the web is closed.
fn missing_note(library: &Library, web_closed: bool) -> Option<String> {
    let why = library.missing.as_ref()?;
    match (&library.download, web_closed) {
        (Some(download), false) => Some(format!("{}, {download}", why.trim_end_matches('.'))),
        _ => Some(why.clone()),
    }
}

fn entry_of(library: &Library) -> Entry {
    let note = match (missing_note(library, scratchcrew_web::reach::for_child().is_some()), &library.source, &library.fetch) {
        (Some(why), ..) => Some(why),
        (None, None, None) => Some("the provider names no sources".into()),
        _ => None,
    };
    Entry {
        ecosystem: library.ecosystem.clone(),
        name: library.name.clone(),
        version: library.version.clone(),
        direct: library.direct || library.standard,
        standard: library.standard,
        project: None,
        note,
        resolved: library.from_registry,
        // The state of the files is that of one work tree.
        of_tree: library.of_tree || !library.inputs.is_empty(),
        public: library.public,
        import: library.import.clone(),
        import_skip: library.import_skip,
        imports: library.imports.clone(),
        imports_of_names: library.imports_of_names.clone(),
        without_code: library.without_code,
        signatures: library.signatures,
        provider: library.provider.as_ref().map(Program::name).unwrap_or_default(),
        near: library.near.clone(),
        other_build: library.other_build.clone(),
    }
}

fn has_sources(library: &Library) -> bool {
    library.missing.is_none() && !library.signatures && (library.source.is_some() || library.fetch.is_some())
}

fn managed(libraries: &[Library]) -> BTreeSet<String> {
    libraries.iter().flat_map(|l| l.manages.iter().cloned()).collect()
}

/// The names that the list lacks. One entry without a proof is enough for a name that is not known to be public.
fn unlisted(libraries: &[Library]) -> BTreeMap<String, bool> {
    let mut names = BTreeMap::new();
    for (name, public) in libraries.iter().flat_map(|library| library.unlisted.iter().map(|name| (name, library.public))) {
        *names.entry(name.clone()).or_insert(true) &= public;
    }
    names
}

/// Short names come first, because they are the main ones.
fn matching(catalog: &Catalog, words: &[String]) -> String {
    const MOST: usize = 50;
    let words: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let used = catalog.libraries.iter().filter(|e| e.direct && !e.standard).map(|e| format!("{} {} (in the build)", e.name, e.version));
    let mut found: Vec<String> = catalog
        .managed
        .iter()
        .cloned()
        .chain(used)
        .filter(|line| {
            let line = line.to_lowercase();
            words.iter().all(|w| line.contains(w.as_str()))
        })
        .collect();
    found.sort_by(|a, b| (a.len(), a).cmp(&(b.len(), b)));
    if found.is_empty() {
        return format!("No library of this build or its platforms has all of these words. The platforms manage {} libraries. Try one word.\n", catalog.managed.len());
    }
    let more = found.len().saturating_sub(MOST);
    let mut out: String = found.into_iter().take(MOST).map(|line| line + "\n").collect();
    if more > 0 {
        out += &format!("{more} more. Add a word to make the list shorter.\n");
    }
    out
}

/// The text of an error as one short line. A long one loses its middle: an error starts with what failed
/// and ends with the cause.
pub fn short(text: &str) -> String {
    const MOST: usize = 200;
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let length = line.chars().count();
    if length <= MOST {
        return line;
    }
    let start: String = line.chars().take(MOST / 2).collect();
    let end: String = line.chars().skip(length - MOST / 2).collect();
    format!("{} ... {}", start.trim_end(), end.trim_start())
}

pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    scratchcrew_base::shared_files::write_whole(path, &serde_json::to_vec_pretty(value)?)
}

#[cfg(test)]
mod tests;
