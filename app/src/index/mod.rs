//! The code index: code graphs of a repository and of the libraries that it uses.
//!
//! [codebase-memory-mcp](https://github.com/DeusData/codebase-memory-mcp) builds and answers the
//! graphs. Providers, one for each language, say which libraries a repository uses and where their
//! sources are. `scratchcrew` gives the graph tool a clean copy of each library and keeps a list of the
//! project names for the agents. It knows no language.

mod answer;
mod bring;
pub mod cache;
mod catalog;
pub mod clean;
mod comments;
pub(crate) mod copy;
pub mod gaps;
pub mod hand_first;
mod later;
pub mod links;
pub mod lookup;
pub mod memory;
pub mod notes;
pub mod program;
pub mod provider;
pub mod related;
pub mod session;
pub mod source;

use answer::{Made, Named, ToolAnswer};
pub use catalog::{Catalog, Entry};
use copy::{ALWAYS_OUT, copy_within};
pub use copy::{big_slot, copy, is_large};

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use provider::{Call, Library, Program, Providers};

const MOST_BYTES: u64 = 4 * 1024 * 1024;
const AT_ONCE: usize = 3;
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

/// The answer for each wanted name after the notes: its projects, the ones from its package
/// registry first, or why it is not indexed.
fn answers(mut asked: Vec<String>, wanted: &[String], hits: &[Vec<usize>], fetched: &[BTreeSet<String>], entries: &[Entry]) -> Vec<String> {
    for ((name, found), got) in wanted.iter().zip(hits).zip(fetched) {
        let found: Vec<&Entry> = found.iter().filter_map(|at| entries.get(*at)).collect();
        // What came from the registry replaces signatures and missing libraries.
        let better = found.iter().any(|e| e.project.as_ref().is_some_and(|p| got.contains(p)));
        let ready: Vec<String> = found
            .iter()
            .filter_map(|e| e.project.as_ref().filter(|p| !better || got.contains(*p)))
            .map(|p| if got.contains(p) { format!("{p} (from its package registry)") } else { p.clone() })
            .collect();
        let said = if ready.is_empty() {
            found.iter().map(|e| format!("{} {} is not indexed: {}", e.name, e.version, e.note.as_deref().unwrap_or("unknown reason"))).collect()
        } else {
            ready
        };
        asked.push(format!("Library \"{name}\": {}", said.join(", ")));
    }
    asked
}

/// A stable number for some bytes (FNV-1a).
pub fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3))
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
    /// The scratchcrew program that indexes the related libraries in the background. None: no
    /// job starts.
    pub background: Option<PathBuf>,
    /// How long a lookup waits for the index of a source folder before it answers. None: wait until the
    /// index is done. The index goes on after an answer only in a process that keeps running, such as
    /// `scratchcrew serve`.
    pub answer_within: Option<std::time::Duration>,
    pub graph: std::sync::Arc<session::Pool>,
    /// The sandbox settings of scratchcrew.toml, which the reach of the copies adds to those of the
    /// process (`copy::Reach`). None without a config.
    pub sandbox: Option<crate::sandbox::Settings>,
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
    /// What the documentation index may reach.
    pub online: crate::docs::Online,
}

impl Indexer {
    pub fn from_env(providers: Providers) -> Result<Indexer> {
        let home = crate::config::home()?;
        let cache = crate::config::cache_dir()?;
        let tool = program::locate(&home);
        // Only the real program, never a test program that links this library.
        let background = crate::procs::own_program().ok().filter(|p| p.file_name().is_some_and(|n| n == "scratchcrew") && (related::most() > 0 || crate::docs::most() > 0));
        // In the sandbox the providers are in it already. The runner says so, not a variable of the
        // room, which processes outside the sandbox get too.
        let providers_for_workers = std::env::var_os(crate::sandbox_run::IN_SANDBOX).is_none();
        let worktrees = crate::git::worktrees_folder().ok();
        Ok(Indexer {
            tool,
            cache,
            providers,
            background,
            answer_within: None,
            graph: Default::default(),
            providers_for_workers,
            sandbox: None,
            worktrees,
            caches: Default::default(),
            secrets: Vec::new(),
            online: Default::default(),
        })
    }

    pub fn of(config: &crate::config::Config) -> Result<Indexer> {
        // The lists of the sandbox are the same for each role.
        Ok(Indexer {
            sandbox: Some(config.sandbox.settings("")),
            secrets: config.secret_variables(),
            online: crate::docs::Online::of(config),
            ..Indexer::from_env(config.providers()?)?
        })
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
            let answer = ToolAnswer::of(answer);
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
            let errors = String::from_utf8_lossy(&output.stderr);
            format!("the graph tool gave no answer for {name}: {}", errors.lines().last().unwrap_or("no message"))
        })?;
        let answer = ToolAnswer::of(answer);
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
    pub(crate) fn list_file(&self, tree: &Path) -> PathBuf {
        self.layout().repos().join(format!("{:016x}.json", hash(tree.as_os_str().as_encoded_bytes())))
    }

    /// The lock of the builds of one work tree, between processes too. Two builds at once would drop
    /// the libraries of each other or fail on a folder that the other just made.
    async fn hold_tree(&self, tree: &Path) -> Result<crate::flock::Held> {
        let name = format!("build-{:016x}.lock", hash(tree.as_os_str().as_encoded_bytes()));
        let lock = crate::flock::open(&self.layout().state().join(name))?;
        Ok(tokio::task::spawn_blocking(move || crate::flock::Held::wait(lock)).await??)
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
        let worker_tree = in_worktrees && crate::git::main_checkout(folder).is_ok_and(|main| main != real);
        if !worker_tree {
            eprintln!("note: the build tool runs for workers only in a work tree of a worker, so not in {}", folder.display());
        }
        worker_tree
    }

    pub(crate) async fn call<'a>(&self, provider: &Program, tree: &'a Path, build_in: Option<&'a Path>) -> Call<'a> {
        let named = if self.providers_for_workers { self.caches(tree).await } else { Vec::new() };
        // Only the provider that names an own cache of a room among its folders opens it.
        // A provider that gave no answer could open one, so it gets them all.
        let opens = |found: &Option<Vec<PathBuf>>| found.as_ref().is_none_or(|folders| folders.iter().any(|c| crate::room::in_own_cache(c)));
        let own_caches = named.iter().any(|(name, found)| *name == provider.name() && opens(found));
        let caches = named.into_iter().flat_map(|(_, found)| found.unwrap_or_default()).collect();
        Call { caches, own_caches, ..self.plain_call(provider, tree, build_in) }
    }

    fn plain_call<'a>(&self, provider: &Program, tree: &'a Path, build_in: Option<&'a Path>) -> Call<'a> {
        let name = provider.name();
        let repository = format!("{:016x}", hash(shared_git_folder(tree).as_os_str().as_encoded_bytes()));
        let (state, cache) = (self.layout().state().join(&name).join(repository), self.layout().shared().join(&name));
        let for_workers = self.providers_for_workers.then_some(tree);
        Call { state, cache, build_in, for_workers, root: self.cache.clone(), caches: Vec::new(), own_caches: false, secrets: self.secrets.clone() }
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
    /// the providers that failed.
    pub async fn libraries(&self, tree: &Path, build_in: Option<&Path>) -> (Vec<Library>, Vec<String>) {
        let build_in = build_in.filter(|folder| self.may_build_in(folder));
        let (mut all, mut problems) = (Vec::new(), Vec::new());
        for program in self.providers.find() {
            match provider::list(&program, tree, &self.call(&program, tree, build_in).await).await {
                Ok(found) => all.extend(found),
                Err(e) => problems.push(format!("provider {}: {e:#}", program.name())),
            }
        }
        // Two parts of a repository can name the same library.
        all.sort_by_key(|l| (l.project(), !l.direct, l.missing.is_some()));
        all.dedup_by_key(|l| l.project());
        (all, problems)
    }

    async fn index_library(&self, tree: &Path, library: &Library, known: &HashSet<String>, again: bool, reach: &copy::Reach) -> Result<String> {
        let name = library.project();
        let layout = self.layout();
        let folder = layout.copy(cache::Copy::Library, &name);
        // Two workers can start at the same time.
        let lock = crate::flock::open(&layout.lock(cache::Copy::Library, &name))?;
        let lock = tokio::task::spawn_blocking(move || crate::flock::Held::wait(lock)).await??;
        let done = layout.done(cache::Copy::Library, &name);
        let stamp = stamp(library);
        let same = std::fs::read_to_string(&done).is_ok_and(|text| text == stamp);
        if !again && same && (known.contains(&name) || self.projects().await?.contains(&name)) {
            return Ok(name);
        }
        crate::shared_files::remove_mark(&done)?;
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
            bail!("no source files");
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
                if let Err(e) = self.graph("delete_project", json!({"project": old.project})).await {
                    tracing::debug!("cannot remove {}: {e:#}", old.project);
                }
                #[expect(clippy::let_underscore_must_use, reason = "a note that stays is read again by the next run of this function")]
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// Where the names are defined, in the repository and in its libraries. Only types and annotations
    /// count, because only they need an import. A name in small letters is a function or a common word
    /// such as "get", and the answer would list many places that do not help.
    pub async fn find(self: &Arc<Self>, tree: &Path, names: &[String]) -> Result<String> {
        let catalog = self.catalog(tree).context("this repository has no index yet. Run: scratchcrew index")?;
        // The worker changed files since the last build of the index.
        if let Err(e) = self.index_folder(tree, None).await {
            tracing::debug!("cannot index {} again: {e:#}", tree.display());
        }
        let mut scopes = lookup::scopes(std::slice::from_ref(&catalog));
        let mut others: Option<Vec<Library>> = None;
        let mut out = String::new();
        for name in &type_names(names) {
            let mut lines = self.search(&scopes, name).await;
            if lines.is_empty() {
                let (new, _) = self.index_holders(tree, &scopes, name, &mut others).await;
                lines = self.search(&new, name).await;
                scopes.extend(new);
            }
            if !lines.is_empty() {
                out += &format!("Code index: \"{name}\" is defined here, the direct libraries first. Import it as shown.\n");
                out += &lines.iter().take(4).map(String::as_str).collect::<String>();
            } else {
                out += &format!("Code index: no project of the index defines a type \"{name}\". The name is wrong, or the library that has it is not indexed.\n");
            }
        }
        if out.contains("no project of the index defines") && !catalog.managed.is_empty() {
            out += "Code index: to find a library that the build does not have yet, run: scratchcrew artifacts WORD\n";
        }
        Ok(out)
    }

    async fn search(self: &Arc<Self>, scopes: &[lookup::Scope], name: &str) -> Vec<String> {
        let mut lines = Vec::new();
        for (at, found) in self.rows_of(scopes, &format!("^{name}$")).await {
            let Some(scope) = scopes.get(at) else { continue };
            let rows = found.into_iter().filter(|r| r.name == name && lookup::is_type(&r.kind));
            lines.extend(rows.take(2).map(|row| lookup::describe(scope, &row)));
        }
        lines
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
            if let Some(why) = missing_note(library, crate::reach::for_child().is_some()) {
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
        self.forget_removed().await;
        let project = self.index_folder(tree, None).await?;
        let (mut libraries, problems) = self.libraries(tree, build_in).await;
        let managed = managed(&libraries);
        let (fetched, notes) = self.fetch_wanted(tree, &mut libraries, wanted, only, &managed).await?;
        let old = self.catalog(tree).map(|c| c.libraries).unwrap_or_default();
        let before: BTreeSet<String> = old.iter().filter_map(|e| e.project.clone()).collect();
        let (mut entries, hits) = self.index_libraries(tree, libraries, wanted, &fetched, &before).await?;
        let asked = answers(notes, wanted, &hits, &fetched, &entries);
        // Libraries from a registry stay in the list until the build uses them.
        let now: BTreeSet<String> = entries.iter().filter_map(|e| e.project.clone()).collect();
        entries.extend(old.into_iter().filter(|e| e.resolved && e.project.as_ref().is_some_and(|p| !now.contains(p))));
        let fresh = self.fresh(tree, self.catalog(tree).map(|c| c.libraries).as_deref(), &entries);
        let catalog = Catalog { root: tree.to_path_buf(), project, libraries: entries, problems, managed: managed.into_iter().collect(), asked, fresh, ..Default::default() };
        write_json(&self.list_file(tree), &catalog)?;
        let catalog = self.with_related(catalog);
        self.start_related(&catalog);
        self.start_docs(&catalog);
        // The job above has the direct libraries only.
        for (name, at) in wanted.iter().zip(&hits) {
            if !at.iter().any(|at| catalog.libraries.get(*at).is_some_and(|e| e.direct)) {
                self.start_asked(tree, name);
            }
        }
        Ok(catalog)
    }

    /// Index the libraries of a build that count, several at once: the direct and the standard ones,
    /// those that the last index had, and those that `wanted` names. Gives the entry of each library,
    /// and for each wanted name the places of its libraries.
    async fn index_libraries(
        self: &Arc<Self>,
        tree: &Path,
        libraries: Vec<Library>,
        wanted: &[String],
        fetched: &[BTreeSet<String>],
        before: &BTreeSet<String>,
    ) -> Result<(Vec<Entry>, Vec<Vec<usize>>)> {
        let fetched_any: BTreeSet<&String> = fetched.iter().flatten().collect();
        let known = Arc::new(self.projects().await?);
        let reach = Arc::new(self.reach_for(tree).await?);
        let limit = Arc::new(tokio::sync::Semaphore::new(AT_ONCE));
        let mut running = tokio::task::JoinSet::new();
        let mut entries = Vec::new();
        let mut hits: Vec<Vec<usize>> = vec![Vec::new(); wanted.len()];
        let libraries: Vec<Library> = libraries.into_iter().filter(|l| l.manages.is_empty()).collect();
        for (at, library) in libraries.into_iter().enumerate() {
            let project = library.project();
            let from_registry = fetched_any.contains(&project);
            let mut asked = false;
            for ((name, fetched), hits) in wanted.iter().zip(fetched.iter()).zip(hits.iter_mut()) {
                if library.matches(name) || fetched.contains(&project) {
                    hits.push(at);
                    asked = true;
                }
            }
            let take = asked || library.direct || library.standard || before.contains(&project);
            let entry = entry_of(&library);
            if take && entry.note.is_none() {
                let (me, known, limit, tree, reach) = (self.clone(), known.clone(), limit.clone(), tree.to_path_buf(), reach.clone());
                // A library from a registry does not change, so a done copy stays.
                let again = asked && !from_registry;
                running.spawn(async move {
                    let _turn = limit.acquire().await;
                    (at, me.index_library(&tree, &library, &known, again, &reach).await)
                });
            }
            entries.push(entry);
        }
        while let Some(finished) = running.join_next().await {
            let (at, result) = finished?;
            let Some(entry) = entries.get_mut(at) else { continue };
            match result {
                Ok(project) => entry.project = Some(project),
                Err(e) => entry.note = Some(short(&format!("{e:#}"))),
            }
        }
        Ok((entries, hits))
    }

    /// A library that the build does not use, or has without its sources, can come from its
    /// package registry: the projects that came for each wanted name, and the notes on names whose
    /// registry gave nothing better. A name that nothing knows is an error.
    async fn fetch_wanted(
        &self,
        tree: &Path,
        libraries: &mut Vec<Library>,
        wanted: &[String],
        only: Option<&str>,
        managed: &BTreeSet<String>,
    ) -> Result<(Vec<BTreeSet<String>>, Vec<String>)> {
        let mut fetched: Vec<BTreeSet<String>> = vec![BTreeSet::new(); wanted.len()];
        let mut notes = Vec::new();
        for (name, fetched) in wanted.iter().zip(&mut fetched) {
            let listed = libraries.iter().filter(|l| l.manages.is_empty() && l.matches(name)).count();
            if libraries.iter().any(|l| l.manages.is_empty() && l.matches(name) && has_sources(l)) {
                continue;
            }
            match self.ask_registries(tree, libraries, name, only).await {
                Ok(found) => {
                    for library in found {
                        fetched.insert(library.project());
                        if !libraries.iter().any(|l| l.project() == library.project()) {
                            libraries.push(library);
                        }
                    }
                }
                Err(e) if listed > 0 => notes.push(format!("Library \"{name}\": its package registry gave nothing better: {}", short(&format!("{e:#}")))),
                Err(e) => bail!("no package registry gives the library \"{name}\": {e:#}. The repository does not use it either.\n{}", absent(managed, name)),
            }
        }
        Ok((fetched, notes))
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
            let _lock = crate::flock::Held::wait(crate::flock::open(&file.with_extension("lock"))?)?;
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
        let inputs = crate::sandbox::Inputs::reader_of(&self.cache, tree, self.sandbox.as_ref())?;
        let view = crate::sandbox::View::new(&inputs);
        let covered: Vec<PathBuf> = crate::sandbox::COVERED.iter().map(PathBuf::from).collect();
        Ok(copy::Reach::workers(view, &self.cache, tree, &inputs.written(), &caches, &covered))
    }

    pub async fn build_file_patterns(&self, tree: &Path) -> Vec<String> {
        let mut patterns = Vec::new();
        for program in self.providers.find() {
            // The call prints fixed patterns and opens no folder of packages, so it asks for none.
            match provider::build_files(&program, &self.plain_call(&program, tree, None)).await {
                Ok(found) => patterns.extend(found),
                Err(e) => tracing::debug!("provider {} names no build files: {e:#}", program.name()),
            }
        }
        patterns.sort();
        patterns.dedup();
        patterns
    }

    /// Build the index of `tree` again if one of the changed `files` is a build file, so
    /// that the next workers find the libraries of the change. The build tool runs in `tree`
    /// unless `SCRATCHCREW_BUILD=0`. Gives None if no build file changed or if `SCRATCHCREW_INDEX=0`, and the
    /// error of [`Self::require`] if the graph program cannot build it.
    pub async fn after_change(self: &Arc<Self>, tree: &Path, patterns: &[String], files: &[String]) -> Option<Result<Catalog>> {
        if !files.iter().any(|f| provider::is_build_file(patterns, f)) {
            return None;
        }
        self.rebuild(tree).await
    }

    pub async fn rebuild(self: &Arc<Self>, tree: &Path) -> Option<Result<Catalog>> {
        if !enabled() {
            return None;
        }
        if let Err(missing) = self.require() {
            return Some(Err(missing));
        }
        let build_in = build_allowed().then_some(tree);
        Some(self.build(tree, &[], build_in).await)
    }

    /// The providers of the languages of a repository, or all for one without libraries.
    pub(crate) fn providers_for(&self, libraries: &[Library]) -> Vec<Program> {
        let all = self.providers.find();
        let used: Vec<Program> = all.iter().filter(|p| libraries.iter().any(|l| l.provider.as_ref() == Some(*p))).cloned().collect();
        if used.is_empty() { all } else { used }
    }

    /// Ask the providers to get one library from its package registry. `wanted` is a
    /// name, or a name and a version with a space between them. The provider `only` answers if
    /// the caller names one, else the providers of the languages of this repository, and if it
    /// has none, all providers.
    async fn ask_registries(&self, tree: &Path, libraries: &[Library], wanted: &str, only: Option<&str>) -> Result<Vec<Library>> {
        let mut words = wanted.split_whitespace();
        let (name, version) = (words.next().unwrap_or_default(), words.next());
        if name.is_empty() || words.next().is_some() {
            bail!("give one library name, and its version after a space if you want one");
        }
        let asked = match only {
            Some(only) => self.providers.find().into_iter().filter(|p| p.name() == only).collect(),
            None => self.providers_for(libraries),
        };
        if asked.is_empty() {
            bail!("no provider is named {}", only.unwrap_or_default());
        }
        let (mut found, mut failed) = (Vec::new(), Vec::new());
        for program in &asked {
            let who = program.name();
            match provider::resolve(program, tree, name, version, &self.call(program, tree, None).await).await {
                Ok(got) => found.extend(got.into_iter().map(|mut l| {
                    l.from_registry = true;
                    l
                })),
                Err(e) => failed.push(format!("provider {who}: {e:#}")),
            }
        }
        if !found.is_empty() {
            return Ok(found);
        }
        if failed.is_empty() {
            let names: Vec<String> = asked.iter().map(Program::name).collect();
            bail!("the providers {} know no library of this name. Give the name in the form of its package registry, such as group:artifact for Java.", names.join(", "));
        }
        bail!("{}", failed.join(". "))
    }
}

/// The names that `find` looks up: the last part of a qualified name such as Serilog.Log or
/// serde::Deserialize, as a compiler or an agent writes it, and only names of types.
fn type_names(names: &[String]) -> Vec<String> {
    let valid = |n: &String| !n.is_empty() && n.chars().all(|c| c.is_alphanumeric() || c == '_') && !n.starts_with(char::is_lowercase);
    names.iter().filter_map(|n| lookup::plain_name(n)).filter(valid).collect()
}

fn last_commit(home: &Path) -> Option<u64> {
    let output = std::process::Command::new("git").arg("--git-dir").arg(home).args(["log", "-1", "--format=%ct", "HEAD"]).stderr(Stdio::null()).output().ok()?;
    String::from_utf8_lossy(&output.stdout).trim().parse().ok()
}

/// Why a library has no sources, with what brings them unless the way to the web is closed.
fn missing_note(library: &Library, web_closed: bool) -> Option<String> {
    let why = library.missing.as_ref()?;
    match (&library.download, web_closed) {
        (Some(download), false) => Some(format!("{why}, {download}")),
        _ => Some(why.clone()),
    }
}

fn entry_of(library: &Library) -> Entry {
    let note = match (missing_note(library, crate::reach::for_child().is_some()), &library.source, &library.fetch) {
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
        import: library.import.clone(),
        import_skip: library.import_skip,
        near: library.near.clone(),
    }
}

fn has_sources(library: &Library) -> bool {
    library.missing.is_none() && !library.signatures && (library.source.is_some() || library.fetch.is_some())
}

fn managed(libraries: &[Library]) -> BTreeSet<String> {
    libraries.iter().flat_map(|l| l.manages.iter().cloned()).collect()
}

fn absent(managed: &BTreeSet<String>, name: &str) -> String {
    let named = managed.iter().find(|line| {
        let mut parts = line.split(':');
        let (group, artifact) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
        artifact == name || format!("{group}:{artifact}") == name
    });
    match named {
        Some(full) => format!("A platform of the build manages it as {full}. The index covers it after the build file names it."),
        None if managed.is_empty() => "Use a name from its lock file or build file.".into(),
        None => "Use a name from its lock file or build file. To find the name of a library that the build could use, run: scratchcrew artifacts WORD".into(),
    }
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

pub(crate) fn short(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(200) {
        Some((cut, _)) => format!("{}...", line.get(..cut).unwrap_or(&line)),
        None => line,
    }
}

/// Changes when the sources of a library change.
fn stamp(library: &Library) -> String {
    let about = library.source.as_ref().and_then(|s| s.metadata().ok()).map(|m| (m.len(), m.modified().ok()));
    format!("{:?} {:?} {:?} {:?} {about:?}", library.source, library.fetch, library.parts, (&library.include, &library.exclude))
}

pub(crate) fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

pub(crate) fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    crate::shared_files::write_whole(path, &serde_json::to_vec_pretty(value)?)
}

#[cfg(test)]
mod tests;
