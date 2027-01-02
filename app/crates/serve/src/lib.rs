//! The MCP server that agents talk to.
//!
//! This crate owns the server of `scratchcrew serve`: which tools a worker gets by its token and
//! its role, and the call of each tool. It joins the web tools, the code index and the docs, and
//! decides nothing that belongs to one of them. The web cache gives it the rule of the source
//! downloads. Its one user is the command `scratchcrew serve`.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]

mod graph;
mod tools;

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
use scratchcrew_index::index::gaps::Asked;
use scratchcrew_index::index::{self, Indexer};
use scratchcrew_web::browser::{self, Pool};
use scratchcrew_web::fetch::{self, Fetcher, Outcome, Page, Unread};
use scratchcrew_web::reach::{self, Reach};
use scratchcrew_web::search::{self, Query, Search};

use graph::{GRAPH_TOOLS, asked_name, code, failed_text, found_any, found_nothing, graph_rule, other_project, repo_error, repository, without_other_projects};
use tools::{code_set, owner, tools_for, wanted_code, wants_graph_tool};

/// The most definitions that `code_find` lists.
const MOST_NAMES: usize = 20;
/// Longest answer of a short lookup tool, in characters.
const MOST_LOOKUP: usize = 8000;

pub struct App {
    token: String,
    search: Search,
    fetcher: Fetcher,
    index: Arc<Indexer>,
    pub pool: Pool,
    worker_dir: std::path::PathBuf,
    /// The descriptions of the tools and the short answers of this server, from `worker/prompts/tools.md`.
    texts: scratchcrew_base::prompts::Parts,
    catalog_texts: scratchcrew_base::prompts::Parts,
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
            search: Search::new(&config.searxng_url, Duration::from_millis(config.search_min_interval_ms), &config.search_engine_tiers)?,
            fetcher: Fetcher::new(guard.clone())?,
            pool: Pool::new(config, guard),
            worker_dir: config.worker_dir.clone(),
            texts: scratchcrew_base::prompts::Parts::load(&config.worker_dir, TEXTS)?,
            catalog_texts: scratchcrew_base::prompts::Parts::load(&config.worker_dir, index::Catalog::TEXTS)?,
            web: Arc::default(),
            index: Arc::new(Indexer { answer_within: Some(std::time::Duration::from_secs(index::source::FILL_SECONDS)), ..index }),
        }))
    }

    async fn page(&self, url: &str) -> Result<Arc<Page>, Unread> {
        let read_browser = |reason: Option<String>, reach: Option<reach::Outcome>| async move {
            match self.pool.read_page(url).await {
                Ok(page) => Ok(Arc::new(page)),
                Err(browser::ReadPageError::Challenged { viewer }) => Err(Unread { text: self.texts.say("tool-host-challenged", &[("VIEWER", &viewer)]), reach: None }),
                Err(browser::ReadPageError::Failed(e)) => {
                    Err(Unread { text: reason.as_deref().map_or(e.clone(), |r| self.texts.say("tool-and-the-browser-did-not", &[("REASON", &r), ("E", &e)])), reach })
                }
            }
        };
        let state = self.pool.challenge_state(url);
        let load = async {
            match state {
                Some(browser::ChallengeState::Skip { viewer }) => Err(Unread { text: self.texts.say("tool-host-challenged", &[("VIEWER", &viewer)]), reach: None }),
                Some(browser::ChallengeState::BrowserOnly) => read_browser(None, None).await,
                None => match self.fetcher.read(url).await? {
                    Outcome::Page(page) => Ok(Arc::new(page)),
                    Outcome::NeedsBrowser { reason, reach } => read_browser(Some(reason), Some(reach)).await,
                },
            }
        };
        self.fetcher.cache.try_get_with(url.to_string(), load).await.map_err(|e: Arc<Unread>| e.as_ref().clone())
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
            #[serde(flatten)]
            asked: fetch::Asked,
        }
        let input: Input = parse(&self.worker_dir, arguments)?;
        // A worker that guesses the paths of source files gets errors, so the note goes on an error too.
        // The note names code_index, so none goes out while a daemon outside the memory limit stops index jobs.
        let hint = scratchcrew_webcache::source_fetch::classify(&input.url)
            .filter(|_| !index::memory::refuses_jobs(&self.index.tool))
            .map_or(String::new(), |fetch| format!("\n\n{}", fetch.hint()));
        let page = self.read_page(&input.url).await.map_err(|e| format!("{e}{hint}"))?;
        let (piece, more) = fetch::piece(&page, &input.asked);
        let body = format!("URL: {}\nTitle: {}\n\n{piece}", page.url, page.title);
        let more = more.map_or(String::new(), |note| format!("\n{note}"));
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
                return Err(self.texts.say("tool-give-library-or-source-not", &[]));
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
            return Err(self.texts.say("tool-is-not-a-work-tree", &[("DISPLAY", &tree.display())]));
        }
        if !build {
            return match self.index.catalog(&tree) {
                Some(catalog) => Ok(catalog.text(&self.catalog_texts)),
                None => Err(self.texts.say("tool-this-repository-has-no-index", &[])),
            };
        }
        // No build folder: a call of an agent never runs the files of a repository.
        let wanted: Vec<String> = input.library.into_iter().collect();
        self.index.build(&tree, &wanted, None).await.map(|c| c.text(&self.catalog_texts)).map_err(|e| self.failed(caller, e))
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
        let plain = index::lookup::plain_name(&wanted).filter(|_| !index::spelled::is_pattern(&wanted));
        let (tool, input) = match name {
            "code_find" => ("search_graph", json!({"project": project, "name_pattern": wanted, "limit": MOST_NAMES, "fields": ["signature", "return_type"]})),
            "code_show" => ("get_code_snippet", json!({"project": project, "qualified_name": wanted})),
            "code_callers" => ("trace_path", json!({"project": project, "function_name": wanted})),
            _ => ("search_code", json!({"project": project, "pattern": wanted, "limit": 10})),
        };
        let text = match plain.filter(|_| name == "code_find") {
            Some(plain) => self.index.named_text(work, &project, &plain, MOST_NAMES).await,
            None => self.index.graph_text_in(work, tool, input).await,
        };
        let mut text = text.map_err(|e| self.failed(caller, e))?;
        if let Some((cut, _)) = text.char_indices().nth(MOST_LOOKUP) {
            text.truncate(cut);
            text.push_str(&format!("\n{}", self.texts.say("tool-cut-here-ask-for-less", &[])));
        }
        if name == "code_find" && found_nothing(tool, &text) {
            text.push_str(&format!("\n{}", self.texts.say("tool-nothing-in-code-lookup-searches", &[("PROJECT", &code(&project))])));
        }
        Ok(self.with_gaps(&project, tool, &wanted, text).await)
    }

    /// A tool of the graph program. A worker names one project of its repository, of its
    /// libraries or of public sources in each call, because the graph program knows every
    /// project of this computer.
    async fn graph(&self, caller: &Caller, work: Option<&std::path::Path>, name: &str, arguments: JsonObject) -> Result<String, String> {
        let argument = |key: &str| arguments.get(key).and_then(Value::as_str).map(String::from);
        let (project, traced) = (argument("project").unwrap_or_default(), argument("function_name").unwrap_or_default());
        let Caller::Repo(home) = caller else {
            let text = self.index.graph_text_in(work, name, Value::Object(arguments)).await.map_err(|e| format!("{e:#}"))?;
            return Ok(self.with_gaps(&project, name, &traced, text).await);
        };
        let note = |part: &str, text: &str| scratchcrew_base::prompts::note(&self.worker_dir, part, text).unwrap_or_else(|e| format!("{e:#}"));
        if let Some(answer) = graph_rule(name, &arguments, &self.index.projects_of(home), note) {
            return answer;
        }
        let asked = asked_name(&arguments);
        let text = match self.index.graph_text_in(work, name, Value::Object(arguments)).await {
            Ok(text) => without_other_projects(&text, &self.texts),
            Err(e) => return Err(without_other_projects(&self.failed(caller, e), &self.texts)),
        };
        if !found_nothing(name, &text) {
            return Ok(self.with_gaps(&project, name, &traced, text).await);
        }
        let Some(asked) = asked else { return Ok(text) };
        let catalogs = self.index.lookup_catalogs(None, home);
        match self.index.lookup(&catalogs, Some(home), &asked).await {
            Ok(found) if found_any(&found.text) => {
                let found: Vec<&str> = found.text.lines().take(7).collect();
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
        let (tree, home) = repository(caller, input.repo, &self.texts)?;
        let found = self.index.lookup_in(tree.as_deref(), &home, &input.name, &self.catalog_texts).await.map_err(|e| self.failed(caller, e))?;
        let asked = Asked::Name { named: &found.named, tree: tree.as_deref(), home: &home };
        Ok(self.index.with_gaps(&self.worker_dir, asked, found.text).await)
    }

    /// The answer of a graph tool, with a note if it depends on a file that the graph holds only in
    /// part. The graph program says so itself only where it shows the source of such a file.
    async fn with_gaps(&self, project: &str, tool: &str, function: &str, text: String) -> String {
        let asked = match tool {
            "search_graph" => Asked::Rows { project, is_empty: found_nothing(tool, &text) },
            // It reads the files themselves, so it finds all of the text.
            "search_code" => Asked::Rows { project, is_empty: false },
            "trace_path" => Asked::Callers { project, function },
            _ => return text,
        };
        self.index.with_gaps(&self.worker_dir, asked, text).await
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
        let question = input.question.filter(|q| !q.trim().is_empty()).ok_or(self.texts.say("tool-give-question-what-you-want", &[]))?;
        let (tree, home) = repository(caller, input.repo, &self.texts)?;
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
        let work = repository(caller, work.map(std::path::PathBuf::from), &self.texts).ok().and_then(|(tree, _)| tree);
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

/// The file of the texts of this server.
const TEXTS: &str = "tools.md";
type Texts = scratchcrew_base::prompts::Parts;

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

#[derive(Clone)]
struct Handler(Arc<App>);

impl ServerHandler for Handler {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("scratchcrew", env!("CARGO_PKG_VERSION")))
            .with_instructions(self.0.texts.say("tool-web-tools-and-the-code", &[]))
    }

    async fn list_tools(&self, _request: Option<PaginatedRequestParams>, context: RequestContext<RoleServer>) -> Result<ListToolsResult, ErrorData> {
        let code = code_set(&context);
        let mut tools = tools_for(code, &self.0.texts);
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
}
