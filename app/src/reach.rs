//! What `scratchcrew serve` knows of a web tool that fails for a reason that does not depend on the
//! arguments of a call: a closed way to the web, or a search server that does not answer. It owns
//! the rule. After `SAME_FAILURES` failures in a row, for as many different keys and with one cause,
//! the tool counts as closed: for `RECHECK` after the last failure it does not try again, and it
//! answers at once with the cause. A key that answered before still goes out, because a filter can
//! close some sites and let others through. A call that reaches a new key opens it again. While
//! the last calls failed, calls go out one at a time, so that a burst of calls stops at the rule.
//! Users: the tools of `server.rs`, and through the page `/reach` of the server the start of a worker
//! (`delegate`) and the note after a command (`web_note`). Other processes of scratchcrew that go to
//! the web, such as a provider of the code index, learn it from `CLOSED_VAR` (`refusal_for`). The
//! texts are in `worker/prompts/web.md`.

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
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
/// How long before the end of `RECHECK` the server asks the last address that failed once more
/// (`Reach::take_recheck`), so that a way that stays closed stays known as closed, and a way that
/// opened again is known at once, without a call of a worker.
pub const RECHECK_AHEAD: Duration = Duration::from_secs(60);
/// The most keys that a run of failures remembers.
const MOST_KEYS: usize = 64;
/// The most keys that answered which the memory keeps. The oldest goes first.
const MOST_REACHED: usize = 256;
/// The most keys that answered which a text names.
const MOST_SHOWN: usize = 10;
/// The page `/reach` of the server.
pub const PAGE: &str = "reach";
/// The variable that a child process of scratchcrew gets while the way to the web is closed: the
/// JSON of `Closed`. A download of the child then stops at once, unless its site answered before.
pub const CLOSED_VAR: &str = "SCRATCHCREW_WEB_CLOSED";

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
    /// Keys that answered before, the latest first: their calls still go out. At most `MOST_SHOWN`.
    #[serde(default)]
    pub reached: Vec<String>,
}

/// The run of failures with one cause since the last call that reached the other side.
#[derive(Debug, Default)]
struct Run {
    cause: Option<Cause>,
    keys: Vec<String>,
    calls: usize,
    last: Option<Instant>,
    /// The address of the last failed call, which the recheck asks again.
    address: Option<String>,
    /// When the recheck took the address last.
    rechecked: Option<Instant>,
}

/// What a tool knows: the run of failures, and the keys that answered during this process.
#[derive(Debug, Default)]
struct Memory {
    run: Run,
    /// The oldest first.
    reached: Vec<String>,
}

fn record(memory: &mut Memory, key: &str, address: Option<&str>, outcome: Outcome, now: Instant) {
    let Memory { run, reached } = memory;
    let Outcome::Failed(cause) = outcome else {
        // A key that answered before goes out while the tool is closed, and its answer shows
        // nothing about the other keys.
        let let_through = closed(run, now).is_some() && reached.iter().any(|k| k == key);
        if !let_through {
            *run = Run::default();
        }
        reached.retain(|k| k != key);
        if reached.len() >= MOST_REACHED {
            reached.remove(0);
        }
        reached.push(key.to_string());
        return;
    };
    if run.cause == Some(cause) {
        reached.retain(|k| k != key);
    } else {
        *run = Run { cause: Some(cause), ..Run::default() };
    }
    if !run.keys.iter().any(|k| k == key) && run.keys.len() < MOST_KEYS {
        run.keys.push(key.to_string());
    }
    run.calls += 1;
    run.last = Some(now);
    run.address = address.map(String::from).or(run.address.take());
}

/// The address that the server asks again now, if the tool is closed and its time runs out soon.
/// It is taken once for each run of the time.
fn take_recheck(memory: &mut Memory, now: Instant) -> Option<String> {
    let run = &mut memory.run;
    let last = run.last?;
    let due = run.keys.len() >= SAME_FAILURES && now.duration_since(last) + RECHECK_AHEAD >= RECHECK;
    if !due || run.rechecked.is_some_and(|taken| taken >= last) {
        return None;
    }
    run.rechecked = Some(now);
    run.address.clone()
}

fn closed(run: &Run, now: Instant) -> Option<Closed> {
    let (cause, last) = (run.cause?, run.last?);
    (run.keys.len() >= SAME_FAILURES && now.duration_since(last) < RECHECK).then_some(Closed { cause, calls: run.calls, keys: run.keys.len(), reached: Vec::new() })
}

/// The evidence if a call for `key` is answered at once. None: the call goes out. A call whose key
/// is unknown is answered at once while the tool is closed.
fn refuses(memory: &Memory, key: Option<&str>, now: Instant) -> Option<Closed> {
    let closed = closed(&memory.run, now)?;
    if key.is_some_and(|key| memory.reached.iter().any(|k| k == key)) {
        return None;
    }
    Some(Closed { reached: memory.reached.iter().rev().take(MOST_SHOWN).cloned().collect(), ..closed })
}

/// Whether a call for `key` waits for its turn: the last call failed, and the key did not answer before.
fn waits(memory: &Memory, key: Option<&str>) -> bool {
    memory.run.calls > 0 && !key.is_some_and(|key| memory.reached.iter().any(|k| k == key))
}

/// What a call may do now.
pub enum Turn<'a> {
    /// It does not go out: the tool is closed for its key.
    Refused(Closed),
    /// It goes out. While the guard lives, other calls that wait for their turn wait.
    Go(Option<tokio::sync::MutexGuard<'a, ()>>),
}

/// The memory of one tool, or of the tools that share one way.
#[derive(Debug, Default)]
pub struct Reach {
    memory: Mutex<Memory>,
    turn: tokio::sync::Mutex<()>,
}

impl Reach {
    /// Decides whether a call for `key` goes out, and waits for its turn while the last calls failed.
    /// The caller records the outcome while it holds the turn.
    pub async fn turn(&self, key: Option<&str>) -> Turn<'_> {
        if let Some(closed) = self.refuses(key) {
            return Turn::Refused(closed);
        }
        if !waits(&self.memory.lock().unwrap_or_else(|poisoned| poisoned.into_inner()), key) {
            return Turn::Go(None);
        }
        let guard = self.turn.lock().await;
        match self.refuses(key) {
            Some(closed) => Turn::Refused(closed),
            None => Turn::Go(Some(guard)),
        }
    }

    /// The evidence if a call for `key` is answered at once. None: the call goes out. Without a key,
    /// whether the tool is closed for a key that never answered.
    pub fn refuses(&self, key: Option<&str>) -> Option<Closed> {
        refuses(&self.memory.lock().unwrap_or_else(|poisoned| poisoned.into_inner()), key, Instant::now())
    }

    /// Counts what a call for `key` found.
    pub fn record(&self, key: &str, outcome: Outcome) {
        record(&mut self.memory.lock().unwrap_or_else(|poisoned| poisoned.into_inner()), key, None, outcome, Instant::now());
    }

    /// Counts what a call to the web address `address` found, by its site.
    pub fn record_address(&self, address: &str, outcome: Outcome) {
        let Some(key) = site(address) else { return };
        record(&mut self.memory.lock().unwrap_or_else(|poisoned| poisoned.into_inner()), &key, Some(address), outcome, Instant::now());
    }

    /// The address to ask again now, if any (`RECHECK_AHEAD`).
    pub fn take_recheck(&self) -> Option<String> {
        take_recheck(&mut self.memory.lock().unwrap_or_else(|poisoned| poisoned.into_inner()), Instant::now())
    }
}

/// The site of an address, as the way to the web counts it: its host and port.
pub fn site(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    Some(format!("{}:{}", url.host_str()?, url.port_or_known_default()?))
}

/// The way to the web of `scratchcrew serve`, which this process is. Other processes have none.
static SERVER: OnceLock<Arc<Reach>> = OnceLock::new();

/// Makes `reach` the way to the web of this process, once.
pub fn serve(reach: Arc<Reach>) {
    // A second server in one process, as in tests, keeps the first.
    let _ = SERVER.set(reach);
}

/// The evidence if a request of this process to `url` does not go out: the way to the web is closed
/// for its site, as the server of this process or `CLOSED_VAR` says. A value of the variable that does
/// not parse counts as closed for every site: it only stops downloads that would fail anyway.
pub fn refusal_for(url: &str) -> Option<Closed> {
    let site = site(url);
    if let Some(reach) = SERVER.get() {
        return reach.refuses(site.as_deref());
    }
    refusal_in(&std::env::var(CLOSED_VAR).ok()?, site.as_deref())
}

/// The evidence in a value of `CLOSED_VAR` if a request to `site` does not go out.
fn refusal_in(value: &str, site: Option<&str>) -> Option<Closed> {
    let closed: Closed = serde_json::from_str(value).unwrap_or(Closed { cause: Cause::NoConnection, calls: 0, keys: 0, reached: Vec::new() });
    (!site.is_some_and(|site| closed.reached.iter().any(|r| r == site))).then_some(closed)
}

/// The value of `CLOSED_VAR` for a child process, or None while the way to the web is not closed.
pub fn for_child() -> Option<String> {
    let closed = match SERVER.get() {
        Some(reach) => reach.refuses(None),
        None => std::env::var(CLOSED_VAR).ok().and_then(|value| serde_json::from_str(&value).ok()),
    }?;
    serde_json::to_string(&closed).ok()
}

/// The report of the server of the worker that this process works for, as `scratchcrew delegate`
/// names it in `SCRATCHCREW_URL` and `SCRATCHCREW_TOKEN`. For a hook, whose use of it only adds
/// text or stops a download early: a server that does not answer gives None, and all stays as it is.
pub fn report_of_worker() -> Option<Report> {
    let (mcp, token) = (std::env::var("SCRATCHCREW_URL").ok()?, std::env::var("SCRATCHCREW_TOKEN").ok()?);
    let url = url::Url::parse(&mcp).and_then(|u| u.join(PAGE)).ok()?;
    let client = reqwest::blocking::Client::builder().no_proxy().timeout(Duration::from_secs(3)).build().ok()?;
    client.get(url).bearer_auth(token).send().ok()?.error_for_status().ok()?.json().ok()
}

/// The value of `CLOSED_VAR` from a report of the server.
pub fn var_of(report: &Report) -> Option<String> {
    report.web.as_ref().and_then(|closed| serde_json::to_string(closed).ok())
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

    /// The sentence that names the sites that answered before, or nothing.
    fn reached(&self, closed: &Closed) -> String {
        if closed.reached.is_empty() {
            return String::new();
        }
        self.0.get("reached", &[("SITES", &closed.reached.join(", "))])
    }

    /// The answer of `tool` in place of a call over the closed way to the web.
    pub fn web_closed(&self, tool: &str, closed: &Closed) -> String {
        let values = [("TOOL", tool), ("EVIDENCE", &self.evidence("evidence-web", closed)), ("REACHED", &self.reached(closed)), ("INSTEAD", &self.0.get("instead", &[]))];
        // An empty REACHED leaves two spaces.
        self.0.get("web-closed", &values).replace("  ", " ")
    }

    /// The note after a command that failed on the closed way to the web.
    pub fn command_closed(&self, closed: &Closed) -> String {
        let (evidence, reached, instead) = (self.evidence("evidence-web", closed), self.reached(closed), self.0.get("instead", &[]));
        // An empty REACHED leaves two spaces.
        self.0.get("command-closed", &[("EVIDENCE", &evidence), ("REACHED", &reached), ("INSTEAD", &instead)]).replace("  ", " ")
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
            lines.push(self.0.get("start-web", &[("EVIDENCE", &self.evidence("evidence-web", web)), ("REACHED", &self.reached(web))]).trim_end().to_string());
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

    fn shut(memory: &Memory, now: Instant) -> Option<Closed> {
        refuses(memory, None, now)
    }

    #[test]
    fn the_same_failure_from_different_keys_closes_a_tool_for_a_while() {
        let start = Instant::now();
        let mut memory = Memory::default();
        record(&mut memory, "a:443", None, Outcome::Failed(BLOCKED), start);
        record(&mut memory, "a:443", None, Outcome::Failed(BLOCKED), start);
        record(&mut memory, "b:443", None, Outcome::Failed(BLOCKED), start);
        assert_eq!(shut(&memory, start), None, "three calls, but to two sites");
        record(&mut memory, "c:443", None, Outcome::Failed(BLOCKED), start);
        assert_eq!(shut(&memory, start), Some(Closed { cause: BLOCKED, calls: 4, keys: 3, reached: vec![] }));
        assert!(shut(&memory, start + RECHECK - Duration::from_secs(1)).is_some());
        assert_eq!(shut(&memory, start + RECHECK), None, "after a while one call goes out");
        record(&mut memory, "d:443", None, Outcome::Failed(BLOCKED), start + RECHECK);
        assert!(shut(&memory, start + RECHECK).is_some(), "the same failure closes it again at once");
        record(&mut memory, "e:443", None, Outcome::Reached, start + RECHECK);
        assert_eq!(shut(&memory, start + RECHECK), None, "a call that reached a new site opens it");
    }

    #[test]
    fn failures_with_different_causes_or_an_answer_between_do_not_close_a_tool() {
        let now = Instant::now();
        for outcomes in [
            vec![("a", Outcome::Failed(BLOCKED)), ("b", Outcome::Failed(Cause::Answer { status: 403, page: 2 })), ("c", Outcome::Failed(BLOCKED))],
            vec![("a", Outcome::Failed(BLOCKED)), ("b", Outcome::Failed(BLOCKED)), ("c", Outcome::Reached), ("d", Outcome::Failed(BLOCKED))],
            vec![("a", Outcome::Failed(Cause::NoName)), ("b", Outcome::Failed(Cause::Timeout)), ("c", Outcome::Failed(Cause::NoName))],
        ] {
            let mut memory = Memory::default();
            for (key, outcome) in &outcomes {
                record(&mut memory, key, None, *outcome, now);
            }
            assert_eq!(shut(&memory, now), None, "{outcomes:?}");
        }
        let mut memory = Memory::default();
        for key in ["a", "b", "c"] {
            record(&mut memory, key, None, Outcome::Failed(Cause::NoName), now);
        }
        assert_eq!(shut(&memory, now), Some(Closed { cause: Cause::NoName, calls: 3, keys: 3, reached: vec![] }), "no name resolves for three sites");
    }

    #[test]
    fn a_site_that_answered_still_goes_out_while_a_filter_closes_others() {
        let now = Instant::now();
        let reached = Outcome::Reached;
        let blocked = Outcome::Failed(BLOCKED);
        // Each case: the calls before, then the key asked and whether it is answered at once.
        type Case<'a> = (Vec<(&'a str, Outcome)>, &'a str, bool, &'a str);
        let cases: Vec<Case> = vec![
            (vec![("docs", reached), ("b", blocked), ("c", blocked), ("d", blocked)], "docs", false, "a site that answered goes out"),
            (vec![("docs", reached), ("b", blocked), ("c", blocked), ("d", blocked)], "e", true, "a new site is answered at once"),
            (vec![("docs", reached), ("b", blocked), ("c", blocked), ("d", blocked), ("docs", reached)], "e", true, "its answer does not open the tool for others"),
            (
                vec![("docs", reached), ("b", blocked), ("c", blocked), ("d", blocked), ("docs", blocked)],
                "docs",
                true,
                "a site that fails with the cause of the run leaves the set",
            ),
            (vec![("docs", reached), ("b", blocked), ("c", blocked), ("d", blocked), ("docs", Outcome::Failed(Cause::Timeout))], "e", false, "another cause starts a new run"),
            (vec![("b", blocked), ("c", blocked), ("d", blocked)], "b", true, "a site that only failed is answered at once"),
        ];
        for (calls, asked, at_once, case) in cases {
            let mut memory = Memory::default();
            for (key, outcome) in calls {
                record(&mut memory, key, None, outcome, now);
            }
            assert_eq!(refuses(&memory, Some(asked), now).is_some(), at_once, "{case}");
        }
        let mut memory = Memory::default();
        for key in (0..MOST_REACHED + 1).map(|n| format!("site-{n}")) {
            record(&mut memory, &key, None, reached, now);
        }
        for key in ["b", "c", "d"] {
            record(&mut memory, key, None, blocked, now);
        }
        assert!(refuses(&memory, Some("site-0"), now).is_some(), "the oldest site left the bounded set");
        assert!(refuses(&memory, Some("site-1"), now).is_none());
        let shown = refuses(&memory, None, now).unwrap().reached;
        assert_eq!(shown.len(), MOST_SHOWN);
        assert_eq!(shown[0], format!("site-{MOST_REACHED}"), "the latest first");
    }

    #[test]
    fn a_child_process_asks_only_the_sites_that_answered_while_the_web_is_closed() {
        let value = serde_json::to_string(&Closed { cause: BLOCKED, calls: 3, keys: 3, reached: vec!["docs.example:443".into()] }).unwrap();
        assert!(refusal_in(&value, Some("registry.example:443")).is_some(), "a site that never answered");
        assert!(refusal_in(&value, None).is_some(), "an address without a site");
        assert!(refusal_in(&value, Some("docs.example:443")).is_none(), "a site that answered before");
        assert!(refusal_in("not json", Some("docs.example:443")).is_some(), "a value that does not parse closes each site");
        assert_eq!(site("https://docs.example/a?b"), Some("docs.example:443".into()));
        assert_eq!(site("http://127.0.0.1:8080/"), Some("127.0.0.1:8080".into()));
    }

    #[test]
    fn the_server_asks_the_last_failed_address_again_before_the_time_runs_out() {
        let start = Instant::now();
        let mut memory = Memory::default();
        for (key, address) in [("a:443", "https://a/x"), ("b:443", "https://b/y")] {
            record(&mut memory, key, Some(address), Outcome::Failed(BLOCKED), start);
        }
        let soon = start + RECHECK - RECHECK_AHEAD;
        assert_eq!(take_recheck(&mut memory, soon), None, "two sites close nothing");
        record(&mut memory, "c:443", Some("https://c/z"), Outcome::Failed(BLOCKED), start);
        assert_eq!(take_recheck(&mut memory, soon - Duration::from_secs(1)), None, "not yet");
        assert_eq!(take_recheck(&mut memory, soon).as_deref(), Some("https://c/z"));
        assert_eq!(take_recheck(&mut memory, soon + Duration::from_secs(30)), None, "once for each run of the time");
        record(&mut memory, "c:443", Some("https://c/z"), Outcome::Failed(BLOCKED), soon + Duration::from_secs(1));
        assert!(shut(&memory, start + RECHECK + Duration::from_secs(10)).is_some(), "the failure of the recheck keeps the tool closed");
        assert_eq!(take_recheck(&mut memory, soon + RECHECK).as_deref(), Some("https://c/z"), "and the next recheck comes");
        record(&mut memory, "c:443", Some("https://c/z"), Outcome::Reached, soon + RECHECK);
        assert_eq!(shut(&memory, soon + RECHECK), None, "a recheck that reached its site opens the tool");
        assert_eq!(take_recheck(&mut memory, soon + RECHECK + RECHECK), None);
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
        let closed = Closed { cause: Cause::Answer { status: 403, page: 7 }, calls: 5, keys: 3, reached: vec![] };
        let answer = texts.web_closed("web_fetch", &closed);
        assert_eq!(
            answer,
            "web_fetch did not try this address: the last 5 calls of web_fetch, to 3 different sites, failed the same way, with the answer 403 and the same page each time. \
             So a filter or the network closes the web here, at least for sites that no call reached before. Such an address fails the same way, and so does a command \
             that downloads from it. Do not try new addresses. Use the sources on this computer: the files of the repository, the libraries that the code index lists, \
             and code_index with a folder on this computer."
        );
        let partly = Closed { reached: vec!["docs.example:443".into(), "api.example:443".into()], ..closed.clone() };
        let answer = texts.web_closed("code_index", &partly);
        assert!(
            answer.contains("Do not try new addresses. These sites answered before, and their calls still go out: docs.example:443, api.example:443. Use the sources"),
            "{answer}"
        );
        let search = texts.search_closed(&Closed { cause: Cause::Refused, calls: 3, keys: 3, reached: vec![] });
        assert!(search.starts_with("web_search did not ask the search server: the last 3 searches failed the same way, because the connection is refused."), "{search}");
        assert_eq!(texts.start(&Report::default(), true), None, "all tools work");
        let start = texts.start(&Report { web: Some(closed), search: None }, false).unwrap();
        assert!(start.starts_with("## The web\n\n"), "{start}");
        assert!(start.contains("- the web: the last 5 calls of web_fetch"), "{start}");
        assert!(start.contains("in commands that download from the web.\n- web_search: the search server did not answer at the start of this worker."), "{start}");
        let start = texts.start(&Report { web: Some(partly), search: None }, true).unwrap();
        assert!(start.contains("from the web. These sites answered before, and their calls still go out: docs.example:443, api.example:443.\n"), "{start}");
    }
}
