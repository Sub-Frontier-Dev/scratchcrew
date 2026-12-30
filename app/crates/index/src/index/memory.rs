//! The memory limits of index jobs. One job of the graph program can need many GB, for example for
//! a whole source repository. A job that does not fit must fail alone, with an answer that says what
//! to do, and not take the memory of the workers of a run or of the computer.
//!
//! The graph program runs one daemon for each user, and the index jobs are children of that daemon.
//! So the limit holds only if the daemon itself runs in a scope with a limit: a limit around one
//! `cli` call does not reach the job. `scratchcrew serve` calls [`Limit::ensure_daemon`] at its
//! start, and `Indexer` calls it before each process of the graph program, also for a question. After
//! an index job, it calls [`stopped`], which reads the count of jobs that the limit stopped.
//! `Indexer::index_source` refuses a source repository with more files than the limit allows.
//!
//! `SCRATCHCREW_INDEX_MEMORY_MB` sets the limit (0 turns it off). By default it is 60 percent of the
//! memory of the computer. A job can use as much swap again, so a large standard library is slow but
//! not refused. Swap in compressed memory (zram) takes memory too, so it has a limit.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use scratchcrew_base::procs::{wait_until, wait_within};

/// The share of the memory of the computer that the graph program gets, in percent.
const SHARE: u64 = 60;
/// The memory budget that the graph program plans with, in percent of the hard limit.
const BUDGET: u64 = 80;
/// Files of a source repository for each MB of the limit. A repository of tens of thousands of
/// files can need several GB.
const FILES_PER_MB: u64 = 2;
const SCOPE: &str = "scratchcrew-graph.scope";
const DAEMON_ARG: &str = "--cbm-daemon-internal";
/// The longest start of the daemon. On a slow computer, it takes many seconds.
pub(super) const START_LIMIT: Duration = Duration::from_secs(30);
/// The longest wait for an answer of systemd.
const SYSTEMD_LIMIT: Duration = Duration::from_secs(10);
/// The longest wait for the end of a scope without a daemon.
const SCOPE_END: Duration = Duration::from_secs(2);
/// The control groups of this computer (cgroup v2).
const CGROUPS: &str = "/sys/fs/cgroup";
/// After a failure, scratchcrew asks systemd again only after this time, so that not each question
/// waits for the same failure.
pub(super) const AGAIN: Duration = Duration::from_secs(60);

/// The limit in MB for a setting and a total memory. None means no limit, which only the setting
/// 0 asks for. A setting that is no number gives the default share, as no setting does, so that a
/// typo never removes the limit.
pub fn limit_from(setting: Option<&str>, total: Option<u64>) -> Option<u64> {
    match setting.map(str::trim).filter(|s| !s.is_empty()).map(str::parse::<u64>) {
        Some(Ok(0)) => None,
        Some(Ok(mb)) => Some(mb),
        Some(Err(_)) | None => total.map(|mb| mb * SHARE / 100),
    }
}

pub fn limit_mb() -> Option<u64> {
    let total = scratchcrew_base::free_memory::own_memory().map(|m| m.total_mb);
    let setting = std::env::var("SCRATCHCREW_INDEX_MEMORY_MB").ok();
    if let Some(value) = setting.as_deref().filter(|v| !v.trim().is_empty() && v.trim().parse::<u64>().is_err()) {
        tracing::warn!("SCRATCHCREW_INDEX_MEMORY_MB={value} is no number of MB, so the graph program gets the default limit");
    }
    limit_from(setting.as_deref(), total)
}

/// The most files of a source repository that one index job takes. `SCRATCHCREW_SOURCE_MAX_FILES`
/// sets it, else it follows the memory limit.
pub fn max_source_files() -> Option<usize> {
    let set = std::env::var("SCRATCHCREW_SOURCE_MAX_FILES").ok().and_then(|v| v.trim().parse().ok());
    set.or_else(|| limit_mb().and_then(|mb| usize::try_from(mb * FILES_PER_MB).ok()))
}

/// The control group of a process, from the text of /proc/PID/cgroup (cgroup v2).
pub fn cgroup_of(text: &str) -> Option<&str> {
    text.lines().find_map(|l| l.strip_prefix("0::"))
}

/// The count of processes that the kernel stopped for memory, from memory.events.
pub fn oom_kills(events: &str) -> u64 {
    events.lines().find_map(|l| l.strip_prefix("oom_kill ")).and_then(|n| n.trim().parse().ok()).unwrap_or(0)
}

fn in_scope(group: &str) -> bool {
    group.ends_with(&format!("/{SCOPE}"))
}

/// Whether scratchcrew refuses index jobs now because of a daemon that runs, as
/// [`Limit::ensure_daemon`] and [`refusal`] decide it, but without starting a daemon.
pub fn refuses_jobs(tool: &Path) -> bool {
    refuses(limit_mb(), &daemons(tool), scopes)
}

/// The rule of [`refuses_jobs`]: a limit is on, and daemons run, but none in the scope. Where no
/// scope can start, scratchcrew starts the daemon without a limit itself, so it refuses no job for that.
fn refuses(limit: Option<u64>, groups: &[String], scopes: impl FnOnce() -> Scopes) -> bool {
    limit.is_some() && !groups.is_empty() && !groups.iter().any(|g| in_scope(g)) && scopes() != Scopes::Missing
}

/// Whether the systemd of the user can start a scope.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Scopes {
    Work,
    /// It cannot, as in most containers, or the computer has no cgroup v2, which the limit needs.
    Missing,
    /// It gave no answer in time, so a limit can still be possible.
    Unknown,
}

impl Scopes {
    /// Whether an answer of this age still holds. A systemd that works stays, and one that failed can come back.
    fn holds(self, age: Duration) -> bool {
        match self {
            Scopes::Work => true,
            Scopes::Missing | Scopes::Unknown => age < AGAIN,
        }
    }
}

fn scopes() -> Scopes {
    if !Path::new(CGROUPS).join("cgroup.controllers").exists() {
        return Scopes::Missing;
    }
    static LAST: Mutex<Option<(Instant, Scopes)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_, scopes)) = last.filter(|(at, scopes)| scopes.holds(at.elapsed())) {
        return scopes;
    }
    let mut probe = Command::new("systemd-run");
    probe.args(["--user", "--scope", "--quiet", "--collect", "--", "true"]);
    let found = match probe.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        Err(_) => Scopes::Missing,
        Ok(mut child) => match wait_within(&mut child, "systemd-run", SYSTEMD_LIMIT) {
            Ok(status) if status.success() => Scopes::Work,
            Ok(_) => Scopes::Missing,
            Err(_) => Scopes::Unknown,
        },
    };
    *last = Some((Instant::now(), found));
    found
}

/// The control groups of the running daemons of the graph program `tool` of this user. A daemon
/// of another program or of another user runs no job of this one.
fn daemons(tool: &Path) -> Vec<String> {
    use std::os::unix::fs::MetadataExt;
    let me = std::fs::metadata("/proc/self").map(|m| m.uid()).ok();
    let tool = tool.canonicalize().unwrap_or_else(|_| tool.to_path_buf());
    let mut found = Vec::new();
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        // The daemon of another user is no daemon of this user's jobs.
        if std::fs::metadata(entry.path()).map(|m| m.uid()).ok() != me {
            continue;
        }
        if std::fs::read_link(entry.path().join("exe")).ok().as_deref() != Some(tool.as_path()) {
            continue;
        }
        if is_daemon(&entry.path())
            && let Ok(text) = std::fs::read_to_string(entry.path().join("cgroup"))
            && let Some(group) = cgroup_of(&text)
        {
            found.push(group.to_string());
        }
    }
    found
}

/// Whether the process with this folder in /proc has the argument of a daemon of the graph program.
fn is_daemon(process: &Path) -> bool {
    std::fs::read(process.join("cmdline")).is_ok_and(|arguments| arguments.split(|b| *b == 0).any(|a| a == DAEMON_ARG.as_bytes()))
}

#[derive(Debug, PartialEq)]
pub enum Daemon {
    /// In the scope with the limit. The folder of its control group.
    Limited(PathBuf),
    /// Outside of it, so its jobs have no limit of scratchcrew.
    Outside(String),
    Unlimited,
    /// A limit is set, but this computer starts no scope, for example without a systemd of the user.
    NoScope,
    /// A limit is set and a scope can start, but the daemon did not start in it. Why.
    NotStarted(String),
    /// A limit is set, but the lock of the start of the daemon could not be taken. Why.
    Unlocked(String),
}

/// How long a process of the graph program for questions stays. The daemon that it uses stays as long.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stays {
    ForQuestions,
    /// It ends after one question, so that a daemon outside the limit ends too and the next start can work.
    ForOne,
}

/// `failed_lately`: a start of the daemon failed a short time ago. A daemon outside the limit is then most likely one
/// that a question started. Else it belongs to other sessions of the user, and ends with none of ours.
fn stays(daemon: &Daemon, failed_lately: bool) -> Stays {
    match daemon {
        Daemon::NotStarted(_) | Daemon::Unlocked(_) => Stays::ForOne,
        Daemon::Outside(_) if failed_lately => Stays::ForOne,
        Daemon::Outside(_) | Daemon::Limited(_) | Daemon::Unlimited | Daemon::NoScope => Stays::ForQuestions,
    }
}

/// The memory limit of the daemon that one indexer starts. The default is no limit.
#[derive(Debug, Clone, Default)]
pub struct Limit {
    mb: Option<u64>,
    /// The last start that failed: when and why. The copies of an indexer share it.
    failed: Arc<Mutex<Option<(Instant, String)>>>,
}

impl Limit {
    /// The limit of the settings.
    pub fn from_env() -> Limit {
        Limit { mb: limit_mb(), failed: Arc::default() }
    }

    /// How long a process stays that starts for a question now, with this daemon.
    pub fn stays(&self, daemon: &Daemon) -> Stays {
        let failed = self.failed.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        stays(daemon, failed.as_ref().is_some_and(|(at, _)| at.elapsed() < AGAIN))
    }

    /// Make sure that the daemon of the graph program runs in the scope with the limit. If no
    /// daemon runs, it starts a permanent one there. A daemon that a client starts by itself ends
    /// with its last client, and the next one starts wherever its caller runs, so only a permanent
    /// daemon stays in the scope. A daemon that runs elsewhere stays, because other sessions of the
    /// user can use it.
    pub fn ensure_daemon(&self, tool: &Path, state: &Path) -> Daemon {
        let Some(mb) = self.mb else { return Daemon::Unlimited };
        // Two processes at once must not both start a daemon, one of them outside the scope.
        let _lock = match lock_start(state) {
            Ok(held) => held,
            Err(e) => return Daemon::Unlocked(format!("{e:#}")),
        };
        let groups = daemons(tool);
        if let Some(group) = groups.iter().find(|g| in_scope(g)) {
            return Daemon::Limited(folder_of(group));
        }
        if let Some(other) = groups.into_iter().next() {
            return if scopes() == Scopes::Missing { Daemon::NoScope } else { Daemon::Outside(other) };
        }
        let mut failed = self.failed.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((_, why)) = failed.as_ref().filter(|(at, _)| at.elapsed() < AGAIN) {
            return Daemon::NotStarted(why.clone());
        }
        let started = match scopes() {
            Scopes::Missing => return Daemon::NoScope,
            Scopes::Work => start(tool, mb),
            Scopes::Unknown => Err(anyhow::anyhow!("systemd gave no answer")),
        };
        started.map_or_else(
            |e| {
                let why = format!("{e:#}");
                *failed = Some((Instant::now(), why.clone()));
                Daemon::NotStarted(why)
            },
            Daemon::Limited,
        )
    }
}

/// Start the daemon in the scope, and give the folder of its control group.
fn start(tool: &Path, mb: u64) -> Result<PathBuf> {
    // `daemons` does not know the daemon of a script around the graph program, but the scope has it.
    match settled_scope()? {
        Scope::Runs(folder) => return Ok(folder),
        Scope::Rest => bail!("{SCOPE} still has processes of an earlier daemon"),
        Scope::Gone => {}
    }
    let mut command = Command::new("systemd-run");
    command.args(scope_args(mb)).arg(tool).args(["daemon", "start"]);
    // The daemon gets the outputs too and keeps them open, so nobody can read them to their end.
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().context("cannot run systemd-run")?;
    let Some(status) = wait_until(&mut child, Instant::now() + START_LIMIT).context("cannot wait for the start of the daemon")? else {
        // Only the start is given up. The daemon below it can still come up, and the next job then finds it.
        child.kill().and_then(|()| child.wait()).context("cannot stop the start of the daemon")?;
        bail!("the start of the daemon took longer than {START_LIMIT:?}");
    };
    ensure!(status.success(), "the start of the daemon failed ({status})");
    match settled_scope()? {
        Scope::Runs(folder) => Ok(folder),
        Scope::Gone | Scope::Rest => bail!("the daemon ended at once"),
    }
}

fn folder_of(group: &str) -> PathBuf {
    Path::new(CGROUPS).join(group.trim_start_matches('/'))
}

/// The scope of the daemon, as systemd and its control group show it.
#[derive(Debug, PartialEq)]
enum Scope {
    /// systemd does not know it, so a new one can start.
    Gone,
    /// systemd still knows it, but no daemon runs in it: it ends now, or a child outlived the daemon.
    Rest,
    /// A daemon runs in it. The folder of its control group.
    Runs(PathBuf),
}

impl Scope {
    /// `group` is the control group that systemd names, empty without one, and `processes` the content
    /// of its `cgroup.procs`.
    fn of(group: &str, processes: &str, is_daemon: impl Fn(&str) -> bool) -> Scope {
        if group.is_empty() {
            Scope::Gone
        } else if processes.lines().any(is_daemon) {
            Scope::Runs(folder_of(group))
        } else {
            Scope::Rest
        }
    }
}

/// The scope after a short wait for its end. systemd still knows a scope for a moment after its last
/// process ended, and no new one with this name can start in that time.
fn settled_scope() -> Result<Scope> {
    let begin = Instant::now();
    loop {
        let scope = scope()?;
        if scope != Scope::Rest || begin.elapsed() > SCOPE_END {
            return Ok(scope);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn scope() -> Result<Scope> {
    let mut show = Command::new("systemctl");
    show.args(["--user", "show", "--value", "--property=ControlGroup", SCOPE]);
    let mut child = show.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().context("cannot run systemctl")?;
    let status = wait_within(&mut child, "systemctl", SYSTEMD_LIMIT)?;
    ensure!(status.success(), "systemctl failed ({status})");
    // One short line, so it never fills the pipe before the end.
    let group = std::io::read_to_string(child.stdout.take().context("no output of systemctl")?).context("cannot read the output of systemctl")?;
    // The folder goes away together with the scope, so one that is not there has no process.
    let processes = std::fs::read_to_string(folder_of(group.trim()).join("cgroup.procs")).unwrap_or_default();
    Ok(Scope::of(group.trim(), &processes, |pid| is_daemon(&Path::new("/proc").join(pid))))
}

/// Wait for the lock of the start of the daemon in the folder `state`. A file lock holds for all
/// scratchcrew processes.
fn lock_start(state: &Path) -> Result<scratchcrew_base::flock::Held> {
    let path = state.join("graph-daemon.lock");
    scratchcrew_base::flock::Held::wait(scratchcrew_base::flock::open(&path)?).with_context(|| format!("cannot lock {}", path.display()))
}

pub fn scope_args(mb: u64) -> Vec<String> {
    let mut args: Vec<String> = ["--user", "--scope", "--quiet", "--collect"].map(String::from).to_vec();
    args.push(format!("--unit={SCOPE}"));
    for property in [format!("MemoryMax={mb}M"), format!("MemorySwapMax={mb}M"), "OOMPolicy=continue".into()] {
        // OOMPolicy: a job that the limit stops must not stop the scope, or the daemon goes with it,
        // and the next client starts one outside the limit.
        args.extend(["-p".to_string(), property]);
    }
    args.extend(["-E".to_string(), format!("CBM_MEM_BUDGET_MB={}", mb * BUDGET / 100), "--".to_string()]);
    args
}

/// The answer that refuses an index job when the daemon runs outside the limit, when it did not
/// start within the limit, or when scratchcrew cannot tell where it runs. A job there could fill the
/// memory of the computer, which the limit exists to prevent.
pub fn refusal(daemon: &Daemon) -> Option<String> {
    match daemon {
        Daemon::Unlocked(why) => Some(format!(
            "scratchcrew does not start this index job: {why}, so it cannot make sure that the daemon of the graph program runs \
             within the memory limit of scratchcrew. Check that scratchcrew can write the folder of that lock. Or set \
             SCRATCHCREW_INDEX_MEMORY_MB=0 to index without a limit."
        )),
        Daemon::Outside(group) => Some(format!(
            "scratchcrew does not start this index job: the daemon of the graph program runs in {group}, outside the memory limit \
             of scratchcrew, so the job could fill the memory of the computer. When no session uses it, stop it with \
             `codebase-memory-mcp daemon stop`, and scratchcrew starts one with the limit. Or set SCRATCHCREW_INDEX_MEMORY_MB=0 to index \
             without a limit."
        )),
        Daemon::NotStarted(why) => Some(format!(
            "scratchcrew does not start this index job: the daemon of the graph program did not start within the memory limit of \
             scratchcrew: {why}. scratchcrew tries again after {} seconds. Or set SCRATCHCREW_INDEX_MEMORY_MB=0 to index without a limit.",
            AGAIN.as_secs()
        )),
        Daemon::Limited(_) | Daemon::Unlimited | Daemon::NoScope => None,
    }
}

/// The error of an index job that [`refusal`] refused. Its text is for the person who runs scratchcrew.
/// A worker gets the note `index-refused` instead, because it cannot change the daemon.
#[derive(Debug)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

pub fn stops(daemon: &Daemon) -> Option<u64> {
    let Daemon::Limited(folder) = daemon else { return None };
    std::fs::read_to_string(folder.join("memory.events")).ok().map(|t| oom_kills(&t))
}

pub fn stopped(before: Option<u64>, after: Option<u64>, what: &str) -> Option<String> {
    let (before, after) = (before?, after?);
    let mb = limit_mb()?;
    (after > before).then(|| {
        format!(
            "Indexing {what} needed more than {mb} MB of memory, the limit of the graph program (SCRATCHCREW_INDEX_MEMORY_MB). \
             Index a smaller part instead: the library of the module that you need, with code_index and its registry name."
        )
    })
}

pub fn warning(daemon: &Daemon) -> Option<String> {
    match daemon {
        Daemon::Unlocked(why) | Daemon::NotStarted(why) => Some(format!("index jobs are refused, because the graph program does not run within its memory limit: {why}")),
        Daemon::NoScope => Some("a memory limit of the graph program is set, but its scope of systemd could not start, so index jobs run without it".into()),
        Daemon::Outside(group) => Some(format!(
            "the daemon of the graph program runs in {group}, outside the memory limit of scratchcrew, so a large index job can fill \
             the memory. When no session uses it, stop it with: codebase-memory-mcp daemon stop"
        )),
        Daemon::Limited(_) | Daemon::Unlimited => None,
    }
}

/// The answer for a source with more files than one index job takes. It names its largest
/// folders, so that the agent indexes the one that it needs.
pub fn too_many_files(place: &str, files: usize, limit: usize, folders: &[(String, usize)]) -> String {
    let listed: Vec<String> = folders.iter().take(12).map(|(name, n)| format!("{name} ({n} files)")).collect();
    format!(
        "The source {place} has {files} files, more than the {limit} files that one index job takes on this computer \
         (SCRATCHCREW_SOURCE_MAX_FILES), because the graph program holds a whole job in memory. Index one folder of it at a time: \
         call code_index again with the same source and path set to the folder that you need. Its largest folders: {}. A \
         folder that is still too large has folders of its own.",
        if listed.is_empty() { "none".to_string() } else { listed.join(", ") }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn a_process_stays_only_beside_a_daemon_that_may_stay() {
        let text = || "x".to_string();
        for (daemon, failed_lately, expected) in [
            (Daemon::Limited("/x".into()), true, Stays::ForQuestions),
            (Daemon::Unlimited, false, Stays::ForQuestions),
            (Daemon::NoScope, false, Stays::ForQuestions),
            (Daemon::Outside(text()), false, Stays::ForQuestions),
            (Daemon::Outside(text()), true, Stays::ForOne),
            (Daemon::NotStarted(text()), true, Stays::ForOne),
            (Daemon::Unlocked(text()), false, Stays::ForOne),
        ] {
            assert_eq!(stays(&daemon, failed_lately), expected, "{daemon:?} {failed_lately}");
        }
    }

    #[test]
    fn jobs_are_refused_only_while_a_daemon_runs_outside_the_scope_with_the_limit() {
        let outside = "/user.slice/app.slice/konsole.scope".to_string();
        let inside = format!("/user.slice/user@1000.service/app.slice/{SCOPE}");
        assert!(refuses(Some(4000), std::slice::from_ref(&outside), || Scopes::Work));
        assert!(refuses(Some(4000), std::slice::from_ref(&outside), || Scopes::Unknown), "a limit can still be possible");
        assert!(!refuses(Some(4000), std::slice::from_ref(&outside), || Scopes::Missing), "scratchcrew cannot limit any daemon here");
        assert!(!refuses(Some(4000), std::slice::from_ref(&inside), || Scopes::Work));
        assert!(!refuses(Some(4000), &[outside.clone(), inside], || Scopes::Work));
        // No daemon yet: scratchcrew starts one in the scope. No limit: every job runs.
        assert!(!refuses(Some(4000), &[], || Scopes::Work));
        assert!(!refuses(None, &[outside], || Scopes::Work));
    }

    #[test]
    fn only_a_daemon_in_the_scope_counts() {
        let daemon = |pid: &str| pid == "7";
        assert_eq!(Scope::of("", "", daemon), Scope::Gone);
        assert_eq!(Scope::of("/app.slice/graph.scope", "5\n7\n", daemon), Scope::Runs("/sys/fs/cgroup/app.slice/graph.scope".into()));
        for (group, processes) in [("/app.slice/graph.scope", ""), ("/app.slice/graph.scope", "5\n70\n"), ("/", "1\n5\n")] {
            assert_eq!(Scope::of(group, processes, daemon), Scope::Rest, "{group} {processes:?}");
        }
    }

    #[test]
    fn a_systemd_that_failed_is_asked_again() {
        for (scopes, soon, late) in [(Scopes::Work, true, true), (Scopes::Missing, true, false), (Scopes::Unknown, true, false)] {
            assert_eq!((scopes.holds(Duration::ZERO), scopes.holds(AGAIN)), (soon, late), "{scopes:?}");
        }
    }

    #[test]
    fn a_job_runs_only_with_the_limit_or_where_none_is_possible() {
        for (daemon, runs) in [
            (Daemon::Limited("/sys/fs/cgroup/graph".into()), true),
            (Daemon::Unlimited, true),
            (Daemon::NoScope, true),
            (Daemon::Outside("/init.scope".into()), false),
            (Daemon::NotStarted("the daemon ended at once".into()), false),
            (Daemon::Unlocked("cannot lock".into()), false),
        ] {
            assert_eq!(refusal(&daemon).is_none(), runs, "{daemon:?}");
        }
    }

    #[test]
    fn the_limit_follows_the_setting_or_the_memory() {
        assert_eq!(limit_from(None, Some(10_000)), Some(6000));
        assert_eq!(limit_from(Some("4096"), Some(10_000)), Some(4096));
        assert_eq!(limit_from(Some("0"), Some(10_000)), None, "0 turns the limit off");
        assert_eq!(limit_from(None, None), None);
        assert_eq!(limit_from(Some("4g"), Some(10_000)), Some(6000), "a value that is no number keeps the default limit");
        assert_eq!(limit_from(Some("-1"), Some(10_000)), Some(6000));
    }

    #[test]
    fn a_large_source_names_its_folders() {
        let answer = too_many_files("github.com/o/r", 31_502, 12_000, &[("extensions".into(), 20_000), ("core".into(), 3_000)]);
        assert!(answer.contains("31502 files") && answer.contains("extensions (20000 files), core (3000 files)") && answer.contains("path"), "{answer}");
        assert!(too_many_files("github.com/o/r", 13_000, 12_000, &[]).contains("folders: none"));
    }

    #[test]
    fn the_scope_of_the_daemon_and_its_stops_are_read() {
        assert_eq!(
            cgroup_of("0::/user.slice/user-1000.slice/user@1000.service/app.slice/scratchcrew-graph.scope\n"),
            Some("/user.slice/user-1000.slice/user@1000.service/app.slice/scratchcrew-graph.scope")
        );
        assert_eq!(cgroup_of("1:name=systemd:/x\n"), None);
        assert_eq!(oom_kills("low 0\nhigh 0\nmax 12\noom 2\noom_kill 2\noom_group_kill 0\n"), 2);
        assert_eq!(oom_kills(""), 0);
        assert!(warning(&Daemon::Outside("/app.slice/x.scope".into())).is_some_and(|w| w.contains("daemon stop")));
        assert!(refusal(&Daemon::Outside("/app.slice/x.scope".into())).is_some_and(|r| r.contains("SCRATCHCREW_INDEX_MEMORY_MB=0")));
        assert_eq!(refusal(&Daemon::Limited("/sys/fs/cgroup/x".into())), None);
        assert!(warning(&Daemon::NoScope).is_some());
        let args = scope_args(5000).join(" ");
        assert!(args.contains("-p MemoryMax=5000M -p MemorySwapMax=5000M -p OOMPolicy=continue") && args.ends_with("-E CBM_MEM_BUDGET_MB=4000 --"), "{args}");
        assert_eq!(warning(&Daemon::Unlimited), None);
        assert_eq!(stopped(None, Some(3), "x"), None);
    }

    #[test]
    fn a_job_that_cannot_take_the_lock_of_the_daemon_start_is_refused() {
        let dir = Folder::new("scratchcrew-graph-lock");
        // A file where the folder of the lock must be: the lock cannot be made.
        std::fs::write(dir.join("not-a-folder"), "").unwrap();
        let error = format!("{:#}", lock_start(&dir.join("not-a-folder")).unwrap_err());
        assert!(error.contains("cannot make") && error.contains("not-a-folder"), "the error names the folder of the lock: {error}");
        let unlocked = Daemon::Unlocked(error);
        assert!(refusal(&unlocked).is_some_and(|r| r.contains("does not start this index job") && r.contains("SCRATCHCREW_INDEX_MEMORY_MB=0")));
        assert!(warning(&unlocked).is_some_and(|w| w.contains("refused")));
        // A lock that another job holds: the start waits for it, and does not go on without it.
        let other = lock_start(&dir).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let state = dir.to_path_buf();
        let waiting = std::thread::spawn(move || tx.send(lock_start(&state).is_ok()).unwrap());
        assert!(rx.recv_timeout(std::time::Duration::from_millis(300)).is_err(), "it waits while another job holds the lock");
        drop(other);
        assert!(rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap(), "it takes the lock when the other job frees it");
        waiting.join().unwrap();
    }
}
