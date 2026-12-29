//! The whole server against fake SearXNG, fake web pages and fake browsers.

use scratchcrew_testing::Folder;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::response::{Html, IntoResponse, Redirect};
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
use scratchcrew_config::config::{BrowserSlot, Config};
use scratchcrew_serve as server;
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

/// Keeps a folder until the runtime of the test ends, because the server of the test uses it.
fn keep(folder: Folder) {
    tokio::spawn(async move {
        let _folder = folder;
        std::future::pending::<()>().await
    });
}

fn fake_graph(folder: &std::path::Path) -> std::path::PathBuf {
    let program = folder.join("graph");
    scratchcrew_testing::script(&program, include_str!("data/graph.py")).unwrap();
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
    let folder = Folder::new("scratchcrew-web");
    let index = scratchcrew_index::index::Indexer {
        tool: fake_graph(&folder),
        cache: folder.join("cache"),
        memory: Default::default(),
        ..scratchcrew_index::index::Indexer::of(&config, Default::default(), None).unwrap()
    };
    keep(folder);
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
    (result.is_error != Some(true), scratchcrew_web::browser::text_of(&result))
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
    let folder = Folder::new("scratchcrew-scope");
    let (own, other) = (folder.join("own"), folder.join("other"));
    for repo in [&own, &other] {
        std::fs::create_dir_all(repo.join(".git")).unwrap();
    }
    let token = scratchcrew_base::scope::token(TOKEN, &scratchcrew_index::index::git_home(&own).unwrap());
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
}

/// A site that counts its requests and answers each with `status` and `page`.
async fn counted_site(status: u16, page: String) -> (String, Arc<AtomicUsize>) {
    let count = Arc::new(AtomicUsize::new(0));
    let counter = count.clone();
    let site = axum::Router::new().fallback(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        let page = page.clone();
        async move { (axum::http::StatusCode::from_u16(status).unwrap(), page) }
    });
    (spawn(site).await, count)
}

/// A server without a browser that may reach `sites`, with the search server at `searxng`.
async fn server_for(sites: &[String], searxng: &str) -> String {
    let config = Config { searxng_url: format!("http://{searxng}"), allow_hosts: sites.to_vec(), search_min_interval_ms: 0, notify: false, ..Config::default() };
    let folder = Folder::new("scratchcrew-web");
    let index = scratchcrew_index::index::Indexer {
        tool: fake_graph(&folder),
        cache: folder.join("cache"),
        memory: Default::default(),
        ..scratchcrew_index::index::Indexer::of(&config, Default::default(), None).unwrap()
    };
    keep(folder);
    spawn(server::router(server::App::with_index(&config, TOKEN.into(), index).unwrap(), CancellationToken::new())).await
}

async fn reach(address: &str, token: &str) -> (u16, Value) {
    let answer = reqwest::Client::builder().no_proxy().build().unwrap().get(format!("http://{address}/reach")).bearer_auth(token).send().await.unwrap();
    let status = answer.status().as_u16();
    (status, answer.json().await.unwrap_or(Value::Null))
}

#[tokio::test]
async fn a_web_that_gives_the_same_refusal_for_each_site_is_not_asked_again() {
    let mut sites = Vec::new();
    for _ in 0..4 {
        sites.push(counted_site(403, "blocked by the filter\n".into()).await);
    }
    let names: Vec<String> = sites.iter().map(|(site, _)| site.clone()).collect();
    let address = server_for(&names, "127.0.0.1:9").await;
    let a = agent(&address, "a").await;
    for (site, path) in [(0, "a"), (0, "b"), (1, "x"), (2, "y")] {
        let (ok, text) = call(&a, "web_fetch", json!({"url": format!("http://{}/{path}", names[site])})).await;
        assert!(!ok && text.contains("the site answered 403"), "{text}");
    }
    let (ok, text) = call(&a, "web_fetch", json!({"url": format!("http://{}/z", names[3])})).await;
    assert!(!ok && text.starts_with("web_fetch did not try this address: the last 4 calls of web_fetch, to 3 different sites, failed the same way, with the answer 403"), "{text}");
    assert_eq!(sites.iter().map(|(_, count)| count.load(Ordering::SeqCst)).collect::<Vec<_>>(), [2, 1, 1, 0], "the fourth site gets no request");
    let (ok, text) = call(&a, "code_index", json!({"source": "https://example.com/o/r"})).await;
    assert!(!ok && text.starts_with("code_index did not try this address:"), "{text}");
    let (ok, text) = call(&a, "browser_navigate", json!({"url": format!("http://{}/z", names[3])})).await;
    assert!(!ok && text.starts_with("browser_navigate did not try this address:"), "{text}");
    let (status, report) = reach(&address, TOKEN).await;
    assert_eq!(status, 200);
    let web = &report["web"];
    assert_eq!([&web["cause"]["kind"], &web["cause"]["status"], &web["calls"], &web["keys"]], [&json!("answer"), &json!(403), &json!(4), &json!(3)], "{report}");
    assert!(web["cause"]["page"].is_u64() && report["search"].is_null(), "{report}");
    assert_eq!(reach(&address, "wrong").await.0, 401, "the page needs the token");
}

#[tokio::test]
async fn sites_that_refuse_each_in_their_own_way_stay_open() {
    for pages in [["Ray ID 1", "Ray ID 2", "Ray ID 3", "Ray ID 4"].map(|p| (403, p)), ["Not Found"; 4].map(|p| (404, p))] {
        let mut sites = Vec::new();
        for (status, page) in pages {
            sites.push(counted_site(status, page.into()).await);
        }
        let names: Vec<String> = sites.iter().map(|(site, _)| site.clone()).collect();
        let a = agent(&server_for(&names, "127.0.0.1:9").await, "a").await;
        for name in &names {
            let (ok, text) = call(&a, "web_fetch", json!({"url": format!("http://{name}/page")})).await;
            assert!(!ok && !text.contains("did not try"), "{pages:?}: {text}");
        }
        assert_eq!(sites[3].1.load(Ordering::SeqCst), 1, "{pages:?}: the fourth site is asked");
    }
}

#[tokio::test]
async fn a_web_that_refuses_each_connection_is_not_asked_again() {
    // Bound but not listening: each connection is refused, and no other test gets the port meanwhile.
    let (mut names, mut held) = (Vec::new(), Vec::new());
    for _ in 0..4 {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        names.push(socket.local_addr().unwrap().to_string());
        held.push(socket);
    }
    let a = agent(&server_for(&names, "127.0.0.1:9").await, "a").await;
    for name in &names[..3] {
        let (ok, text) = call(&a, "web_fetch", json!({"url": format!("http://{name}/page")})).await;
        assert!(!ok && !text.contains("did not try"), "{text}");
    }
    let (ok, text) = call(&a, "web_fetch", json!({"url": format!("http://{}/page", names[3])})).await;
    assert!(
        !ok && text.starts_with("web_fetch did not try this address: the last 3 calls of web_fetch, to 3 different sites, failed the same way, because the connection is refused."),
        "{text}"
    );
}

#[tokio::test]
async fn a_search_server_that_refuses_each_search_is_not_asked_again() {
    let (searxng, searches) = counted_site(403, "Forbidden".into()).await;
    let address = server_for(&[], &searxng).await;
    let a = agent(&address, "a").await;
    for query in ["first", "second", "second", "third"] {
        let (ok, text) = call(&a, "web_search", json!({"query": query})).await;
        assert!(!ok && text.contains("SearXNG answered 403"), "{text}");
    }
    let (ok, text) = call(&a, "web_search", json!({"query": "fourth"})).await;
    assert!(!ok && text.starts_with("web_search did not ask the search server: the last 4 searches failed the same way, with the answer 403"), "{text}");
    assert_eq!(searches.load(Ordering::SeqCst), 4, "the fifth search does not go out");
    let (_, report) = reach(&address, TOKEN).await;
    assert_eq!((report["web"].clone(), report["search"]["keys"].clone()), (Value::Null, json!(3)));
}

#[tokio::test]
async fn the_start_of_a_worker_reads_the_closed_tools_of_the_server() {
    let (searxng, _) = counted_site(503, "Service Unavailable".into()).await;
    let address = server_for(&[], &searxng).await;
    let mcp = format!("http://{address}/mcp");
    let texts = scratchcrew_web::reach::Texts::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../worker")).unwrap();
    let open = scratchcrew_web::reach::report(&mcp, TOKEN).await.unwrap();
    assert_eq!(texts.start(&open, true), None, "all tools work");
    let a = agent(&address, "a").await;
    for query in ["one", "two", "three"] {
        call(&a, "web_search", json!({"query": query})).await;
    }
    let closed = scratchcrew_web::reach::report(&mcp, TOKEN).await.unwrap();
    let section = texts.start(&closed, true).expect("a section on the closed search");
    assert!(section.contains("- web_search: the last 3 searches failed the same way, with the answer 503"), "{section}");
    assert!(!section.contains("web_fetch"), "{section}");
    assert!(scratchcrew_web::reach::report(&mcp, "wrong").await.is_err(), "the report needs the token");
}

#[tokio::test]
async fn a_site_that_answered_still_goes_out_while_a_filter_closes_others() {
    let (docs, docs_count) = counted_site(200, "<html><head><title>Docs</title></head><body><p>The manual of the library.</p></body></html>".into()).await;
    let mut blocked = Vec::new();
    for _ in 0..4 {
        blocked.push(counted_site(403, "blocked by the filter\n".into()).await);
    }
    let mut names = vec![docs.clone()];
    names.extend(blocked.iter().map(|(site, _)| site.clone()));
    let a = agent(&server_for(&names, "127.0.0.1:9").await, "a").await;
    let (ok, text) = call(&a, "web_fetch", json!({"url": format!("http://{docs}/first")})).await;
    assert!(ok && text.contains("The manual of the library."), "{text}");
    for (site, _) in &blocked[..3] {
        let (ok, text) = call(&a, "web_fetch", json!({"url": format!("http://{site}/page")})).await;
        assert!(!ok && text.contains("the site answered 403"), "{text}");
    }
    let (ok, text) = call(&a, "web_fetch", json!({"url": format!("http://{docs}/second")})).await;
    assert!(ok && text.contains("The manual of the library."), "the site that answered before still goes out: {text}");
    assert_eq!(docs_count.load(Ordering::SeqCst), 2);
    let (ok, text) = call(&a, "web_fetch", json!({"url": format!("http://{}/page", blocked[3].0)})).await;
    assert!(!ok && text.starts_with("web_fetch did not try this address: the last 3 calls of web_fetch, to 3 different sites"), "{text}");
    assert!(text.contains(&format!("These sites answered before, and their calls still go out: {docs}.")), "{text}");
    assert_eq!(blocked[3].1.load(Ordering::SeqCst), 0, "a new site is answered at once");
}

#[tokio::test]
async fn a_failed_source_of_the_code_index_counts_for_the_way_to_the_web() {
    let mut sites = Vec::new();
    for _ in 0..4 {
        sites.push(counted_site(403, "blocked by the filter\n".into()).await);
    }
    let names: Vec<String> = sites.iter().map(|(site, _)| site.clone()).collect();
    let a = agent(&server_for(&names, "127.0.0.1:9").await, "a").await;
    for name in &names[..2] {
        let (ok, _) = call(&a, "web_fetch", json!({"url": format!("http://{name}/page")})).await;
        assert!(!ok);
    }
    let (ok, text) = call(&a, "code_index", json!({"source": format!("http://{}/owner/repo", names[2])})).await;
    assert!(!ok && !text.contains("did not try"), "{text}");
    assert!(sites[2].1.load(Ordering::SeqCst) >= 1, "the address of the source was asked once over HTTP");
    let (ok, text) = call(&a, "web_fetch", json!({"url": format!("http://{}/page", names[3])})).await;
    assert!(!ok && text.starts_with("web_fetch did not try this address: the last 3 calls of web_fetch, to 3 different sites"), "{text}");
}

/// A site that answers with a page once each site of `all` has a request, and with an error if that
/// does not happen.
async fn site_that_waits_for(all: Arc<tokio::sync::Barrier>) -> String {
    spawn(axum::Router::new().fallback(move || async move {
        match tokio::time::timeout(std::time::Duration::from_secs(10), all.wait()).await {
            Ok(_) => Html("<html><head><title>Slow</title></head><body><p>A page that takes its time to come.</p></body></html>").into_response(),
            Err(_) => axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response(),
        }
    }))
    .await
}

#[tokio::test]
async fn calls_at_once_stay_parallel_on_a_web_that_works() {
    let all = Arc::new(tokio::sync::Barrier::new(4));
    let mut names = Vec::new();
    for _ in 0..4 {
        names.push(site_that_waits_for(all.clone()).await);
    }
    let (refusing, _) = counted_site(403, "Ray ID 1".into()).await;
    names.push(refusing.clone());
    let a = agent(&server_for(&names, "127.0.0.1:9").await, "a").await;
    // One site that refuses a client, as some do on a web that works.
    let (ok, _) = call(&a, "web_fetch", json!({"url": format!("http://{refusing}/page")})).await;
    assert!(!ok);
    let calls = names[..4].iter().map(|name| call(&a, "web_fetch", json!({"url": format!("http://{name}/page")})));
    let answers = futures_util::future::join_all(calls).await;
    assert!(answers.iter().all(|(ok, _)| *ok), "the four calls of one turn did not run at the same time: {answers:?}");
}
