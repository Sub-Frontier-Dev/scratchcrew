//! A program of the code index notes that may run longer than a worker should wait. It owns the
//! rule of the wait: the hook gives the program a short time, and a program that needs more runs
//! on after the hook, with its output in a file. A later call of the hook collects it.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// A library whose way into the index still runs.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Coming {
    pub library: String,
    /// The agent that read the library by hand, which gets the note of the result.
    pub session: String,
    pid: u32,
    /// The start of the process in clock ticks since boot, so that a reused pid is not taken for it.
    ticks: Option<u64>,
    output: PathBuf,
}

pub(super) enum Started {
    /// The program ended in the short time. This is its output.
    Done(String),
    Later(Coming),
}

/// Starts the program with its output in the file `output`, and waits for it at most `short`.
pub(super) fn start(command: &mut Command, output: &Path, library: &str, session: &str, short: Duration) -> Option<Started> {
    let file = File::create(output).ok()?;
    // A group of its own, so that the end of the hook and of its group leaves the program alone.
    std::os::unix::process::CommandExt::process_group(command, 0);
    let mut child = command.stdin(Stdio::null()).stdout(file).stderr(Stdio::null()).spawn().ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return Some(Started::Done(read(output))),
            Ok(None) if started.elapsed() < short => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => {
                let pid = child.id();
                return Some(Started::Later(Coming {
                    library: library.to_string(),
                    session: session.to_string(),
                    pid,
                    ticks: scratchcrew_base::procs::start_ticks(pid),
                    output: output.to_path_buf(),
                }));
            }
            Err(_) => return None,
        }
    }
}

fn read(output: &Path) -> String {
    let text = std::fs::read_to_string(output).unwrap_or_default();
    #[expect(clippy::let_underscore_must_use, reason = "the file is only the way of the output from the program to the hook")]
    let _ = std::fs::remove_file(output);
    text
}

fn runs(coming: &Coming) -> bool {
    coming.ticks.is_some() && scratchcrew_base::procs::start_ticks(coming.pid) == coming.ticks
}

/// Takes the libraries of `session` whose program has ended out of `coming`, each with its output.
pub(super) fn take_ended(coming: &mut Vec<Coming>, session: &str) -> Vec<(String, String)> {
    let (ended, left): (Vec<Coming>, Vec<Coming>) = std::mem::take(coming).into_iter().partition(|c| c.session == session && !runs(c));
    *coming = left;
    ended.into_iter().map(|c| (c.library.clone(), read(&c.output))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    fn shell(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        command
    }

    #[test]
    fn a_short_program_answers_at_once_and_a_long_one_is_collected_later() {
        let dir = Folder::new("scratchcrew-later");
        let Some(Started::Done(text)) = start(&mut shell("echo quick"), &dir.join("a.out"), "a", "s1", Duration::from_secs(5)) else { panic!("a short program ends in its time") };
        assert_eq!(text, "quick\n");
        assert!(!dir.join("a.out").exists(), "the file of an output that was read is removed");

        // Both wait for this test, so an answer shows that the caller waits only the short time.
        let go = dir.join("go");
        let waits = |text: &str| shell(&format!("while [ -d '{}' ] && [ ! -e '{}' ]; do sleep 0.05; done; echo {text}", dir.0.display(), go.display()));
        let Some(Started::Later(slow)) = start(&mut waits("slow"), &dir.join("b.out"), "b", "s1", Duration::from_millis(200)) else { panic!("a long program runs on") };
        let Some(Started::Later(other)) = start(&mut waits("other"), &dir.join("c.out"), "c", "s2", Duration::from_millis(200)) else { panic!("a long program runs on") };
        let mut coming = vec![slow, other];
        assert!(take_ended(&mut coming, "s1").is_empty(), "a program that still runs is not taken");
        assert_eq!(coming.len(), 2);
        std::fs::write(&go, "").unwrap();
        let ended = |coming: &mut Vec<Coming>, session: &str| {
            (0..1200).find_map(|_| {
                std::thread::sleep(Duration::from_millis(50));
                Some(take_ended(coming, session)).filter(|ended| !ended.is_empty())
            })
        };
        assert_eq!(ended(&mut coming, "s1").unwrap(), [("b".to_string(), "slow\n".to_string())]);
        assert_eq!(coming.iter().map(|c| c.library.as_str()).collect::<Vec<_>>(), ["c"], "the library of another agent waits for that agent");
        assert_eq!(ended(&mut coming, "s2").unwrap(), [("c".to_string(), "other\n".to_string())]);

        assert!(start(&mut Command::new(dir.join("no-such-program")), &dir.join("d.out"), "d", "s1", Duration::from_secs(1)).is_none(), "a program that does not start");
    }
}
