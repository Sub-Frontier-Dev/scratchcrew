//! The web cache proxy against a local HTTPS site with its own certificate authority. No network.
//!
//! The proxy trusts the site only through SSL_CERT_FILE, as with a filtering proxy that only the
//! system store trusts. That variable belongs to the whole process, so this file has one test.

use scratchcrew_testing::Folder;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use hudsucker::hyper::body::Incoming;
use hudsucker::hyper::server::conn::http1;
use hudsucker::hyper::service::service_fn;
use hudsucker::hyper::{Request, Response};
use hudsucker::hyper_util::rt::TokioIo;
use hudsucker::rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use hudsucker::rustls::ServerConfig;
use hudsucker::rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use scratchcrew_webcache::webcache::{self, Options, store::Limits};
use tokio_util::sync::CancellationToken;

/// A site at https://localhost:PORT. It counts the requests for each path.
async fn site(counts: Arc<[AtomicUsize; 3]>) -> (u16, String) {
    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca_cert = ca_params.self_signed(&ca_key).unwrap();
    let issuer = Issuer::new(ca_params, ca_key);
    let key = KeyPair::generate().unwrap();
    let cert = CertificateParams::new(vec!["localhost".to_string()]).unwrap().signed_by(&key, &issuer).unwrap();
    let mut config = ServerConfig::builder_with_provider(Arc::new(hudsucker::rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.der().clone()], PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.serialize_der())))
        .unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else { return };
            let (acceptor, counts) = (acceptor.clone(), counts.clone());
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(tcp).await else { return };
                let service = service_fn(move |request: Request<Incoming>| {
                    let counts = counts.clone();
                    async move {
                        let path = request.uri().path();
                        let which = ["/file", "/private", "/big"].iter().position(|p| *p == path).unwrap_or(0);
                        counts[which].fetch_add(1, Ordering::SeqCst);
                        let control = if which == 1 { "private" } else { "public, max-age=60" };
                        // The big body is larger than one stored answer may be.
                        let body = "x".repeat(if which == 2 { 3 << 20 } else { 100_000 });
                        Ok::<_, std::convert::Infallible>(
                            Response::builder()
                                .header("cache-control", control)
                                .header("set-cookie", "bot=1")
                                .body(http_body_util::Full::new(hudsucker::hyper::body::Bytes::from(body)))
                                .unwrap(),
                        )
                    }
                });
                #[expect(clippy::let_underscore_must_use, reason = "a client that closed the connection first is no error")]
                let _ = http1::Builder::new().serve_connection(TokioIo::new(tls), service).await;
            });
        }
    });
    (port, ca_cert.pem())
}

#[test]
fn a_second_get_comes_from_the_cache() {
    let dir = Folder::new("scratchcrew-web-cache");
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let counts = Arc::new([AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0)]);
    let (port, site_ca) = runtime.block_on(site(counts.clone()));
    let roots = dir.join("roots.pem");
    std::fs::write(&roots, &site_ca).unwrap();
    // SAFETY: no other thread reads the environment now. The site above only waits for connections.
    unsafe { std::env::set_var("SSL_CERT_FILE", &roots) };

    let options = Options {
        limits: Limits { max_age: 3600, max_entry: 1 << 20, max_total: 1 << 24 },
        cache_dir: dir.join("cache"),
        state_dir: dir.join("state"),
        bypass_hosts: Vec::new(),
        public_hosts: vec!["localhost".into()],
        refuse_source_downloads: true,
        graph_tool: std::path::PathBuf::from("/nonexistent/codebase-memory-mcp"),
        index_refuses_jobs: scratchcrew_index::index::memory::refuses_jobs,
    };
    let (authority, bundle) = webcache::prepare(&options).unwrap();
    let bundle = std::fs::read_to_string(bundle).unwrap();
    assert!(bundle.contains(site_ca.trim()) && bundle.contains(authority.cert_pem.trim()), "the bundle lacks a certificate");

    runtime.block_on(async {
        let cancel = CancellationToken::new();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_port = listener.local_addr().unwrap().port();
        let proxy = tokio::spawn(webcache::serve(options.clone(), listener, cancel.clone()));

        // The client trusts only the authority of the proxy, so each answer passed through it.
        let client = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://w-test-1@127.0.0.1:{proxy_port}")).unwrap())
            .tls_certs_only([reqwest::Certificate::from_pem(authority.cert_pem.as_bytes()).unwrap()])
            .build()
            .unwrap();
        let get = |path: &str| client.get(format!("https://localhost:{port}{path}")).send();

        let first = get("/file").await.unwrap();
        assert_eq!(first.status(), 200);
        assert!(first.headers().get("x-scratchcrew-cache").is_none());
        assert!(first.headers().get("set-cookie").is_some());
        assert_eq!(first.text().await.unwrap().len(), 100_000);
        // The answer goes into the store just after its body ended.
        let stored = || std::fs::read_dir(&options.cache_dir).unwrap().flatten().any(|e| e.path().extension().is_some_and(|x| x == "json"));
        for _ in 0..100 {
            if stored() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let second = get("/file").await.unwrap();
        assert_eq!(second.headers().get("x-scratchcrew-cache").map(|v| v.to_str().unwrap()), Some("hit"));
        // The cookie was for the first client only.
        assert!(second.headers().get("set-cookie").is_none());
        assert_eq!(second.text().await.unwrap().len(), 100_000);
        assert_eq!(counts[0].load(Ordering::SeqCst), 1, "the site saw the cached request again");

        // An answer marked private is never stored.
        for _ in 0..2 {
            let private = get("/private").await.unwrap();
            assert!(private.headers().get("x-scratchcrew-cache").is_none());
            private.text().await.unwrap();
        }
        assert_eq!(counts[1].load(Ordering::SeqCst), 2);
        // A body above max_entry streams through whole and is not stored.
        for _ in 0..2 {
            let big = get("/big").await.unwrap();
            assert!(big.headers().get("x-scratchcrew-cache").is_none());
            assert_eq!(big.text().await.unwrap().len(), 3 << 20);
        }
        assert_eq!(counts[2].load(Ordering::SeqCst), 2);

        // A script that downloads single files of a repository gets the code_index call instead.
        // The proxy answers itself, so no request leaves this computer.
        let script = reqwest::Client::builder().proxy(reqwest::Proxy::all(format!("http://w-test-1@127.0.0.1:{proxy_port}")).unwrap()).user_agent("curl/8.11.1").build().unwrap();
        let refused = script.get("http://raw.githubusercontent.com/owner/tool/v1.2.3/src/a.c").send().await.unwrap();
        assert_eq!(refused.status(), 403);
        let note = refused.text().await.unwrap();
        assert!(note.contains(r#"source "https://github.com/owner/tool@v1.2.3""#), "{note}");

        // A request to this computer itself is refused, plain and as a tunnel: the proxy runs outside
        // the network of the workers, and would lead them to each service of the computer. The site
        // of this test counts as public only by the name `localhost`.
        let before: Vec<usize> = counts.iter().map(|count| count.load(Ordering::SeqCst)).collect();
        let own = script.get(format!("http://127.0.0.1:{port}/file")).send().await.unwrap();
        assert_eq!(own.status(), 403);
        let note = own.text().await.unwrap();
        assert!(note.starts_with("The web cache of scratchcrew passes no request on to the computer that it runs on"), "{note}");
        let tunnel = client.get(format!("https://127.0.0.1:{port}/file")).send().await;
        assert!(tunnel.is_err(), "a tunnel to this computer: {tunnel:?}");
        let after: Vec<usize> = counts.iter().map(|count| count.load(Ordering::SeqCst)).collect();
        assert_eq!(before, after, "no request reached the site");

        cancel.cancel();
        proxy.await.unwrap().unwrap();
    });

    let stats = webcache::stats::read(&options.state_dir.join(webcache::stats::FILE)).unwrap();
    let worker = &stats.workers["w-test-1"].counts;
    assert_eq!((worker.hits, worker.stored), (1, 1));
    assert_eq!(worker.hit_bytes, 100_000);
    assert_eq!(worker.misses, 5);
    // The download of the script, and the plain request and the tunnel to this computer. A tunnel
    // that the proxy passed on fails at the client too, so only this count shows the refusal.
    assert_eq!(worker.refused, 3);
    assert_eq!(stats.entries, 1);
}
