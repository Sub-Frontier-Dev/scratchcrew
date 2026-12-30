//! The daemon of the graph program starts within the memory limit, whatever scratchcrew asks the program first,
//! and no index job runs without the limit where one is possible.
//! The tests need a computer with cgroup v2, as the limit itself does.

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use scratchcrew_testing::Folder;

/// What the stand-in of `systemd-run` writes when it starts the daemon.
const STARTED: &str = "the daemon starts in the scope";
/// A start that works: a daemon then runs in the group of the scope, until the folder of the test is gone.
const WORKS: &str = r#"sh -c 'while [ -e "$0" ]; do sleep 0.2; done' "$0" --cbm-daemon-internal &
sed -n 's/^0:://p' /proc/self/cgroup > "${0%/*}/group""#;
/// A scope that systemd still knows, without a process in it.
const REST: &str = r#"echo /no-such-group > "${0%/*}/group""#;

/// A computer without a running daemon. Its `systemd-run` and its graph program write each call into one file.
struct Computer {
    home: Folder,
    log: PathBuf,
}

struct Done {
    calls: Vec<String>,
    said: String,
    took: Duration,
}

impl Done {
    fn count(&self, call: &str) -> usize {
        self.calls.iter().filter(|c| c.contains(call)).count()
    }
}

impl Computer {
    /// `probe` is what systemd does when scratchcrew asks for any scope, and `start` when it starts the daemon in one.
    fn new(probe: &str, start: &str) -> Computer {
        let home = Folder::new("scratchcrew-graph-daemon");
        let log = home.join("calls");
        for folder in ["bin", "repo"] {
            std::fs::create_dir_all(home.join(folder)).unwrap();
        }
        let run = format!("case \"$*\" in\n*' daemon start') echo '{STARTED}' >> '{}'\n{start} ;;\n*) {probe} ;;\nesac", log.display());
        scratchcrew_testing::script(&home.join("bin/systemd-run"), &format!("#!/bin/sh\n{run}\n")).unwrap();
        scratchcrew_testing::script(&home.join("bin/systemctl"), "#!/bin/sh\ncat \"${0%/*}/group\" 2>/dev/null\nexit 0\n").unwrap();
        let version = "[ \"$1\" = --version ] && { echo codebase-memory-mcp 99.0.0; exit; }";
        let answer = format!("echo \"graph $*\" >> '{}'\necho '{{}}'", log.display());
        scratchcrew_testing::script(&home.join("bin/graph"), &format!("#!/bin/sh\n{version}\n{answer}\n")).unwrap();
        assert!(Command::new("git").args(["init", "-q"]).current_dir(home.join("repo")).status().unwrap().success());
        Computer { home, log }
    }

    /// Run one scratchcrew command.
    fn run(&self, subcommand: &str, limit: &str) -> Done {
        let path = format!("{}:/usr/bin:/bin", self.home.join("bin").display());
        let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
        command.arg(subcommand).current_dir(self.home.join("repo")).env_clear();
        command.envs([("PATH", path), ("HOME", self.home.0.display().to_string()), ("SCRATCHCREW_INDEX_MEMORY_MB", limit.into())]);
        let begin = Instant::now();
        let output = command.env("SCRATCHCREW_GRAPH_BIN", self.home.join("bin/graph")).output().unwrap();
        let took = begin.elapsed();
        let calls = std::fs::read_to_string(&self.log).unwrap_or_default().lines().map(String::from).collect();
        Done { calls, said: String::from_utf8_lossy(&output.stderr).into_owned(), took }
    }
}

const JOB: &str = "index_repository";

#[test]
fn the_daemon_starts_once_in_its_limit_before_each_question_and_each_job() {
    // A start can take many seconds.
    for (command, start) in [("clean", format!("sleep 6; {WORKS}")), ("index", WORKS.into())] {
        let done = Computer::new("exit 0", &start).run(command, "4000");
        assert_eq!(done.calls[0], STARTED, "{command}: {:?}", done.calls);
        assert_eq!(done.count(STARTED), 1, "{command}: {:?}", done.calls);
        // A question goes to a running process first, which has no arguments.
        let asked = if command == "clean" { "graph " } else { JOB };
        assert!(done.count(asked) > 0, "{command}: {:?}", done.calls);
    }
}

/// The end of the daemon, such as at its memory limit, takes the process that answers the questions with it. The
/// next process would start a daemon of its own outside the limit, and each later job would then be refused.
#[test]
fn a_daemon_that_ends_during_a_question_starts_again_in_its_limit() {
    let computer = Computer::new("exit 0", &format!("{WORKS}\necho $! > \"${{0%/*}}/pid\""));
    let graph = format!(
        "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo codebase-memory-mcp 99.0.0; exit; }}\necho \"graph $*\" >> '{}'\n\
         [ $# = 0 ] && {{ cd \"${{0%/*}}\"; kill \"$(cat pid)\"; rm group; exit; }}\necho '{{}}'\n",
        computer.log.display()
    );
    scratchcrew_testing::script(&computer.home.join("bin/graph"), &graph).unwrap();
    let done = computer.run("clean", "4000");
    let of_interest: Vec<&str> = done.calls.iter().map(|call| call.split(" --json").next().unwrap_or_default()).take(4).collect();
    assert_eq!(of_interest, [STARTED, "graph ", STARTED, "graph cli"], "{:?}", done.calls);
}

#[test]
fn a_failed_start_refuses_a_job_and_lets_a_question_pass() {
    for (start, why) in [("exit 1", "the start of the daemon failed"), ("exit 0", "the daemon ended at once")] {
        let asked = Computer::new("exit 0", start).run("clean", "4000");
        assert!(asked.count("graph") > 1, "{:?}", asked.calls);
        assert_eq!(asked.count(STARTED), 1, "no question waits for the same failure again: {:?}", asked.calls);
        assert!(asked.took < Duration::from_secs(5), "{:?}", asked.took);
        let job = Computer::new("exit 0", start).run("index", "4000");
        assert_eq!(job.count(JOB), 0, "{:?}", job.calls);
        assert!(job.said.contains(why) && job.said.contains("SCRATCHCREW_INDEX_MEMORY_MB=0"), "{}", job.said);
    }
}

#[test]
fn a_new_daemon_starts_only_after_the_end_of_the_old_scope() {
    let ends = format!("{REST}; {{ sleep 0.5; rm \"${{0%/*}}/group\"; }} &");
    let done = Computer::new(&ends, WORKS).run("index", "4000");
    assert!(done.count(STARTED) == 1 && done.count(JOB) > 0, "{:?} {}", done.calls, done.said);
    let done = Computer::new(REST, WORKS).run("index", "4000");
    assert!(done.count(STARTED) == 0 && done.count(JOB) == 0 && done.said.contains("processes of an earlier daemon"), "{:?} {}", done.calls, done.said);
}

#[test]
fn a_systemd_that_hangs_holds_no_question_for_long_and_refuses_a_job() {
    let hangs = Computer::new("exec sleep 60", WORKS);
    let (asked, job) = std::thread::scope(|threads| {
        let asked = threads.spawn(|| hangs.run("clean", "4000"));
        let job = threads.spawn(|| Computer::new("exec sleep 60", WORKS).run("index", "4000"));
        (asked.join().unwrap(), job.join().unwrap())
    });
    assert!(asked.count("graph") > 0 && asked.took < Duration::from_secs(40), "{:?} {:?}", asked.took, asked.calls);
    assert!(job.count(JOB) == 0 && job.said.contains("systemd gave no answer"), "{:?} {}", job.calls, job.said);
}

/// Without a permanent daemon, the daemon ends with its last client, and each job then waits for a new one.
#[test]
fn a_process_of_the_graph_program_stays_during_the_jobs_where_no_daemon_is_permanent() {
    for (probe, limit, stays) in [("exit 1", "4000", true), ("exit 0", "0", true), ("exit 0", "4000", false)] {
        let computer = Computer::new(probe, WORKS);
        // The job ends when the process is there, or after a while.
        let job = format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo codebase-memory-mcp 99.0.0; exit; }}\necho \"graph $*\" >> '{log}'\n[ $# = 0 ] && exit\n\
             n=0; until grep -qx 'graph ' '{log}' || [ $n = {tries} ]; do n=$((n+1)); sleep 0.1; done\necho '{{}}'\n",
            log = computer.log.display(),
            tries = if stays { 100 } else { 5 },
        );
        scratchcrew_testing::script(&computer.home.join("bin/graph"), &job).unwrap();
        let done = computer.run("index", limit);
        assert!(done.count(JOB) > 0, "{probe}, {limit}: {:?}", done.calls);
        assert_eq!(done.calls.iter().any(|call| call == "graph "), stays, "{probe}, {limit}: {:?}", done.calls);
    }
}

#[test]
fn without_scopes_or_without_a_limit_a_job_runs_and_no_daemon_starts_in_a_scope() {
    for (probe, limit) in [("exit 1", "4000"), ("exit 0", "0")] {
        let done = Computer::new(probe, WORKS).run("index", limit);
        assert!(done.count(JOB) > 0 && done.count(STARTED) == 0, "{probe}, {limit}: {:?} {}", done.calls, done.said);
    }
}
