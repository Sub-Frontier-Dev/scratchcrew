//! Why a provider failed, on its way from the process of the provider to the index. The error output of
//! a provider also holds log lines, and no rule tells them from a reason of several lines. So a
//! provider can give its reason as the last line of its answer, in the form of [`Failed`].

use std::process::Output;

use scratchcrew_base::child_text::{last_lines, plain};
use serde::{Deserialize, Serialize};

/// How much of its error output stands for the reason, if a provider gives none.
const MOST_LINES: usize = 8;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Failed {
    failed: String,
}

impl Failed {
    pub fn of(problem: &anyhow::Error) -> Failed {
        Failed { failed: format!("{problem:#}") }
    }
}

/// The reason of a provider that ended with a failure.
pub(super) fn reason(output: &Output) -> String {
    let last = output.stdout.split(|byte| *byte == b'\n').rfind(|line| !line.trim_ascii().is_empty());
    let given = last.and_then(|line| serde_json::from_slice::<Failed>(line).ok()).map(|Failed { failed }| plain(failed.as_bytes()));
    // Any Rust program marks its last error with "Error: ".
    let shown = |text: String| text.lines().map(|line| line.strip_prefix("Error: ").unwrap_or(line)).collect::<Vec<_>>().join("\n");
    let reason = given.unwrap_or_else(|| shown(last_lines(&plain(&output.stderr), MOST_LINES)));
    if reason.trim().is_empty() { format!("it ended with {} and gave no reason", output.status) } else { reason.trim().to_string() }
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    use super::*;

    const LOG: &str = "\u{1b}[2m2026-01-01T00:00:00Z\u{1b}[0m \u{1b}[34mDEBUG\u{1b}[0m received a frame\n";

    fn ended(status: i32, stdout: &str, stderr: &str) -> Output {
        Output { status: ExitStatus::from_raw(status), stdout: stdout.into(), stderr: stderr.into() }
    }

    #[test]
    fn a_reason_is_whole_and_without_the_log_lines_around_it() {
        let long: String = (1..30).map(|n| format!("module {n}: not found\n")).collect();
        for told in ["the registry has no x", "\u{1b}[31mthe registry has no x\u{1b}[0m", &format!("the download failed:\n{long}Error: 29 modules failed")] {
            let line = serde_json::to_string(&Failed::of(&anyhow::anyhow!(told.to_string()))).unwrap();
            let log = LOG.repeat(20);
            let got = reason(&ended(256, &format!("{{\"ecosystem\":\"x\"}}\n{line}\n"), &format!("{log}Error: {told}\n{log}")));
            assert_eq!(got, plain(told.as_bytes()));
        }
    }

    #[test]
    fn a_provider_without_that_line_is_told_by_the_end_of_its_error_output() {
        let log = LOG.repeat(20);
        let got = reason(&ended(256, "", &format!("{log}\u{1b}[1mthe server gave no answer\u{1b}[0m\n\n")));
        assert!(got.ends_with("received a frame\nthe server gave no answer"), "{got}");
        assert!(!got.contains('\u{1b}'), "{got}");
        assert_eq!(got.lines().count(), MOST_LINES);
    }

    #[test]
    fn a_provider_that_says_nothing_is_told_by_its_status() {
        assert_eq!(reason(&ended(9, "", "\n")), "it ended with signal: 9 (SIGKILL) and gave no reason");
        assert_eq!(reason(&ended(256 * 3, "{\"failed\":\"\"}\n", "")), "it ended with exit status: 3 and gave no reason");
    }
}
