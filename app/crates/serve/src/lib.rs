//! The MCP server that agents talk to.
//!
//! This crate owns the server of `scratchcrew serve`: which tools a worker gets by its token and
//! its role, and the call of each tool. It joins the web tools, the code index and the docs, and
//! decides nothing that belongs to one of them. The web cache gives it the rule of the source
//! downloads. Its one user is the command `scratchcrew serve`.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]
#![deny(unreachable_pub)]

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::{StatusCode, header, request::Parts};
use axum::middleware::{self, Next};
use axum::response::Response;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation, JsonObject, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
    Tool,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use scratchcrew_base::guard::Guard;
use scratchcrew_base::scope::{self, Caller};
use scratchcrew_config::config::Config;
use scratchcrew_index::index::{self, Indexer};
use scratchcrew_web::browser::{self, Pool};
use scratchcrew_web::fetch::{self, Fetcher, Outcome, Page, Unread};
use scratchcrew_web::reach::{self, Reach};
use scratchcrew_web::search::{self, Query, Search};

pub struct App {
    token: String,
    search: Search,
    fetcher: Fetcher,
    index: Arc<Indexer>,
    pub pool: Pool,
    worker_dir: std::path::PathBuf,
    /// What the calls of web_fetch found out about the way to the web.
    pub web: Arc<Reach>,
}

impl App {
    pub fn new(config: &Config, token: String) -> anyhow::Result<Arc<App>> {
        App::with_index(config, token, scratchcrew_setup::index(config)?)
    }

    pub fn with_index(config: &Config, token: String, index: Indexer) -> anyhow::Result<Arc<App>> {
        let guard = Arc::new(Guard::new(&config.allow_hosts));
        Ok(Arc::new(App {
            token,
            search: Search::new(&config.searxng_url, Duration::from_millis(config.search_min_interval_ms))?,
            fetcher: Fetcher::new(guard.clone())?,
            pool: Pool::new(config, guard),
            worker_dir: config.worker_dir.clone(),
            web: Arc::default(),
            index: Arc::new(Indexer { answer_within: Some(std::time::Duration::from_secs(index::source::FILL_SECONDS)), ..index }),
        }))
    }

    async fn page(&self, url: &str) -> Result<Arc<Page>, Unread> {
        self.fetcher
            .cache
            .try_get_with(url.to_string(), async {
                match self.fetcher.read(url).await? {
                    Outcome::Page(page) => Ok(Arc::new(page)),
                    Outcome::NeedsBrowser { reason, reach } => match self.pool.read_page(url).await {
                        Ok(page) => Ok(Arc::new(page)),
                        Err(e) => Err(Unread { text: format!("{reason}, and the browser did not help: {e}"), reach: Some(reach) }),
                    },
                }
            })
            .await
            .map_err(|e: Arc<Unread>| e.as_ref().clone())
    }

    /// A page from the cache, or over the web while the way to the web is not closed. Each call that
    /// goes out counts for the way, by the site of its address.
    async fn read_page(&self, url: &str) -> Result<Arc<Page>, String> {
        if let Some(page) = self.fetcher.cache.get(url).await {
            return Ok(page);
        }
        let site = reach::site(url);
        if let Some(closed) = self.web.refuses(site.as_deref()) {
            return Err(self.closed_text(|texts| texts.web_closed("web_fetch", &closed)));
        }
        let read = self.page(url).await;
        let outcome = match &read {
            Ok(_) => Some(reach::Outcome::Reached),
            Err(unread) => unread.reach,
        };
        if let Some(outcome) = outcome {
            self.web.record_address(url, outcome);
        }
        read.map_err(|unread| unread.text)
    }

    fn closed_text(&self, text: impl Fn(&reach::Texts) -> String) -> String {
        reach::Texts::load(&self.worker_dir).map_or_else(|e| format!("{e:#}"), |texts| text(&texts))
    }

    /// The answer of code_index in place of a call that would go over the closed way to the web.
    fn index_over_closed_web(&self, arguments: &JsonObject) -> Option<String> {
        let source = arguments.get("source").and_then(Value::as_str).filter(|s| !s.trim().is_empty())?;
        let closed = self.web.refuses(reach::site(source.trim()).as_deref())?;
        Some(self.closed_text(|texts| texts.web_closed("code_index", &closed)))
    }

    /// The answer of a browser tool in place of a call that would open an address over the closed way to the web.
    fn browse_over_closed_web(&self, tool: &str, arguments: &JsonObject) -> Option<String> {
        let url = arguments.get("url").and_then(Value::as_str)?;
        let closed = self.web.refuses(reach::site(url.trim()).as_deref())?;
        Some(self.closed_text(|texts| texts.web_closed(tool, &closed)))
    }

    /// Asks the last address that failed once more when the time of a closed way runs out, so that
    /// its state stays true without a call of a worker. The address is one that a worker asked for.
    async fn recheck_web(&self) {
        if let Some(url) = self.web.take_recheck() {
            self.learn_way(&url).await;
        }
    }

    /// Asks a web address once over HTTP after another program failed on it, such as git for the
    /// source of code_index, whose failure names no typed cause. The answer counts for the way to the
    /// web as a call of web_fetch. It is one request for each failed call, and none on success.
    async fn learn_way(&self, address: &str) {
        let outcome = match self.fetcher.read(address).await {
            Ok(Outcome::Page(_)) => Some(reach::Outcome::Reached),
            Ok(Outcome::NeedsBrowser { reach, .. }) => Some(reach),
            Err(unread) => unread.reach,
        };
        if let Some(outcome) = outcome {
            self.web.record_address(address, outcome);
        }
    }

    /// The tools that are closed now, for the page `/reach`.
    fn reach(&self) -> reach::Report {
        reach::Report { web: self.web.refuses(None), search: self.search.reach.refuses(None) }
    }

    async fn web_fetch(&self, arguments: JsonObject) -> Result<String, String> {
        #[derive(Deserialize)]
        struct Input {
            url: String,
            #[serde(default)]
            start: usize,
            max_chars: Option<usize>,
            find: Option<String>,
        }
        let input: Input = parse(&self.worker_dir, arguments)?;
        // A worker that guesses the paths of source files gets errors, so the note goes on an error too.
        // The note names code_index, so none goes out while scratchcrew refuses index jobs.
        let hint = scratchcrew_webcache::source_fetch::classify(&input.url)
            .filter(|_| !index::memory::refuses_jobs(&self.index.tool))
            .map_or(String::new(), |fetch| format!("\n\n{}", fetch.hint()));
        let page = self.read_page(&input.url).await.map_err(|e| format!("{e}{hint}"))?;
        let max = input.max_chars.unwrap_or(12_000).clamp(500, 40_000);
        let (piece, next) = match input.find.as_deref().map(str::trim).filter(|w| !w.is_empty()) {
            Some(word) => (fetch::find(&page.text, word, max), None),
            None => fetch::part(&page.text, input.start, max),
        };
        let body = format!("URL: {}\nTitle: {}\n\n{piece}", page.url, page.title);
        let more = next.map_or(String::new(), |n| format!("\nMore text follows. Call web_fetch again with start={n}."));
        Ok(format!("Read with: {}\n{}{more}{hint}", page.via, browser::marked(&body)))
    }

    /// The list of code graphs of a repository, or a new build of them. A worker gets only
    /// the work trees of its own repository.
    async fn code(&self, caller: &Caller, build: bool, arguments: JsonObject) -> Result<String, String> {
        #[derive(Deserialize)]
        struct Input {
            repo: Option<std::path::PathBuf>,
            library: Option<String>,
            source: Option<String>,
            path: Option<String>,
            #[serde(default)]
            upgrade: bool,
        }
        let input: Input = parse(&self.worker_dir, arguments)?;
        let source = input.source.filter(|s| !s.trim().is_empty());
        if let (true, Some(source)) = (build, &source) {
            if input.library.is_some() {
                return Err("give library or source, not both".into());
            }
            // The repository of the caller records the source, so that its lookup searches one ref.
            let home = match (caller, input.repo.as_deref().filter(|r| r.is_absolute())) {
                (Caller::Repo(home), _) => Some(home.clone()),
                (Caller::Owner, Some(repo)) => index::work_tree(repo).and_then(|t| index::git_home(&t)).ok(),
                (Caller::Owner, None) => None,
            };
            return self.index.index_source_for(home.as_deref(), source, input.path.as_deref(), input.upgrade).await.map_err(|e| self.failed(caller, e));
        }
        let note = |part: &str, text: &str| scratchcrew_base::prompts::note(&self.worker_dir, part, text).unwrap_or_else(|e| format!("{e:#}"));
        let allowed = match caller {
            Caller::Repo(home) => self.index.projects_of(home),
            Caller::Owner => Default::default(),
        };
        let wrong = |error: &str| repo_error(error, input.repo.as_deref(), &allowed, note);
        let Some(repo) = input.repo.as_ref().filter(|r| r.is_absolute()) else { return Err(wrong("")) };
        let tree = index::work_tree(repo).map_err(|e| wrong(&format!("{e:#}")))?;
        if let Caller::Repo(home) = caller
            && index::git_home(&tree).ok().as_ref() != Some(home)
        {
            return Err(format!("{} is not a work tree of the repository of this worker", tree.display()));
        }
        if !build {
            return match self.index.catalog(&tree) {
                Some(catalog) => Ok(catalog.text()),
                None => Err("this repository has no index yet. Call code_index.".into()),
            };
        }
        // No build folder: a call of an agent never runs the files of a repository.
        let wanted: Vec<String> = input.library.into_iter().collect();
        self.index.build(&tree, &wanted, None).await.map(|c| c.text()).map_err(|e| self.failed(caller, e))
    }

    /// The short lookup tools: one call of the graph program each, with few inputs. A worker
    /// gets only the projects of its repository, of its libraries and of public sources.
    async fn lookup(&self, caller: &Caller, work: Option<&std::path::Path>, name: &str, arguments: JsonObject) -> Result<String, String> {
        #[derive(Deserialize)]
        struct Input {
            project: String,
            #[serde(alias = "symbol", alias = "function", alias = "text")]
            name: String,
        }
        let Input { project, name: wanted } = parse(&self.worker_dir, arguments)?;
        if let Caller::Repo(home) = caller {
            let note = |part: &str, text: &str| scratchcrew_base::prompts::note(&self.worker_dir, part, text).unwrap_or_else(|e| format!("{e:#}"));
            if let Some(refused) = other_project(&project, &self.index.projects_of(home), note) {
                return Err(refused);
            }
        }
        // A plain name finds itself inside longer names, in any case. A regular expression
        // stays as it is.
        let pattern = match index::lookup::plain_name(&wanted) {
            Some(plain) if !wanted.contains(['^', '$', '|', '(', '[', '*', '+', '?', '{', '\\']) => index::lookup::any_case(&plain),
            _ => wanted.clone(),
        };
        let (tool, input) = match name {
            "code_find" => ("search_graph", json!({"project": project, "name_pattern": pattern, "limit": 20, "fields": ["signature", "return_type"]})),
            "code_show" => ("get_code_snippet", json!({"project": project, "qualified_name": wanted})),
            "code_callers" => ("trace_path", json!({"project": project, "function_name": wanted})),
            _ => ("search_code", json!({"project": project, "pattern": wanted, "limit": 10})),
        };
        let mut text = self.index.graph_text_in(work, tool, input).await.map_err(|e| self.failed(caller, e))?;
        if let Some((cut, _)) = text.char_indices().nth(MOST_LOOKUP) {
            text.truncate(cut);
            text.push_str("\n(cut here, ask for less)");
        }
        if name == "code_find" && found_nothing(tool, &text) {
            text.push_str(&format!("\nNothing in {}. code_lookup searches all projects of the repository at once.", code(&project)));
        }
        Ok(self.with_gaps(&[&project], tool, &wanted, text).await)
    }

    /// A tool of the graph program. A worker names one project of its repository, of its
    /// libraries or of public sources in each call, because the graph program knows every
    /// project of this computer.
    async fn graph(&self, caller: &Caller, work: Option<&std::path::Path>, name: &str, arguments: JsonObject) -> Result<String, String> {
        let argument = |key: &str| arguments.get(key).and_then(Value::as_str).map(String::from);
        let (project, traced) = (argument("project").unwrap_or_default(), argument("function_name").unwrap_or_default());
        let Caller::Repo(home) = caller else {
            let text = self.index.graph_text_in(work, name, Value::Object(arguments)).await.map_err(|e| format!("{e:#}"))?;
            return Ok(self.with_gaps(&[&project], name, &traced, text).await);
        };
        let note = |part: &str, text: &str| scratchcrew_base::prompts::note(&self.worker_dir, part, text).unwrap_or_else(|e| format!("{e:#}"));
        if let Some(answer) = graph_rule(name, &arguments, &self.index.projects_of(home), note) {
            return answer;
        }
        let asked = asked_name(&arguments);
        let text = match self.index.graph_text_in(work, name, Value::Object(arguments)).await {
            Ok(text) => without_other_projects(&text),
            Err(e) => return Err(without_other_projects(&self.failed(caller, e))),
        };
        if !found_nothing(name, &text) {
            return Ok(self.with_gaps(&[&project], name, &traced, text).await);
        }
        let Some(asked) = asked else { return Ok(text) };
        let catalogs = self.index.lookup_catalogs(None, home);
        match self.index.lookup(&catalogs, Some(home), &asked).await {
            Ok(found) if found_any(&found) => {
                let found: Vec<&str> = found.lines().take(7).collect();
                Ok(format!("{text}\n\n{}", note("graph-nothing", &found.join("\n"))))
            }
            _ => Ok(text),
        }
    }

    async fn code_lookup(&self, caller: &Caller, arguments: JsonObject) -> Result<String, String> {
        #[derive(Deserialize)]
        struct Input {
            #[serde(alias = "symbol", alias = "text", alias = "query")]
            name: String,
            repo: Option<std::path::PathBuf>,
        }
        let input: Input = parse(&self.worker_dir, arguments)?;
        let (tree, home) = repository(caller, input.repo)?;
        let found = self.index.lookup_in(tree.as_deref(), &home, &input.name).await.map_err(|e| self.failed(caller, e))?;
        let projects = self.index.projects_of(&home);
        let projects: Vec<&str> = projects.iter().map(String::as_str).collect();
        Ok(self.with_gaps(&projects, "search_graph", &input.name, found).await)
    }

    /// The answer of a graph tool, with a note if it depends on a file that the graph holds only in
    /// part. The graph program says so itself only where it shows the source of such a file.
    async fn with_gaps(&self, projects: &[&str], tool: &str, name: &str, text: String) -> String {
        let callers_of = match tool {
            "search_graph" | "search_code" => None,
            "trace_path" => Some(name),
            _ => return text,
        };
        let note = match self.index.gap_note(projects, callers_of, &text).await {
            Some(index::gaps::Note::Files(lines)) => scratchcrew_base::prompts::note(&self.worker_dir, "graph-gaps", &lines),
            Some(index::gaps::Note::Unlisted(count)) => scratchcrew_base::prompts::note(&self.worker_dir, "graph-gaps-unlisted", &count.to_string()),
            None => return text,
        };
        match note {
            Ok(note) => format!("{text}\n\n{note}"),
            Err(e) => {
                eprintln!("scratchcrew: {e:#}");
                text
            }
        }
    }

    async fn docs_search(&self, caller: &Caller, code: Option<&str>, arguments: JsonObject) -> Result<String, String> {
        #[derive(Deserialize)]
        struct Input {
            #[serde(alias = "query", alias = "text")]
            question: Option<String>,
            library: Option<String>,
            section: Option<String>,
            repo: Option<std::path::PathBuf>,
        }
        let input: Input = parse(&self.worker_dir, arguments)?;
        // The pages are public, so one section needs no check of the repository.
        if let Some(section) = input.section.filter(|s| !s.trim().is_empty()) {
            return scratchcrew_docs::Docs::of(self.index.clone()).docs_section(&section).await.map_err(|e| format!("{e:#}"));
        }
        let question = input.question.filter(|q| !q.trim().is_empty()).ok_or("give question: what you want to know, in plain words")?;
        let (tree, home) = repository(caller, input.repo)?;
        let catalogs = self.index.lookup_catalogs(tree.as_deref(), &home);
        let shown = if wanted_code(code).contains(&"manage") { scratchcrew_docs::SHOWN } else { scratchcrew_docs::SHOWN_FOR_A_TASK };
        scratchcrew_docs::Docs::of(self.index.clone()).search_docs(&catalogs, &home, &question, input.library.as_deref(), shown).await.map_err(|e| format!("{e:#}"))
    }

    /// The text of a failed tool call. A worker gets a note in place of a refused index job,
    /// because the refusal tells the person who runs scratchcrew what to change, and a worker cannot.
    fn failed(&self, caller: &Caller, error: anyhow::Error) -> String {
        failed_text(&self.worker_dir, caller, error)
    }

    async fn call(&self, owner: &str, caller: &Caller, (code, work): (Option<&str>, Option<&str>), name: &str, arguments: JsonObject) -> CallToolResult {
        // The work folder that the config of the worker names counts only as a work tree of its repository.
        let work = repository(caller, work.map(std::path::PathBuf::from)).ok().and_then(|(tree, _)| tree);
        let result = match name {
            "web_search" => match parse::<Query>(&self.worker_dir, arguments) {
                Ok(query) => match self.search.search(&query).await {
                    Ok(text) => Ok(success(browser::marked(&text))),
                    Err(search::Failure::Closed(closed)) => Err(self.closed_text(|texts| texts.search_closed(&closed))),
                    Err(search::Failure::Failed(text)) => Err(text),
                },
                Err(e) => Err(e),
            },
            "web_fetch" => self.web_fetch(arguments).await.map(success),
            "code_index" => match self.index_over_closed_web(&arguments) {
                Some(text) => Err(text),
                None => {
                    let source = arguments.get("source").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from);
                    let indexed = self.code(caller, true, arguments).await;
                    if let (Err(_), Some(source)) = (&indexed, source) {
                        self.learn_way(&source).await;
                    }
                    indexed.map(success)
                }
            },
            "code_libraries" => self.code(caller, false, arguments).await.map(success),
            "code_find" | "code_show" | "code_callers" | "code_search" => self.lookup(caller, work.as_deref(), name, arguments).await.map(success),
            "code_lookup" => self.code_lookup(caller, arguments).await.map(success),
            "docs_search" => self.docs_search(caller, code, arguments).await.map(success),
            _ if GRAPH_TOOLS.contains(&name) => self.graph(caller, work.as_deref(), name, arguments).await.map(success),
            _ => match self.browse_over_closed_web(name, &arguments) {
                Some(text) => Err(text),
                None => self.pool.agent_call(owner, name, arguments).await,
            },
        };
        result.unwrap_or_else(|e| CallToolResult::error(vec![ContentBlock::text(e)]))
    }
}

fn failed_text(worker_dir: &std::path::Path, caller: &Caller, error: anyhow::Error) -> String {
    let refused = error.chain().any(|e| e.downcast_ref::<index::memory::Refused>().is_some());
    let building = error.chain().find_map(|e| e.downcast_ref::<index::takeover::Building>());
    if let (Some(building), Caller::Repo(_)) = (building, caller) {
        return scratchcrew_base::prompts::note(worker_dir, "graph-building", &building.folder.display().to_string()).unwrap_or_else(|e| format!("{e:#}"));
    }
    if !refused || matches!(caller, Caller::Owner) {
        return format!("{error:#}");
    }
    tracing::warn!("{error:#}");
    scratchcrew_base::prompts::note(worker_dir, "index-refused", "").unwrap_or_else(|e| format!("{e:#}"))
}

/// The error of code_libraries or code_index for a repo that is no folder of a git repository. A
/// worker that names a project of the code graph there, or the folder of one, wants to search that
/// project, so it gets the tools that take it. `error` says what failed, or is empty for a repo that
/// is missing or no full path.
fn repo_error(error: &str, repo: Option<&std::path::Path>, allowed: &std::collections::BTreeSet<String>, note: impl Fn(&str, &str) -> String) -> String {
    match repo.and_then(std::path::Path::file_name).and_then(|name| name.to_str()).filter(|name| allowed.contains(*name)) {
        Some(project) => note("code-repo-project", project),
        None if error.is_empty() => note("code-repo", ""),
        None => format!("{error}. {}", note("code-repo", "")),
    }
}

/// The tools of the graph program that a worker with the full code tools gets through scratchcrew. They
/// only read graphs. The ones that read a folder of the computer, such as `detect_changes`, stay
/// out, because scratchcrew runs them outside the sandbox of the worker.
const GRAPH_TOOLS: [&str; 9] =
    ["search_graph", "query_graph", "trace_path", "get_code_snippet", "get_graph_schema", "get_architecture", "search_code", "list_projects", "index_status"];

/// The answer of scratchcrew in place of the graph program, or None if the call may run: a worker gets
/// the list of its own projects, and a call must name one of them. `note` gives a part of the notes.
fn graph_rule(name: &str, arguments: &JsonObject, allowed: &std::collections::BTreeSet<String>, note: impl Fn(&str, &str) -> String) -> Option<Result<String, String>> {
    if name == "list_projects" {
        return Some(Ok(note("graph-projects", &listed(allowed))));
    }
    let project = arguments.get("project").and_then(Value::as_str).unwrap_or_default();
    if project.is_empty() {
        return Some(Err(format!("{} {}", note("graph-no-project", ""), nearest(allowed, "", &note))));
    }
    other_project(project, allowed, note).map(Err)
}

/// The refusal of a project that is not one of the task, for the graph tools and the short lookup
/// tools alike. None for a project of the task.
fn other_project(project: &str, allowed: &std::collections::BTreeSet<String>, note: impl Fn(&str, &str) -> String) -> Option<String> {
    (!allowed.contains(project)).then(|| format!("{} {}", note("graph-other-project", project), nearest(allowed, project, &note)))
}

/// The most bytes of the names of projects in a refusal. A task with many work trees and
/// libraries has a list of many kilobytes, and the harness would cut a refusal that long.
const LISTED_BYTES: usize = 1500;

/// The projects of the task for a refusal: all of them if they fit into [`LISTED_BYTES`], or else
/// those nearest to the asked project, and the number of the others. A shared word counts by how
/// rare it is among the projects, so the name of a library outweighs a host or a prefix.
fn nearest(allowed: &std::collections::BTreeSet<String>, asked: &str, note: &impl Fn(&str, &str) -> String) -> String {
    let all = listed(allowed);
    if all.len() <= LISTED_BYTES {
        return note("graph-projects", &all);
    }
    let words = |name: &str| name.split(['-', '_', '/']).filter(|w| !w.is_empty()).map(str::to_string).collect::<std::collections::BTreeSet<_>>();
    let asked = words(asked);
    let named: Vec<(std::collections::BTreeSet<String>, &String)> = allowed.iter().map(|p| (words(p), p)).collect();
    let mut users: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    for word in named.iter().flat_map(|(words, _)| words.intersection(&asked)) {
        *users.entry(word.as_str()).or_default() += 1;
    }
    let weight = |words: &std::collections::BTreeSet<String>| words.intersection(&asked).filter_map(|w| users.get(w.as_str())).map(|count| 1.0 / *count as f64).sum::<f64>();
    let mut ranked: Vec<(f64, &String)> = named.iter().map(|(words, p)| (weight(words), *p)).collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut shown = Vec::new();
    let mut bytes = 0;
    for (_, project) in ranked {
        let marked = code(project);
        if bytes + marked.len() + 2 > LISTED_BYTES {
            break;
        }
        bytes += marked.len() + 2;
        shown.push(marked);
    }
    note("graph-projects-some", &format!("{}, and {}", shown.join(", "), allowed.len() - shown.len()))
}

fn listed(allowed: &std::collections::BTreeSet<String>) -> String {
    if allowed.is_empty() { "none yet".to_string() } else { allowed.iter().map(|p| code(p)).collect::<Vec<_>>().join(", ") }
}

/// A project name in code marks. Names often end in a version, such as `lib-x-3.46.1.3`, and a
/// model copies the period of a sentence that ends with a bare name into the next call.
fn code(project: &str) -> String {
    format!("`{project}`")
}

/// The answer of the graph program without its list of all projects of this computer, which it
/// gives when it does not know a project.
fn without_other_projects(text: &str) -> String {
    if !text.contains("available_projects") {
        return text.to_string();
    }
    let (before, json) = text.split_at(text.find('{').unwrap_or(0));
    match serde_json::from_str::<Value>(json) {
        Ok(Value::Object(mut answer)) => {
            answer.remove("available_projects");
            answer.remove("count");
            format!("{before}{}", Value::Object(answer))
        }
        _ => "The graph program does not know this project. It may not be indexed yet.".to_string(),
    }
}

/// The counts in the JSON answer of a search of the graph program. The program owns the format, so
/// each field may be missing.
#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct Found {
    total: Value,
    total_results: Value,
    files: Value,
}

/// True if a search of the graph program found nothing. An agent picks the form of the answer:
/// JSON, or the text form, which has a line such as "total: 0".
fn found_nothing(name: &str, text: &str) -> bool {
    let answer: Found = serde_json::from_str(text).unwrap_or_default();
    let zero = |count: &Value, key: &str| *count == json!(0) || text.lines().any(|line| line.trim() == format!("{key}: 0"));
    match name {
        "search_graph" => zero(&answer.total, "total"),
        "search_code" => zero(&answer.total_results, "total_results") || answer.files == json!([]),
        _ => false,
    }
}

fn found_any(lookup: &str) -> bool {
    lookup.starts_with("Code lookup") && (lookup.contains(" definition in ") || lookup.contains(" definitions in "))
}

/// The name that a search of the graph program asked for, without the marks of a regular
/// expression, such as `Foo` in `(?i).*Foo.*`.
fn asked_name(arguments: &JsonObject) -> Option<String> {
    let raw = ["name_pattern", "query", "pattern", "qualified_name"].iter().find_map(|k| arguments.get(*k)?.as_str())?;
    let mut text = raw.replace("(?i)", " ");
    for mark in ["\\b", "\\w", "\\s", "\\d", "\\W", "\\S", "\\D"] {
        text = text.replace(mark, " ");
    }
    let text: String = text.chars().map(|c| if "\\^$.*+?()[]{}|@#".contains(c) { ' ' } else { c }).collect();
    text.split_whitespace()
        .find(|w| w.len() >= 3 && w.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && w.chars().all(|c| c.is_alphanumeric() || "_.:".contains(c)))
        .map(str::to_string)
}

/// The work tree that a call names, if it names one, and the repository of the caller. A worker reaches
/// only its own repository.
fn repository(caller: &Caller, repo: Option<std::path::PathBuf>) -> Result<(Option<std::path::PathBuf>, std::path::PathBuf), String> {
    let tree = match repo.filter(|r| r.is_absolute()) {
        Some(repo) => Some(index::work_tree(&repo).map_err(|e| format!("{e:#}"))?),
        None => None,
    };
    let home = match (caller, &tree) {
        (Caller::Repo(home), _) => home.clone(),
        (Caller::Owner, Some(tree)) => index::git_home(tree).map_err(|e| format!("{e:#}"))?,
        (Caller::Owner, None) => return Err("give repo: the full path of a folder in the repository".into()),
    };
    if let Some(tree) = &tree
        && index::git_home(tree).ok().as_ref() != Some(&home)
    {
        return Err(format!("{} is not a work tree of the repository of this worker", tree.display()));
    }
    Ok((tree, home))
}

fn success(text: String) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(text)])
}

/// The arguments of a call as the input of its tool. A failure names what is wrong and the
/// parameters that the call gave, so that a model sees the name that it used in place of another.
fn parse<T: serde::de::DeserializeOwned>(worker_dir: &std::path::Path, arguments: JsonObject) -> Result<T, String> {
    let given: Vec<&String> = arguments.keys().collect();
    let given = serde_json::to_string(&given).unwrap_or_default();
    serde_json::from_value(Value::Object(arguments.clone())).map_err(|e| {
        let error = e.to_string();
        scratchcrew_base::prompts::Parts::load(worker_dir, "notes.md").map_or(error.clone(), |notes| notes.get("bad-arguments", &[("ERROR", &error), ("GIVEN", &given)]))
    })
}

fn tool(name: &'static str, description: &'static str, schema: Value) -> Tool {
    let schema = match schema {
        Value::Object(map) => map,
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => JsonObject::new(),
    };
    Tool::new(name, description, Arc::new(schema))
}

/// Longest answer of a short lookup tool, in characters.
const MOST_LOOKUP: usize = 8000;

fn lookup_tool(name: &'static str, description: &'static str, second: &'static str, what: &'static str) -> Tool {
    let mut properties = serde_json::Map::new();
    properties.insert("project".into(), json!({"type": "string"}));
    properties.insert(second.into(), json!({"type": "string", "description": what}));
    tool(name, description, json!({"type": "object", "required": ["project", second], "properties": properties}))
}

fn lookup_all_tool() -> Tool {
    tool(
        "code_lookup",
        "Find a class, function or annotation in all code graph projects of your repository at once: its libraries first, then the repository. Any case, and a part of the name is enough. Gives the project, the file and the import line.",
        json!({"type": "object", "required": ["name"], "properties": {
            "name": {"type": "string", "description": "a name such as QuarkusTest, without package"},
            "repo": {"type": "string", "description": "full path of a folder in the repository, to search its own project too"}
        }}),
    )
}

fn docs_tool() -> Tool {
    tool(
        "docs_search",
        "Search the official documentation of the languages and libraries of your repository, in their versions. Good for how something is done: guides, settings and examples. For the exact signature of a name, use code_lookup.",
        json!({"type": "object", "properties": {
            "question": {"type": "string", "description": "what you want to know, with the words that the documentation would use, such as: retry a failed payment request"},
            "library": {"type": "string", "description": "only the documentation of this library, language or tool, such as python or react. Add the version if the project uses several: react 18. One that the project does not use works too, such as postgresql, npm:zod, com.google.guava:guava or https://github.com/owner/repository@v1.2.3. Its first question can take two minutes"},
            "section": {"type": "string", "description": "the id of a section from an earlier answer, to read all of it. Then no question is needed."},
            "repo": {"type": "string", "description": "full path of a folder in the repository. A worker does not need it."}
        }}),
    )
}

fn short_tools() -> Vec<Tool> {
    vec![
        lookup_tool("code_find", "Find classes and functions in a code graph project, with signatures.", "name", "name or regular expression"),
        lookup_tool("code_show", "Show the source of one class or function.", "symbol", "full name from code_find"),
        lookup_tool("code_callers", "Show who calls a function and what it calls.", "function", "function name"),
        lookup_tool("code_search", "Find text in the files of a code graph project.", "text", "text to find"),
    ]
}

fn own_tools() -> Vec<Tool> {
    vec![
        tool(
            "web_search",
            "Search the web. Returns numbered results with title, address and a short text.",
            json!({"type": "object", "required": ["query"], "properties": {
                "query": {"type": "string"},
                "max_results": {"type": "integer", "description": "1 to 20, default 8"},
                "page": {"type": "integer"},
                "time_range": {"type": "string", "enum": ["day", "week", "month", "year"]},
                "language": {"type": "string", "description": "for example en or de"}
            }}),
        ),
        tool(
            "web_fetch",
            "Read one web page as Markdown. Uses a real browser by itself when the site needs one. If you look for one name on a long page, set find.",
            json!({"type": "object", "required": ["url"], "properties": {
                "url": {"type": "string", "description": "full address with http or https"},
                "start": {"type": "integer", "description": "character to start at, for long pages"},
                "find": {"type": "string", "description": "show only the places with this word or phrase, with their positions"},
                "max_chars": {"type": "integer", "description": "default 12000"}
            }}),
        ),
        tool(
            "code_libraries",
            "List the code graph projects of a repository and of its libraries.",
            json!({"type": "object", "required": ["repo"], "properties": {
                "repo": {"type": "string", "description": "full path of a folder in the repository"}
            }}),
        ),
        tool(
            "code_index",
            "Build the code graphs of a repository again. With library, also index that library or standard library. A library that the build does not use, or has only as signatures, comes from its package registry. With source, index a public source repository at a tag, branch or commit as its own project, for example a server or tool that is not a package.",
            json!({"type": "object", "properties": {
                "repo": {"type": "string", "description": "full path of a folder in the repository. Not needed with source."},
                "library": {"type": "string", "description": "name as in its registry, version optional: group:artifact[:version], an npm, PyPI, crate, Go module or NuGet name such as serde@1.0.200, or rust-std, jdk"},
                "source": {"type": "string", "description": "https address of a public git repository, ref optional: https://github.com/owner/repo@v1.2.3. Without a ref, the default branch."},
                "path": {"type": "string", "description": "with source: one folder of the repository, such as core/runtime. A large repository is indexed one folder at a time."},
                "upgrade": {"type": "boolean", "description": "with source: the repository moves to this ref for good, so code_lookup searches it in place of the ref that the repository used before. Without it, the first ref that the repository indexed stays the one that code_lookup searches."}
            }}),
        ),
    ]
}

/// The tools of `scratchcrew` itself for a client. The header `X-Scratchcrew-Code` picks the code tools:
/// "none", or a list of "manage", "basic" and "short". Without it, a client gets "manage".
fn tools_for(code: Option<&str>) -> Vec<Tool> {
    let wanted = wanted_code(code);
    let mut tools = own_tools();
    let builds = wanted.contains(&"manage") || wanted.contains(&"basic");
    if !builds {
        tools.retain(|t| !t.name.starts_with("code_"));
    }
    if wanted.contains(&"short") {
        tools.extend(short_tools());
    }
    if builds || wanted.contains(&"short") {
        tools.push(lookup_all_tool());
    }
    if builds {
        tools.push(docs_tool());
    }
    tools
}

fn wanted_code(code: Option<&str>) -> Vec<&str> {
    code.unwrap_or("manage").split(',').map(str::trim).collect()
}

/// The tools of the graph program that find and read code. The others list the graphs or query
/// their structure, which a worker with an exact task does not need.
/// True if the client gets this tool of the graph program.
fn wants_graph_tool(code: Option<&str>, tool: &str) -> bool {
    let wanted = wanted_code(code);
    wanted.contains(&"manage") || (wanted.contains(&"basic") && scratchcrew_index::index::is_basic_tool(tool))
}

/// The code tools that a client asks for, as [`tools_for`] reads them.
fn code_set(context: &RequestContext<RoleServer>) -> Option<&str> {
    context.extensions.get::<Parts>()?.headers.get("x-scratchcrew-code")?.to_str().ok()
}

fn owner(context: &RequestContext<RoleServer>) -> String {
    let headers = context.extensions.get::<Parts>().map(|p| &p.headers);
    ["x-scratchcrew-agent", "mcp-session-id"].iter().find_map(|name| headers?.get(*name)?.to_str().ok()).unwrap_or("shared").to_string()
}

#[derive(Clone)]
struct Handler(Arc<App>);

impl ServerHandler for Handler {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_server_info(Implementation::new("scratchcrew", env!("CARGO_PKG_VERSION"))).with_instructions(
            "Web tools and the code index. Use web_search to find pages and web_fetch to read them. \
                 Use the browser tools only to click or type on a page. \
                 Use code_libraries and code_index for the code graphs of a repository and its libraries.",
        )
    }

    async fn list_tools(&self, _request: Option<PaginatedRequestParams>, context: RequestContext<RoleServer>) -> Result<ListToolsResult, ErrorData> {
        let code = code_set(&context);
        let mut tools = tools_for(code);
        if GRAPH_TOOLS.iter().any(|tool| wants_graph_tool(code, tool)) {
            let graph = self.0.index.graph_tools().await;
            tools.extend(
                graph
                    .into_iter()
                    .filter(|t| t["name"].as_str().is_some_and(|n| GRAPH_TOOLS.contains(&n) && wants_graph_tool(code, n)))
                    .filter_map(|t| serde_json::from_value::<Tool>(t).ok()),
            );
        }
        match self.0.pool.tools().await {
            Ok(browser) => tools.extend(browser),
            Err(e) => tracing::warn!("browser tools are missing: {e}"),
        }
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(&self, request: CallToolRequestParams, context: RequestContext<RoleServer>) -> Result<CallToolResponse, ErrorData> {
        let owner = owner(&context);
        // The token check puts the caller there. Without it, the caller gets no code tools.
        let caller = context.extensions.get::<Parts>().and_then(|p| p.extensions.get::<Caller>()).cloned().unwrap_or_else(|| Caller::Repo(std::path::PathBuf::new()));
        let mut arguments = request.arguments.unwrap_or_default();
        let work = context.extensions.get::<Parts>().and_then(|p| p.headers.get("x-scratchcrew-work")?.to_str().ok());
        with_work_folder(&request.name, &mut arguments, &caller, work);
        Ok(self.0.call(&owner, &caller, (code_set(&context), work), &request.name, arguments).await.into())
    }
}

/// The tools of the code index of a repository take the work folder of a worker when a call
/// names no repo: the header X-Scratchcrew-Work, which scratchcrew writes into the config of each worker. The
/// tool checks it as any repo, so a worker still reaches only its own repository.
fn with_work_folder(tool: &str, arguments: &mut JsonObject, caller: &Caller, work: Option<&str>) {
    let named = arguments.get("repo").and_then(Value::as_str).is_some_and(|r| !r.trim().is_empty());
    if let (Caller::Repo(_), Some(work), false) = (caller, work, named)
        && ["code_index", "code_libraries", "code_lookup", "docs_search"].contains(&tool)
    {
        arguments.insert("repo".into(), Value::String(work.into()));
    }
}

async fn require_token(State(app): State<Arc<App>>, mut request: Request, next: Next) -> Result<Response, StatusCode> {
    let sent = request.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or_default();
    let caller = scope::caller(&app.token, sent).ok_or(StatusCode::UNAUTHORIZED)?;
    request.extensions_mut().insert(caller);
    Ok(next.run(request).await)
}

pub fn router(app: Arc<App>, cancel: CancellationToken) -> axum::Router {
    let mut sessions = LocalSessionManager::default();
    // An agent can think for a long time between two calls.
    sessions.session_config.keep_alive = Some(Duration::from_secs(8 * 3600));
    let handler = app.clone();
    let service = StreamableHttpService::new(move || Ok(Handler(handler.clone())), Arc::new(sessions), StreamableHttpServerConfig::default().with_cancellation_token(cancel));
    let reach =
        axum::Router::new().route(&format!("/{}", reach::PAGE), axum::routing::get(|State(app): State<Arc<App>>| async move { axum::Json(app.reach()) })).with_state(app.clone());
    axum::Router::new().nest_service("/mcp", service).merge(reach).layer(middleware::from_fn_with_state(app, require_token)).route("/health", axum::routing::get(|| async { "ok" }))
}

pub async fn serve(app: Arc<App>, listener: tokio::net::TcpListener, cancel: CancellationToken) -> anyhow::Result<()> {
    let sweeper = {
        let (app, cancel) = (app.clone(), cancel.clone());
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = cancel.cancelled() => break,
                    () = tokio::time::sleep(Duration::from_secs(30)) => {
                        app.pool.sweep().await;
                        app.recheck_web().await;
                    }
                }
            }
        })
    };
    let router = router(app.clone(), cancel.clone());
    axum::serve(listener, router).with_graceful_shutdown(cancel.cancelled_owned()).await?;
    sweeper.await?;
    app.pool.shutdown().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_search_is_found_in_the_json_and_in_the_text_form_of_the_answer() {
        // The JSON forms as the graph program gives them, with fields that this check does not read.
        assert!(found_nothing("search_graph", r#"{"total":0,"results":[],"has_more":false}"#));
        assert!(!found_nothing("search_graph", r#"{"total":2,"results":[{"name":"A"},{"name":"B"}],"has_more":false}"#));
        assert!(found_nothing("search_code", r#"{"total_results":0,"files":[]}"#) && found_nothing("search_code", r#"{"files":[]}"#));
        assert!(!found_nothing("search_code", r#"{"total_results":3,"files":[{"path":"a.rs"}]}"#));
        for odd in ["[]", "\"total: 1\"", "{\"total\":\"0\"}", "no json"] {
            assert!(!found_nothing("search_graph", odd), "{odd}");
        }
        assert!(!found_nothing("get_code_snippet", r#"{"total":0}"#), "another tool has no count to read");
    }
    use index::memory::Refused;

    #[test]
    fn a_call_whose_arguments_do_not_fit_hears_what_is_wrong_and_what_it_gave() {
        // A call of a code tool without its parameter name must say which parameters exist, not only "missing field".
        #[derive(Debug, serde::Deserialize)]
        #[expect(dead_code, reason = "the test only parses into the struct")]
        struct Input {
            project: String,
            #[serde(alias = "text")]
            name: String,
        }
        let worker_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker");
        let arguments = |value: Value| value.as_object().unwrap().clone();
        let missing = parse::<Input>(&worker_dir, arguments(json!({"project": "lib-a-1"}))).unwrap_err();
        assert!(missing.contains("missing field `name`") && missing.contains(r#"["project"]"#) && missing.contains("schema"), "{missing}");
        let wrong_type = parse::<Input>(&worker_dir, arguments(json!({"project": 3, "name": "A"}))).unwrap_err();
        assert!(wrong_type.contains("invalid type") && wrong_type.contains("project"), "{wrong_type}");
        let none = parse::<Input>(&worker_dir, JsonObject::new()).unwrap_err();
        assert!(none.contains("[]"), "a call without arguments: {none}");
        assert!(parse::<Input>(&worker_dir, arguments(json!({"project": "p", "text": "A"}))).is_ok(), "an alias fits");
    }

    #[test]
    fn a_repo_that_names_a_project_of_the_code_graph_gets_the_way_to_search_it() {
        let worker_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker");
        let note = |part: &str, text: &str| scratchcrew_base::prompts::note(&worker_dir, part, text).unwrap();
        let mine: std::collections::BTreeSet<String> = ["lib-maven-g.a-2.0.0".to_string(), "src-github.com-o-r-1.0".to_string(), "repo-a".to_string()].into();
        for (given, project) in [
            ("lib-maven-g.a-2.0.0", "lib-maven-g.a-2.0.0"),
            ("src-github.com-o-r-1.0", "src-github.com-o-r-1.0"),
            ("/home/a/.cache/scratchcrew/src/src-github.com-o-r-1.0", "src-github.com-o-r-1.0"),
            ("/home/a/.cache/scratchcrew/lib/lib-maven-g.a-2.0.0/", "lib-maven-g.a-2.0.0"),
        ] {
            let error = repo_error("no git repository", Some(std::path::Path::new(given)), &mine, note);
            assert!(error.contains(&format!("`{project}` is a project of the code graph")) && error.contains("mcp__web__search_graph"), "{given}: {error}");
        }
        // Another path keeps its error and learns what repo is.
        for given in [Some("relative/folder"), Some("/tmp/x"), None] {
            let error = repo_error("no git repository", given.map(std::path::Path::new), &mine, note);
            assert!(error.starts_with("no git repository. ") && error.contains("the full path of the folder of a git repository"), "{given:?}: {error}");
        }
        assert_eq!(repo_error("", None, &mine, note), note("code-repo", ""), "a missing repo gets the note alone");
    }

    #[test]
    fn a_worker_reads_only_the_graph_projects_of_its_task() {
        let worker_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker");
        let note = |part: &str, text: &str| scratchcrew_base::prompts::note(&worker_dir, part, text).unwrap();
        let mine: std::collections::BTreeSet<String> = ["lib-x".to_string(), "repo-a".to_string()].into();
        let args = |v: Value| v.as_object().cloned().unwrap();
        assert_eq!(graph_rule("list_projects", &args(json!({})), &mine, note).unwrap().unwrap(), "The projects of this task are: `lib-x`, `repo-a`.");
        assert!(graph_rule("search_graph", &args(json!({"project": "repo-a"})), &mine, note).is_none());
        let other = graph_rule("search_graph", &args(json!({"project": "other"})), &mine, note).unwrap().unwrap_err();
        let refused = "The project `other` does not belong to this task. If you have the tool mcp__web__code_index, you can add a library in any version, also one that the build does not use. Give this repository as repo and the name of the library as library, such as group:artifact:version or name@version. Then use the project that it names. The projects of this task are: `lib-x`, `repo-a`.";
        assert_eq!(other, refused);
        // The short lookup tools refuse with the same text.
        assert_eq!(other_project("other", &mine, note).unwrap(), refused);
        // A name that ends in a version stays apart from the period of its sentence.
        let versioned: std::collections::BTreeSet<String> = ["lib-x-3.46.1.3".to_string()].into();
        let asked = other_project("lib-y-2.0.1", &versioned, note).unwrap();
        assert!(asked.contains("`lib-y-2.0.1` does not belong") && asked.ends_with("are: `lib-x-3.46.1.3`."), "{asked}");
        assert!(other_project("lib-x", &mine, note).is_none());
        for project in [json!(null), json!(""), json!(7)] {
            let none = graph_rule("search_code", &args(json!({"project": project})), &mine, note).unwrap().unwrap_err();
            assert!(none.starts_with("Name the project in the argument project."), "{none}");
        }
        let empty = std::collections::BTreeSet::new();
        assert!(graph_rule("search_graph", &args(json!({"project": "repo-a"})), &empty, note).unwrap().is_err(), "no list, no project");
    }

    #[test]
    fn a_coder_gets_the_tools_that_find_and_read_code_and_no_tool_that_lists_graphs() {
        let offered = |code: &str| -> Vec<&str> { GRAPH_TOOLS.into_iter().filter(|tool| wants_graph_tool(Some(code), tool)).collect() };
        assert_eq!(offered("basic"), scratchcrew_index::index::BASIC_GRAPH_TOOLS);
        assert_eq!(offered("manage"), GRAPH_TOOLS);
        assert_eq!(offered("manage,short"), GRAPH_TOOLS);
        assert!(offered("short").is_empty() && offered("none").is_empty());
        let own = |code: &str| tools_for(Some(code)).iter().map(|tool| tool.name.to_string()).collect::<Vec<_>>();
        assert_eq!(own("basic"), own("manage"));
    }

    #[test]
    fn a_refusal_names_the_nearest_projects_of_a_long_list_within_its_budget() {
        let worker_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker");
        let note = |part: &str, text: &str| scratchcrew_base::prompts::note(&worker_dir, part, text).unwrap();
        let args = |v: Value| v.as_object().cloned().unwrap();
        let mut many: std::collections::BTreeSet<String> = (0..120).map(|n| format!("home-agent-.cache-scratchcrew-worktrees-coder-{n:06x}")).collect();
        many.extend((0..60).map(|n| format!("lib-jvm-io.example-library-{n}-1.0")));
        let near = "src-github.com-quarkusio-quarkus-3.40.2-extensions-smallrye-openapi";
        many.insert(near.to_string());
        let asked = "src-github.com-quarkusio-quarkus-4.0.2-extensions-smallrye-openapi";
        let other = other_project(asked, &many, note).unwrap();
        let none = graph_rule("search_code", &args(json!({})), &many, note).unwrap().unwrap_err();
        let unknown = other_project("zzz", &many, note).unwrap();
        for refusal in [&other, &none, &unknown] {
            assert!(refusal.len() <= 2 * LISTED_BYTES, "a refusal stays short: {} bytes", refusal.len());
            assert!(refusal.contains("more. mcp__web__code_lookup searches all of them at once."), "{refusal}");
        }
        assert!(other.contains(&format!("are: `{near}`, ")), "the nearest project comes first: {other}");
        // A rare word counts for more than the words that many projects share.
        many.extend(
            ["core", "bom", "agroal", "jackson", "panache", "quartz", "scheduler", "devservices"].map(|e| format!("src-github.com-quarkusio-quarkus-4.0.2-extensions-{e}")),
        );
        let library = "lib-maven-io.quarkus.quarkus-smallrye-openapi-3.40.2";
        many.insert(library.to_string());
        let rare = other_project("src-github.com-quarkusio-quarkus-3.40.2-extensions-smallrye-openapi-x", &many, note).unwrap();
        assert!(rare.contains(&format!("`{near}`, `{library}`, ")), "the library with the rare words comes next: {rare}");
        let all = graph_rule("list_projects", &args(json!({})), &many, note).unwrap().unwrap();
        assert!(many.iter().all(|p| all.contains(p.as_str())));
    }

    #[test]
    fn graph_answers_lose_the_projects_of_the_computer_and_empty_searches_are_found() {
        let error = r#"{"error":"project not found","available_projects":["home-x-secret","repo-a"],"count":2}"#;
        let clean = without_other_projects(error);
        assert!(!clean.contains("secret") && clean.contains("project not found"), "{clean}");
        assert_eq!(without_other_projects("total: 3"), "total: 3");
        assert!(!without_other_projects("available_projects: [home-x-secret]").contains("secret"));
        assert!(found_nothing("search_graph", "total: 0\nresults: 0"));
        assert!(found_nothing("search_code", r#"{"files":[],"total_results":0}"#));
        assert!(!found_nothing("search_graph", "total: 3\n"));
        // The text form of codebase-memory-mcp 0.13.0.
        assert!(found_nothing("search_graph", "results: 0  (cols: qn label file lines in out)\nhint: \"No results\"\ntotal: 0\nreturned: 0\n"));
        assert!(found_nothing("search_code", "results: 0  (cols: qn label file)\ntotal_grep_matches: 0\ntotal_results: 0\n"));
        assert!(!found_nothing("search_code", "results: 3  (cols: qn)\ntotal_results: 4\nresult_offset: 0\n"));
        assert!(!found_nothing("search_graph", "results: 6\n  @0+config.Config Struct src/config.rs 20-37 31 2\ntotal: 46\n"));
        assert!(found_any("Code lookup \"X\": 29 definitions in 1 of 1 projects, the closest first."));
        assert!(found_any("Code lookup \"X\": exact name\n2 definitions in lib-a."));
        assert!(!found_any("Code lookup \"X\": no definition and no text in the 1 projects of this repository."));
        let args = |v: Value| v.as_object().cloned().unwrap();
        assert_eq!(asked_name(&args(json!({"name_pattern": ".*ArcConfig.*"}))).as_deref(), Some("ArcConfig"));
        assert_eq!(asked_name(&args(json!({"pattern": "@ConfigMapping"}))).as_deref(), Some("ConfigMapping"));
        assert_eq!(asked_name(&args(json!({"name_pattern": "(?i)\\bfoo"}))).as_deref(), Some("foo"));
    }

    #[test]
    fn a_worker_gets_a_note_in_place_of_a_refused_index_job() {
        let worker_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker");
        let worker = Caller::Repo("/w/.git".into());
        let refused = || anyhow::Error::from(Refused("stop it with `codebase-memory-mcp daemon stop`".into()));
        let note = failed_text(&worker_dir, &worker, refused());
        assert!(note.starts_with("The code index cannot index more code") && !note.contains("daemon stop"), "{note}");
        // The refusal under a context, as a lookup that indexes a library first gives it.
        let wrapped = failed_text(&worker_dir, &worker, refused().context("indexing the library of Foo"));
        assert_eq!(wrapped, note);
        // The person who runs scratchcrew gets the whole refusal, and other errors stay as they are.
        assert!(failed_text(&worker_dir, &Caller::Owner, refused()).contains("daemon stop"));
        assert_eq!(failed_text(&worker_dir, &worker, anyhow::anyhow!("no such library")), "no such library");
        // A graph that is still being built is another answer than an empty result.
        let building = || anyhow::Error::from(index::takeover::Building { folder: "/w/tree".into() });
        let note = failed_text(&worker_dir, &worker, building());
        assert!(note.contains("the index of the folder /w/tree is still being built") && note.contains("not an empty result"), "{note}");
        assert!(failed_text(&worker_dir, &Caller::Owner, building()).contains("Ask again in a few minutes"));
    }
}
