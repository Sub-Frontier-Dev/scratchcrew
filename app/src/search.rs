//! Web search through SearXNG, with a shared cache and a request queue. A search server that fails
//! for each search answers at once (`reach`).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde::Deserialize;
use tokio::sync::{Mutex, Semaphore};
use tokio::time::Instant;

use crate::reach::{self, Cause, Reach};

const MAX_WAITING: usize = 60;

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
}

struct Waiting<'a>(&'a AtomicUsize);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Search {
    pub fn new(base: &str, min_interval: Duration) -> reqwest::Result<Search> {
        Ok(Search {
            reach: Reach::default(),
            client: reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(30)).build()?,
            base: base.trim_end_matches('/').to_string(),
            cache: moka::future::Cache::builder().max_capacity(500).time_to_live(Duration::from_secs(24 * 3600)).build(),
            last_start: Mutex::new(None),
            parallel: Semaphore::new(2),
            waiting: AtomicUsize::new(0),
            min_interval,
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
                if let Some(closed) = self.reach.closed() {
                    return Err(Failure::Closed(closed));
                }
                // Equal searches that run at the same time share one request. Errors are not cached.
                let asked = self.cache.try_get_with(key.clone(), self.request(q, text, page)).await;
                match &asked {
                    Ok(_) => self.reach.record(&key, reach::Outcome::Reached),
                    Err(e) => e.reach.into_iter().for_each(|outcome| self.reach.record(&key, outcome)),
                }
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
        let failed = |text: String, cause: Cause| Asked { text, reach: Some(reach::Outcome::Failed(cause)) };
        if self.waiting.fetch_add(1, Ordering::SeqCst) >= MAX_WAITING {
            self.waiting.fetch_sub(1, Ordering::SeqCst);
            return Err(Asked { text: "the search queue is full, try again in a minute".into(), reach: None });
        }
        let _waiting = Waiting(&self.waiting);
        let _permit = self.parallel.acquire().await.map_err(|e| Asked { text: e.to_string(), reach: None })?;
        {
            // Space the request starts, so public search engines do not block us.
            let mut last = self.last_start.lock().await;
            if let Some(previous) = *last {
                tokio::time::sleep_until(previous + self.min_interval).await;
            }
            *last = Some(Instant::now());
        }
        let mut params = vec![("q", text.to_string()), ("format", "json".into()), ("pageno", page.to_string())];
        if let Some(range) = q.time_range.as_deref().filter(|r| ["day", "week", "month", "year"].contains(r)) {
            params.push(("time_range", range.to_string()));
        }
        if let Some(language) = &q.language {
            params.push(("language", language.clone()));
        }
        let response = self.client.get(format!("{}/search", self.base)).query(&params).send().await.map_err(|e| {
            let cause = Cause::of_request(&e, &crate::fetch::error_chain(&e));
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
