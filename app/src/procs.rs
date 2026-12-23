//! The processes of this computer, from `/proc`: parents, children, process groups, command lines,
//! ages, resident memory and signals, and the memory of the computer. This module owns the reading
//! of `/proc`, and the rule whether a process that scratchcrew started still runs (`life`). It also
//! owns the start of a program that scratchcrew has just written (`spawn_written`) and the path of
//! scratchcrew itself (`own_program`), which each part uses that starts scratchcrew again.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};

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
pub(crate) fn start_ticks(pid: u32) -> Option<u64> {
    let fields = stat_fields(pid)?;
    if fields.first().map(String::as_str) == Some("Z") {
        return None;
    }
    fields.get(19)?.parse().ok()
}

/// Whether a process that scratchcrew started, and recorded by its pid and its start, still runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Life {
    Lives,
    Gone,
    /// The record cannot tell, such as a record without the start of the process, or no record at all.
    #[default]
    Unknown,
}

impl Life {
    /// Only a process that is surely gone counts as gone. The callers act on a gone process: they start
    /// its work again, and a second start beside a process that runs throws work away.
    pub(crate) fn gone(self) -> bool {
        match self {
            Life::Gone => true,
            Life::Lives | Life::Unknown => false,
        }
    }
}

/// The one answer to "does the process that scratchcrew started still run", for the jobs of `scratchcrew run`
/// and the states of the workers. The process can lead a group of its own, and a process of that
/// group, such as the harness of a worker, can outlive it.
pub(crate) fn life(pid: u32, ticks: Option<u64>) -> Life {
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

pub(crate) fn cmdline(pid: u32) -> Vec<String> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    raw.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect()
}

/// One reading of the processes that run now: the children of each process, and the members of
/// each process group.
#[derive(Debug, Default)]
pub(crate) struct Table {
    pub(crate) children: HashMap<u32, Vec<u32>>,
    pub(crate) groups: HashMap<u32, Vec<u32>>,
}

pub(crate) fn table() -> Table {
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

pub(crate) fn children() -> HashMap<u32, Vec<u32>> {
    table().children
}

pub(crate) fn tree(pid: u32, children: &HashMap<u32, Vec<u32>>) -> Vec<u32> {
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
pub(crate) fn group_tree(pgid: u32, table: &Table) -> Vec<u32> {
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
pub(crate) fn kb_field(text: &str, name: &str) -> Option<u64> {
    let line = text.lines().find(|l| l.strip_prefix(name).is_some_and(|rest| rest.starts_with(':')))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

/// The resident memory of these processes together, in MB. A process that ended meanwhile, and a
/// kernel thread, count 0.
pub(crate) fn resident_mb(pids: &[u32]) -> u64 {
    let kb = |pid: &u32| std::fs::read_to_string(format!("/proc/{pid}/status")).ok().and_then(|text| kb_field(&text, "VmRSS"));
    pids.iter().filter_map(kb).sum::<u64>() / 1024
}

/// How long a process has run, in seconds.
pub(crate) fn age_seconds(pid: u32) -> Option<f64> {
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

pub(crate) fn meminfo() -> Option<String> {
    std::fs::read_to_string("/proc/meminfo").ok()
}

/// The network namespace of a process, as the kernel names it, such as `net:[4026531833]`.
pub(crate) fn net_namespace(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/ns/net")).ok()
}

/// The user id map of a process. Empty until the process or its parent writes it.
pub(crate) fn uid_map(pid: u32) -> Option<String> {
    std::fs::read_to_string(format!("/proc/{pid}/uid_map")).ok()
}

pub(crate) fn local_port_range() -> Option<String> {
    std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range").ok()
}

pub(crate) fn group_alive(pgid: u32) -> bool {
    Command::new("kill").args(["-0", "--", &format!("-{pgid}")]).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

pub(crate) fn signal_group(pgid: u32, name: &str) {
    #[expect(clippy::let_underscore_must_use, reason = "a group that is gone already is no error: the signal had nothing to stop")]
    let _ = Command::new("kill").arg(format!("-{name}")).args(["--", &format!("-{pgid}")]).stderr(Stdio::null()).status();
}

pub(crate) fn signal(pids: &[u32], name: &str) {
    if pids.is_empty() {
        return;
    }
    #[expect(clippy::let_underscore_must_use, reason = "a process that ended meanwhile is no error: the signal had nothing to stop")]
    let _ = Command::new("kill").arg(format!("-{name}")).arg("--").args(pids.iter().map(u32::to_string)).stderr(Stdio::null()).status();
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;

    #[test]
    fn scratchcrew_starts_the_program_that_an_update_put_in_its_place() {
        let folder = std::env::temp_dir().join(format!("scratchcrew-own-{}", crate::config::random_hex(8)));
        std::fs::create_dir_all(&folder).unwrap();
        let new = folder.join("scratchcrew");
        // Before the update is written, the old program is only gone: its name stays for the error.
        let gone = PathBuf::from(format!("{} (deleted)", new.display()));
        assert_eq!(after_update(gone.clone()), gone);
        std::fs::write(&new, "new program").unwrap();
        assert_eq!(after_update(gone), new, "the program now at the path");
        assert_eq!(after_update(new.clone()), new, "a program that was not replaced");
        let odd = folder.join("scratchcrew (deleted) copy");
        assert_eq!(after_update(odd.clone()), odd, "a name with the words inside");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn each_part_that_starts_scratchcrew_again_asks_own_program() {
        // A part that reads current_exe itself starts "scratchcrew (deleted)" after an update, and fails.
        fn sources(folder: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(folder).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    sources(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("src/procs.rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    if text.contains(concat!("current", "_exe")) {
                        found.push(path.display().to_string());
                    }
                }
            }
        }
        let mut found = Vec::new();
        sources(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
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
        signal(&[child.id()], "KILL");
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
        signal_group(group, "KILL");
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
