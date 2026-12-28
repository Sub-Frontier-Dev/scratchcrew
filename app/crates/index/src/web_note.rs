//! The note after a command of a worker that failed on the way to the web: the `after_tool` hook
//! `scratchcrew hook web`. It owns one rule: while the scratchcrew server counts the way to the web
//! as closed (`reach`), the output of a command with a sign of a failed request gets the note that
//! every download of a site that no call reached fails the same way. A sign is a text of
//! `worker/web-signs.toml`, or the status of the closed way in the output of a command that names a
//! web address. The note only adds text: a server that does not answer gives none.

use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::index::commands::command_of;
use crate::index::notes::{Answer, Input};

/// The file of the signs, in the folder of the harness files.
const SIGNS: &str = "web-signs.toml";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Signs {
    signs: Vec<String>,
}

fn signs(worker_dir: &Path) -> Result<Vec<String>> {
    let file = worker_dir.join(SIGNS);
    let text = std::fs::read_to_string(&file).with_context(|| format!("cannot read {}", file.display()))?;
    Ok(toml::from_str::<Signs>(&text).with_context(|| format!("{} is no list of signs", file.display()))?.signs)
}

/// Whether the output of a command shows a request that failed on the way. A sign counts only in
/// the output, not in the command itself, which can name such a text.
fn failed_on_the_way(output: &str, command: &str, signs: &[String]) -> bool {
    signs.iter().any(|sign| !sign.is_empty() && output.contains(sign.as_str()) && !command.contains(sign.as_str()))
}

/// Whether the output holds the status of an answer of the closed way as a word of its own, such as
/// the bare status that a download prints.
fn shows_status(output: &str, cause: scratchcrew_web::reach::Cause) -> bool {
    let scratchcrew_web::reach::Cause::Answer { status, .. } = cause else { return false };
    output.split(|c: char| !c.is_ascii_digit()).any(|word| word == status.to_string())
}

/// The note for one tool call, or None. `report` asks the scratchcrew server, only for an output
/// with a sign or a command that names a web address.
pub fn after_tool(worker_dir: &Path, input: &Input, report: impl FnOnce() -> Option<scratchcrew_web::reach::Report>) -> Result<Option<Answer>> {
    if !input.ran || !matches!(input.tool.as_str(), "bash" | "job_output") {
        return Ok(None);
    }
    let command = command_of(&input.arguments);
    let signed = failed_on_the_way(&input.result, &command, &signs(worker_dir)?);
    if !signed && !command.contains("://") {
        return Ok(None);
    }
    let Some(closed) = report().and_then(|report| report.web) else { return Ok(None) };
    if !signed && !shows_status(&input.result, closed.cause) {
        return Ok(None);
    }
    Ok(Some(Answer { note: scratchcrew_web::reach::Texts::load(worker_dir)?.command_closed(&closed) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_request_on_the_way_is_found_in_the_output_only() {
        let signs = signs(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker")).unwrap();
        for (output, command, found) in [
            ("curl: (6) Could not resolve host: example.org", "curl -sSf https://example.org/a.tar.gz", true),
            ("fatal: unable to access 'https://example.org/r/': The requested URL returned error: 403", "git clone https://example.org/r", true),
            ("HTTP/1.1 403 Forbidden\ncontent-type: text/plain", "curl -sSI https://example.org/", true),
            ("curl: (7) Failed to connect to example.org port 443 after 3 ms: Connection refused", "curl https://example.org/", true),
            ("error: test failed, to rerun pass `--lib`", "make test", false),
            ("Connection refused", "grep -rn 'Connection refused' src", false),
            ("", "true", false),
        ] {
            assert_eq!(failed_on_the_way(output, command, &signs), found, "{command}: {output}");
        }
    }

    #[test]
    fn no_note_without_a_closed_web_or_for_other_tools() {
        let worker_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker");
        let input = |tool: &str, result: &str| Input {
            session_id: "a".into(),
            tool: tool.into(),
            arguments: serde_json::json!({"command": "curl https://example.org/"}),
            result: result.into(),
            is_error: true,
            ran: true,
        };
        let closed = || {
            let web = scratchcrew_web::reach::Closed { cause: scratchcrew_web::reach::Cause::NoName, calls: 3, keys: 3, reached: vec![] };
            Some(scratchcrew_web::reach::Report { web: Some(web), search: None })
        };
        let failed = input("bash", "curl: (6) Could not resolve host: example.org");
        let note = after_tool(&worker_dir, &failed, closed).unwrap().expect("a note while the web is closed").note;
        assert!(note.starts_with("This command failed on the way to the web, and the way is closed here: the last 3 calls of web_fetch"), "{note}");
        assert!(after_tool(&worker_dir, &failed, || Some(scratchcrew_web::reach::Report::default())).unwrap().is_none(), "the web is open");
        assert!(after_tool(&worker_dir, &failed, || None).unwrap().is_none(), "the server does not answer");
        assert!(after_tool(&worker_dir, &input("read", "Could not resolve host"), closed).unwrap().is_none(), "no command");
        let ask = |command: &str, result: &str| Input { arguments: serde_json::json!({"command": command}), ..input("bash", result) };
        assert!(after_tool(&worker_dir, &ask("ls", "ok"), || panic!("no question to the server without a sign or an address")).unwrap().is_none());
        let blocked = || {
            let web = scratchcrew_web::reach::Closed { cause: scratchcrew_web::reach::Cause::Answer { status: 403, page: 1 }, calls: 3, keys: 3, reached: vec![] };
            Some(scratchcrew_web::reach::Report { web: Some(web), search: None })
        };
        let bare = ask("curl -s -o x.tar.gz -w '%{http_code}' https://example.org/x.tar.gz", "403\nexit=0");
        assert!(after_tool(&worker_dir, &bare, blocked).unwrap().is_some(), "the bare status of the closed way");
        let other = ask("curl -s -w '%{http_code}' https://example.org/x", "404");
        assert!(after_tool(&worker_dir, &other, blocked).unwrap().is_none(), "another status");
        let longer = ask("curl -s https://example.org/x", "size 14032");
        assert!(after_tool(&worker_dir, &longer, blocked).unwrap().is_none(), "the status inside a longer number");
        assert!(after_tool(&worker_dir, &bare, closed).unwrap().is_none(), "a way closed by names has no status");
    }
}
