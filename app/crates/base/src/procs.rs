//! The processes of this computer, from `/proc`: parents, children, process groups, command lines,
//! ages, resident memory and signals, and the memory of the computer. This module owns the reading
//! of `/proc`, and the rule whether a process that scratchcrew started still runs (`life`). It also
//! owns the start of a program that scratchcrew has just written (`spawn_written`), the wait for a
//! child with a time limit (`wait_within`), the stop of programs with all below them (`stop_tree`,
//! `end_trees`), the reading of the output of a child (`Reading`) and the path of scratchcrew itself (`own_program`), which each part uses that starts it again.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

pub fn own_program() -> std::io::Result<PathBuf> {
    std::env::current_exe().map(after_update)
}

/// Linux names the program of a process "PATH (deleted)" once another file took its place, as an
/// update does that renames the new program over the old one. The program at PATH is then the one
/// to start. Without a file there the name stays, so that the error names what is missing.
fn after_update(exe: PathBuf) -> PathBuf {
    match exe.to_str().and_then(|p| p.strip_suffix(" (deleted)")).map(PathBuf::from) {
        Some(path) if path.is_file() => path,
        _ => exe,
    }
}

/// The fields of `/proc/PID/stat` after the name of the program, which can hold spaces.
fn stat_fields(pid: u32) -> Option<Vec<String>> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, rest) = stat.rsplit_once(')')?;
    Some(rest.split_whitespace().map(str::to_string).collect())
}

/// The start of a process in clock ticks after boot. None for a process that is gone or a zombie.
pub fn start_ticks(pid: u32) -> Option<u64> {
    let fields = stat_fields(pid)?;
    if fields.first().map(String::as_str) == Some("Z") {
        return None;
    }
    fields.get(19)?.parse().ok()
}

/// Whether a process that scratchcrew started, and recorded by its pid and its start, still runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Life {
    Lives,
    Gone,
    /// The record cannot tell, such as a record without the start of the process, or no record at all.
    #[default]
    Unknown,
}

impl Life {
    /// Only a process that is surely gone counts as gone. The callers act on a gone process: they start
    /// its work again, and a second start beside a process that runs throws work away.
    pub fn gone(self) -> bool {
        match self {
            Life::Gone => true,
            Life::Lives | Life::Unknown => false,
        }
    }
}

/// The one answer to "does the process that scratchcrew started still run", for the jobs of `scratchcrew run`
/// and the states of the workers. The process can lead a group of its own, and a process of that
/// group, such as the harness of a worker, can outlive it.
pub fn life(pid: u32, ticks: Option<u64>) -> Life {
    life_of(ticks, start_ticks(pid), || group_alive(pid))
}

/// `recorded` is the start of the process at its record, `now` the start of the process that has its
/// pid now. Linux gives a pid to no new process while a group of that id lives, so a pid with another
/// start means that the group is gone too.
fn life_of(recorded: Option<u64>, now: Option<u64>, group_lives: impl FnOnce() -> bool) -> Life {
    match (recorded, now) {
        (Some(recorded), Some(now)) if recorded == now => Life::Lives,
        (Some(_), Some(_)) => Life::Gone,
        (None, Some(_)) => Life::Unknown,
        (_, None) if group_lives() => Life::Lives,
        (_, None) => Life::Gone,
    }
}

pub fn cmdline(pid: u32) -> Vec<String> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    raw.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect()
}

/// One reading of the processes that run now: the children of each process, and the members of
/// each process group.
#[derive(Debug, Default)]
pub struct Table {
    pub(crate) children: HashMap<u32, Vec<u32>>,
    pub(crate) groups: HashMap<u32, Vec<u32>>,
}

pub fn table() -> Table {
    let mut found = Table::default();
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        let Some(fields) = stat_fields(pid) else { continue };
        let number = |at: usize| fields.get(at).and_then(|f| f.parse::<u32>().ok());
        let (Some(parent), Some(group)) = (number(1), number(2)) else { continue };
        found.children.entry(parent).or_default().push(pid);
        found.groups.entry(group).or_default().push(pid);
    }
    found
}

pub fn children() -> HashMap<u32, Vec<u32>> {
    table().children
}

pub fn tree(pid: u32, children: &HashMap<u32, Vec<u32>>) -> Vec<u32> {
    let mut all = vec![pid];
    let mut at = 0;
    while let Some(parent) = all.get(at).copied() {
        all.extend(children.get(&parent).into_iter().flatten().copied());
        at += 1;
    }
    all
}

/// The processes of a job that leads the process group `pgid`: each member of the group, and each
/// process below one of them. A build that starts a group of its own stays part of the job.
pub fn group_tree(pgid: u32, table: &Table) -> Vec<u32> {
    let mut all = vec![pgid];
    all.extend(table.groups.get(&pgid).into_iter().flatten().filter(|pid| **pid != pgid));
    let mut seen: std::collections::HashSet<u32> = all.iter().copied().collect();
    let mut at = 0;
    while let Some(parent) = all.get(at) {
        let below: Vec<u32> = table.children.get(parent).into_iter().flatten().copied().filter(|pid| seen.insert(*pid)).collect();
        all.extend(below);
        at += 1;
    }
    all
}

/// The value in kB of a line `Name: N kB` of a file of `/proc`, such as meminfo or status.
pub fn kb_field(text: &str, name: &str) -> Option<u64> {
    let line = text.lines().find(|l| l.strip_prefix(name).is_some_and(|rest| rest.starts_with(':')))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

/// The resident memory of these processes together, in MB. A process that ended meanwhile, and a
/// kernel thread, count 0.
pub fn resident_mb(pids: &[u32]) -> u64 {
    let kb = |pid: &u32| std::fs::read_to_string(format!("/proc/{pid}/status")).ok().and_then(|text| kb_field(&text, "VmRSS"));
    pids.iter().filter_map(kb).sum::<u64>() / 1024
}

/// How long a process has run, in seconds.
pub fn age_seconds(pid: u32) -> Option<f64> {
    let ticks = start_ticks(pid)? as f64;
    let uptime: f64 = std::fs::read_to_string("/proc/uptime").ok()?.split_whitespace().next()?.parse().ok()?;
    Some((uptime - ticks / ticks_per_second()).max(0.0))
}

fn ticks_per_second() -> f64 {
    // getconf is a process of its own, and the value never changes while scratchcrew runs.
    static TICKS: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *TICKS.get_or_init(|| {
        let out = Command::new("getconf").arg("CLK_TCK").stderr(Stdio::null()).output();
        out.ok().and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok()).unwrap_or(100.0)
    })
}

pub fn meminfo() -> Option<String> {
    std::fs::read_to_string("/proc/meminfo").ok()
}

/// The network namespace of a process, as the kernel names it, such as `net:[4026531833]`.
pub fn net_namespace(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/ns/net")).ok()
}

/// The user id map of a process. Empty until the process or its parent writes it.
pub fn uid_map(pid: u32) -> Option<String> {
    std::fs::read_to_string(format!("/proc/{pid}/uid_map")).ok()
}

pub fn local_port_range() -> Option<String> {
    std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range").ok()
}

pub fn group_alive(pgid: u32) -> bool {
    target(pgid).is_some_and(|group| rustix::process::test_kill_process_group(group).is_ok())
}

/// What scratchcrew sends to a program. The system call sends it, so it needs no program `kill` on the computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// Holds the program where it is.
    Stop,
    /// Asks the program to end, so that it can clean up first.
    Term,
    /// Ends the program at once.
    Kill,
}

impl Signal {
    fn number(self) -> rustix::process::Signal {
        match self {
            Signal::Stop => rustix::process::Signal::STOP,
            Signal::Term => rustix::process::Signal::TERM,
            Signal::Kill => rustix::process::Signal::KILL,
        }
    }
}

/// The process or group that a signal goes to. The kernel reads 0 as the group of the caller, and the group 1 as
/// each process of the user, so neither is a target.
fn target(id: u32) -> Option<rustix::process::Pid> {
    i32::try_from(id).ok().filter(|id| *id > 1).and_then(rustix::process::Pid::from_raw)
}

/// Whether the signal reached the process. One that is gone already, or belongs to another user, does not get it.
fn send(pid: u32, signal: Signal) -> bool {
    target(pid).is_some_and(|pid| rustix::process::kill_process(pid, signal.number()).is_ok())
}

pub fn signal_group(pgid: u32, signal: Signal) {
    if let Some(group) = target(pgid) {
        #[expect(clippy::let_underscore_must_use, reason = "a group that is gone already is no error: the signal had nothing to stop")]
        let _ = rustix::process::kill_process_group(group, signal.number());
    }
}

pub fn signal(pids: &[u32], signal: Signal) {
    for pid in pids {
        send(*pid, signal);
    }
}

/// The longest time to hold the programs of a tree. Only a program that the kernel cannot stop at the moment, such
/// as one that waits for a disk, or one of another user takes longer than some milliseconds.
const HOLD_LIMIT: Duration = Duration::from_secs(2);

/// Stops a program at once together with each program below it, see [`stop_trees`].
pub fn stop_tree(pid: u32) {
    stop_trees(&[pid], HOLD_LIMIT);
}

/// Stops these programs together with each program below them. A list of the programs alone misses a child that
/// starts after the list, so each program is held first, until the list has no new one. After `limit` it holds no
/// more and stops what it found. A program whose parent ended before is no longer below it, and stays.
fn stop_trees(roots: &[u32], limit: Duration) {
    let deadline = Instant::now() + limit;
    let mut found: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
    loop {
        let table = children();
        let new: Vec<u32> = roots.iter().flat_map(|pid| tree(*pid, &table)).filter(|pid| found.insert(*pid)).collect();
        if new.is_empty() || Instant::now() >= deadline {
            break;
        }
        let reached: Vec<u32> = new.into_iter().filter(|pid| send(*pid, Signal::Stop)).collect();
        // A program that starts a child right now still finishes that after the signal.
        while !reached.iter().all(|pid| rests(*pid)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    signal(&found.into_iter().collect::<Vec<_>>(), Signal::Kill);
}

/// True for a process that is held, that ended or that is gone, so that it starts no child.
fn rests(pid: u32) -> bool {
    stat_fields(pid).and_then(|fields| fields.into_iter().next()).is_none_or(|state| ["T", "t", "Z", "X"].contains(&state.as_str()))
}

/// Asks these programs and all below them to end, and stops at once what still runs after `grace`.
pub fn end_trees(roots: &[u32], grace: Duration) {
    let table = children();
    // The start of a process tells it from a later one with the same pid.
    let mut asked: Vec<(u32, u64)> = roots.iter().flat_map(|pid| tree(*pid, &table)).filter_map(|pid| Some((pid, start_ticks(pid)?))).collect();
    signal(&asked.iter().map(|(pid, _)| *pid).collect::<Vec<_>>(), Signal::Term);
    let deadline = Instant::now() + grace;
    loop {
        asked.retain(|(pid, start)| start_ticks(*pid) == Some(*start));
        if asked.is_empty() || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    stop_trees(&asked.iter().map(|(pid, _)| *pid).collect::<Vec<_>>(), HOLD_LIMIT);
}

/// The longest time that a program stays busy after scratchcrew wrote it, and the time between tries.
const BUSY_FOR: std::time::Duration = std::time::Duration::from_secs(2);
const BUSY_TRY: std::time::Duration = std::time::Duration::from_millis(25);

/// Starts a program that scratchcrew may have just written. While scratchcrew writes a file, a thread that forks
/// gives its child the handle until the child starts its own program. Until then the file cannot
/// start ("Text file busy"), so a busy file gets more tries within `BUSY_FOR`.
pub fn spawn_written(command: &mut Command) -> std::io::Result<std::process::Child> {
    let started = std::time::Instant::now();
    loop {
        match command.spawn() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && started.elapsed() < BUSY_FOR => std::thread::sleep(BUSY_TRY),
            other => return other,
        }
    }
}

/// The status of a child that ends before `deadline`, or None.
pub fn wait_until(child: &mut std::process::Child, deadline: Instant) -> std::io::Result<Option<ExitStatus>> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Wait for a child, but not longer than `limit`. After that it is stopped with all
/// programs below it and reaped, and the wait fails.
pub fn wait_within(child: &mut std::process::Child, name: &str, limit: Duration) -> Result<ExitStatus> {
    let wait = || format!("cannot wait for {name}");
    if let Some(status) = wait_until(child, Instant::now() + limit).with_context(wait)? {
        return Ok(status);
    }
    stop_tree(child.id());
    child.wait().with_context(wait)?;
    bail!("{name} took longer than {limit:?}")
}

/// The time to read the last output of a program that ended just before its deadline.
const LAST_OUTPUT: Duration = Duration::from_secs(1);

/// An output of a child, read beside the wait for the child, which would else stop at a full pipe.
pub struct Reading {
    /// None once nobody wants the output any more. The thread then still reads, so that a program that was left
    /// behind goes on, but it keeps nothing.
    text: Arc<Mutex<Option<Vec<u8>>>>,
    ended: std::sync::mpsc::Receiver<()>,
}

impl Reading {
    pub fn of(mut stream: Option<impl std::io::Read + Send + 'static>) -> Reading {
        let text = Arc::new(Mutex::new(Some(Vec::new())));
        let (end, ended) = std::sync::mpsc::channel::<()>();
        let into = text.clone();
        std::thread::spawn(move || {
            // Its drop at the end of the thread tells the end of the output.
            let _end = end;
            let mut part = [0; 8192];
            // What came before an error is still the output.
            while let Some(some) = stream_part(stream.as_mut(), &mut part) {
                if let Some(text) = into.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).as_mut() {
                    text.extend_from_slice(some);
                }
            }
        });
        Reading { text, ended }
    }

    /// The output of a child that ended. A program that it left behind can hold the output open, so this waits for
    /// the end of the output until `deadline` only, and gives what came until then.
    pub fn until(self, deadline: Instant) -> Vec<u8> {
        let wait = deadline.saturating_duration_since(Instant::now()).max(LAST_OUTPUT);
        #[expect(clippy::let_underscore_must_use, reason = "the end of the output and the end of the time both give what is there")]
        let _ = self.ended.recv_timeout(wait);
        self.text.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take().unwrap_or_default()
    }
}

/// The result of a thread that reads the output of a child that ended. It waits until `deadline`, as
/// [`Reading::until`] does.
pub fn joined<T>(thread: std::thread::JoinHandle<T>, name: &str, deadline: Instant) -> Result<T> {
    let deadline = deadline.max(Instant::now() + LAST_OUTPUT);
    while !thread.is_finished() {
        if Instant::now() >= deadline {
            bail!("{name} did not end: another program holds the output open");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    thread.join().map_err(|_panic| anyhow::anyhow!("{name} stopped by a fault"))
}

/// The next part of a stream, or None at its end.
fn stream_part<'a>(stream: Option<&mut impl std::io::Read>, part: &'a mut [u8]) -> Option<&'a [u8]> {
    let stream = stream?;
    let count = loop {
        match stream.read(part) {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            read => break read.ok()?,
        }
    };
    part.get(..count).filter(|part| !part.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The programs with `mark` among their arguments.
    fn marked(mark: &str) -> usize {
        table().children.into_values().flatten().filter(|pid| start_ticks(*pid).is_some() && cmdline(*pid).iter().any(|a| a == mark)).count()
    }

    #[test]
    fn a_program_that_starts_children_all_the_time_is_stopped_with_all_of_them() {
        // Each child waits for the input that this test holds, so none outlives the test. The number is only a guard.
        let mark = format!("scratchcrew-stop-{}", std::process::id());
        let script = "exec 3<&0; n=0; while [ $n -lt 1500 ]; do sh -c 'read -r x <&3' \"$0\" & n=$((n+1)); done; wait";
        let mut program = Command::new("sh").args(["-c", script, &mark]).stdin(Stdio::piped()).spawn().unwrap();
        let _input = program.stdin.take();
        wait_for("the program starts children", || marked(&mark) > 1);
        stop_tree(program.id());
        program.wait().unwrap();
        // A stopped program needs a moment to end. One that was missed waits for the input of this test for ever.
        wait_for("no program is left", || marked(&mark) == 0);
    }

    #[test]
    fn programs_are_stopped_also_after_the_time_to_hold_them() {
        let mut program = Command::new("sh").args(["-c", "sleep 60 & sleep 60"]).spawn().unwrap();
        wait_for("both programs below it run", || tree(program.id(), &children()).len() == 3);
        let all = tree(program.id(), &children());
        stop_trees(&[program.id()], Duration::ZERO);
        program.wait().unwrap();
        wait_for("no program of the tree is left", || all.iter().all(|pid| start_ticks(*pid).is_none()));
    }

    #[test]
    fn programs_that_are_asked_to_end_get_their_time_and_then_are_stopped() {
        let dir = scratchcrew_testing::Folder::new("scratchcrew-end");
        let wait = format!("touch \"$1\"; while [ -d '{}' ]; do sleep 0.05; done", dir.0.display());
        for (at, trap, grace, cleaned) in [(0, "trap 'touch \"$1.clean\"; exit' TERM", 60, true), (1, "trap '' TERM", 0, false)] {
            let ready = dir.join(at.to_string());
            // The shell below is a second program, which a signal to the first alone would leave.
            let script = format!("{trap}; sh -c '{}' sh \"$1.below\" & {wait}", wait.replace('\'', "'\\''"));
            let mut program = Command::new("sh").args(["-c", &script, "sh"]).arg(&ready).spawn().unwrap();
            let below = ready.with_extension("below");
            wait_for("both programs run", || ready.exists() && below.exists());
            let all = tree(program.id(), &children());
            end_trees(&[program.id()], Duration::from_secs(grace));
            program.wait().unwrap();
            assert_eq!(ready.with_extension("clean").exists(), cleaned);
            wait_for("no program of the tree is left", || all.iter().all(|pid| start_ticks(*pid).is_none()));
        }
    }

    #[test]
    fn an_output_that_a_program_left_behind_holds_open_is_read_until_the_deadline() {
        let dir = scratchcrew_testing::Folder::new("scratchcrew-reading");
        let read = |script: &str| {
            let mut child = Command::new("sh").args(["-c", script]).arg(&dir.0).stdout(Stdio::piped()).spawn().unwrap();
            let reading = Reading::of(child.stdout.take());
            child.wait().unwrap();
            String::from_utf8(reading.until(Instant::now())).unwrap()
        };
        let begin = Instant::now();
        // The program that stays ends with the folder of this test.
        assert_eq!(read("echo note; while [ -d \"$0\" ]; do sleep 0.05; done &"), "note\n");
        assert!(begin.elapsed() < Duration::from_secs(30), "it does not wait for the program that stays");
        assert_eq!(read("i=0; while [ $i -lt 20000 ]; do echo 0123456789; i=$((i+1)); done").len(), 220_000, "more than a pipe holds");
        assert_eq!(Reading::of(None::<std::fs::File>).until(Instant::now()), b"");
    }

    #[test]
    fn a_signal_never_goes_to_the_own_group_or_to_each_process() {
        assert!([0, 1, u32::MAX].into_iter().all(|id| target(id).is_none()));
    }

    #[test]
    fn a_child_that_passes_its_time_limit_is_stopped() {
        let mut slow = Command::new("sleep").arg("30").spawn().unwrap();
        let begin = Instant::now();
        let error = wait_within(&mut slow, "the nap", Duration::from_millis(100)).unwrap_err();
        assert!(error.to_string().contains("the nap took longer than"), "{error}");
        assert!(begin.elapsed() < Duration::from_secs(10) && slow.try_wait().unwrap().is_some(), "it is stopped and reaped");
        let mut quick = Command::new("false").spawn().unwrap();
        assert_eq!(wait_within(&mut quick, "false", Duration::from_secs(20)).unwrap().code(), Some(1));
    }
    use scratchcrew_testing::Folder;
    use std::os::unix::process::CommandExt;

    #[test]
    fn scratchcrew_starts_the_program_that_an_update_put_in_its_place() {
        let folder = Folder::new("scratchcrew-own");
        let new = folder.join("scratchcrew");
        // Before the update is written, the old program is only gone: its name stays for the error.
        let gone = PathBuf::from(format!("{} (deleted)", new.display()));
        assert_eq!(after_update(gone.clone()), gone);
        std::fs::write(&new, "new program").unwrap();
        assert_eq!(after_update(gone), new, "the program now at the path");
        assert_eq!(after_update(new.clone()), new, "a program that was not replaced");
        let odd = folder.join("scratchcrew (deleted) copy");
        assert_eq!(after_update(odd.clone()), odd, "a name with the words inside");
    }

    #[test]
    fn each_part_that_starts_scratchcrew_again_asks_own_program() {
        // A part that reads current_exe itself starts "scratchcrew (deleted)" after an update, and fails.
        fn sources(folder: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(folder).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    sources(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("base/src/procs.rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    if text.contains(concat!("current", "_exe")) {
                        found.push(path.display().to_string());
                    }
                }
            }
        }
        let mut found = Vec::new();
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        sources(crates, &mut found);
        sources(&crates.join("../src"), &mut found);
        assert!(found.is_empty(), "these read the path of scratchcrew without own_program: {found:?}");
    }

    /// A new process has no command line for a moment, and a shell needs time to start its own.
    fn wait_for(what: &str, ready: impl Fn() -> bool) {
        let start = std::time::Instant::now();
        while !ready() {
            assert!(start.elapsed().as_secs() < 20, "{what}");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn a_child_process_is_found_with_its_command_and_age() {
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        wait_for("the child has its command line", || cmdline(child.id()) == ["sleep", "30"]);
        let me = std::process::id();
        let found = tree(me, &children());
        assert!(found.contains(&child.id()), "{found:?}");
        assert!(age_seconds(child.id()).is_some_and(|a| a < 60.0));
        signal(&[child.id()], Signal::Kill);
        child.wait().unwrap();
        assert_eq!(start_ticks(child.id()), None, "a process that is gone");
    }

    #[test]
    fn a_job_is_its_group_and_the_processes_below_it() {
        let mut leader = Command::new("sh").args(["-c", "sleep 30 & sleep 30; wait"]).process_group(0).spawn().unwrap();
        let group = leader.id();
        let sleeps = || group_tree(group, &table()).iter().filter(|pid| cmdline(**pid) == ["sleep", "30"]).count();
        wait_for("the shell started both programs", || sleeps() == 2);
        assert_eq!(group_tree(group, &table()).first(), Some(&group));
        assert!(resident_mb(&[std::process::id()]) > 0, "this test runs in memory");
        assert_eq!(resident_mb(&[u32::MAX]), 0, "a pid that is gone counts 0");
        signal_group(group, Signal::Kill);
        leader.wait().unwrap();
    }

    #[test]
    fn a_recorded_process_lives_while_its_start_matches_or_its_group_runs() {
        let cases = [
            ("the same start", Some(7), Some(7), false, Life::Lives),
            ("another process has the pid", Some(7), Some(9), true, Life::Gone),
            ("the pid is free, the group runs on", Some(7), None, true, Life::Lives),
            ("the pid is free and the group is gone", Some(7), None, false, Life::Gone),
            ("a record without the start, the pid is taken", None, Some(9), false, Life::Unknown),
            ("a record without the start, the pid is free", None, None, false, Life::Gone),
        ];
        for (name, recorded, now, group, expected) in cases {
            assert_eq!(life_of(recorded, now, || group), expected, "{name}");
        }
        assert!(Life::Gone.gone() && !Life::Lives.gone() && !Life::Unknown.gone(), "an unknown is no reason to start again");
        let me = std::process::id();
        assert_eq!(life(me, start_ticks(me)), Life::Lives);
        let mut ended = Command::new("true").spawn().unwrap();
        let (pid, ticks) = (ended.id(), start_ticks(ended.id()));
        ended.wait().unwrap();
        assert_eq!(life(pid, ticks), Life::Gone, "a process that ended");
    }

    #[test]
    fn a_kb_line_is_read_by_its_name() {
        let status = "Name:\tsleep\nVmRSS:\t    2048 kB\nVmRSSx: 1 kB\n";
        assert_eq!(kb_field(status, "VmRSS"), Some(2048));
        assert_eq!(kb_field(status, "VmSwap"), None);
        assert_eq!(kb_field("VmRSS: many kB\n", "VmRSS"), None);
    }
}
