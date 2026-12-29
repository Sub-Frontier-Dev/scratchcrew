//! The daemon of the graph program starts within the memory limit, whatever scratchcrew asks the program first.

use std::path::PathBuf;
use std::process::Command;

use scratchcrew_testing::Folder;

/// What the stand-in of `systemd-run` writes when it starts the daemon.
const STARTED: &str = "the daemon starts in the scope";

/// A computer without a running daemon. Its `systemd-run` and its graph program write each call into one file.
struct Computer {
    home: Folder,
    log: PathBuf,
}

impl Computer {
    fn new(start: &str) -> Computer {
        let home = Folder::new("scratchcrew-graph-daemon");
        let log = home.join("calls");
        for folder in ["bin", "repo"] {
            std::fs::create_dir_all(home.join(folder)).unwrap();
        }
        // The probe for a scope works, and the start of the daemon does what `start` says.
        let start = format!("case \"$*\" in *' daemon start') echo '{STARTED}' >> '{}'; {start} ;; esac", log.display());
        scratchcrew_testing::script(&home.join("bin/systemd-run"), &format!("#!/bin/sh\n{start}\n")).unwrap();
        scratchcrew_testing::script(&home.join("bin/systemctl"), "#!/bin/sh\necho inactive\n").unwrap();
        let version = "[ \"$1\" = --version ] && { echo codebase-memory-mcp 99.0.0; exit; }";
        let answer = format!("echo \"graph $*\" >> '{}'\necho '{{}}'", log.display());
        scratchcrew_testing::script(&home.join("bin/graph"), &format!("#!/bin/sh\n{version}\n{answer}\n")).unwrap();
        assert!(Command::new("git").args(["init", "-q"]).current_dir(home.join("repo")).status().unwrap().success());
        Computer { home, log }
    }

    /// The calls of one scratchcrew command, in their order.
    fn calls(&self, subcommand: &str, limit: &str) -> Vec<String> {
        let path = format!("{}:/usr/bin:/bin", self.home.join("bin").display());
        let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
        command.arg(subcommand).current_dir(self.home.join("repo")).env_clear();
        command.envs([("PATH", path), ("HOME", self.home.0.display().to_string()), ("SCRATCHCREW_INDEX_MEMORY_MB", limit.into())]);
        command.env("SCRATCHCREW_GRAPH_BIN", self.home.join("bin/graph")).output().unwrap();
        std::fs::read_to_string(&self.log).unwrap_or_default().lines().map(String::from).collect()
    }
}

#[test]
fn a_question_to_the_graph_first_starts_the_daemon_in_its_limit() {
    for command in ["clean", "index"] {
        let calls = Computer::new("exit 1").calls(command, "4000");
        assert!(calls.iter().any(|call| call.starts_with("graph")), "{command} asks the graph: {calls:?}");
        assert_eq!(calls[0], STARTED, "{command}: {calls:?}");
    }
}

#[test]
fn without_a_limit_no_daemon_starts_in_a_scope() {
    let calls = Computer::new("exit 1").calls("clean", "0");
    assert!(!calls.is_empty() && !calls.iter().any(|call| call == STARTED), "{calls:?}");
}

#[test]
fn a_slow_start_of_the_daemon_ends_before_the_question() {
    // Only the first start is slow, so that the test is short.
    let start = "calls=${0%/*}/../calls; [ -e \"$calls.slow\" ] || { touch \"$calls.slow\"; sleep 6; echo the start ended >> \"$calls\"; }; exit 1";
    let calls = Computer::new(start).calls("clean", "4000");
    assert_eq!(calls[..2], [STARTED, "the start ended"], "{calls:?}");
}

#[test]
fn no_question_waits_for_a_daemon_that_is_gone() {
    let begin = std::time::Instant::now();
    let calls = Computer::new("exit 0").calls("clean", "4000");
    assert!(calls.iter().any(|call| call == STARTED) && calls.iter().any(|call| call.starts_with("graph")), "{calls:?}");
    assert!(begin.elapsed() < std::time::Duration::from_secs(4), "{:?}", begin.elapsed());
}
