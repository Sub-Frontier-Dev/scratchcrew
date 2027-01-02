//! Web search through SearXNG, with a shared cache, a request queue, and optional ordered engine
//! fallback tiers cooled down for `TIER_COOLDOWN` after engine failures. A search server that fails
//! for each search answers at once (`reach`).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde::Deserialize;
use tokio::sync::{Mutex, Semaphore};
use tokio::time::Instant;

use crate::reach::{self, Cause, Reach};
use scratchcrew_config::config::{Config, SearchEngineTier};

const MAX_WAITING: usize = 60;
const TIER_COOLDOWN: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Deserialize)]
pub struct Query {
    pub query: String,
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub time_range: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub max_results: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct Hit {
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub content: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Reply {
    #[serde(default)]
    results: Vec<Hit>,
    #[serde(default)]
    unresponsive_engines: Vec<serde_json::Value>,
}

pub struct Search {
    /// What the searches found out about the search server.
    pub reach: Reach,
    client: reqwest::Client,
    base: String,
    cache: moka::future::Cache<String, Arc<Vec<Hit>>>,
    last_start: Mutex<Option<Instant>>,
    parallel: Semaphore,
    waiting: AtomicUsize,
    min_interval: Duration,
    tiers: Vec<String>,
    tier_cooldowns: std::sync::Mutex<Vec<Option<Cooldown>>>,
}

#[derive(Debug, Clone, Copy)]
struct Cooldown {
    set_at: Instant,
    until: Instant,
}

struct Waiting<'a>(&'a AtomicUsize);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Search {
    pub fn new(base: &str, min_interval: Duration, tiers: &[SearchEngineTier]) -> reqwest::Result<Search> {
        let joined: Vec<String> = tiers.iter().map(|tier| tier.joined().to_string()).collect();
        let tier_cooldowns = std::sync::Mutex::new(vec![None; joined.len()]);
        Ok(Search {
            reach: Reach::default(),
            client: reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(30)).build()?,
            base: base.trim_end_matches('/').to_string(),
            cache: moka::future::Cache::builder().max_capacity(500).time_to_live(Duration::from_secs(24 * 3600)).build(),
            last_start: Mutex::new(None),
            parallel: Semaphore::new(2),
            waiting: AtomicUsize::new(0),
            min_interval,
            tiers: joined,
            tier_cooldowns,
        })
    }

    pub async fn search(&self, q: &Query) -> Result<String, Failure> {
        let text = q.query.trim();
        if text.is_empty() {
            return Err(Failure::Failed("the query is empty".into()));
        }
        let page = q.page.unwrap_or(1).clamp(1, 10);
        let key = format!("{text}\u{1}{page}\u{1}{:?}\u{1}{:?}", q.time_range, q.language);
        let hits = match self.cache.get(&key).await {
            Some(hits) => hits,
            None => {
                if let Some(closed) = self.reach.refuses(Some(&key)) {
                    return Err(Failure::Closed(closed));
                }
                // Equal searches that run at the same time share one request and one Reach record. Errors are not cached.
                let reach = &self.reach;
                let key_for_reach = key.clone();
                let asked = self
                    .cache
                    .try_get_with(key.clone(), async move {
                        let outcome = self.request(q, text, page).await;
                        match &outcome {
                            Ok(_) => reach.record(&key_for_reach, reach::Outcome::Reached),
                            Err(e) => e.reach.into_iter().for_each(|r| reach.record(&key_for_reach, r)),
                        }
                        outcome
                    })
                    .await;
                asked.map_err(|e: Arc<Asked>| Failure::Failed(e.text.clone()))?
            }
        };

        if hits.is_empty() {
            return Ok("No results.".into());
        }
        let limit = q.max_results.unwrap_or(8).clamp(1, 20);
        let mut out = String::new();
        for (i, hit) in hits.iter().take(limit).enumerate() {
            let snippet: String = hit.content.as_deref().unwrap_or("").chars().take(400).collect();
            out.push_str(&format!("{}. {}\n   {}\n   {}\n", i + 1, one_line(&hit.title), hit.url, one_line(&snippet)));
        }
        Ok(out)
    }

    async fn request(&self, q: &Query, text: &str, page: u32) -> Result<Arc<Vec<Hit>>, Asked> {
        if self.waiting.fetch_add(1, Ordering::SeqCst) >= MAX_WAITING {
            self.waiting.fetch_sub(1, Ordering::SeqCst);
            return Err(Asked { text: "the search queue is full, try again in a minute".into(), reach: None });
        }
        let _waiting = Waiting(&self.waiting);
        if self.tiers.is_empty() {
            return self.request_tier(q, text, page, None).await;
        }
        let (indices, all_cooled) = {
            let cooldowns = self.tier_cooldowns.lock().unwrap_or_else(|p| p.into_inner());
            active_tier_indices(&cooldowns, Instant::now())
        };
        let mut engine_errors = Vec::new();
        for idx in indices {
            if !all_cooled && !engine_errors.is_empty() && self.is_tier_cooled(idx, Instant::now()) {
                continue;
            }
            let engines = self.tiers.get(idx).map(String::as_str);
            let started = Instant::now();
            match self.request_tier(q, text, page, engines).await {
                Ok(hits) => {
                    self.clear_tier_cooldown(idx, started);
                    return Ok(hits);
                }
                Err(asked) if asked.reach == Some(reach::Outcome::Failed(Cause::Engines)) => {
                    let now = Instant::now();
                    self.cool_tier(idx, now);
                    engine_errors.push(asked.text);
                }
                Err(asked) => return Err(asked),
            }
        }
        Err(Asked { text: engine_errors.join("; "), reach: Some(reach::Outcome::Failed(Cause::Engines)) })
    }

    fn is_tier_cooled(&self, idx: usize, now: Instant) -> bool {
        self.tier_cooldowns.lock().unwrap_or_else(|p| p.into_inner()).get(idx).and_then(|c| *c).is_some_and(|c| now < c.until)
    }

    fn cool_tier(&self, idx: usize, now: Instant) {
        if let Some(slot) = self.tier_cooldowns.lock().unwrap_or_else(|p| p.into_inner()).get_mut(idx) {
            *slot = Some(Cooldown { set_at: now, until: now + TIER_COOLDOWN });
        }
    }

    fn clear_tier_cooldown(&self, idx: usize, attempt_started: Instant) {
        if let Some(slot) = self.tier_cooldowns.lock().unwrap_or_else(|p| p.into_inner()).get_mut(idx)
            && slot.is_some_and(|c| c.set_at <= attempt_started)
        {
            *slot = None;
        }
    }

    async fn request_tier(&self, q: &Query, text: &str, page: u32, engines: Option<&str>) -> Result<Arc<Vec<Hit>>, Asked> {
        let _permit = self.parallel.acquire().await.map_err(|e| Asked { text: e.to_string(), reach: None })?;
        let failed = |text: String, cause: Cause| Asked { text, reach: Some(reach::Outcome::Failed(cause)) };
        {
            // Space the request starts, so public search engines do not block us.
            let mut last = self.last_start.lock().await;
            if let Some(previous) = *last {
                let gap = crate::fetch::jittered_interval(self.min_interval, self.min_interval / 2, rand::random::<u64>());
                tokio::time::sleep_until(previous + gap).await;
            }
            *last = Some(Instant::now());
        }
        let mut params = vec![("q", text.to_string()), ("format", "json".into()), ("pageno", page.to_string())];
        if let Some(engines) = engines {
            params.push(("engines", engines.to_string()));
        }
        if let Some(range) = q.time_range.as_deref().filter(|r| ["day", "week", "month", "year"].contains(r)) {
            params.push(("time_range", range.to_string()));
        }
        if let Some(language) = &q.language {
            params.push(("language", language.clone()));
        }
        let response = self.client.get(format!("{}/search", self.base)).query(&params).send().await.map_err(|e| {
            let cause = Cause::of_request(&e);
            failed(format!("cannot reach SearXNG at {} (run `scratchcrew up`): {e}", self.base), cause)
        })?;
        let status = response.status();
        let body = response.bytes().await.map_err(|e| failed(format!("SearXNG broke off its reply: {e}"), Cause::NoConnection))?;
        let answer = || Cause::of_answer(status.as_u16(), body.get(..PAGE_START).unwrap_or(&body));
        if !status.is_success() {
            return Err(failed(format!("SearXNG answered {status}"), answer()));
        }
        let reply: Reply = serde_json::from_slice(&body).map_err(|e| failed(format!("SearXNG sent an unreadable reply: {e}"), answer()))?;
        if reply.results.is_empty() && !reply.unresponsive_engines.is_empty() {
            let failing = serde_json::to_string(&reply.unresponsive_engines).unwrap_or_default();
            return Err(failed(format!("no results, because search engines failed: {failing}"), Cause::Engines));
        }
        Ok(Arc::new(reply.results))
    }
}

/// Returns indices of tiers not currently on cooldown and whether all tiers were cooled down.
/// If every tier is cooled down, returns all indices in order so callers still retry.
fn active_tier_indices(cooldowns: &[Option<Cooldown>], now: Instant) -> (Vec<usize>, bool) {
    let active: Vec<usize> = cooldowns.iter().enumerate().filter_map(|(i, c)| c.is_none_or(|c| now >= c.until).then_some(i)).collect();
    if active.is_empty() { ((0..cooldowns.len()).collect(), true) } else { (active, false) }
}

/// The most bytes of a reply that its cause compares.
const PAGE_START: usize = 2048;

/// Why a search gave no results.
#[derive(Debug)]
pub enum Failure {
    /// The search server failed for the last searches, so this one did not go out.
    Closed(reach::Closed),
    Failed(String),
}

/// A search that failed: the text for the agent, and what it found out about the search server.
/// None: the search did not go out.
#[derive(Debug)]
struct Asked {
    text: String,
    reach: Option<reach::Outcome>,
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// True if the search server runs. Workers call it before they start, because a stopped search
/// server makes every web search of a run fail. A real search asks other search engines and can
/// take several seconds on a server that works, so the health page of the server comes first.
pub async fn answers(config: &Config) -> bool {
    let base = config.searxng_url.trim_end_matches('/');
    let client = |seconds| reqwest::Client::builder().no_proxy().timeout(std::time::Duration::from_secs(seconds)).build();
    let Ok(quick) = client(5) else { return false };
    match quick.get(format!("{base}/healthz")).send().await {
        Ok(answer) if answer.status().is_success() => true,
        // A server without a health page answers 404, so one search decides.
        Ok(answer) if answer.status() == reqwest::StatusCode::NOT_FOUND => json_works(config).await,
        _ => false,
    }
}

/// True if the search server answers a search in JSON, as web_search asks for it. A server can
/// answer its health page and still refuse JSON, by its settings or its limiter. `scratchcrew serve`
/// checks it once at its start, because a search can take several seconds.
pub async fn json_works(config: &Config) -> bool {
    let base = config.searxng_url.trim_end_matches('/');
    let Ok(client) = reqwest::Client::builder().no_proxy().timeout(std::time::Duration::from_secs(15)).build() else { return false };
    let answer = client.get(format!("{base}/search?q=test&format=json")).send().await;
    match answer {
        Ok(answer) if answer.status().is_success() => answer.json::<serde_json::Value>().await.is_ok(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn server(router: axum::Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        format!("http://{address}")
    }

    #[tokio::test]
    async fn a_running_search_server_counts_also_when_its_search_is_slow() {
        use axum::routing::get;
        let healthy = server(axum::Router::new().route("/healthz", get(|| async { "OK" }))).await;
        let old = server(axum::Router::new().route("/search", get(|| async { "{}" }))).await;
        let config = |url: String| Config { searxng_url: url, ..Config::default() };
        assert!(answers(&config(healthy)).await);
        assert!(answers(&config(old)).await, "a server without a health page that searches");
        assert!(!answers(&config("http://127.0.0.1:1".into())).await);
        let refuses =
            server(axum::Router::new().route("/healthz", get(|| async { "OK" })).route("/search", get(|| async { (axum::http::StatusCode::FORBIDDEN, "format not allowed") })))
                .await;
        assert!(answers(&config(refuses.clone())).await, "the quick probe sees only the health page");
        assert!(!json_works(&config(refuses)).await, "the check of scratchcrew serve sees the refused JSON");
        assert!(json_works(&config(server(axum::Router::new().route("/search", get(|| async { "{}" }))).await)).await);
    }

    #[test]
    fn active_tier_indices_skips_cooled_tiers_unless_all_are_cooled() {
        let now = Instant::now();
        let future = Cooldown { set_at: now, until: now + Duration::from_secs(60) };
        let at_now = Cooldown { set_at: now - Duration::from_secs(60), until: now };
        assert_eq!(active_tier_indices(&[None, None, None], now), (vec![0, 1, 2], false));
        assert_eq!(active_tier_indices(&[Some(future), None, Some(at_now)], now), (vec![1, 2], false));
        assert_eq!(active_tier_indices(&[Some(future), Some(future)], now), (vec![0, 1], true));
    }

    #[tokio::test]
    async fn tiers_fall_back_on_engine_failure_and_skip_cooled_tiers() {
        use axum::extract::Query as AxumQuery;
        use axum::routing::get;
        use std::collections::HashMap;
        let calls = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = calls.clone();
        let url = server(axum::Router::new().route(
            "/search",
            get(move |AxumQuery(params): AxumQuery<HashMap<String, String>>| {
                let seen = seen.clone();
                async move {
                    let engines = params.get("engines").cloned().unwrap_or_default();
                    let query = params.get("q").cloned().unwrap_or_default();
                    seen.lock().unwrap().push(format!("{query}:{engines}"));
                    match query.as_str() {
                        "down" => (axum::http::StatusCode::INTERNAL_SERVER_ERROR, "boom".to_string()),
                        "empty" => (axum::http::StatusCode::OK, r#"{"results":[],"unresponsive_engines":[]}"#.to_string()),
                        "partial" => (
                            axum::http::StatusCode::OK,
                            r#"{"results":[{"url":"https://example.com","title":"Partial","content":"ok"}],"unresponsive_engines":[["duckduckgo","Suspended"]]}"#.to_string(),
                        ),
                        "allfail1" | "allfail2" | "allfail3" => (axum::http::StatusCode::OK, r#"{"results":[],"unresponsive_engines":[["eng","Suspended"]]}"#.to_string()),
                        _ if engines == "duckduckgo,bing" => (axum::http::StatusCode::OK, r#"{"results":[],"unresponsive_engines":[["duckduckgo","Suspended"]]}"#.to_string()),
                        _ => (axum::http::StatusCode::OK, r#"{"results":[{"url":"https://example.com","title":"Hit","content":"ok"}],"unresponsive_engines":[]}"#.to_string()),
                    }
                }
            }),
        ))
        .await;
        let tiers = vec![SearchEngineTier::try_from(vec!["duckduckgo".into(), "bing".into()]).unwrap(), SearchEngineTier::try_from(vec!["brave".into()]).unwrap()];
        let search = Search::new(&url, Duration::ZERO, &tiers).unwrap();
        let ask = |q: &str| Query { query: q.into(), page: None, time_range: None, language: None, max_results: None };

        // Partial results with unresponsive_engines still return without fallback or cooldown.
        assert!(search.search(&ask("partial")).await.unwrap().contains("Partial"));
        assert_eq!(calls.lock().unwrap().as_slice(), ["partial:duckduckgo,bing"]);
        calls.lock().unwrap().clear();

        // Genuine zero-hit query stops on tier 1 without calling tier 2.
        assert_eq!(search.search(&ask("empty")).await.unwrap(), "No results.");
        assert_eq!(calls.lock().unwrap().as_slice(), ["empty:duckduckgo,bing"]);
        calls.lock().unwrap().clear();

        // Server error stops immediately without retrying tier 2.
        assert!(matches!(search.search(&ask("down")).await, Err(Failure::Failed(_))));
        assert_eq!(calls.lock().unwrap().as_slice(), ["down:duckduckgo,bing"]);
        calls.lock().unwrap().clear();

        // Engine failure falls back to tier 2 and cools down tier 1 for the next query.
        assert!(search.search(&ask("first")).await.unwrap().contains("Hit"));
        assert_eq!(calls.lock().unwrap().as_slice(), ["first:duckduckgo,bing", "first:brave"]);
        calls.lock().unwrap().clear();

        assert!(search.search(&ask("second")).await.unwrap().contains("Hit"));
        assert_eq!(calls.lock().unwrap().as_slice(), ["second:brave"]);

        // An earlier success does not clear a newer cooldown.
        let before = Instant::now();
        search.cool_tier(1, before + Duration::from_millis(1));
        search.clear_tier_cooldown(1, before);
        assert!(search.is_tier_cooled(1, before + Duration::from_secs(10)));

        // Three failed queries close Reach, and empty tiers omit the engines parameter.
        let fresh = Search::new(&url, Duration::ZERO, &tiers).unwrap();
        for q in ["allfail1", "allfail2", "allfail3"] {
            assert!(matches!(fresh.search(&ask(q)).await, Err(Failure::Failed(msg)) if msg.contains("eng")));
        }
        assert!(matches!(fresh.search(&ask("blocked")).await, Err(Failure::Closed(_))));

        calls.lock().unwrap().clear();
        let plain = Search::new(&url, Duration::ZERO, &[]).unwrap();
        assert!(plain.search(&ask("plain")).await.unwrap().contains("Hit"));
        assert_eq!(calls.lock().unwrap().as_slice(), ["plain:"]);
    }
}
