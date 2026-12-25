//! How the check of a task ended. This module owns the rule which end of the process of a check is a
//! verdict on the code (`CheckEnd::of`). `state` acts on the result: a failure goes to a worker, a
//! stop by a signal from outside runs the check again, and a check that could not start goes to the
//! orchestrator. The run names the end in its log.

use std::fmt;
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;

use scratchcrew_sandbox::sandbox_run;

/// The signals that stop a process from outside, by their names: the kernel when the memory is full,
/// a memory limit of the sandbox, a person or a service manager. A program never brings them on itself
/// by a fault, as it does SEGV, ABRT or PIPE.
const FROM_OUTSIDE: [(i32, &str); 4] = [(libc::SIGHUP, "HUP"), (libc::SIGINT, "INT"), (libc::SIGKILL, "KILL"), (libc::SIGTERM, "TERM")];

/// A shell gives 128 + N for a command that the signal N stopped. bwrap and `scratchcrew check` give
/// the same for their child and for a signal that they catch themselves.
const SIGNALED: i32 = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckEnd {
    Passed,
    /// A verdict on the code: an exit status other than 0, also 128 + N for a signal that the
    /// program brought on itself.
    Failed {
        status: i32,
    },
    /// The run stopped the check after its time limit.
    TimedOut {
        minutes: u64,
    },
    /// A signal from outside stopped the check. It says nothing about the code.
    Killed {
        signal: i32,
    },
    /// The sandbox of the check could not be set up, so no command of the check ran. It says nothing
    /// about the code. The check printed the reason (`reason_of`).
    CannotStart,
}

impl CheckEnd {
    /// The end of the process of `scratchcrew check` with its `output`, which the run stopped after
    /// `stopped_after` minutes, if it did.
    pub(crate) fn of(status: ExitStatus, stopped_after: Option<u64>, output: &str) -> CheckEnd {
        if status.success() {
            return CheckEnd::Passed;
        }
        if let Some(minutes) = stopped_after {
            return CheckEnd::TimedOut { minutes };
        }
        match status.code() {
            // The process of the check is scratchcrew itself, and the code of the task runs below it in
            // the sandbox. So a signal on that process never comes from the code.
            None => CheckEnd::Killed { signal: status.signal().unwrap_or_default() },
            Some(code) if sandbox_run::start_failure(code, output).is_some() => CheckEnd::CannotStart,
            Some(code) => match code.checked_sub(SIGNALED).filter(|n| FROM_OUTSIDE.iter().any(|(s, _)| s == n)) {
                Some(signal) => CheckEnd::Killed { signal },
                None => CheckEnd::Failed { status: code },
            },
        }
    }
}

/// What a check that could not start printed, as its reason. Without the marker of the sandbox, the
/// output itself.
pub(crate) fn reason_of(output: &str) -> String {
    let reason = sandbox_run::failure_in(output).unwrap_or(output.trim());
    reason.lines().map(str::trim).filter(|line| !line.is_empty()).collect::<Vec<_>>().join(" ")
}

/// The name of a signal, such as KILL, or its number.
pub(crate) fn signal_name(signal: i32) -> String {
    FROM_OUTSIDE.iter().find(|(s, _)| *s == signal).map_or_else(|| signal.to_string(), |(_, name)| name.to_string())
}

/// The end after "the check", for the log.
impl fmt::Display for CheckEnd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CheckEnd::Passed => write!(f, "passed"),
            CheckEnd::Failed { status } => write!(f, "failed with exit status {status}"),
            CheckEnd::TimedOut { minutes } => write!(f, "failed, as the run stopped it after {minutes} minutes"),
            CheckEnd::Killed { signal } => write!(f, "was stopped by the signal {} from outside", signal_name(*signal)),
            CheckEnd::CannotStart => write!(f, "could not start, as its sandbox could not be set up"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exited(code: i32) -> ExitStatus {
        ExitStatus::from_raw(code << 8)
    }

    #[test]
    fn only_a_signal_from_outside_is_no_verdict_on_the_code() {
        let signaled = ExitStatus::from_raw;
        let cases = [
            (exited(0), None, CheckEnd::Passed, "exit 0"),
            (exited(1), None, CheckEnd::Failed { status: 1 }, "exit 1, also of a build tool that reports a child that the kernel stopped as a failure"),
            (exited(2), None, CheckEnd::Failed { status: 2 }, "exit 2"),
            (signaled(9), None, CheckEnd::Killed { signal: 9 }, "KILL on the process of the check"),
            (signaled(11), None, CheckEnd::Killed { signal: 11 }, "any signal on the process of the check, which is scratchcrew"),
            (signaled(15), Some(30), CheckEnd::TimedOut { minutes: 30 }, "the run stopped it for the time limit"),
            (exited(143), Some(30), CheckEnd::TimedOut { minutes: 30 }, "scratchcrew check caught the TERM of the time limit"),
            (exited(0), Some(30), CheckEnd::Passed, "it passed before the stop of the time limit reached it"),
            (exited(137), None, CheckEnd::Killed { signal: 9 }, "a shell whose child KILL stopped, also a program that exits with 137 by itself"),
            (exited(143), None, CheckEnd::Killed { signal: 15 }, "a shell whose child TERM stopped, or scratchcrew check that caught TERM"),
            (exited(130), None, CheckEnd::Killed { signal: 2 }, "INT"),
            (exited(129), None, CheckEnd::Killed { signal: 1 }, "HUP"),
            (exited(139), None, CheckEnd::Failed { status: 139 }, "a program that SEGV stopped crashed by itself"),
            (exited(134), None, CheckEnd::Failed { status: 134 }, "ABRT, such as a failed assert of C"),
            (exited(141), None, CheckEnd::Failed { status: 141 }, "PIPE: a pipe of the check that pipefail fails"),
            (exited(126), None, CheckEnd::Failed { status: 126 }, "a command that cannot run"),
            (exited(128), None, CheckEnd::Failed { status: 128 }, "128 names no signal"),
            (exited(255), None, CheckEnd::Failed { status: 255 }, "255"),
        ];
        for (status, stopped, end, case) in cases {
            assert_eq!(CheckEnd::of(status, stopped, ""), end, "{case}");
        }
    }

    #[test]
    fn a_check_without_a_sandbox_says_nothing_about_the_code_and_its_marker_tells_it_from_a_command_that_cannot_run() {
        let marker = sandbox_run::FAILURE;
        let bwrap = format!("{marker}bwrap does not work here, so the check does not run. scratchcrew doctor says how to fix it\n");
        let network =
            format!("{marker}this version of pasta cannot forward the published ports of containers (it refuses \"auto\"). Update the package passt, so the check does not run\n");
        let socket = format!("{marker}the container socket of the room ended before it served, so the check does not run\n");
        let later = format!("compiling\n{marker}the room is gone, so the check does not run\n");
        let inside = format!("compiling {marker}inside a line\n");
        let cases = [
            (exited(126), None, bwrap.as_str(), CheckEnd::CannotStart, "bwrap does not work"),
            (exited(126), None, network.as_str(), CheckEnd::CannotStart, "the network of the role cannot start"),
            (exited(126), None, socket.as_str(), CheckEnd::CannotStart, "the container socket of the room does not start"),
            (exited(126), None, "no message\n", CheckEnd::Failed { status: 126 }, "a program of the check that ends with 126 by itself, without the marker"),
            (exited(126), None, "", CheckEnd::Failed { status: 126 }, "126 without any output"),
            (exited(126), None, "make: ./run.sh: Permission denied\n", CheckEnd::Failed { status: 126 }, "a command that cannot run, as a shell says it"),
            (exited(126), None, later.as_str(), CheckEnd::CannotStart, "the marker line after other output"),
            (exited(126), None, inside.as_str(), CheckEnd::Failed { status: 126 }, "the marker in the middle of a line is no marker"),
            (exited(1), None, bwrap.as_str(), CheckEnd::Failed { status: 1 }, "the marker with another status says nothing, as the runner always gives 126"),
            (exited(0), None, bwrap.as_str(), CheckEnd::Passed, "a pass stays a pass"),
            (exited(126), Some(30), bwrap.as_str(), CheckEnd::TimedOut { minutes: 30 }, "the time limit comes first"),
        ];
        for (status, stopped, output, end, case) in cases {
            assert_eq!(CheckEnd::of(status, stopped, output), end, "{case}");
        }
    }

    #[test]
    fn the_reason_is_what_the_check_printed_from_its_marker_on() {
        let marker = sandbox_run::FAILURE;
        assert_eq!(reason_of(&format!("{marker}the room is gone, so the check does not run\n")), format!("{marker}the room is gone, so the check does not run"));
        assert_eq!(reason_of(&format!("a\n{marker}one\n\n  two\n")), format!("{marker}one two"), "one line, without the output before the marker");
        assert_eq!(reason_of("no marker\n"), "no marker");
    }

    #[test]
    fn the_log_names_each_end_and_the_signal() {
        assert_eq!(CheckEnd::Passed.to_string(), "passed");
        assert_eq!(CheckEnd::Failed { status: 1 }.to_string(), "failed with exit status 1");
        assert_eq!(CheckEnd::TimedOut { minutes: 30 }.to_string(), "failed, as the run stopped it after 30 minutes");
        assert_eq!(CheckEnd::Killed { signal: 9 }.to_string(), "was stopped by the signal KILL from outside");
        assert_eq!(CheckEnd::CannotStart.to_string(), "could not start, as its sandbox could not be set up");
        assert_eq!(signal_name(15), "TERM");
        assert_eq!(signal_name(11), "11");
    }
}
