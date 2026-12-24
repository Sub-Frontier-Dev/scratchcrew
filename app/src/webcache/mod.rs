//! An opt-in caching proxy for the commands of workers, such as `curl` and `pip`. It opens
//! HTTPS with its own certificate authority, keeps shared GET answers on disk, and passes
//! everything else through. See docs/web-tools.md.

pub mod ca;
pub mod rules;
pub mod stats;
pub mod store;

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;

use anyhow::{Context, Result};
use base64::Engine;
use http_body_util::combinators::BoxBody;
use hudsucker::certificate_authority::RcgenAuthority;
use hudsucker::hyper::body::{Body as HttpBody, Bytes, Frame, SizeHint};
use hudsucker::hyper::header::{self, HeaderMap};
use hudsucker::hyper::{Method, Request, Response, StatusCode};
use hudsucker::rustls::crypto::aws_lc_rs;
use hudsucker::rustls::{ClientConfig, RootCertStore};
use hudsucker::tokio_tungstenite::Connector;
use hudsucker::{Body, HttpContext, HttpHandler, Proxy, RequestOrResponse};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::config::Config;
use crate::guard;
use stats::{Counts, Stats};
use store::{Limits, Meta, Store};

pub use crate::clock::now_secs as now;

#[derive(Debug, Clone)]
pub struct Options {
    pub limits: Limits,
    pub cache_dir: PathBuf,
    pub state_dir: PathBuf,
    /// Hosts that never go through the cache, such as the model servers.
    pub bypass_hosts: Vec<String>,
    /// Private hosts, as "host" or "host:port", that the cache treats as public. For tests.
    pub public_hosts: Vec<String>,
    pub refuse_source_downloads: bool,
    /// The graph program, and the question whether scratchcrew refuses its index jobs now. While it
    /// does, no download is refused, because the refusal sends the worker to code_index. The
    /// caller gives both, so that the web cache needs no code of the index.
    pub graph_tool: PathBuf,
    pub index_refuses_jobs: fn(&Path) -> bool,
}

impl Options {
    pub fn from_config(config: &Config, graph_tool: PathBuf, index_refuses_jobs: fn(&Path) -> bool) -> Result<Options> {
        let mb = 1024 * 1024;
        let settings = &config.web_cache;
        Ok(Options {
            limits: Limits {
                max_age: settings.max_age_hours.saturating_mul(3600),
                max_entry: settings.max_entry_mb.saturating_mul(mb),
                max_total: settings.max_total_mb.saturating_mul(mb),
            },
            cache_dir: crate::paths::cache_dir()?.join("web-cache"),
            state_dir: crate::paths::state_dir()?,
            bypass_hosts: model_hosts(config),
            public_hosts: Vec::new(),
            refuse_source_downloads: settings.refuse_source_downloads,
            graph_tool,
            index_refuses_jobs,
        })
    }
}

/// The hosts of the model server and of the scheduler. Their requests never go through the proxy.
pub fn model_hosts(config: &Config) -> Vec<String> {
    let mut hosts: Vec<String> = [&config.llm.base_url, &config.llm.scheduler]
        .iter()
        .filter_map(|raw| url::Url::parse(raw).ok())
        .filter_map(|url| url.host_str().map(|h| h.trim_matches(['[', ']']).to_ascii_lowercase()))
        .collect();
    hosts.sort();
    hosts.dedup();
    hosts
}

const NO_PROXY: &str = "localhost,.localhost,127.0.0.1,::1,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16,169.254.0.0/16,100.64.0.0/10,fc00::/7,fe80::/10";

/// The variables that name the proxy for the commands of a worker. `sandbox_net` reads them too.
pub(crate) const PROXY_VARIABLES: [&str; 4] = ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"];

/// The variables that give the commands of a worker the proxy, with the hosts that go without it and
/// the CA bundle for the common clients. The id of the worker is the user name of the proxy, so that
/// the proxy counts the hits of each worker for `scratchcrew dash`. Empty if the proxy is off or does not
/// answer.
pub fn worker_env(config: &Config, worker: &str) -> Vec<(String, String)> {
    let settings = &config.web_cache;
    let bundle = crate::paths::state_dir().map(|dir| dir.join(ca::BUNDLE_FILE)).ok().filter(|_| settings.enabled);
    let Some(bundle) = bundle else { return Vec::new() };
    let answers = settings.listen.parse::<std::net::SocketAddr>().is_ok_and(|address| std::net::TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_ok());
    if !answers || !bundle.is_file() {
        eprintln!("warning: [web_cache] is on, but scratchcrew serve does not answer at {}, so this worker gets no proxy", settings.listen);
        return Vec::new();
    }
    let proxy = format!("http://{worker}:x@{}", settings.listen);
    let no_proxy = std::iter::once(NO_PROXY.to_string()).chain(model_hosts(config)).collect::<Vec<_>>().join(",");
    let bundle = bundle.display().to_string();
    let mut vars: Vec<(String, String)> = PROXY_VARIABLES.iter().map(|name| (name.to_string(), proxy.clone())).collect();
    vars.extend(["NO_PROXY", "no_proxy"].map(|name| (name.to_string(), no_proxy.clone())));
    vars.extend(BUNDLE_VARIABLES.map(|name| (name.to_string(), bundle.clone())));
    vars
}

/// The variables by which the common clients find the certificates that they trust.
const BUNDLE_VARIABLES: [&str; 7] = ["SSL_CERT_FILE", "CURL_CA_BUNDLE", "REQUESTS_CA_BUNDLE", "PIP_CERT", "NODE_EXTRA_CA_CERTS", "CARGO_HTTP_CAINFO", "GIT_SSL_CAINFO"];

struct Shared {
    store: Store,
    stats: Stats,
    bypass: Vec<String>,
    public: Vec<String>,
    refuse_source_downloads: bool,
    graph_tool: PathBuf,
    index_refuses_jobs: fn(&Path) -> bool,
}

impl Shared {
    /// True for a host that the proxy must not open or cache: a model server, this computer,
    /// or a private address. A name counts as private if one of its addresses is.
    async fn local(&self, host: &str, port: u16) -> bool {
        let host = host.trim_matches(['[', ']']).trim_end_matches('.').to_ascii_lowercase();
        if self.public.iter().any(|p| *p == host || *p == format!("{host}:{port}")) {
            return false;
        }
        if self.bypass.contains(&host) || host == "localhost" || host.ends_with(".localhost") {
            return true;
        }
        if let Ok(ip) = host.parse::<IpAddr>() {
            return !guard::is_public(ip);
        }
        match tokio::net::lookup_host((host.as_str(), port)).await {
            Ok(mut addresses) => addresses.any(|a| !guard::is_public(a.ip())),
            // The connection fails anyway. A plain tunnel makes the client see the real error.
            Err(_) => true,
        }
    }
}

#[derive(Clone)]
struct Pending {
    key: String,
    request: HeaderMap,
}

/// hudsucker gives each request and its answer the same copy of this. A copy of a CONNECT
/// request also serves the requests inside that tunnel, so the worker id carries over.
#[derive(Clone)]
struct Handler {
    shared: Arc<Shared>,
    worker: Option<String>,
    public_tunnel: bool,
    pending: Option<Pending>,
}

impl Handler {
    fn count(&self, change: Counts) {
        self.shared.stats.add(self.worker.as_deref(), change);
    }

    async fn hit(&self, key: &str, request: &HeaderMap) -> Option<Response<Body>> {
        let (path, meta) = self.shared.store.find(key, request, now())?;
        // An open file stays readable if the store deletes it in the meantime.
        let file = tokio::fs::File::open(&path).await.ok()?;
        let mut builder = Response::builder().status(meta.status);
        for (name, value) in &meta.headers {
            builder = builder.header(name, value);
        }
        let age = now().saturating_sub(meta.stored);
        let body = Body::from_stream(tokio_util::io::ReaderStream::new(file));
        let response = builder.header(header::CONTENT_LENGTH, meta.size).header(header::AGE, age).header("x-scratchcrew-cache", "hit").body(body).ok()?;
        self.count(Counts { hits: 1, hit_bytes: meta.size, ..Counts::default() });
        Some(response)
    }
}

/// The answer to a refused download: 403 and the note as plain text, so that curl shows it.
fn refused(note: String) -> Response<Body> {
    let mut response = Response::new(Body::from(note));
    *response.status_mut() = StatusCode::FORBIDDEN;
    response.headers_mut().insert(header::CONTENT_TYPE, header::HeaderValue::from_static("text/plain; charset=utf-8"));
    response
}

/// The worker id from the user name in the proxy address. The header never goes on.
fn take_worker(headers: &mut HeaderMap) -> Option<String> {
    let value = headers.remove(header::PROXY_AUTHORIZATION)?;
    let encoded = value.to_str().ok()?.strip_prefix("Basic ")?;
    let decoded = base64::engine::general_purpose::STANDARD.decode(encoded.trim()).ok()?;
    let text = String::from_utf8(decoded).ok()?;
    stats::worker_id(text.split(':').next().unwrap_or(""))
}

impl HttpHandler for Handler {
    async fn handle_request(&mut self, _ctx: &HttpContext, mut req: Request<Body>) -> RequestOrResponse {
        if let Some(id) = take_worker(req.headers_mut()) {
            self.worker = Some(id);
        }
        req.headers_mut().remove("proxy-connection");
        if req.method() == Method::CONNECT {
            return req.into();
        }
        let uri = req.uri().clone();
        let port = uri.port_u16().unwrap_or(if uri.scheme_str() == Some("https") { 443 } else { 80 });
        if self.shared.refuse_source_downloads
            && let Some(note) = rules::refusal(req.headers(), &uri.to_string())
            && !(self.shared.index_refuses_jobs)(&self.shared.graph_tool)
        {
            self.count(Counts { refused: 1, ..Counts::default() });
            return refused(note).into();
        }
        let local = match uri.host() {
            Some(host) => !self.public_tunnel && self.shared.local(host, port).await,
            None => true,
        };
        let usage = if local { rules::Use::Pass } else { rules::for_request(req.method(), req.headers()) };
        if usage == rules::Use::Pass {
            self.count(Counts { passed: 1, ..Counts::default() });
            return req.into();
        }
        let key = rules::key(req.method(), &uri.to_string());
        if usage == rules::Use::Cache
            && let Some(response) = self.hit(&key, req.headers()).await
        {
            return response.into();
        }
        self.pending = Some(Pending { key, request: req.headers().clone() });
        req.into()
    }

    async fn handle_response(&mut self, _ctx: &HttpContext, res: Response<Body>) -> Response<Body> {
        let Some(pending) = self.pending.take() else { return res };
        self.count(Counts { misses: 1, ..Counts::default() });
        let limits = self.shared.store.limits();
        let length = res.headers().get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
        let headers = stored_headers(res.headers());
        let sink = match headers {
            Some(headers) if rules::storable(res.status(), res.headers()) && length.is_none_or(|l| l <= limits.max_entry) => {
                let names = rules::vary_names(res.headers());
                let meta = Meta { key: pending.key, vary: rules::vary_values(&names, &pending.request), status: res.status().as_u16(), headers, stored: now(), size: 0 };
                let (sender, receiver) = mpsc::unbounded_channel();
                tokio::spawn(keep(self.shared.clone(), self.worker.clone(), meta, receiver));
                Some(sender)
            }
            _ => None,
        };
        let (parts, body) = res.into_parts();
        let tee = Tee { inner: body, sink, limit: limits.max_entry, seen: 0, shared: self.shared.clone(), worker: self.worker.clone() };
        Response::from_parts(parts, Body::from(BoxBody::new(tee)))
    }

    async fn handle_error(&mut self, _ctx: &HttpContext, err: hudsucker::hyper_util::client::legacy::Error) -> Response<Body> {
        tracing::debug!("web cache: request failed: {err:?}");
        let mut response = Response::new(Body::from(format!("scratchcrew web cache: the request failed: {err}\n")));
        *response.status_mut() = StatusCode::BAD_GATEWAY;
        response
    }

    async fn should_intercept_connect(&mut self, _ctx: &HttpContext, req: &Request<Body>) -> bool {
        let Some(authority) = req.uri().authority() else { return false };
        let public = !self.shared.local(authority.host(), authority.port_u16().unwrap_or(443)).await;
        if !public {
            self.count(Counts { passed: 1, ..Counts::default() });
        }
        self.public_tunnel = public;
        public
    }
}

fn stored_headers(headers: &HeaderMap) -> Option<Vec<(String, String)>> {
    let mut kept = Vec::new();
    for (name, value) in headers {
        let name = name.as_str();
        if rules::not_stored(name) {
            continue;
        }
        kept.push((name.to_string(), value.to_str().ok()?.to_string()));
    }
    Some(kept)
}

enum Piece {
    Data(Bytes),
    End(u64),
}

async fn keep(shared: Arc<Shared>, worker: Option<String>, mut meta: Meta, mut pieces: mpsc::UnboundedReceiver<Piece>) {
    let (id, part) = shared.store.begin();
    let mut file = tokio::fs::File::create(&part).await.ok();
    let mut written = 0u64;
    while let Some(piece) = pieces.recv().await {
        match piece {
            Piece::Data(bytes) => {
                if let Some(f) = &mut file
                    && f.write_all(&bytes).await.is_err()
                {
                    file = None;
                }
                written += bytes.len() as u64;
            }
            Piece::End(size) => {
                let flushed = match &mut file {
                    Some(f) => f.flush().await.is_ok(),
                    None => false,
                };
                drop(file);
                if flushed && written == size {
                    meta.size = size;
                    let store_shared = shared.clone();
                    let kept = tokio::task::spawn_blocking(move || store_shared.store.commit(&id, meta, now())).await;
                    match kept {
                        Ok(Ok(())) => shared.stats.add(worker.as_deref(), Counts { stored: 1, ..Counts::default() }),
                        Ok(Err(e)) => tracing::warn!("web cache: cannot store an answer: {e:#}"),
                        Err(e) => tracing::warn!("web cache: cannot store an answer: {e}"),
                    }
                    return;
                }
                break;
            }
        }
    }
    #[expect(clippy::let_underscore_must_use, reason = "a part that stays is removed when the store opens")]
    let _ = tokio::fs::remove_file(&part).await;
}

struct Tee {
    inner: Body,
    sink: Option<mpsc::UnboundedSender<Piece>>,
    limit: u64,
    seen: u64,
    shared: Arc<Shared>,
    worker: Option<String>,
}

impl Tee {
    fn finish(&mut self) {
        if let Some(sink) = self.sink.take() {
            #[expect(clippy::let_underscore_must_use, reason = "a keeper that ended does not store the answer, and the client still gets it")]
            let _ = sink.send(Piece::End(self.seen));
        }
    }
}

impl HttpBody for Tee {
    type Data = Bytes;
    type Error = hudsucker::Error;

    fn poll_frame(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        let this = self.get_mut();
        let polled = Pin::new(&mut this.inner).poll_frame(cx);
        match &polled {
            Poll::Ready(Some(Ok(frame))) => {
                if let Some(data) = frame.data_ref() {
                    this.seen += data.len() as u64;
                    if this.seen > this.limit {
                        this.sink = None;
                    } else if let Some(sink) = &this.sink {
                        #[expect(clippy::let_underscore_must_use, reason = "a keeper that ended does not store the answer, and the client still gets it")]
                        let _ = sink.send(Piece::Data(data.clone()));
                    }
                }
                // hyper stops asking once the body says that it ended.
                if this.inner.is_end_stream() {
                    this.finish();
                }
            }
            Poll::Ready(Some(Err(_))) => this.sink = None,
            Poll::Ready(None) => this.finish(),
            Poll::Pending => {}
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

impl Drop for Tee {
    fn drop(&mut self) {
        // An empty body is never asked for a piece. A client that left early ends the body without an end.
        if self.inner.is_end_stream() {
            self.finish();
        }
        self.shared.stats.add(self.worker.as_deref(), Counts { miss_bytes: self.seen, ..Counts::default() });
    }
}

pub fn prepare(options: &Options) -> Result<(ca::Authority, PathBuf)> {
    let authority = ca::load_or_create(&options.state_dir)?;
    let bundle = ca::write_bundle(&options.state_dir, &authority)?;
    Ok((authority, bundle))
}

pub async fn serve(options: Options, listener: tokio::net::TcpListener, cancel: CancellationToken) -> Result<()> {
    let (authority, bundle) = prepare(&options)?;
    let store = Store::open(&options.cache_dir, options.limits, now())?;
    let stats = Stats::open(&options.state_dir.join(stats::FILE));
    let shared = Arc::new(Shared {
        store,
        stats,
        bypass: options.bypass_hosts.clone(),
        public: options.public_hosts.clone(),
        refuse_source_downloads: options.refuse_source_downloads,
        graph_tool: options.graph_tool.clone(),
        index_refuses_jobs: options.index_refuses_jobs,
    });

    // The sites are checked against the system store, which SSL_CERT_FILE and SSL_CERT_DIR replace.
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(ca::system_roots());
    let tls =
        ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider())).with_safe_default_protocol_versions()?.with_root_certificates(roots).with_no_client_auth();
    let connector = hyper_rustls::HttpsConnectorBuilder::new().with_tls_config(tls.clone()).https_or_http().enable_http1().build();
    let handler = Handler { shared: shared.clone(), worker: None, public_tunnel: false, pending: None };
    let proxy = Proxy::builder()
        .with_listener(listener)
        .with_ca(RcgenAuthority::new(authority.issuer, 1000, aws_lc_rs::default_provider()))
        .with_http_connector(connector)
        .with_http_handler(handler)
        .with_websocket_connector(Connector::Rustls(Arc::new(tls)))
        .with_graceful_shutdown(cancel.clone().cancelled_owned())
        .build()
        .context("cannot build the web cache proxy")?;
    tracing::info!("web cache proxy is on, CA bundle at {}", bundle.display());

    let flusher = {
        let (shared, cancel) = (shared.clone(), cancel.clone());
        tokio::spawn(async move {
            loop {
                let stop = tokio::select! {
                    () = cancel.cancelled() => true,
                    () = tokio::time::sleep(Duration::from_secs(5)) => false,
                };
                let usage = shared.store.usage();
                let flush = shared.clone();
                #[expect(clippy::let_underscore_must_use, reason = "a flush that failed loses only numbers of the statistics")]
                let _ = tokio::task::spawn_blocking(move || flush.stats.flush(usage)).await;
                if stop {
                    break;
                }
            }
        })
    };
    let result = proxy.start().await.context("the web cache proxy stopped");
    cancel.cancel();
    #[expect(clippy::let_underscore_must_use, reason = "the result of the proxy is the result, and the flusher only has to end")]
    let _ = flusher.await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared(public: &[&str]) -> (Shared, PathBuf) {
        let dir = std::env::temp_dir().join(format!("scratchcrew-local-{}", crate::paths::random_hex(6)));
        let store = Store::open(&dir, Limits { max_age: 1, max_entry: 1, max_total: 1 }, 0).unwrap();
        let stats = Stats::open(&dir.join("stats.json"));
        let public = public.iter().map(|s| s.to_string()).collect();
        (
            Shared {
                store,
                stats,
                bypass: vec!["models.example".into()],
                public,
                refuse_source_downloads: true,
                graph_tool: PathBuf::new(),
                index_refuses_jobs: crate::index::memory::refuses_jobs,
            },
            dir,
        )
    }

    #[tokio::test]
    async fn local_hosts_are_never_opened() {
        let (shared_hosts, dir) = shared(&[]);
        for host in ["models.example", "Models.Example.", "localhost", "a.localhost", "127.0.0.1", "10.1.2.3", "192.168.1.1", "[::1]", "fd00::1"] {
            assert!(shared_hosts.local(host, 443).await, "{host}");
        }
        assert!(!shared_hosts.local("8.8.8.8", 443).await);
        assert!(!shared_hosts.local("2001:4860::8888", 443).await);
        std::fs::remove_dir_all(dir).unwrap();
        let (test_hosts, dir) = shared(&["localhost:8443"]);
        assert!(!test_hosts.local("localhost", 8443).await);
        assert!(test_hosts.local("localhost", 443).await);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_worker_comes_from_the_proxy_address() {
        let mut headers = HeaderMap::new();
        let login = base64::engine::general_purpose::STANDARD.encode("w-17-42:");
        headers.insert(header::PROXY_AUTHORIZATION, format!("Basic {login}").parse().unwrap());
        assert_eq!(take_worker(&mut headers).as_deref(), Some("w-17-42"));
        assert!(headers.is_empty());
    }

    #[test]
    fn no_variables_without_a_running_proxy() {
        let mut config = Config::default();
        assert!(worker_env(&config, "w-1").is_empty());
        config.llm.base_url = "http://models.example:4000/v1".into();
        assert_eq!(model_hosts(&config), ["models.example"]);
        config.web_cache.enabled = true;
        config.web_cache.listen = "127.0.0.1:1".into();
        assert!(worker_env(&config, "w-1").is_empty());
    }
}
