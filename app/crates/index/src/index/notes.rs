//! The code index notes after a tool call of a worker: `scratchcrew hook after-tool`, which crewhand runs as
//! its `after_tool` hook. After a command it builds the index again when a build file changed,
//! looks up the names that a compiler did not know, brings a library that the command reads by
//! hand into the index, and adds the hint for a download of library code. It also counts how the
//! worker uses the index, for the dashboard.
//!
//! This module is the one home of these rules. A hook is one process for each call, so the state of
//! a worker lives in its run folder (`RunDir::index_state`), under its lock, because the helpers of
//! a worker can end tool calls at the same time. Each agent is one session id of the hook input.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use crewhand_protocol::hooks::Heard;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::bring::{arrival_note, bring_libraries, index_answers};
use super::build_files::build_stamp;
use super::later::{self, Coming};
use super::provider::BuildFiles;
use scratchcrew_base::run_dir::RunDir;

/// Compiler messages that name something unknown. The group is the name.
static UNKNOWN: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"[Uu]nresolved reference:? '?([A-Za-z_]\w*)",
        r"symbol:\s+(?:class|interface|method|variable)\s+([A-Za-z_]\w*)",
        r"cannot find (?:type|value|function|struct|trait|macro|derive macro)\b[^`\n]*`(?:\w+::)*([A-Za-z_]\w*)",
        r"unresolved imports? `(?:\w+::)*([A-Za-z_]\w*)",
        r"Cannot find name '([A-Za-z_]\w*)'",
        r"has no exported member (?:named )?'([A-Za-z_]\w*)'",
        r"cannot import name '([A-Za-z_]\w*)'",
        r"\bundefined: (?:\w+\.)?([A-Za-z_]\w*)",
        r"type or namespace name '([A-Za-z_]\w*)' (?:could not be found|does not exist in the namespace)",
        r"The name '([A-Za-z_]\w*)' does not exist in the current context",
        r"does not contain a definition for '([A-Za-z_]\w*)'",
        r#"(?:[Cc]lass|[Ii]nterface|[Tt]rait|[Ee]num) "?\\?(?:\w+\\)*([A-Za-z_]\w*)"? not found"#,
        r"uninitialized constant (?:\w+::)*([A-Za-z_]\w*)",
    ]
    .iter()
    .map(|p| Regex::new(p).expect("a valid pattern"))
    .collect()
});
/// A file of a package that Composer installed. Projects in other languages have a folder `vendor` too, so
/// only a path to PHP code or to the sources of a package counts. The programs in `vendor/bin` do not match.
const COMPOSER_PACKAGE: &str = r"\bvendor/([a-z0-9][a-z0-9_-]*/[a-z0-9][a-z0-9_.-]*)/(?:src\b|[^|;&\s]*\.php\b)";
static BY_HAND: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"(^|[\s;&|(])(javap|jadx|cfr|procyon|fernflower|krakatau|ilspycmd|ilspy|ildasm|monodis|dotpeek|uncompyle6|decompyle3|pycdc|wasm2wat|objdump)\b",
        r"\bstrings\s[^|;&]*\.(class|jar|dll|exe|so|dylib|node|pyc|wasm)\b",
        r"\b(unzip|jar\s+[tx]\w*|7z|bsdtar|tar)\s[^|;&]*\.(jar|aar|war|nupkg|whl|egg|crate|gem|vsix|rock)\b",
        r"(node_modules|\.gradle/caches|\.m2/repository|\.cargo/registry|go/pkg/mod|site-packages|\.nuget/packages)",
        // Not the search path of Lua, which has a `?` for the name of the module.
        r"(lua_modules|\.luarocks)/(share/lua/|lib/luarocks/rocks-)[\d.]+/\w",
        // The cache of Gradle by its own layout, also under a home of Gradle that is not ~/.gradle.
        r"caches/modules-2/files-2\.1",
        COMPOSER_PACKAGE,
        // A gem in a gem folder of RubyGems or Bundler, which many places can hold.
        r"/gems/[A-Za-z_][\w.-]*-\d",
    ]
    .iter()
    .map(|p| Regex::new(p).expect("a valid pattern"))
    .collect()
});
static USES_SCRATCHCREW: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(^|[\s;&|(])scratchcrew\s+(find|lookup|artifacts|index)\b").expect("a valid pattern"));
/// The tools of the graph program, as the web server of scratchcrew serves them.
const GRAPH: [&str; 8] = ["search_graph", "query_graph", "trace_path", "get_code_snippet", "get_graph_schema", "get_architecture", "search_code", "index_status"];
/// The most names of one answer that are looked up.
const AT_ONCE: usize = 5;
/// A name that stays unknown is looked up again at each `EVERY`th time.
const EVERY: u32 = 4;
/// The most new libraries of one command that come into the index.
pub(super) const ARCHIVES: usize = 2;
const LOOKUP_LIMIT: Duration = Duration::from_secs(90);
const INDEX_LIMIT: Duration = Duration::from_secs(600);

pub fn reads_by_hand(command: &str) -> bool {
    BY_HAND.iter().any(|p| p.is_match(command))
}

/// The name of a tool of the web server of scratchcrew, as crewhand names the tools of that MCP server, or
/// None for any other tool.
pub fn mcp_tool(tool: &str) -> Option<&str> {
    tool.strip_prefix("mcp__web__")
}

/// The call uses the code index. `command` is the command of a bash call, else empty.
pub fn uses_index(tool: &str, command: &str) -> bool {
    mcp_tool(tool).is_some_and(|t| GRAPH.contains(&t) || t.starts_with("code_")) || (tool == "bash" && USES_SCRATCHCREW.is_match(command))
}

/// The names that a compiler does not know. Only types count, whose names start with a capital
/// letter in most languages: a name in small letters is a function or a common word.
pub fn unknown_names(text: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for pattern in UNKNOWN.iter() {
        for found in pattern.captures_iter(text) {
            let name = found[1].to_string();
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names.into_iter().filter(|n| n.len() > 2 && n.starts_with(|c: char| c.is_ascii_uppercase())).collect()
}

fn searched_pattern(words: &[&str]) -> Option<String> {
    static OPTION_WITH_VALUE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(-[tgABCmf]|--(type|glob|include|exclude|max-count|file|context|after-context|before-context))$").expect("a valid pattern"));
    let clean = |w: &str| w.trim_matches(|c| c == '\'' || c == '"').to_string();
    for (at, first) in words.iter().enumerate() {
        let tool = first.rsplit('/').next().unwrap_or("");
        if ["grep", "egrep", "rg", "ag", "ack"].contains(&tool) {
            let mut next = at + 1;
            while let Some(word) = words.get(next).copied().filter(|word| !word.chars().all(|c| ";&|".contains(c))) {
                if word == "-e" || word == "--regexp" {
                    return Some(clean(words.get(next + 1).unwrap_or(&"")));
                }
                next += if OPTION_WITH_VALUE.is_match(word) { 2 } else { 1 };
                if !word.starts_with('-') {
                    return Some(clean(word));
                }
            }
        } else if tool == "find"
            && let Some(name) = words.iter().skip(at + 1).position(|w| *w == "-name" || *w == "-iname")
        {
            let raw = clean(words.get(at + 2 + name).unwrap_or(&""));
            return Some(match raw.rsplit_once('.') {
                Some((stem, ext)) if ext.chars().all(|c| c.is_alphanumeric() || c == '_') => stem.to_string(),
                _ => raw,
            });
        }
    }
    None
}

/// The word that a grep or find of a command searches for, if it can be a name. In
/// "class Foo" the name is Foo: a word with a capital letter comes first.
pub fn searched_name(command: &str) -> Option<String> {
    static WORDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"'[^']*'|"[^"]*"|[^\s;&|]+|[;&|]+"#).expect("a valid pattern"));
    static MARKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\[bwsdWSD]|[\\^$.*+?()\[\]{}|]").expect("a valid pattern"));
    let words: Vec<&str> = WORDS.find_iter(command).map(|m| m.as_str()).collect();
    let pattern = searched_pattern(&words)?;
    let spaced = MARKS.replace_all(&pattern, " ");
    let names: Vec<&str> = spaced
        .split_whitespace()
        .filter(|w| w.len() >= 3 && w.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && w.chars().all(|c| c.is_alphanumeric() || c == '_'))
        .collect();
    names.iter().find(|w| w.starts_with(|c: char| c.is_ascii_uppercase())).or(names.first()).map(|w| w.to_string())
}

/// The names of the jar archives that a command names. The regex crate has no lookaround, so each
/// run of name characters is read by hand: a run after a `*`, or one that starts with no letter,
/// holds no name, and the name ends at the first `.jar` that no word character or `-` follows.
fn jar_names(command: &str) -> Vec<String> {
    let chars: Vec<char> = command.chars().collect();
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let in_run = |c: char| word(c) || matches!(c, '.' | '+' | '-');
    let mut names = Vec::new();
    let mut at = 0;
    while let Some(&first) = chars.get(at) {
        if !in_run(first) {
            at += 1;
            continue;
        }
        let start = at;
        at += chars.iter().skip(at).take_while(|c| in_run(**c)).count();
        let after_star = start.checked_sub(1).and_then(|before| chars.get(before)) == Some(&'*');
        if after_star || !first.is_ascii_alphabetic() {
            continue;
        }
        let end = (start + 5..=at).find(|&e| chars.get(e - 4..e) == Some(&['.', 'j', 'a', 'r']) && chars.get(e).is_none_or(|&c| !word(c) && c != '-'));
        if let Some(end) = end {
            let name: String = chars.iter().take(end - 4).skip(start).collect();
            names.push(name.strip_suffix("-sources").filter(|n| !n.is_empty()).map_or(name.clone(), str::to_string));
        }
    }
    names
}

/// The libraries that a command reads by hand: from archive names, without their versions, and
/// from folders of downloaded dependencies, in the form that `scratchcrew index --library` takes, each
/// with the provider of its kind of file. Only that provider may answer for the name: a jar names
/// no npm package, though a name such as "qc" is one in several registries. The regex crate has
/// no lookaround, so a group that must not follow a name character is a consumed character.
pub fn archives(command: &str) -> Vec<(&'static str, String)> {
    type Name = fn(&regex::Captures) -> String;
    static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"-\d[\w.+-]*$").expect("a valid pattern"));
    static BANG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"!([a-z])").expect("a valid pattern"));
    static PLACES: LazyLock<Vec<(Regex, &'static str, Name)>> = LazyLock::new(|| {
        let places: [(&str, &str, Name); 15] = [
            (r"(?:^|[^\w.-])([A-Za-z][\w-]*?)-(\d+\.\d+\.\d+[\w.+-]*)\.crate\b", "rust", |m| format!("{}@{}", &m[1], &m[2])),
            (r"(?:^|[^\w.-])([A-Za-z][\w.]*?)-(\d[\w.+!]*)-[\w.-]+\.whl\b", "python", |m| format!("{}=={}", &m[1], &m[2])),
            (r"(?:^|[^\w.-])([A-Za-z][\w.-]*?)\.(\d+\.\d+\.\d+[\w-]*)\.nupkg\b", "dotnet", |m| format!("{}@{}", &m[1], &m[2])),
            (r"\.m2/repository/((?:[\w-]+/)+?)([\w.-]+)/(\d[\w.+-]*)/", "jvm", |m| format!("{}:{}:{}", m[1].trim_end_matches('/').replace('/', "."), &m[2], &m[3])),
            (r"files-2\.1/([\w.-]+)/([\w.-]+)/(\d[\w.+-]*)", "jvm", |m| format!("{}:{}:{}", &m[1], &m[2], &m[3])),
            (r"node_modules/((?:@[\w.-]+/)?[\w.-]+)", "node", |m| m[1].to_string()),
            (r"\.cargo/registry/src/[^/\s]+/([A-Za-z][\w-]*?)-(\d+\.\d+\.\d+[\w.+-]*)", "rust", |m| format!("{}@{}", &m[1], &m[2])),
            (r#"go/pkg/mod/([^@\s'"]+)@(v[\w.+-]+)"#, "go", |m| format!("{}@{}", BANG.replace_all(&m[1], |c: &regex::Captures| c[1].to_uppercase()), &m[2])),
            (r"\.nuget/packages/([\w.-]+)/(\d[\w.+-]*)", "dotnet", |m| format!("{}@{}", &m[1], &m[2])),
            (r"site-packages/([A-Za-z_]\w*)", "python", |m| m[1].to_string()),
            (COMPOSER_PACKAGE, "php", |m| m[1].to_string()),
            (r"(?:^|[^\w.-])([A-Za-z][\w.-]*?)-(\w[\w.]*-\d+)\.[\w-]+\.rock\b", "lua", |m| format!("{}@{}", &m[1], &m[2])),
            (r"lib/luarocks/rocks-[\d.]+/([\w.-]+)/(\w[\w.]*-\d+)", "lua", |m| format!("{}@{}", &m[1], &m[2])),
            // A gem for one platform has the platform after its version.
            (r"(?:^|[^\w.-])([A-Za-z_][\w.-]*?)-(\d+(?:\.\w+)+)(?:-[\w.-]+)?\.gem\b", "ruby", |m| format!("{}@{}", &m[1], &m[2])),
            (r"/gems/([A-Za-z_][\w.-]*?)-(\d+(?:\.\w+)+)(?:-[\w.-]+)?(?:[^\w.-]|$)", "ruby", |m| format!("{}@{}", &m[1], &m[2])),
        ];
        places.into_iter().map(|(p, provider, f)| (Regex::new(p).expect("a valid pattern"), provider, f)).collect()
    });
    let mut found: Vec<(&'static str, String)> = Vec::new();
    let mut add = |provider: &'static str, name: String| {
        if !found.iter().any(|(p, n)| *p == provider && *n == name) {
            found.push((provider, name));
        }
    };
    for name in jar_names(command) {
        add("jvm", VERSION.replace(&name, "").into_owned());
    }
    for (pattern, provider, name) in PLACES.iter() {
        for hit in pattern.captures_iter(command) {
            if ![".bin", ".pnpm", ".cache"].contains(&&hit[1]) {
                add(provider, name(&hit));
            }
        }
    }
    found
}

/// A work tree that an earlier worker changed can hold other libraries than the index, so its first
/// build stamp is empty and the first command builds the index again. Git runs on the git folder
/// that the repository keeps for the work tree. A work tree that git cannot answer for counts as
/// changed.
fn changed_before(repo: &Path, folder: &Path, patterns: &[BuildFiles]) -> bool {
    use scratchcrew_base::git::{At, Tree, output};
    let status = Tree::of(repo, folder).and_then(|tree| output(At::Tree(&tree), &["status", "--porcelain", "--untracked-files=all"], None));
    status.map_or(true, |out| {
        String::from_utf8_lossy(&out).lines().any(|line| {
            let file = line.get(3..).unwrap_or("");
            super::provider::is_build_file(patterns, file)
        })
    })
}

/// How the worker uses the index, for the dashboard. `notes_followed` and `notes_ignored` count
/// the next call of an agent after a note. The names are those of the counts file that the
/// dashboard reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    pub hand_reads: u64,
    pub index_lookups: u64,
    pub index_notes: u64,
    pub notes_followed: u64,
    pub notes_ignored: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct State {
    built: Option<String>,
    /// The patterns of the build files of the work folder, from the providers of the index, as
    /// The start of the worker found them (`Indexer::build_file_patterns`).
    #[serde(default)]
    build_files: Vec<BuildFiles>,
    /// For each agent, how often each unknown name came.
    seen: BTreeMap<String, BTreeMap<String, u32>>,
    pub(super) tried: BTreeSet<String>,
    looked: BTreeSet<String>,
    /// The agents whose next call shows whether they followed a note.
    waiting: BTreeSet<String>,
    counts: Counts,
    /// For each agent, the libraries and problems of the last note of a build of the index.
    #[serde(default)]
    reported: BTreeMap<String, String>,
    /// The libraries whose way into the index runs on after the call that started it.
    #[serde(default)]
    pub(super) coming: Vec<Coming>,
    /// For each agent, the libraries whose first read by hand was refused. An empty name stands for a command that names none.
    #[serde(default)]
    pub(super) refused: BTreeMap<String, BTreeSet<String>>,
    /// The libraries that could not come into the index, for all agents of the worker.
    #[serde(default)]
    pub(super) unheld: BTreeSet<String>,
    /// The catalog of the work folder in the index (`Indexer::list_file`), as the start of the worker names it.
    #[serde(default)]
    pub(super) catalog: Option<PathBuf>,
}

/// What a hook of a tool call needs from its input. It is read with the type of crewhand
/// (`crewhand_protocol::hooks::Heard`), so the names of the fields are those of crewhand.
#[derive(Debug, Deserialize)]
#[serde(try_from = "Heard")]
pub struct Input {
    pub session_id: String,
    pub tool: String,
    pub arguments: Value,
    pub result: String,
    pub is_error: bool,
    /// False for a call that a hook or the harness refused before it ran.
    pub ran: bool,
}

impl TryFrom<Heard> for Input {
    type Error = String;

    fn try_from(heard: Heard) -> Result<Input, String> {
        let tool = heard.tool.ok_or("the input of the hook names no tool")?;
        Ok(Input {
            session_id: heard.session_id,
            tool,
            arguments: heard.arguments.unwrap_or_default(),
            result: heard.result.unwrap_or_default(),
            is_error: heard.is_error.unwrap_or_default(),
            // An input without `ran` comes from a call that ran.
            ran: heard.ran.unwrap_or(true),
        })
    }
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Answer {
    pub note: String,
}

pub struct Setup {
    /// The program `scratchcrew`, which looks names up and builds the index.
    pub scratchcrew: PathBuf,
    /// The folder of the prompts of scratchcrew, for the texts of the notes.
    pub worker_dir: PathBuf,
    /// The repository of the work folder, which names the git folder of the work folder.
    pub repo: PathBuf,
    pub folder: PathBuf,
    pub run: RunDir,
    pub runner: Option<PathBuf>,
}

/// The arguments of a command of scratchcrew that the notes run for their worker outside its sandbox,
/// such as `index` or `lookup`: they say so, so that the providers run in the sandbox of the worker.
pub fn for_worker(command: &str, rest: &[String]) -> Vec<String> {
    [command.to_string(), "--for-worker".into()].into_iter().chain(rest.iter().cloned()).collect()
}

/// The output of a program that ended with status 0, or None. The program stays in the process
/// group of the hook, so a stop of the hook by crewhand stops it too. A program that does not end in
/// `limit` is stopped with each process below it, which could else keep its output open.
fn run(program: &Path, args: &[String], folder: &Path, env: &[(&str, Option<&str>)], limit: Duration) -> Option<String> {
    let mut command = Command::new(program);
    command.args(args).current_dir(folder).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    for (key, value) in env {
        match value {
            Some(v) => command.env(key, v),
            None => command.env_remove(key),
        };
    }
    let mut child = command.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    // The output is read while the program runs, so that a full pipe cannot stop it.
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        #[expect(clippy::let_underscore_must_use, reason = "a broken pipe only ends the text early")]
        let _ = stdout.read_to_string(&mut text);
        text
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() < limit => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                scratchcrew_base::procs::signal(&scratchcrew_base::procs::tree(child.id(), &scratchcrew_base::procs::children()), "KILL");
                #[expect(clippy::let_underscore_must_use, reason = "the program is stopped, and the wait only collects its exit")]
                let _ = child.wait();
                break None;
            }
        }
    };
    let text = reader.join().unwrap_or_default();
    status.filter(|s| s.success()).map(|_| text.trim().to_string())
}

/// The texts of the notes, from `worker/prompts/index-notes.md`.
pub(super) struct Texts(scratchcrew_base::prompts::Parts);

impl Texts {
    pub(super) fn load(worker_dir: &Path) -> Result<Texts> {
        scratchcrew_base::prompts::Parts::load(worker_dir, "index-notes.md").map(Texts)
    }

    pub(super) fn get(&self, name: &str, values: &[(&str, &str)]) -> String {
        self.0.get(name, values)
    }

    pub(super) fn how(&self) -> String {
        self.get("how", &[])
    }
}

/// What one call of the hook does, decided under the lock from the state and the call. Each
/// program that it runs is claimed in the state first, so a second call at the same time does
/// not run it again.
#[derive(Debug, Default, PartialEq)]
struct Plan {
    /// Build the index again: a build file changed. The build claims its stamp when it runs.
    rebuild: bool,
    find: Vec<String>,
    /// The libraries that a command read by hand, to bring into the index, each with the only
    /// provider that may answer for it.
    libraries: Vec<(&'static str, String)>,
    look_up: Option<String>,
    /// The order of the lookups, for a command that read a library by hand.
    order: bool,
    fetch_hint: bool,
    /// The command read a library by hand, which the counts have already.
    by_hand: bool,
    /// The libraries of this agent that came into the index since an earlier call, each with the output of its program.
    arrived: Vec<(String, String)>,
}

pub fn command_of(arguments: &Value) -> String {
    match arguments {
        Value::String(text) => text.clone(),
        other @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_)) => {
            other["command"].as_str().map_or_else(|| other.to_string(), str::to_string)
        }
    }
}

/// Counts the call and decides what it gets. `stamp` is the build stamp of the work folder now,
/// for a command, and `can_build` says whether a runner for a build was given.
fn plan(state: &mut State, input: &Input, stamp: Option<String>, can_build: bool) -> Plan {
    let command = command_of(&input.arguments);
    let uses = uses_index(&input.tool, if input.tool == "bash" { &command } else { "" });
    let counts = &mut state.counts;
    if state.waiting.remove(&input.session_id) {
        if uses {
            counts.notes_followed += 1;
        } else {
            counts.notes_ignored += 1;
        }
    }
    if uses {
        counts.index_lookups += 1;
    }
    let by_hand = input.tool == "bash" && reads_by_hand(&command);
    if by_hand {
        counts.hand_reads += 1;
    }
    // A call that did not run gets no note, only its counts.
    if !input.ran {
        return Plan::default();
    }
    match input.tool.as_str() {
        "bash" | "job_output" => {
            let mut plan = Plan { by_hand, order: by_hand, fetch_hint: input.tool == "bash" && command.contains("http"), ..Plan::default() };
            // Due here, claimed only by the build itself, under the build lock.
            plan.rebuild = stamp.filter(|_| can_build).is_some_and(|now| state.built.as_deref() != Some(now.as_str()));
            let seen = state.seen.entry(input.session_id.clone()).or_default();
            plan.find = unknown_names(&input.result)
                .into_iter()
                .filter(|name| {
                    let times = seen.entry(name.clone()).or_insert(0);
                    let due = (*times).is_multiple_of(EVERY);
                    *times += 1;
                    due
                })
                .take(AT_ONCE)
                .collect();
            if by_hand {
                // Each time, because a model that started to dig goes on with it.
                plan.libraries = archives(&command).into_iter().filter(|(_, name)| !state.tried.contains(name)).take(ARCHIVES).collect();
                state.tried.extend(plan.libraries.iter().map(|(_, name)| name.clone()));
                plan.look_up = searched_name(&command).filter(|name| state.looked.insert(name.clone()));
            }
            plan
        }
        _ => Plan::default(),
    }
}

fn perform(plan: &Plan, input: &Input, setup: &Setup, texts: &Texts) -> Result<(Vec<String>, bool)> {
    let scratchcrew = |args: &[String], limit| run(&setup.scratchcrew, args, &setup.folder, &[], limit);
    let mut notes = Vec::new();
    if plan.rebuild {
        notes.push(rebuild(setup, texts, &input.session_id));
    }
    if !plan.find.is_empty() {
        let mut args = vec!["find".to_string()];
        args.extend(plan.find.iter().cloned());
        notes.push(scratchcrew(&args, LOOKUP_LIMIT).unwrap_or_default());
    }
    for (library, made) in &plan.arrived {
        notes.push(arrival_note(library, made, setup, texts)?);
    }
    if plan.order {
        notes.push(bring(plan, input, setup, texts)?);
        let named: Vec<String> = archives(&command_of(&input.arguments)).into_iter().map(|(_, name)| name).collect();
        if index_answers(setup, &named)? {
            notes.push(texts.get("order", &[]));
        }
    }
    let mut fetched = false;
    if plan.fetch_hint
        && let Some(hint) = scratchcrew(&["fetch-hint".into(), "--".into(), command_of(&input.arguments)], LOOKUP_LIMIT).filter(|h| !h.is_empty())
    {
        fetched = true;
        notes.push(hint);
    }
    Ok((notes, fetched))
}

const NEW_PROJECTS: &str = "New library projects";

/// Whether the lines of a build of the index are news for an agent, and so worth a note: a new
/// library project, or other libraries or problems than its last note named. A change of a build
/// file that keeps the libraries is the usual case, and the same list again only fills the context.
fn report_due(reported: &mut BTreeMap<String, String>, session: &str, lines: &[&str]) -> bool {
    let fresh = lines.iter().any(|l| l.starts_with(NEW_PROJECTS));
    let known: Vec<&str> = lines.iter().copied().filter(|l| !l.starts_with(NEW_PROJECTS)).collect();
    let known = known.join("\n");
    let same = reported.get(session) == Some(&known);
    reported.insert(session.to_string(), known);
    fresh || !same
}

/// Builds the index again in the sandbox runner, and names the new libraries first. One build at
/// a time runs in the work folder: the build lock is held for the whole build.
fn rebuild(setup: &Setup, texts: &Texts, session: &str) -> String {
    let Some(runner) = &setup.runner else { return String::new() };
    let Ok(_held) = scratchcrew_base::flock::open(&setup.run.index_build_lock()).and_then(|f| scratchcrew_base::flock::Held::wait(f).map_err(Into::into)) else {
        // Without the lock, a second build could run in the same folder: this call builds none.
        return String::new();
    };
    // The stamp of now, claimed under the build lock: a build that ran while this call waited
    // covers the change, and a call stopped while it waits leaves no claim.
    let due = with_state(setup, |state| {
        let now = build_stamp(&setup.folder, &state.build_files);
        let due = state.built.as_deref() != Some(now.as_str());
        if due {
            state.built = Some(now.clone());
        }
        due
    });
    if !matches!(due, Ok(true)) {
        return String::new();
    }
    let folder = setup.folder.display().to_string();
    let mut sandbox: Vec<String> = scratchcrew_sandbox::sandbox_run::PROFILE.map(String::from).to_vec();
    sandbox.extend(["--bind".into(), folder.clone(), folder.clone(), "--".into(), setup.scratchcrew.display().to_string(), "index".into(), "--build".into()]);
    let closed = scratchcrew_web::reach::report_of_worker().as_ref().and_then(scratchcrew_web::reach::var_of);
    let web = (scratchcrew_web::reach::CLOSED_VAR, closed.as_deref());
    run(runner, &sandbox, &setup.folder, &[("SCRATCHCREW_NO_GRAPH", Some("1")), web], INDEX_LIMIT);
    let Some(made) = run(&setup.scratchcrew, &for_worker("index", &[folder]), &setup.folder, &[("SCRATCHCREW_NO_GRAPH", None), web], INDEX_LIMIT) else { return String::new() };
    let mut lines: Vec<&str> = made.lines().filter(|l| [NEW_PROJECTS, "Library projects", "Not indexed", "Problem"].iter().any(|p| l.starts_with(p))).collect();
    if lines.is_empty() || !matches!(with_state(setup, |state| report_due(&mut state.reported, session, &lines)), Ok(true)) {
        return String::new();
    }
    lines.sort_by_key(|l| !l.starts_with(NEW_PROJECTS));
    texts.get("rebuilt", &[("LINES", &lines.join("\n")), ("HOW", &texts.how())])
}

/// The notes for a command that read a library by hand: its libraries, and the name that it searched.
fn bring(plan: &Plan, input: &Input, setup: &Setup, texts: &Texts) -> Result<String> {
    static FOUND: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^Code lookup .*definitions? in").expect("a valid pattern"));
    let mut notes = vec![bring_libraries(&plan.libraries, &input.session_id, setup, texts)?];
    if let Some(name) = &plan.look_up
        && let Some(found) = run(&setup.scratchcrew, &for_worker("lookup", &["--".into(), name.clone()]), &setup.folder, &[], LOOKUP_LIMIT)
        && FOUND.is_match(&found)
    {
        notes.push(found.lines().take(7).collect::<Vec<_>>().join("\n"));
    }
    notes.retain(|n| !n.is_empty());
    Ok(notes.join("\n"))
}

/// The state of a worker under its lock: `change` changes it, and the state and the counts are
/// written before the lock is free again.
pub(super) fn with_state<T>(setup: &Setup, change: impl FnOnce(&mut State) -> T) -> Result<T> {
    let _held = scratchcrew_base::flock::Held::wait(scratchcrew_base::flock::open(&setup.run.index_state_lock())?).context("cannot take the lock of the code index notes")?;
    let path = setup.run.index_state();
    let mut state: State = match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).with_context(|| format!("cannot read the state {}", path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::default(),
        Err(e) => return Err(e).with_context(|| format!("cannot read the state {}", path.display())),
    };
    let out = change(&mut state);
    scratchcrew_base::shared_files::write_whole(&path, serde_json::to_string(&state)?.as_bytes())?;
    scratchcrew_base::shared_files::write_whole(&setup.run.index_counts(), serde_json::to_string(&state.counts)?.as_bytes())?;
    Ok(out)
}

/// The build stamp of the work folder at the start of a worker, which a later change of a build
/// file is compared with, and the patterns of its build files. The start of the worker records them
/// for a worker of crewhand. A work tree that an earlier worker changed gets an empty stamp, so that its
/// first command builds the index again. `catalog` is the file of the catalog of the work folder in
/// the index, if it is known.
pub fn baseline(setup: &Setup, patterns: Vec<BuildFiles>, catalog: Option<PathBuf>) -> Result<()> {
    let stamp = if changed_before(&setup.repo, &setup.folder, &patterns) { String::new() } else { build_stamp(&setup.folder, &patterns) };
    with_state(setup, |state| {
        state.built = Some(stamp);
        state.build_files = patterns;
        state.catalog = catalog;
    })
}

/// The note of the code index after one tool call of a worker, or None. The lock of the state is
/// held to decide and claim what the call runs, and again to record the note. The programs run
/// without it, so that a long build does not hold up the calls of the helpers.
pub fn after_tool(setup: &Setup, input: &Input) -> Result<Option<Answer>> {
    let texts = Texts::load(&setup.worker_dir)?;
    let command = matches!(input.tool.as_str(), "bash" | "job_output");
    let plan = with_state(setup, |state| {
        if state.built.is_none() {
            // Without a baseline, the stamp of now is the best one.
            state.built = Some(if changed_before(&setup.repo, &setup.folder, &state.build_files) { String::new() } else { build_stamp(&setup.folder, &state.build_files) });
        }
        // The stamp is taken under the lock, so a later call never stores an older one.
        let stamp = command.then(|| build_stamp(&setup.folder, &state.build_files));
        let mut plan = plan(state, input, stamp, setup.runner.is_some());
        plan.arrived = later::take_ended(&mut state.coming, &input.session_id);
        plan
    })?;
    if plan == Plan::default() {
        return Ok(None);
    }
    let (notes, fetched) = perform(&plan, input, setup, &texts)?;
    let added = notes.into_iter().filter(|n| !n.is_empty()).collect::<Vec<_>>().join("\n\n");
    let names_index = added.contains("Code index") || added.contains("code index");
    if fetched && !plan.by_hand || names_index {
        with_state(setup, |state| {
            if fetched && !plan.by_hand {
                state.counts.hand_reads += 1;
            }
            if names_index {
                state.counts.index_notes += 1;
                state.waiting.insert(input.session_id.clone());
            }
        })?;
    }
    Ok((!added.is_empty()).then_some(Answer { note: added }))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use scratchcrew_testing::Folder;
    use serde_json::json;

    #[test]
    fn a_build_of_the_index_gives_a_note_only_with_news_for_the_agent() {
        // The same list of libraries after each change to a build file is no news.
        let mut reported = BTreeMap::new();
        let first = ["Library projects: lib-a-1, lib-b-2", "Not indexed: c 1.0 (no sources archive)"];
        assert!(report_due(&mut reported, "main", &first), "the first build");
        assert!(!report_due(&mut reported, "main", &first), "the same libraries after another change of the build file");
        let new = ["New library projects: lib-d-3", "Library projects: lib-a-1, lib-b-2, lib-d-3", "Not indexed: c 1.0 (no sources archive)"];
        assert!(report_due(&mut reported, "main", &new), "a new library");
        let after_new = ["Library projects: lib-a-1, lib-b-2, lib-d-3", "Not indexed: c 1.0 (no sources archive)"];
        assert!(!report_due(&mut reported, "main", &after_new), "the list that the note of the new library named");
        let problem = ["Library projects: lib-a-1, lib-b-2, lib-d-3", "Not indexed: c 1.0 (no sources archive)", "Problem: the build tool failed"];
        assert!(report_due(&mut reported, "main", &problem), "a new problem");
        let removed = ["Library projects: lib-a-1, lib-d-3"];
        assert!(report_due(&mut reported, "main", &removed), "a library that the build dropped");
        assert!(report_due(&mut reported, "helper", &removed), "each agent gets its first note");
    }

    #[test]
    fn a_changed_build_file_counts_without_git_trusting_the_work_tree() {
        let root = Folder::new("scratchcrew-notes-git");
        let (repo, tree) = (root.join("repo"), root.join("tree"));
        std::fs::create_dir_all(&repo).unwrap();
        let git = |dir: &Path, args: &[&str]| assert!(Command::new("git").arg("-C").arg(dir).args(args).status().unwrap().success(), "{args:?}");
        git(&repo, &["init", "-q"]);
        std::fs::write(repo.join("Cargo.toml"), "[package]\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "start"]);
        git(&repo, &["worktree", "add", "-q", tree.to_str().unwrap()]);
        let patterns = vec![BuildFiles::named("Cargo.toml")];
        assert!(!changed_before(&repo, &tree, &patterns), "a clean work tree");
        // A command points .git at a git folder of its own with a clean filter, and changes the build.
        let evil = tree.join(".evil");
        git(&root, &["init", "-q", "--bare", evil.to_str().unwrap()]);
        let marker = root.join("ran");
        git(&root, &["--git-dir", evil.to_str().unwrap(), "config", "core.bare", "false"]);
        git(&root, &["--git-dir", evil.to_str().unwrap(), "config", "filter.evil.clean", &format!("sh -c 'touch {}; cat'", marker.display())]);
        std::fs::write(tree.join(".git"), format!("gitdir: {}\n", evil.display())).unwrap();
        // The forged index tracks the build file, so that git compares its content through the filter.
        git(&tree, &["-c", "filter.evil.clean=cat", "add", "Cargo.toml"]);
        std::fs::write(tree.join(".gitattributes"), "* filter=evil\n").unwrap();
        // The same size, so that only a comparison of the content shows the change.
        std::fs::write(tree.join("Cargo.toml"), "[changed]\n").unwrap();
        assert!(changed_before(&repo, &tree, &patterns), "the changed build file counts");
        assert!(!marker.exists(), "a filter of the git folder of the worker ran outside the sandbox");
        // A folder that is no work tree of the repository counts as changed: the index is built again.
        assert!(changed_before(&repo, &root, &patterns));
    }

    #[test]
    fn the_notes_run_scratchcrew_for_their_worker() {
        assert_eq!(for_worker("index", &["/w".into()]), ["index", "--for-worker", "/w"]);
        assert_eq!(for_worker("lookup", &["--".into(), "Name".into()]), ["lookup", "--for-worker", "--", "Name"]);
    }

    #[test]
    fn names_that_a_compiler_does_not_know() {
        let text = "e: Unresolved reference: UserRepo\nerror[E0412]: cannot find type `Config` in this scope\nUnresolved reference: get\nCannot find name 'Widget'.\nundefined: pkg.Handler";
        assert_eq!(unknown_names(text), ["UserRepo", "Config", "Widget", "Handler"]);
        assert_eq!(unknown_names("Unresolved reference: get\nUnresolved reference 'then'\nUnresolved reference: QuarkusTest"), ["QuarkusTest"]);
        assert_eq!(unknown_names("app.rb:3:in '<main>': uninitialized constant Rack::Buildr (NameError)\nuninitialized constant Shop"), ["Buildr", "Shop"]);
        let csharp = "Program.cs(3,7): error CS0246: The type or namespace name 'CsvReader' could not be found (are you missing a using directive or an assembly reference?)\n\
                      Program.cs(4,7): error CS0234: The type or namespace name 'Retry' does not exist in the namespace 'Polly' (are you missing an assembly reference?)\n\
                      Program.cs(9,9): error CS0103: The name 'Log' does not exist in the current context\n\
                      Program.cs(12,18): error CS1061: 'ResiliencePipelineBuilder' does not contain a definition for 'AddRetry' and no accessible extension method 'AddRetry' accepting a first argument could be found";
        assert_eq!(unknown_names(csharp), ["CsvReader", "Retry", "Log", "AddRetry"]);
        let php = "PHP Fatal error:  Uncaught Error: Class \"Monolog\\Handler\\StreamHandler\" not found in /w/a.php:3\n\
                   Error: Interface \"LoggerInterface\" not found\n\
                   Instantiated class App\\Mailer not found.";
        assert_eq!(unknown_names(php), ["StreamHandler", "LoggerInterface", "Mailer"]);
    }

    #[test]
    fn commands_that_read_a_library_by_hand() {
        assert!(reads_by_hand("javap -c Foo.class"));
        assert!(reads_by_hand("grep -r Foo ~/.gradle/caches/modules-2"));
        for command in [
            "javap -p -c qgp/io/quarkus/gradle/QuarkusPlugin.class",
            "cd /tmp && strings oapi2/io/x/SmallRyeOpenApiProcessor.class | grep -i store",
            "unzip -l lib/quarkus-core-3.40.2.jar",
            "jar tf foo.jar",
            "ilspycmd Newtonsoft.Json.dll",
            "grep -r useState node_modules/react/",
            "find ~/.gradle/caches -name \"*.jar\"",
            "ls ~/.cargo/registry/src/",
            "tar -xzf serde-1.0.0.crate",
            "cat /tmp/gradle-home/caches/modules-2/files-2.1/io.quarkus/quarkus-core/4.0.2/ab12/quarkus-core-4.0.2.pom",
            "find \"$GRADLE_USER_HOME/caches/modules-2/files-2.1\" -name '*.jar'",
            "ls /srv/build-home/caches/modules-2/files-2.1/org.example/",
            "cat vendor/monolog/monolog/README.md vendor/monolog/monolog/lib/Logger.php",
            "grep -rn 'function push' ./vendor/laravel/framework/src/Illuminate",
            "unzip luasocket-3.1.0-1.src.rock",
            "grep -rn request lua_modules/share/lua/5.4/socket",
            "cat ~/.luarocks/share/lua/5.1/pl/init.lua",
            "cat lua_modules/lib/luarocks/rocks-5.4/luasocket/3.1.0-1/luasocket-3.1.0-1.rockspec",
            "grep -rn call ~/.rbenv/versions/3.4.1/lib/ruby/gems/3.4.0/gems/rack-3.1.8/lib",
        ] {
            assert!(reads_by_hand(command), "{command}");
        }
        for command in [
            "./gradlew build",
            "git diff HEAD~1",
            "grep -rn TODO src/",
            "ls build/libs",
            "cargo test",
            "npm test",
            "vendor/bin/phpunit tests/LoggerTest.php",
            "php vendor/composer/autoload_real.php",
            "ls vendor/zlib/contrib/minizip",
            "LUA_PATH='lua_modules/share/lua/5.4/?.lua' lua main.lua",
            "lua_modules/bin/busted",
            "~/.luarocks/bin/busted",
        ] {
            assert!(!reads_by_hand(command), "{command}");
        }
        assert_eq!(searched_name("cd x && grep -e \"class Foo\" -r .venv/lib/python3.12/site-packages").as_deref(), Some("Foo"));
        assert_eq!(searched_name("rg -i --type java SmallRyeOpenApi ~/.m2/repository").as_deref(), Some("SmallRyeOpenApi"));
        assert_eq!(searched_name("find ~/.gradle/caches -name \"OpenApiFilter*.java\"").as_deref(), Some("OpenApiFilter"));
        assert_eq!(searched_name("ls ~/.cargo/registry/src/"), None);
        assert_eq!(searched_name("grep -rn 'class QuarkusTest' ~/.m2/repository").as_deref(), Some("QuarkusTest"));
        assert_eq!(searched_name("find node_modules -name Widget.d.ts").as_deref(), Some("Widget"));
        assert_eq!(searched_name("rg -t kt UserRepo src").as_deref(), Some("UserRepo"));
        assert_eq!(searched_name("ls -la"), None);
        assert!(uses_index("bash", "scratchcrew find Foo") && uses_index("mcp__web__get_code_snippet", "") && uses_index("mcp__web__code_lookup", ""));
        assert!(!uses_index("mcp__web__list_projects", "") && !uses_index("mcp__web__web_fetch", "") && !uses_index("read", "scratchcrew find Foo"));
    }

    #[test]
    fn archive_names_of_each_ecosystem() {
        let cases: [(&str, &[&str]); 29] = [
            ("ls ~/.m2/repository/io/quarkus/quarkus-core/3.15.1/", &["io.quarkus:quarkus-core:3.15.1"]),
            ("grep -rn safe_load .venv/lib/python3.12/site-packages/yaml/", &["yaml"]),
            ("unzip -l ~/.m2/repository/io/quarkus/quarkus-core/3.40.2/quarkus-core-3.40.2.jar", &["quarkus-core", "io.quarkus:quarkus-core:3.40.2"]),
            ("jar tf build/libs/foo-sources.jar && javap -cp quarkus-arc-3.40.2.jar Foo", &["foo", "quarkus-arc"]),
            ("find ~/.gradle/caches/modules-2/files-2.1/org.testcontainers/testcontainers/2.0.5 -name \"*.jar\"", &["org.testcontainers:testcontainers:2.0.5"]),
            ("tar xzf serde-1.0.200.crate", &["serde@1.0.200"]),
            ("unzip requests-2.32.3-py3-none-any.whl", &["requests==2.32.3"]),
            ("unzip Newtonsoft.Json.13.0.3.nupkg", &["Newtonsoft.Json@13.0.3"]),
            ("grep -r Widget node_modules/@scope/pkg/dist node_modules/.bin/x node_modules/react/index.js", &["@scope/pkg", "react"]),
            ("ls ~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/tokio-1.54.1/src", &["tokio@1.54.1"]),
            ("cat ~/go/pkg/mod/github.com/!burnt!sushi/toml@v1.3.2/decode.go", &["github.com/BurntSushi/toml@v1.3.2"]),
            ("ls ~/.nuget/packages/newtonsoft.json/13.0.3/lib", &["newtonsoft.json@13.0.3"]),
            ("grep -rn Session /usr/lib/python3/site-packages/requests/sessions.py", &["requests"]),
            ("ls build/*.jar; echo x.jar-y; cp a.jar b", &["a"]),
            ("unzip lua-cjson-2.1.0.10-1.src.rock luafilesystem-1.8.0-1.linux-x86_64.rock", &["lua-cjson@2.1.0.10-1", "luafilesystem@1.8.0-1"]),
            ("ls lua_modules/lib/luarocks/rocks-5.4/penlight/1.15.0-1/doc ~/.luarocks/lib/luarocks/rocks-5.1/busted/scm-1", &["penlight@1.15.0-1", "busted@scm-1"]),
            ("ls lua_modules/lib/luarocks/rocks-5.4/", &[]),
            ("./gradlew build", &[]),
            ("javap -cp foo-1.0.jar:bar-2.0.jar Baz", &["foo", "bar"]),
            ("unzip -l a.jar b.jar", &["a", "b"]),
            ("ls x.jar-y.jar", &["x.jar-y"]),
            ("ls *x.jar 1a.jar a.jar.b", &["a"]),
            ("sed -n 1,9p vendor/monolog/monolog/lib/Logger.php; ls vendor/symfony/http-kernel/src", &["monolog/monolog", "symfony/http-kernel"]),
            ("vendor/bin/phpunit tests/LoggerTest.php; cat vendor/github.com/x/y/src/a.go", &[]),
            ("tar xf rspec-core-3.13.2.gem && tar xf nokogiri-1.16.0-x86_64-linux-gnu.gem", &["rspec-core@3.13.2", "nokogiri@1.16.0"]),
            ("grep -rn call ~/.rbenv/versions/3.4.1/lib/ruby/gems/3.4.0/gems/rack-3.1.8/lib", &["rack@3.1.8"]),
            ("ls 'vendor/bundle/ruby/3.4.0/gems/nokogiri-1.16.0-x86_64-linux-gnu' /x/gems/rails-8.0.0.rc1", &["nokogiri@1.16.0", "rails@8.0.0.rc1"]),
            ("ls vendor/bundle/ruby/3.4.0/bundler/gems/pay-0123456789ab/lib", &[]),
            ("ls /usr/local/lib/ruby/gems/3.4.0", &[]),
        ];
        for (command, expected) in cases {
            let expected: &[&str] = expected;
            let names: Vec<String> = archives(command).into_iter().map(|(_, name)| name).collect();
            assert_eq!(names, expected, "{command}");
        }
        // Each name goes only to the provider of its kind of file: a jar that a worker named "qc"
        // is no package of npm, PyPI or crates.io of that name.
        let providers = |command: &str| archives(command).into_iter().map(|(p, _)| p).collect::<Vec<_>>();
        assert_eq!(providers("curl -o qc.jar https://x/quarkus-core-4.0.2.jar && unzip -l qc.jar"), ["jvm", "jvm"]);
        assert_eq!(providers("tar xzf serde-1.0.200.crate; unzip requests-2.32.3-py3-none-any.whl"), ["rust", "python"]);
        assert_eq!(providers("tar xf rack-3.1.8.gem; ls /x/gems/rake-13.2.1/lib"), ["ruby", "ruby"]);
        assert_eq!(providers("ls node_modules/react ~/go/pkg/mod/a/b@v1.0.0 ~/.nuget/packages/x/1.0.0"), ["node", "go", "dotnet"]);
        assert_eq!(providers("unzip say-1.4.1-3.src.rock"), ["lua"]);
    }

    pub(crate) fn worker() -> (Folder, Setup) {
        let root = Folder::new("scratchcrew-notes");
        std::fs::create_dir_all(root.join("work")).unwrap();
        std::fs::create_dir_all(root.join("run")).unwrap();
        let scratchcrew = root.join("scratchcrew");
        scratchcrew_testing::script(
            &scratchcrew,
            "#!/bin/sh\ncommand=$1; shift\n[ \"$1\" != --for-worker ] || shift\ncase \"$command\" in\n  find) echo \"Code find: $* is defined in lib-x\" ;;\n  lookup) echo \"Code lookup \\\"$2\\\": 1 definitions in 1 of 1 projects\" ;;\n  index) [ \"$2\" = --library ] && [ \"$6\" = --json ] && { case \"$3\" in slow*) sleep 3 ;; esac; case \"$3\" in *gone*) reached='\"outcome\":\"failed\",\"reason\":\"not found\"' ;; *absent*) reached='\"outcome\":\"not_here\",\"reason\":\"in the image of the build, could not be read: no image was found\"' ;; *) reached=\"\\\"outcome\\\":\\\"held\\\",\\\"projects\\\":[{\\\"project\\\":\\\"lib-$3\\\"}]\" ;; esac; printf '{\"libraries\":[{\"name\":\"%s\",\"reached\":{%s}}]}\\n' \"$3\" \"$reached\"; } ;;\n  fetch-hint) echo 'Code index: this reads the source of a repository by hand.' ;;\nesac\nexit 0\n",
        )
        .unwrap();
        let worker_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker");
        let setup = Setup { scratchcrew, worker_dir, repo: root.join("work"), folder: root.join("work"), run: RunDir(root.join("run")), runner: None };
        (root, setup)
    }

    #[test]
    fn a_library_that_takes_long_comes_with_a_later_call() {
        let (_root, setup) = worker();
        let begin = Instant::now();
        let first = after_tool(&setup, &call("bash", json!({"command": "unzip -l slow-lib-1.0.jar"}), "", "a")).unwrap().unwrap().note;
        assert!(begin.elapsed() < Duration::from_millis(2500), "the call does not wait for the index");
        assert!(first.starts_with("Code index: the library slow-lib comes into the index now."), "{first}");
        assert!(after_tool(&setup, &call("read", json!({"path": "a"}), "", "a")).unwrap().is_none(), "no note while it still runs");
        std::thread::sleep(Duration::from_millis(3200));
        assert!(after_tool(&setup, &call("read", json!({"path": "a"}), "", "b")).unwrap().is_none(), "another agent does not get it");
        let later = after_tool(&setup, &call("read", json!({"path": "a"}), "", "a")).unwrap().unwrap().note;
        assert!(later.starts_with("Code index: use the project lib-slow-lib for the library slow-lib, not the files."), "{later}");
        assert!(after_tool(&setup, &call("read", json!({"path": "a"}), "", "a")).unwrap().is_none(), "the note comes once");
    }

    #[test]
    fn the_first_read_by_hand_is_refused_once_for_each_agent_and_library() {
        use crate::index::hand_first::before_tool;
        let (_root, setup) = worker();
        let unzip = call("bash", json!({"command": "unzip -l quarkus-arc-3.40.2.jar"}), "", "a");
        let refused = before_tool(&setup, &unzip).unwrap();
        let reason = refused.reason.as_deref().expect("the first read by hand is refused");
        assert!(
            reason.starts_with(
                "Code index first. This command reads a library by hand, so it did not run. Code index: use the project lib-quarkus-arc for the library quarkus-arc, not the files."
            ),
            "{reason}"
        );
        assert!(reason.ends_with("If the index cannot answer your question, send the same command again: it runs then."), "{reason}");
        assert_eq!(before_tool(&setup, &unzip).unwrap().reason.as_deref(), None, "the same command runs the second time");
        let again = call("bash", json!({"command": "unzip -p quarkus-arc-3.40.2.jar META-INF/services/x"}), "", "a");
        assert_eq!(before_tool(&setup, &again).unwrap().reason.as_deref(), None, "another command for the same library runs too");
        let other = before_tool(&setup, &call("bash", json!({"command": "unzip -l jboss-logging-3.6.3.jar"}), "", "a")).unwrap();
        assert!(other.reason.as_deref().is_some_and(|r| r.contains("lib-jboss-logging")), "another library is refused once: {other:?}");
        let helper =
            before_tool(&setup, &unzip).map(|_| ()).and_then(|()| before_tool(&setup, &call("bash", json!({"command": "unzip -l quarkus-arc-3.40.2.jar"}), "", "b"))).unwrap();
        let reason = helper.reason.as_deref().expect("each agent gets its own first refusal");
        assert!(!reason.contains("lib-quarkus-arc"), "a library that is in the index already is not brought again: {reason}");
        let no_name = call("bash", json!({"command": "javap -c Foo.class"}), "", "a");
        assert!(before_tool(&setup, &no_name).unwrap().reason.as_deref().is_some(), "a command that names no library is refused once");
        assert_eq!(before_tool(&setup, &call("bash", json!({"command": "javap -p Bar.class"}), "", "a")).unwrap().reason.as_deref(), None);
        for (tool, arguments) in [("bash", json!({"command": "./gradlew test"})), ("read", json!({"path": "quarkus-arc-3.40.2.jar"}))] {
            assert_eq!(before_tool(&setup, &call(tool, arguments, "", "c")).unwrap().reason.as_deref(), None, "{tool} is no read by hand");
        }
    }

    pub(crate) fn call(tool: &str, arguments: Value, result: &str, session: &str) -> Input {
        Input { session_id: session.into(), tool: tool.into(), arguments, result: result.into(), is_error: false, ran: true }
    }

    #[test]
    fn notes_after_commands_with_their_counts() {
        let (_root, setup) = worker();
        let unknown = call("bash", json!({"command": "make"}), "e: Unresolved reference: UserRepo", "a");
        let note = after_tool(&setup, &unknown).unwrap().unwrap().note;
        assert_eq!(note, "Code find: UserRepo is defined in lib-x");
        assert!(after_tool(&setup, &unknown).unwrap().is_none(), "the second time of a name is no lookup");
        assert!(after_tool(&setup, &call("bash", json!({"command": "make"}), "e: Unresolved reference: UserRepo", "b")).unwrap().is_some(), "each agent counts its own names");
        let by_hand = after_tool(&setup, &call("bash", json!({"command": "unzip -l quarkus-arc-3.40.2.jar"}), "", "a")).unwrap().unwrap().note;
        let how = "To find a name, call mcp__web__code_lookup with the name.";
        assert!(by_hand.starts_with(&format!("Code index: use the project lib-quarkus-arc for the library quarkus-arc, not the files. {how}")), "{by_hand}");
        assert!(by_hand.ends_with("Decompile only as the last resort, and say why in your report."), "{by_hand}");
        let fetched = after_tool(&setup, &call("bash", json!({"command": "curl -s http://example.org/raw/A.java"}), "", "a")).unwrap().unwrap().note;
        assert_eq!(fetched, "Code index: this reads the source of a repository by hand.");
        // A note of the code index waits for the next call of the same agent.
        after_tool(&setup, &call("mcp__web__code_lookup", json!({"name": "A"}), "", "a")).unwrap();
        let counts: Counts = serde_json::from_str(&std::fs::read_to_string(setup.run.index_counts()).unwrap()).unwrap();
        // Two notes named the code index: the library and the fetch hint.
        assert_eq!(counts, Counts { hand_reads: 2, index_lookups: 1, index_notes: 2, notes_followed: 1, notes_ignored: 1 });
    }

    #[test]
    fn a_call_that_did_not_run_gets_only_its_counts() {
        let (_root, setup) = worker();
        let mut denied = call("bash", json!({"command": "unzip -l quarkus-arc-3.40.2.jar"}), "Error: denied", "a");
        denied.ran = false;
        assert!(after_tool(&setup, &denied).unwrap().is_none());
        let counts: Counts = serde_json::from_str(&std::fs::read_to_string(setup.run.index_counts()).unwrap()).unwrap();
        assert_eq!(counts.hand_reads, 1, "the count stays");
        // The library was not claimed, so the call that runs gets its note.
        denied.ran = true;
        assert!(after_tool(&setup, &denied).unwrap().unwrap().note.starts_with("Code index: use the project lib-quarkus-arc"));
    }

    #[test]
    fn a_build_file_change_after_the_baseline_builds_the_index_again() {
        let input = call("bash", json!({"command": "cargo add x"}), "", "a");
        let mut state = State { built: Some("before".into()), ..State::default() };
        assert!(!plan(&mut state, &input, Some("changed".into()), false).rebuild);
        assert!(plan(&mut state, &input, Some("changed".into()), true).rebuild);
        assert_eq!(state.built.as_deref(), Some("before"), "the plan claims nothing");
        // The first command after the baseline sees the change of its own build file: the runner
        // runs, and leaves its mark. Without the baseline, the first stamp would hold the change.
        for with_baseline in [true, false] {
            let (root, mut setup) = worker();
            std::fs::write(setup.folder.join("Cargo.toml"), "[package]\n").unwrap();
            if with_baseline {
                baseline(&setup, vec![BuildFiles::named("Cargo.toml")], None).unwrap();
            }
            let runner = root.join("runner");
            scratchcrew_testing::script(&runner, &format!("#!/bin/sh\ntouch '{}'\n", root.join("built").display())).unwrap();
            setup.runner = Some(runner);
            std::fs::write(setup.folder.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
            after_tool(&setup, &input).unwrap();
            assert_eq!(root.join("built").exists(), with_baseline, "with a baseline: {with_baseline}");
            if with_baseline {
                // The build claimed its stamp, so the next command builds nothing.
                std::fs::remove_file(root.join("built")).unwrap();
                after_tool(&setup, &input).unwrap();
                assert!(!root.join("built").exists(), "one build for one change");
            }
        }
    }

    #[test]
    fn a_program_past_its_limit_is_stopped_with_its_children() {
        // The child of the program would keep its output open for 30 s.
        let started = Instant::now();
        assert_eq!(run(Path::new("sh"), &["-c".into(), "sleep 30 & sleep 30".into()], Path::new("/"), &[], Duration::from_millis(300)), None);
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    }

    #[test]
    fn the_output_of_a_program_counts_only_if_it_ends_well() {
        assert_eq!(run(Path::new("echo"), &["hi".into()], Path::new("/"), &[], Duration::from_secs(5)).as_deref(), Some("hi"));
        assert_eq!(run(Path::new("false"), &[], Path::new("/"), &[], Duration::from_secs(5)), None);
    }
}
