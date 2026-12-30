//! Running processes of the graph program for read-only queries. A start of the graph program is
//! slow and a query through a running process is fast, so this module keeps a few processes that
//! speak MCP over standard input and output. A job that builds a graph does not come here: it runs
//! in the daemon with the memory limit (`memory`).

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use super::memory::Stays;
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::Mutex;

/// One answer of the graph program to a request, in the form of JSON-RPC. The program owns the
/// format, so a field that this reader does not know is passed over, and one that is missing is empty.
#[derive(Deserialize)]
struct Message {
    #[serde(default)]
    id: Value,
    #[serde(default)]
    error: Option<Value>,
    #[serde(default)]
    result: Value,
}

/// The answer of the graph program to `tools/list`.
#[derive(Deserialize)]
struct Tools {
    tools: Vec<Value>,
}

/// The tools that only read a graph. Only these go to a running process.
pub const READ_TOOLS: [&str; 9] =
    ["search_graph", "search_code", "list_projects", "get_code_snippet", "query_graph", "trace_path", "get_architecture", "get_graph_schema", "index_status"];

const SESSIONS: usize = 4;
/// How long a process waits for the next question beside a daemon that must not stay. The questions of one lookup
/// follow each other faster.
const IDLE: Duration = Duration::from_secs(10);

/// The longest wait for the answer of one query. A query that takes longer ends its process.
const QUERY_LIMIT: Duration = Duration::from_secs(120);

struct Live {
    child: Child,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    next: u64,
    stays: Stays,
    /// The time of the last answer, or of the start.
    used: std::time::Instant,
}

impl Live {
    async fn start(tool: &Path, stays: Stays) -> Result<Live> {
        let mut child = tokio::process::Command::new(tool)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("cannot run {}", tool.display()))?;
        let stdin = child.stdin.take().context("no input of the graph program")?;
        let lines = BufReader::new(child.stdout.take().context("no output of the graph program")?).lines();
        let mut live = Live { child, stdin, lines, next: 0, stays, used: std::time::Instant::now() };
        let hello = json!({"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "scratchcrew", "version": env!("CARGO_PKG_VERSION")}});
        // It waits for the daemon, which can start only now.
        let first = tokio::time::timeout(super::memory::START_LIMIT, live.request("initialize", hello)).await;
        first.context("the graph program did not start in time")?.context("the graph program does not speak MCP")?;
        live.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await?;
        Ok(live)
    }

    async fn send(&mut self, message: &Value) -> Result<()> {
        self.stdin.write_all(format!("{message}\n").as_bytes()).await?;
        self.stdin.flush().await?;
        Ok(())
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next += 1;
        let id = self.next;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).await?;
        let wait = async {
            while let Some(line) = self.lines.next_line().await? {
                let Ok(message) = serde_json::from_str::<Message>(&line) else { continue };
                if message.id != json!(id) {
                    continue;
                }
                if let Some(error) = message.error {
                    bail!("the graph program refused {method}: {error}");
                }
                return Ok(message.result);
            }
            bail!("the graph program ended")
        };
        tokio::time::timeout(QUERY_LIMIT, wait).await.context("the graph program did not answer in time")?
    }
}

/// The running processes of one graph program. A process that fails is dropped, and the next query
/// starts a new one. If the program cannot run as a server at all, the pool stops trying, and the
/// caller starts one process for each query.
pub struct Pool {
    slots: [Arc<Mutex<Option<Live>>>; SESSIONS],
    /// One permit for each slot, so that a query waits for any free slot, not for one that a
    /// long query holds.
    free: Arc<tokio::sync::Semaphore>,
    /// Held while somebody picks a slot, so that a look at all slots hides none from another query.
    picks: std::sync::Mutex<()>,
    /// The last start that failed. No process starts again for `pause` after it, so that a program that runs no
    /// server does not cost each query a try.
    broken: std::sync::Mutex<Option<std::time::Instant>>,
    pause: Duration,
    /// How long a process with [`Stays::UntilIdle`] waits for the next question.
    idle: Duration,
    listed: tokio::sync::OnceCell<Vec<Value>>,
}

impl Default for Pool {
    fn default() -> Pool {
        Pool {
            slots: Default::default(),
            free: Arc::new(tokio::sync::Semaphore::new(SESSIONS)),
            idle: IDLE,
            picks: Default::default(),
            broken: Default::default(),
            pause: super::memory::AGAIN,
            listed: Default::default(),
        }
    }
}

impl std::fmt::Debug for Pool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Pool")
    }
}

impl Pool {
    /// The answer of a read-only tool, in the form of `codebase-memory-mcp cli --json`: the
    /// result of `tools/call`. None if no process can serve it, so that the caller starts one.
    ///
    /// `look` makes sure that the daemon runs where it must. It runs directly before each start of a process, which
    /// would else start a daemon itself, and says how long the process stays. After an error no process starts.
    pub async fn call<L: Future<Output = Result<Stays>>>(&self, tool: &Path, name: &str, input: &Value, look: impl Fn() -> L) -> Option<Value> {
        if !READ_TOOLS.contains(&name) {
            return None;
        }
        self.request(tool, "tools/call", json!({"name": name, "arguments": input}), look).await
    }

    /// Keep one process running, if none runs yet. The daemon of the graph program ends with its last client,
    /// unless it is a permanent one, and a build with many jobs then waits for a new daemon again and again.
    pub async fn hold(&self, tool: &Path) {
        if self.is_broken() {
            return;
        }
        // Without a free permit, each slot serves a query, so processes run.
        let Ok(_permit) = self.free.try_acquire() else { return };
        // A slot that is in use has a process that runs or starts.
        let [first, ..] = &self.slots;
        let taken = {
            let _pick = self.picks.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            first.try_lock()
        };
        let Ok(mut slot) = taken else { return };
        let runs = slot.as_mut().is_some_and(|live| matches!(live.child.try_wait(), Ok(None)));
        if !runs {
            *slot = self.start(tool, Stays::Always).await;
        }
    }

    /// A slot that no query uses, one with a process first: after a start that failed, only such a slot can answer.
    fn free_slot(&self) -> Option<tokio::sync::OwnedMutexGuard<Option<Live>>> {
        let _pick = self.picks.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut free: Vec<_> = self.slots.iter().filter_map(|slot| slot.clone().try_lock_owned().ok()).collect();
        let at = free.iter().position(|slot| slot.is_some()).unwrap_or_default();
        (at < free.len()).then(|| free.swap_remove(at))
    }

    fn is_broken(&self) -> bool {
        self.broken.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).is_some_and(|at| at.elapsed() < self.pause)
    }

    /// A new process for a slot. After a start that failed, none is tried for a while.
    async fn start(&self, tool: &Path, stays: Stays) -> Option<Live> {
        match Live::start(tool, stays).await {
            Ok(live) => Some(live),
            Err(error) => {
                tracing::warn!("the graph program runs no server for queries, so each query starts it: {error:#}");
                *self.broken.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(std::time::Instant::now());
                None
            }
        }
    }

    /// True if the list of [`Pool::tools`] is there, so that it starts no process.
    pub fn has_tools(&self) -> bool {
        self.listed.initialized()
    }

    /// `look` is that of [`Pool::call`].
    pub async fn tools<L: Future<Output = Result<Stays>>>(&self, tool: &Path, look: impl Fn() -> L) -> Vec<Value> {
        let listed = self.listed.get_or_try_init(|| async {
            let answer = self.request(tool, "tools/list", json!({}), &look).await.ok_or(())?;
            Tools::deserialize(&answer).map(|listed| listed.tools).map_err(|_no_list| ())
        });
        listed.await.cloned().unwrap_or_default()
    }

    async fn request<L: Future<Output = Result<Stays>>>(&self, tool: &Path, method: &str, params: Value, look: impl Fn() -> L) -> Option<Value> {
        let _permit = self.free.acquire().await.ok()?;
        // The permit leaves at least one slot free.
        let mut slot = self.free_slot()?;
        if slot.is_none() && !self.is_broken() {
            let stays = look().await.map_err(|error| tracing::warn!("no new process of the graph program starts: {error:#}")).ok()?;
            *slot = self.start(tool, stays).await;
            if stays == Stays::UntilIdle && slot.is_some() {
                let of = tokio::sync::OwnedMutexGuard::mutex(&slot);
                tokio::spawn(end_when_idle(Arc::downgrade(of), self.free.clone(), self.idle));
            }
        }
        let live = slot.as_mut()?;
        match live.request(method, params).await {
            Ok(answer) => {
                live.used = std::time::Instant::now();
                Some(answer)
            }
            Err(error) => {
                tracing::warn!("a running graph program failed on {method}, so a new one starts: {error:#}");
                if let Some(mut dead) = slot.take() {
                    #[expect(clippy::let_underscore_must_use, reason = "a process that is gone already needs no stop")]
                    let _ = dead.child.start_kill();
                }
                None
            }
        }
    }
}

/// Ends the process of a slot when no question came for `idle`. A question that was given up counts too, because
/// this looks at the process and not at the question.
async fn end_when_idle(slot: std::sync::Weak<Mutex<Option<Live>>>, free: Arc<tokio::sync::Semaphore>, idle: Duration) {
    loop {
        tokio::time::sleep(idle).await;
        // The look takes a slot like a query, so it needs a permit too.
        let Ok(_permit) = free.acquire().await else { return };
        let Some(slot) = slot.upgrade() else { return };
        // A slot that is in use has a question.
        let Ok(mut held) = slot.try_lock() else { continue };
        match held.as_ref() {
            Some(live) if live.stays == Stays::UntilIdle && live.used.elapsed() < idle => {}
            Some(live) if live.stays == Stays::UntilIdle => {
                *held = None;
                return;
            }
            Some(_) | None => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn an_answer_of_the_graph_program_reads_with_and_without_the_fields_that_it_may_leave_out() {
        // The lines as the program writes them: an answer, a refusal, a notice without an id, and a list of tools.
        let answer: Message = serde_json::from_str(r#"{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"ok"}],"isError":false}}"#).unwrap();
        assert_eq!((answer.id, answer.error.is_none(), answer.result["isError"].clone()), (json!(3), true, json!(false)));
        let refused: Message = serde_json::from_str(r#"{"jsonrpc":"2.0","id":4,"error":{"code":-32601,"message":"Method not found"}}"#).unwrap();
        assert_eq!((refused.id, refused.error.map(|error| error["message"].clone()), refused.result), (json!(4), Some(json!("Method not found")), Value::Null));
        let notice: Message = serde_json::from_str(r#"{"jsonrpc":"2.0","method":"notifications/progress","params":{"later":1}}"#).unwrap();
        assert_eq!(notice.id, Value::Null, "a line without an id answers no request");
        let listed = json!({"tools": [{"name": "search_graph", "inputSchema": {"type": "object"}}], "nextCursor": "x"});
        assert_eq!(Tools::deserialize(&listed).unwrap().tools.len(), 1);
        assert!(Tools::deserialize(&json!({"tools": "none"})).is_err() && Tools::deserialize(&json!({})).is_err());
    }

    /// A graph program that speaks MCP and answers each query with its own process id and a count.
    const SERVER: &str = r#"#!/usr/bin/env python3
import json, os, sys
count = 0
for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message:
        continue
    if message["method"] == "initialize":
        result = {"protocolVersion": "2025-03-26"}
    elif message["method"] == "tools/list":
        result = {"tools": [{"name": "search_graph", "inputSchema": {"type": "object"}}]}
    else:
        count += 1
        result = {"content": [{"type": "text", "text": f"{os.getpid()} {count}"}]}
    print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
"#;

    fn program(dir: &Path, name: &str, text: &str) -> std::path::PathBuf {
        let file = dir.join(name);
        scratchcrew_testing::script(&file, text).unwrap();
        file
    }

    fn text(answer: &Value) -> String {
        answer["content"][0]["text"].as_str().unwrap_or_default().to_string()
    }

    #[tokio::test]
    async fn queries_go_to_one_running_process_and_a_program_without_a_server_falls_back() {
        let dir = Folder::new("scratchcrew-session");
        let server = program(&dir, "server", SERVER);
        let pool = Pool::default();
        let first = text(&pool.call(&server, "search_graph", &json!({"project": "p"}), ready).await.unwrap());
        let second = text(&pool.call(&server, "search_code", &json!({"project": "p"}), ready).await.unwrap());
        let (pid, _) = first.split_once(' ').unwrap();
        assert_eq!(second, format!("{pid} 2"), "the second query reaches the same process");
        assert!(pool.call(&server, "index_repository", &json!({}), ready).await.is_none(), "a job that builds a graph never goes here");
        assert_eq!(pool.tools(&server, ready).await[0]["name"], "search_graph");
        let plain = program(&dir, "plain", "#!/bin/sh\nexit 1\n");
        let without = Pool::default();
        assert!(without.call(&plain, "search_graph", &json!({}), ready).await.is_none());
        assert!(without.is_broken(), "it does not try again for each query");
    }

    async fn while_questions_come(server: &Path) {
        let look = async || Ok(Stays::UntilIdle);
        let pool = Pool { idle: Duration::from_secs(3600), ..Pool::default() };
        assert_eq!(pool.tools(server, look).await.len(), 1);
        let pid = async || text(&pool.call(server, "search_graph", &json!({}), look).await.unwrap()).split_once(' ').unwrap().0.to_string();
        assert_eq!(pid().await, pid().await, "one process answers questions that follow each other");
        let pool = Pool { idle: Duration::from_millis(50), ..Pool::default() };
        assert!(pool.call(server, "search_graph", &json!({}), look).await.is_some());
        for _ in 0..600 {
            if pool.slots[0].lock().await.is_none() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the process stays without a question");
    }

    async fn ready() -> Result<Stays> {
        Ok(Stays::Always)
    }

    #[tokio::test]
    async fn the_look_at_the_daemon_comes_directly_before_each_start_of_a_process() {
        let dir = Folder::new("scratchcrew-session");
        let looks = std::sync::atomic::AtomicUsize::new(0);
        let look = async || {
            looks.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(Stays::Always)
        };
        let seen = || looks.load(std::sync::atomic::Ordering::Relaxed);
        // Each process answers nothing and ends after a while. The query without a permit starts one after that.
        let pool = Pool { pause: Duration::ZERO, ..Pool::default() };
        let ends = program(&dir, "ends", "#!/bin/sh\necho start >> \"$0.starts\"\nsleep 0.3\nexit 1\n");
        let query = async || pool.call(&ends, "search_graph", &json!({}), look).await;
        tokio::join!(query(), query(), query(), query(), query());
        assert_eq!((seen(), std::fs::read_to_string(dir.join("ends.starts")).unwrap().lines().count()), (5, 5));
        // A process that runs needs no look, and a look that fails starts none.
        let server = program(&dir, "server", SERVER);
        let pool = Pool::default();
        assert!(pool.call(&server, "search_graph", &json!({}), async || bail!("no daemon")).await.is_none());
        assert!(pool.slots[0].lock().await.is_none() && !pool.is_broken());
        for _ in 0..2 {
            pool.call(&server, "search_graph", &json!({}), look).await.unwrap();
        }
        assert_eq!(seen(), 6);
        // Beside a daemon that must not stay, a process stays only while questions come.
        while_questions_come(&server).await;
    }

    #[tokio::test]
    async fn one_process_stays_for_all_jobs_until_it_ends() {
        let dir = Folder::new("scratchcrew-session");
        let server = program(&dir, "server", SERVER);
        let pool = Pool::default();
        let pid = async || text(&pool.call(&server, "search_graph", &json!({}), ready).await.unwrap()).split_once(' ').unwrap().0.to_string();
        let held = async || pool.slots[0].lock().await.as_ref().and_then(|live| live.child.id()).map(|id| id.to_string());
        tokio::join!(pool.hold(&server), pool.hold(&server), pool.hold(&server));
        let first = held().await.unwrap();
        pool.hold(&server).await;
        assert_eq!(pid().await, first, "a query uses the process that stays");
        pool.slots[0].lock().await.as_mut().unwrap().child.kill().await.unwrap();
        pool.hold(&server).await;
        assert_ne!(held().await.unwrap(), first, "a new process follows one that ended");
        // Without a server, the job goes on alone, and the next ones start none again.
        let without = Pool::default();
        let plain = program(&dir, "plain", "#!/bin/sh\necho start >> \"$0.starts\"\nexit 1\n");
        without.hold(&plain).await;
        without.hold(&plain).await;
        assert!(without.slots[0].lock().await.is_none());
        assert_eq!(std::fs::read_to_string(dir.join("plain.starts")).unwrap(), "start\n");
        // The query without a permit waits for the others, and then starts no process that would fail as theirs did.
        let queue = Pool::default();
        let silent = program(&dir, "silent", "#!/bin/sh\necho start >> \"$0.starts\"\nsleep 0.5\nexit 1\n");
        let query = async || queue.call(&silent, "search_graph", &json!({}), ready).await;
        const { assert!(SESSIONS == 4, "one query more than slots") };
        tokio::join!(query(), query(), query(), query(), query());
        assert_eq!(std::fs::read_to_string(dir.join("silent.starts")).unwrap().lines().count(), SESSIONS);
        let half = Pool::default();
        // The process does not have to be the first one.
        *half.slots[2].lock().await = Some(Live::start(&server, Stays::Always).await.unwrap());
        *half.broken.lock().unwrap() = Some(std::time::Instant::now());
        assert!(half.call(&server, "search_graph", &json!({}), ready).await.is_some(), "the process that runs still answers");
        // A start can fail for a moment only, as during an update of the program.
        let later = Pool { pause: Duration::ZERO, ..Pool::default() };
        later.hold(&dir.join("not-there-yet")).await;
        assert!(later.call(&server, "search_graph", &json!({}), ready).await.is_some());
    }

    #[tokio::test]
    async fn each_query_gets_a_process_while_the_one_that_stays_starts() {
        let dir = Folder::new("scratchcrew-session");
        // No process starts before the test lets it, so all queries come during the start.
        program(&dir, "real", SERVER);
        let server = program(&dir, "server", "#!/bin/sh\nwhile [ -d \"${0%/*}\" ] && [ ! -e \"$0.go\" ]; do sleep 0.05; done\nexec \"${0%/*}/real\"\n");
        let pool = Pool::default();
        let query = async || pool.call(&server, "search_graph", &json!({}), ready).await;
        let go = async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            std::fs::write(dir.join("server.go"), "").unwrap();
        };
        const { assert!(SESSIONS == 4, "one query for each slot") };
        let ((), (), one, two, three, four) = tokio::join!(pool.hold(&server), go, query(), query(), query(), query());
        assert!([&one, &two, &three, &four].into_iter().all(Option::is_some), "{one:?} {two:?} {three:?} {four:?}");
    }
}
