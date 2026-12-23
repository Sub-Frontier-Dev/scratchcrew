//! What `scratchcrew serve` knows of a web tool that fails for a reason that does not depend on the
//! arguments of a call: a closed way to the web, or a search server that does not answer. It owns
//! the rule. After `SAME_FAILURES` failures in a row, for as many different keys and with one cause,
//! the tool counts as closed: for `RECHECK` after the last failure it does not try again, and it
//! answers at once with the cause. A call that reaches the other side opens it again. Users: the
//! tools web_fetch, web_search and code_index in `server.rs`, and the first message of a worker
//! (`delegate`), through the page `/reach` of the server. The texts are in `worker/prompts/web.md`.

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::prompts::Parts;

/// So many failures with one cause, each for another key, close a tool. Real sites that refuse a
/// client give pages that differ from site to site, so the same page from three sites comes from
/// the way between, such as a filter or a proxy.
pub const SAME_FAILURES: usize = 3;
/// How long a closed tool answers at once before one call tries again.
pub const RECHECK: Duration = Duration::from_secs(300);
/// The most keys that a run of failures remembers.
const MOST_KEYS: usize = 64;
/// The page `/reach` of the server.
pub const PAGE: &str = "reach";

/// Why a call did not reach the other side, without anything of its arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Cause {
    /// An answer with this status and a page with this hash of its start.
    Answer { status: u16, page: u64 },
    /// The name of the host does not resolve.
    NoName,
    /// The connection is refused.
    Refused,
    /// No answer in time.
    Timeout,
    /// The connection failed in another way.
    NoConnection,
    /// The search engines behind the search server failed.
    Engines,
}

impl Cause {
    /// The cause of a failed request of reqwest, from the typed sources of its error. Only a client
    /// with the resolver of the guard (`guard::PublicResolver`) tells a name that does not resolve.
    pub fn of_request(error: &reqwest::Error) -> Cause {
        if error.is_timeout() {
            return Cause::Timeout;
        }
        if matches!(crate::guard::NoAddress::of(error), Some(crate::guard::NoAddress::Lookup(_))) {
            return Cause::NoName;
        }
        let mut source = std::error::Error::source(error);
        while let Some(inner) = source {
            if inner.downcast_ref::<std::io::Error>().is_some_and(|io| io.kind() == std::io::ErrorKind::ConnectionRefused) {
                return Cause::Refused;
            }
            source = inner.source();
        }
        Cause::NoConnection
    }

    /// The cause of an answer with a status that refuses the client, from the start of its page.
    pub fn of_answer(status: u16, page: &[u8]) -> Cause {
        let text = String::from_utf8_lossy(page);
        let words: Vec<&str> = text.split_whitespace().collect();
        Cause::Answer { status, page: crate::index::hash(words.join(" ").as_bytes()) }
    }
}

/// The statuses of an answer that can come from the way between, such as a filter or a proxy, for
/// each address. Others, such as 404, show that the site itself answered.
pub fn refuses_client(status: u16) -> bool {
    matches!(status, 403 | 407 | 429 | 451 | 502 | 503 | 504)
}

/// What one call found out about the other side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The other side answered, also with an error of the address itself.
    Reached,
    Failed(Cause),
}

/// The evidence that a tool is closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Closed {
    pub cause: Cause,
    /// The failed calls in a row.
    pub calls: usize,
    /// The different keys among them: sites or searches.
    pub keys: usize,
}

/// The run of failures with one cause since the last call that reached the other side.
#[derive(Debug, Default)]
struct Run {
    cause: Option<Cause>,
    keys: Vec<String>,
    calls: usize,
    last: Option<Instant>,
}

fn record(run: &mut Run, key: &str, outcome: Outcome, now: Instant) {
    let Outcome::Failed(cause) = outcome else {
        *run = Run::default();
        return;
    };
    if run.cause != Some(cause) {
        *run = Run { cause: Some(cause), ..Run::default() };
    }
    if !run.keys.iter().any(|k| k == key) && run.keys.len() < MOST_KEYS {
        run.keys.push(key.to_string());
    }
    run.calls += 1;
    run.last = Some(now);
}

fn closed(run: &Run, now: Instant) -> Option<Closed> {
    let (cause, last) = (run.cause?, run.last?);
    (run.keys.len() >= SAME_FAILURES && now.duration_since(last) < RECHECK).then_some(Closed { cause, calls: run.calls, keys: run.keys.len() })
}

/// The memory of one tool, or of the tools that share one way.
#[derive(Debug, Default)]
pub struct Reach(Mutex<Run>);

impl Reach {
    /// The evidence if the tool is closed now. None: the next call goes out.
    pub fn closed(&self) -> Option<Closed> {
        closed(&self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner()), Instant::now())
    }

    /// Counts what a call for `key` found.
    pub fn record(&self, key: &str, outcome: Outcome) {
        record(&mut self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner()), key, outcome, Instant::now());
    }
}

/// The page `/reach` of the server: the tools that are closed now.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    /// web_fetch, and code_index of an address of the web.
    pub web: Option<Closed>,
    pub search: Option<Closed>,
}

/// The report of the server at `mcp`, the address of its MCP page, with the token of a worker.
pub async fn report(mcp: &str, token: &str) -> Result<Report> {
    let url = url::Url::parse(mcp).and_then(|u| u.join(PAGE)).with_context(|| format!("no address of the server in {mcp}"))?;
    let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(5)).build()?;
    let answer = client.get(url.clone()).bearer_auth(token).send().await.with_context(|| format!("cannot reach {url}"))?;
    let answer = answer.error_for_status().with_context(|| format!("{url} refused the request"))?;
    answer.json().await.with_context(|| format!("{url} sent no report"))
}

/// The texts of `worker/prompts/web.md`.
pub struct Texts(Parts);

impl Texts {
    pub fn load(worker_dir: &Path) -> Result<Texts> {
        Parts::load(worker_dir, "web.md").map(Texts)
    }

    fn cause(&self, cause: Cause) -> String {
        match cause {
            Cause::Answer { status, .. } => self.0.get("cause-answer", &[("STATUS", &status.to_string())]),
            Cause::NoName => self.0.get("cause-no-name", &[]),
            Cause::Refused => self.0.get("cause-refused", &[]),
            Cause::Timeout => self.0.get("cause-timeout", &[]),
            Cause::NoConnection => self.0.get("cause-no-connection", &[]),
            Cause::Engines => self.0.get("cause-engines", &[]),
        }
    }

    fn evidence(&self, part: &str, closed: &Closed) -> String {
        self.0.get(part, &[("CALLS", &closed.calls.to_string()), ("KEYS", &closed.keys.to_string()), ("CAUSE", &self.cause(closed.cause))])
    }

    /// The answer of `tool` in place of a call over the closed way to the web.
    pub fn web_closed(&self, tool: &str, closed: &Closed) -> String {
        self.0.get("web-closed", &[("TOOL", tool), ("EVIDENCE", &self.evidence("evidence-web", closed)), ("INSTEAD", &self.0.get("instead", &[]))])
    }

    /// The answer of web_search in place of a call of the closed search server.
    pub fn search_closed(&self, closed: &Closed) -> String {
        self.0.get("search-closed", &[("EVIDENCE", &self.evidence("evidence-search", closed)), ("INSTEAD", &self.0.get("instead", &[]))])
    }

    /// The section of the first message of a worker on the tools that do not work, or None if all
    /// work. `search_answered` is the check of the search server at the start of the worker.
    pub fn start(&self, report: &Report, search_answered: bool) -> Option<String> {
        let mut lines = Vec::new();
        if let Some(web) = &report.web {
            lines.push(self.0.get("start-web", &[("EVIDENCE", &self.evidence("evidence-web", web))]));
        }
        match (&report.search, search_answered) {
            (Some(search), _) => lines.push(self.0.get("start-search", &[("EVIDENCE", &self.evidence("evidence-search", search))])),
            (None, false) => lines.push(self.0.get("start-search", &[("EVIDENCE", &self.0.get("evidence-search-start", &[]))])),
            (None, true) => {}
        }
        (!lines.is_empty()).then(|| self.0.get("start", &[("LINES", &lines.join("\n")), ("INSTEAD", &self.0.get("instead", &[]))]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCKED: Cause = Cause::Answer { status: 403, page: 1 };

    #[test]
    fn the_same_failure_from_different_keys_closes_a_tool_for_a_while() {
        let start = Instant::now();
        let mut run = Run::default();
        record(&mut run, "a:443", Outcome::Failed(BLOCKED), start);
        record(&mut run, "a:443", Outcome::Failed(BLOCKED), start);
        record(&mut run, "b:443", Outcome::Failed(BLOCKED), start);
        assert_eq!(closed(&run, start), None, "three calls, but to two sites");
        record(&mut run, "c:443", Outcome::Failed(BLOCKED), start);
        assert_eq!(closed(&run, start), Some(Closed { cause: BLOCKED, calls: 4, keys: 3 }));
        assert!(closed(&run, start + RECHECK - Duration::from_secs(1)).is_some());
        assert_eq!(closed(&run, start + RECHECK), None, "after a while one call goes out");
        record(&mut run, "d:443", Outcome::Failed(BLOCKED), start + RECHECK);
        assert!(closed(&run, start + RECHECK).is_some(), "the same failure closes it again at once");
        record(&mut run, "e:443", Outcome::Reached, start + RECHECK);
        assert_eq!(closed(&run, start + RECHECK), None, "a call that reached its site opens it");
    }

    #[test]
    fn failures_with_different_causes_or_an_answer_between_do_not_close_a_tool() {
        let now = Instant::now();
        for outcomes in [
            vec![("a", Outcome::Failed(BLOCKED)), ("b", Outcome::Failed(Cause::Answer { status: 403, page: 2 })), ("c", Outcome::Failed(BLOCKED))],
            vec![("a", Outcome::Failed(BLOCKED)), ("b", Outcome::Failed(BLOCKED)), ("c", Outcome::Reached), ("d", Outcome::Failed(BLOCKED))],
            vec![("a", Outcome::Failed(Cause::NoName)), ("b", Outcome::Failed(Cause::Timeout)), ("c", Outcome::Failed(Cause::NoName))],
        ] {
            let mut run = Run::default();
            for (key, outcome) in &outcomes {
                record(&mut run, key, *outcome, now);
            }
            assert_eq!(closed(&run, now), None, "{outcomes:?}");
        }
        let mut run = Run::default();
        for key in ["a", "b", "c"] {
            record(&mut run, key, Outcome::Failed(Cause::NoName), now);
        }
        assert_eq!(closed(&run, now), Some(Closed { cause: Cause::NoName, calls: 3, keys: 3 }), "no name resolves for three sites");
    }

    #[test]
    fn a_page_counts_by_its_words() {
        assert_eq!(Cause::of_answer(403, b"blocked  by the\nsandbox\n"), Cause::of_answer(403, b"blocked by the sandbox"));
        assert_ne!(Cause::of_answer(403, b"blocked by the sandbox"), Cause::of_answer(403, b"Ray ID 8f2a"));
        assert_ne!(Cause::of_answer(403, b"x"), Cause::of_answer(503, b"x"));
        assert!(refuses_client(403) && refuses_client(407) && refuses_client(503));
        assert!(!refuses_client(404) && !refuses_client(410) && !refuses_client(500));
    }

    #[test]
    fn the_texts_name_the_cause_and_the_way_instead() {
        let texts = Texts::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../worker")).unwrap();
        let closed = Closed { cause: Cause::Answer { status: 403, page: 7 }, calls: 5, keys: 3 };
        let answer = texts.web_closed("web_fetch", &closed);
        assert!(answer.starts_with("web_fetch did not try the web: the last 5 calls of web_fetch, to 3 different sites, failed the same way, with the answer 403"), "{answer}");
        assert!(answer.contains("code_index with a folder on this computer"), "{answer}");
        let search = texts.search_closed(&Closed { cause: Cause::Refused, calls: 3, keys: 3 });
        assert!(search.starts_with("web_search did not ask the search server: the last 3 searches failed the same way, because the connection is refused."), "{search}");
        assert_eq!(texts.start(&Report::default(), true), None, "all tools work");
        let start = texts.start(&Report { web: Some(closed), search: None }, false).unwrap();
        assert!(start.starts_with("## The web\n\n"), "{start}");
        assert!(start.contains("- the web: the last 5 calls of web_fetch"), "{start}");
        assert!(start.contains("commands that download from the web fail the same way."), "{start}");
        assert!(start.contains("- web_search: the search server did not answer at the start of this worker."), "{start}");
    }
}
