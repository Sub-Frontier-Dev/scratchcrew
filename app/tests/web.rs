//! The whole server against fake SearXNG, fake web pages and fake browsers.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::response::{Html, Redirect};
use axum::routing::get;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, JsonObject, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::{RequestContext, RunningService};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, RoleClient, RoleServer, ServerHandler, ServiceExt};
use scratchcrew::config::{BrowserSlot, Config};
use scratchcrew::server;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const TOKEN: &str = "test-token";
type Log = Arc<Mutex<Vec<(String, JsonObject)>>>;

/// Behaves like Playwright MCP, as far as scratchcrew uses it.
#[derive(Clone)]
struct FakeBrowser {
    log: Log,
    url: Arc<Mutex<String>>,
}

impl ServerHandler for FakeBrowser {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }

    async fn list_tools(&self, _: Option<PaginatedRequestParams>, _: RequestContext<RoleServer>) -> Result<ListToolsResult, ErrorData> {
        let schema: JsonObject = serde_json::from_value(json!({
            "type": "object", "properties": {"url": {"type": "string"}, "filename": {"type": "string"}}
        }))
        .unwrap();
        let names = ["browser_run_code_unsafe", "browser_evaluate", "browser_file_upload", "browser_navigate", "browser_snapshot", "browser_close", "browser_click"];
        Ok(ListToolsResult::with_all_items(names.map(|n| Tool::new(n, "fake", Arc::new(schema.clone()))).to_vec()))
    }

    async fn call_tool(&self, request: CallToolRequestParams, _: RequestContext<RoleServer>) -> Result<CallToolResponse, ErrorData> {
        let arguments = request.arguments.unwrap_or_default();
        self.log.lock().unwrap().push((request.name.to_string(), arguments.clone()));
        if let Some(url) = arguments.get("url").and_then(Value::as_str) {
            *self.url.lock().unwrap() = url.to_string();
        }
        let url = self.url.lock().unwrap().clone();
        let title = if url.contains("challenge") { "Just a moment..." } else { "Fake" };
        let page = format!("### Page\n- Page URL: {url}\n- Page Title: {title}\n");
        let text = match request.name.as_ref() {
            "browser_navigate" => format!("{page}### Snapshot\n- [Snapshot](../x.yml)"),
            "browser_snapshot" => format!("{page}### Snapshot\n```yaml\n- text: snapshot of {url}\n```"),
            "browser_evaluate" => {
                let value = json!({"url": url, "title": "Rendered", "html": "<html><body><p>Text made by scripts</p></body></html>"});
                format!("### Result\n{value}\n### Ran Playwright code\n")
            }
            _ => "ok".to_string(),
        };
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]).into())
    }
}

async fn spawn(router: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    address
}

async fn fake_browser() -> (String, Log) {
    let browser = FakeBrowser { log: Default::default(), url: Arc::new(Mutex::new("about:blank".into())) };
    let log = browser.log.clone();
    let service = StreamableHttpService::new(move || Ok(browser.clone()), Arc::new(LocalSessionManager::default()), StreamableHttpServerConfig::default());
    let address = spawn(axum::Router::new().nest_service("/mcp", service)).await;
    (format!("http://{address}/mcp"), log)
}

struct Setup {
    address: String,
    pages: String,
    searches: Arc<AtomicUsize>,
    browsers: Vec<Log>,
}

fn fake_graph(folder: &std::path::Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let program = folder.join("graph");
    std::fs::create_dir_all(folder).unwrap();
    std::fs::write(&program, include_str!("data/graph.py")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    program
}

async fn setup() -> Setup {
    let searches = Arc::new(AtomicUsize::new(0));
    let counter = searches.clone();
    let searxng = spawn(axum::Router::new().route(
        "/search",
        get(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            async { axum::Json(json!({"results": [{"url": "https://example.com/a", "title": "First hit", "content": "About\n things"}]})) }
        }),
    ))
    .await;
    let pages = spawn(
        axum::Router::new()
            .route("/plain", get(|| async { Html("<html><head><title>Plain</title></head><body><p>Readable text.</p></body></html>") }))
            .route("/scripted", get(|| async { Html("<html><body><div id=app></div><script src=a.js></script></body></html>") }))
            .route("/blocked", get(|| async { (axum::http::StatusCode::FORBIDDEN, "no bots") }))
            .route("/escape", get(|| async { Redirect::temporary("http://127.0.0.1:9/secret") })),
    )
    .await;
    let (first, first_log) = fake_browser().await;
    let (second, second_log) = fake_browser().await;
    let slot = |mcp: String| BrowserSlot { mcp, viewer: "http://viewer".into() };
    let config = Config {
        searxng_url: format!("http://{searxng}"),
        allow_hosts: vec![pages.clone()],
        browsers: vec![slot(first), slot(second)],
        lease_wait_secs: 1,
        challenge_settle_secs: 0,
        search_min_interval_ms: 0,
        notify: false,
        ..Config::default()
    };
    // The graph program and the cache of the user stay out of the test.
    let folder = std::env::temp_dir().join(format!("scratchcrew-web-{}", scratchcrew::config::random_hex(8)));
    let index =
        scratchcrew::index::Indexer { tool: fake_graph(&folder), cache: folder.join("cache"), providers: Default::default(), ..scratchcrew::index::Indexer::of(&config).unwrap() };
    let app = server::App::with_index(&config, TOKEN.into(), index).unwrap();
    let address = spawn(server::router(app, CancellationToken::new())).await;
    Setup { address, pages: format!("http://{pages}"), searches, browsers: vec![first_log, second_log] }
}

async fn agent(address: &str, name: &str) -> RunningService<RoleClient, ()> {
    let headers = HashMap::from([("x-scratchcrew-agent".parse().unwrap(), name.parse().unwrap())]);
    let config = StreamableHttpClientTransportConfig::with_uri(format!("http://{address}/mcp")).auth_header(TOKEN).custom_headers(headers);
    ().serve(StreamableHttpClientTransport::from_config(config)).await.unwrap()
}

async fn call(agent: &RunningService<RoleClient, ()>, name: &str, arguments: Value) -> (bool, String) {
    let request = CallToolRequestParams::new(name.to_string()).with_arguments(serde_json::from_value(arguments).unwrap());
    let result = agent.call_tool(request).await.unwrap();
    (result.is_error != Some(true), scratchcrew::browser::text_of(&result))
}

#[tokio::test]
async fn a_request_without_the_token_is_refused() {
    let s = setup().await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let url = format!("http://{}/mcp", s.address);
    assert_eq!(client.post(&url).body("{}").send().await.unwrap().status(), 401);
    assert_eq!(client.post(&url).header("authorization", "Bearer wrong").body("{}").send().await.unwrap().status(), 401);
}

#[tokio::test]
async fn only_safe_tools_are_offered_and_run() {
    let s = setup().await;
    let a = agent(&s.address, "a").await;
    let tools = a.list_all_tools().await.unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
    // The tools of the graph program come only where it is installed, and never the ones that
    // build, delete or read a folder of the computer.
    let graph = ["search_graph", "query_graph", "trace_path", "get_code_snippet", "get_graph_schema", "get_architecture", "search_code", "list_projects", "index_status"];
    let own: Vec<&str> = names.iter().copied().filter(|n| !graph.contains(n)).collect();
    assert_eq!(
        own,
        ["web_search", "web_fetch", "code_libraries", "code_index", "code_lookup", "docs_search", "browser_navigate", "browser_snapshot", "browser_click", "browser_close"]
    );
    for unsafe_tool in ["index_repository", "delete_project", "detect_changes", "check_index_coverage", "manage_adr", "ingest_traces"] {
        assert!(!names.contains(&unsafe_tool), "{unsafe_tool}");
    }
    let navigate = tools.iter().find(|t| t.name == "browser_navigate").unwrap();
    assert!(!navigate.input_schema["properties"].as_object().unwrap().contains_key("filename"));
    for hidden in ["browser_run_code_unsafe", "browser_evaluate", "browser_file_upload"] {
        let (ok, _) = call(&a, hidden, json!({})).await;
        assert!(!ok, "{hidden}");
    }
    let (ok, text) = call(&a, "browser_navigate", json!({"url": "http://192.168.1.10:8000/v1"})).await;
    assert!(!ok && text.contains("refused"), "{text}");
    assert!(s.browsers.iter().all(|log| log.lock().unwrap().is_empty()), "nothing reached a browser");
    // code_index takes only public https repositories as a source.
    for (source, said) in [("/etc", "not a local path"), ("http://example.com/o/r", "only https"), ("https://192.168.1.10/o/r", "refused")] {
        let (ok, text) = call(&a, "code_index", json!({"source": source})).await;
        assert!(!ok && text.contains(said), "{source}: {text}");
    }
    let (ok, text) = call(&a, "code_index", json!({"source": "https://example.com/o/r", "library": "x"})).await;
    assert!(!ok && text.contains("not both"), "{text}");
}

#[tokio::test]
async fn the_header_picks_the_code_tools() {
    let setup = setup().await;
    let code_names = |wanted: Option<&'static str>| {
        let address = setup.address.clone();
        async move {
            let mut config = StreamableHttpClientTransportConfig::with_uri(format!("http://{address}/mcp")).auth_header(TOKEN);
            if let Some(wanted) = wanted {
                config.custom_headers.insert("x-scratchcrew-code".parse().unwrap(), wanted.parse().unwrap());
            }
            let agent = ().serve(StreamableHttpClientTransport::from_config(config)).await.unwrap();
            let tools = agent.list_all_tools().await.unwrap();
            tools.into_iter().map(|t| t.name.to_string()).filter(|n| n.starts_with("code_") || n.starts_with("docs_")).collect::<Vec<_>>()
        }
    };
    let short = ["code_find", "code_show", "code_callers", "code_search", "code_lookup"];
    assert_eq!(code_names(None).await, ["code_libraries", "code_index", "code_lookup", "docs_search"]);
    assert_eq!(code_names(Some("none")).await, Vec::<String>::new());
    assert_eq!(code_names(Some("short")).await, short);
    assert_eq!(code_names(Some("manage,short")).await.len(), 8);
}

#[tokio::test]
async fn search_results_are_marked_and_cached() {
    let s = setup().await;
    let a = agent(&s.address, "a").await;
    let (ok, text) = call(&a, "web_search", json!({"query": "things"})).await;
    assert!(ok && text.contains("1. First hit") && text.contains("About things") && text.contains("Untrusted"), "{text}");
    call(&a, "web_search", json!({"query": "things"})).await;
    assert_eq!(s.searches.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn pages_come_over_http_or_through_a_browser() {
    let s = setup().await;
    let a = agent(&s.address, "a").await;
    let (ok, text) = call(&a, "web_fetch", json!({"url": format!("{}/plain", s.pages)})).await;
    assert!(ok && text.starts_with("Read with: http") && text.contains("Readable text."), "{text}");
    for path in ["scripted", "blocked"] {
        let (ok, text) = call(&a, "web_fetch", json!({"url": format!("{}/{path}", s.pages)})).await;
        assert!(ok && text.starts_with("Read with: browser") && text.contains("Text made by scripts"), "{path}: {text}");
    }
    // The browser is given back after each read.
    let log = s.browsers[0].lock().unwrap();
    assert_eq!(log.iter().filter(|(n, _)| n == "browser_close").count(), 2);
}

#[tokio::test]
async fn a_redirect_to_a_private_address_is_refused() {
    let s = setup().await;
    let a = agent(&s.address, "a").await;
    let (ok, text) = call(&a, "web_fetch", json!({"url": format!("{}/escape", s.pages)})).await;
    assert!(!ok && text.contains("refused"), "{text}");
}

#[tokio::test]
async fn two_agents_get_two_browsers_and_a_third_waits() {
    let s = setup().await;
    let url = format!("{}/plain", s.pages);
    let (a, b, c) = (agent(&s.address, "a").await, agent(&s.address, "b").await, agent(&s.address, "c").await);
    let (ok, text) = call(&a, "browser_navigate", json!({"url": url, "filename": "x"})).await;
    assert!(ok && text.contains("snapshot of") && !text.contains("[Snapshot]("), "{text}");
    assert!(call(&b, "browser_navigate", json!({"url": url})).await.0);
    for log in &s.browsers {
        let log = log.lock().unwrap();
        assert_eq!(log[0].0, "browser_navigate");
        assert!(!log[0].1.contains_key("filename"));
    }
    let (ok, text) = call(&c, "browser_snapshot", json!({})).await;
    assert!(!ok && text.contains("busy"), "{text}");
    assert!(call(&a, "browser_close", json!({})).await.0);
    assert!(call(&c, "browser_snapshot", json!({})).await.0);
}

#[tokio::test]
async fn a_challenge_asks_for_a_person() {
    let s = setup().await;
    let a = agent(&s.address, "a").await;
    let (ok, text) = call(&a, "browser_navigate", json!({"url": format!("{}/challenge", s.pages)})).await;
    assert!(ok && text.contains("A person must solve this challenge. Browser screen: http://viewer"), "{text}");
}

#[tokio::test]
async fn a_worker_token_opens_only_its_own_repository() {
    let s = setup().await;
    let folder = std::env::temp_dir().join(format!("scratchcrew-scope-{}", scratchcrew::config::random_hex(8)));
    let (own, other) = (folder.join("own"), folder.join("other"));
    for repo in [&own, &other] {
        std::fs::create_dir_all(repo.join(".git")).unwrap();
    }
    let token = scratchcrew::scope::token(TOKEN, &scratchcrew::index::git_home(&own).unwrap());
    let config = StreamableHttpClientTransportConfig::with_uri(format!("http://{}/mcp", s.address)).auth_header(token.clone());
    let worker = ().serve(StreamableHttpClientTransport::from_config(config)).await.unwrap();
    let (ok, text) = call(&worker, "code_libraries", json!({"repo": own})).await;
    assert!(!ok && text.contains("no index yet"), "its own repository: {text}");
    for tool in ["code_libraries", "code_index", "code_lookup"] {
        let (ok, text) = call(&worker, tool, json!({"repo": other, "name": "x"})).await;
        assert!(!ok && text.contains("not a work tree of the repository of this worker"), "{tool}: {text}");
    }
    let (ok, text) = call(&worker, "code_find", json!({"project": "home-someone-secret", "name": "x"})).await;
    assert!(!ok && text.contains("does not belong to this task") && text.contains("If you have the tool mcp__web__code_index"), "{text}");
    // Without an index, the lookup of a worker has no project to search.
    let (ok, text) = call(&worker, "code_lookup", json!({"name": "x"})).await;
    assert!(!ok && text.contains("no index yet"), "{text}");
    // A call without repo takes the work folder that scratchcrew names in the header of each worker,
    // checked as any repo: its own repository opens, another one does not.
    let with_work = |work: &std::path::Path| {
        let mut config = StreamableHttpClientTransportConfig::with_uri(format!("http://{}/mcp", s.address)).auth_header(token.clone());
        config.custom_headers.insert("x-scratchcrew-work".parse().unwrap(), work.display().to_string().parse().unwrap());
        ().serve(StreamableHttpClientTransport::from_config(config))
    };
    let (ok, text) = call(&worker, "code_libraries", json!({})).await;
    assert!(!ok && text.starts_with("The argument repo is the full path"), "without the header: {text}");
    let mine = with_work(&own).await.unwrap();
    for tool in ["code_libraries", "code_index"] {
        let (ok, text) = call(&mine, tool, json!({})).await;
        assert!(!text.contains("The argument repo"), "{tool} without repo: {text}");
        assert!(ok || !text.contains("not a work tree"), "{tool}: {text}");
    }
    // code_index built the index of its own work folder, which code_libraries now lists.
    let (ok, text) = call(&mine, "code_libraries", json!({})).await;
    assert!(ok && text.contains("## Code index"), "its own work folder: {text}");
    let theirs = with_work(&other).await.unwrap();
    let (ok, text) = call(&theirs, "code_libraries", json!({})).await;
    assert!(!ok && text.contains("not a work tree of the repository of this worker"), "another repository: {text}");
    // The main token still opens every repository.
    let owner = agent(&s.address, "owner").await;
    let (ok, text) = call(&owner, "code_lookup", json!({"name": "x"})).await;
    assert!(!ok && text.contains("give repo"), "{text}");
    let (ok, text) = call(&owner, "code_libraries", json!({"repo": other})).await;
    assert!(!ok && text.contains("no index yet"), "{text}");
    // A token with a changed repository is refused.
    let forged = token.replacen("repo.", "repo.A", 1);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let url = format!("http://{}/mcp", s.address);
    let status = client.post(&url).header("authorization", format!("Bearer {forged}")).body("{}").send().await.unwrap().status();
    assert_eq!(status, 401);
    std::fs::remove_dir_all(folder).unwrap();
}
