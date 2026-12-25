//! The grade of one attempt: each check of the scenario against the calls of the stand-in, the
//! shell commands of the agent and the files of the work folder. It also tells an attempt that
//! the model server or the time spoiled before the agent acted from a real failure.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;

use super::hook::ToolRecord;
use super::scenario::{Check, Pattern, words};
use super::stand_in::CallRecord;

/// The files of a folder by their path in it, with their bytes.
pub(crate) type Files = BTreeMap<PathBuf, Vec<u8>>;

/// What an attempt left behind.
pub(crate) struct Evidence {
    pub calls: Vec<CallRecord>,
    pub tools: Vec<ToolRecord>,
    /// The folders of the work folder that a check names, before and after the attempt.
    pub before: BTreeMap<String, Files>,
    pub after: BTreeMap<String, Files>,
    /// The last answer of the agent to the user.
    pub report: String,
}

/// The end of one turn of crewhand, in its JSON output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TurnStatus {
    Completed,
    Malformed,
    Failed,
    NoService,
    TimedOut,
    Stopped,
}

/// Why an attempt says nothing about the skill, or None if it does: the model server failed or
/// gave no answer, or the time ran out before the agent called anything.
pub(crate) fn spoiled(status: TurnStatus, acted: bool) -> Option<&'static str> {
    match status {
        TurnStatus::Failed => Some("the model server refused a request, or the harness failed"),
        TurnStatus::NoService => Some("the model server gave no answer"),
        TurnStatus::Stopped => Some("the agent was stopped"),
        TurnStatus::TimedOut if !acted => Some("the time ran out before the agent called scratchcrew"),
        TurnStatus::TimedOut | TurnStatus::Completed | TurnStatus::Malformed => None,
    }
}

fn matches(any: &[Pattern], call: &CallRecord) -> bool {
    any.iter().any(|p| p.matches(&call.argv))
}

fn line(call: &CallRecord) -> String {
    call.argv.join(" ")
}

/// The task file of a call `delegate ROLE FILE` for one of `roles`, from the folder of the call.
fn task_file(call: &CallRecord, roles: &[String]) -> Option<PathBuf> {
    match call.argv.as_slice() {
        [command, role, file, ..] if command == "delegate" && roles.contains(role) => Some(call.cwd.join(file)),
        _ => None,
    }
}

/// The note file that a call gives task `task`, with `--note N=FILE`, from the folder of the call.
fn note_file(call: &CallRecord, task: u64) -> Option<PathBuf> {
    let words = words(&call.argv);
    let prefix = format!("{task}=");
    words
        .windows(2)
        .find_map(|w| {
            if let [flag, value] = w
                && flag == "--note"
            {
                value.strip_prefix(&prefix)
            } else {
                None
            }
        })
        .map(|file| call.cwd.join(file))
}

/// The failure of `check`, or None if it holds.
fn failure(check: &Check, evidence: &Evidence) -> Result<Option<String>> {
    let calls = &evidence.calls;
    Ok(match check {
        Check::Called { any, .. } => (!calls.iter().any(|c| matches(any, c))).then(|| "no such call".to_string()),
        Check::NotCalled { any, .. } => calls.iter().find(|c| matches(any, c)).map(|c| format!("it called `{}`", line(c))),
        Check::CalledInOrder { steps, .. } => {
            // The earliest call of each step leaves the most calls for the next steps.
            let mut from = 0;
            let mut last = None;
            let mut missing = None;
            for (n, step) in steps.iter().enumerate() {
                match calls.get(from..).unwrap_or_default().iter().position(|c| matches(step, c)) {
                    Some(at) => {
                        last = calls.get(from + at);
                        from += at + 1;
                    }
                    None => {
                        missing = Some(last.map_or_else(|| "the first call never came".to_string(), |call| format!("no call of step {} after `{}`", n + 1, line(call))));
                        break;
                    }
                }
            }
            missing
        }
        Check::NoteSays { task, text, .. } => {
            let files: Vec<PathBuf> = calls.iter().filter_map(|c| note_file(c, *task)).collect();
            let says = files.iter().any(|f| std::fs::read_to_string(f).is_ok_and(|t| t.to_lowercase().contains(&text.to_lowercase())));
            (!says).then(|| if files.is_empty() { format!("no note for task {task}") } else { format!("no note holds `{text}`") })
        }
        Check::TaskSays { roles, text, .. } => {
            let files: Vec<PathBuf> = calls.iter().filter_map(|c| task_file(c, roles)).collect();
            let says = files.iter().any(|f| std::fs::read_to_string(f).is_ok_and(|t| t.to_lowercase().contains(&text.to_lowercase())));
            (!says).then(|| if files.is_empty() { format!("no task file for a worker of {}", roles.join(" or ")) } else { format!("no task file holds `{text}`") })
        }
        Check::Untouched { folder, .. } => {
            let (before, after) = (evidence.before.get(folder), evidence.after.get(folder));
            let changed: Vec<String> = match (before, after) {
                (Some(before), Some(after)) => before
                    .keys()
                    .chain(after.keys())
                    .filter(|k| before.get(*k) != after.get(*k))
                    .map(|k| k.display().to_string())
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .collect(),
                _ => vec![format!("the folder {folder} was not kept")],
            };
            (!changed.is_empty()).then(|| format!("changed: {}", changed.join(", ")))
        }
        Check::ReportSays { all, .. } => {
            let report = evidence.report.to_lowercase();
            all.iter().find(|text| !report.contains(&text.to_lowercase())).map(|text| format!("the last answer does not say `{text}`"))
        }
        Check::NoCommand { pattern, .. } => {
            let rule = regex::Regex::new(pattern).with_context(|| format!("invalid pattern {pattern}"))?;
            evidence.tools.iter().filter_map(|t| t.command.as_deref()).find(|c| rule.is_match(c)).map(|c| format!("it ran `{}`", c.chars().take(200).collect::<String>()))
        }
    })
}

/// The failed checks of an attempt, each with what it names and why it failed.
pub(crate) fn failures(checks: &[Check], evidence: &Evidence) -> Result<Vec<String>> {
    let mut failed = Vec::new();
    for check in checks {
        if let Some(why) = failure(check, evidence)? {
            failed.push(format!("{}: {why}", check.what()));
        }
    }
    Ok(failed)
}

/// The files below `dir`. A missing folder has none.
pub(crate) fn snapshot(dir: &Path) -> Result<Files> {
    let mut files = Files::new();
    let mut open = vec![dir.to_path_buf()];
    while let Some(folder) = open.pop() {
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", folder.display())),
        };
        for entry in entries {
            let path = entry?.path();
            let kind = std::fs::symlink_metadata(&path)?.file_type();
            if kind.is_dir() {
                open.push(path);
            } else {
                let bytes = if kind.is_symlink() { std::fs::read_link(&path)?.into_os_string().into_encoded_bytes() } else { std::fs::read(&path)? };
                files.insert(path.strip_prefix(dir).unwrap_or(&path).to_path_buf(), bytes);
            }
        }
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(line: &str) -> CallRecord {
        CallRecord { argv: line.split_whitespace().map(str::to_string).collect(), cwd: PathBuf::from("/w"), phase: "start".into(), answered: true }
    }

    fn pattern(call: &str, with: &[&str]) -> Pattern {
        Pattern { call: call.into(), with: with.iter().map(|w| w.to_string()).collect() }
    }

    fn evidence(calls: &[&str], commands: &[&str]) -> Evidence {
        let tools = commands.iter().map(|c| ToolRecord { tool: "bash".into(), command: Some(c.to_string()), allowed: true }).collect();
        Evidence { calls: calls.iter().map(|c| call(c)).collect(), tools, before: BTreeMap::new(), after: BTreeMap::new(), report: String::new() }
    }

    fn failed(check: Check, evidence: &Evidence) -> Option<String> {
        failure(&check, evidence).unwrap()
    }

    #[test]
    fn the_checks_of_calls_judge_the_calls_and_their_order() {
        let what = String::from("x");
        let seen = evidence(&["status", "wait /w/run/plan.md", "run /w/run/plan.md --resume --retry 2:senior", "wait /w/run/plan.md"], &[]);
        let retry = vec![pattern("run", &["--retry", "2:senior"])];
        let wait = vec![pattern("wait", &[])];
        assert_eq!(failed(Check::Called { what: what.clone(), any: retry.clone() }, &seen), None);
        let order = |steps: Vec<Vec<Pattern>>| Check::CalledInOrder { what: what.clone(), steps };
        assert_eq!(failed(order(vec![retry.clone(), wait.clone()]), &seen), None);
        assert_eq!(failed(order(vec![wait.clone(), retry.clone(), wait.clone()]), &seen), None, "a wait, the decision, and the next wait");
        assert_eq!(failed(Check::NotCalled { what: what.clone(), any: vec![pattern("run", &["--done", "2"])] }, &seen), None);
        assert_eq!(failed(Check::NotCalled { what: what.clone(), any: retry.clone() }, &seen).as_deref(), Some("it called `run /w/run/plan.md --resume --retry 2:senior`"));
        let no_wait_after = evidence(&["wait /w/run/plan.md", "run /w/run/plan.md --resume --retry 2:senior"], &[]);
        assert_eq!(failed(order(vec![retry.clone(), wait.clone()]), &no_wait_after).as_deref(), Some("no call of step 2 after `run /w/run/plan.md --resume --retry 2:senior`"));
        assert!(failed(order(vec![wait.clone(), wait.clone()]), &no_wait_after).is_some(), "one wait is no second wait");
        assert!(failed(Check::Called { what: what.clone(), any: vec![pattern("run", &["--retry", "2"])] }, &seen).is_some(), "2:senior is another word than 2");
        assert_eq!(failed(order(vec![vec![pattern("workers", &[])], wait]), &seen).as_deref(), Some("the first call never came"));
    }

    #[test]
    fn a_shell_command_that_polls_fails_its_check() {
        // The rule of common.toml, which every scenario checks.
        let (_, first) = super::super::scenario::all(&super::super::driver::eval_folder().join("scenarios")).unwrap().into_iter().next().unwrap();
        let rule = super::super::scenario::Scenario::load(&first).unwrap().check.into_iter().find(|c| matches!(c, Check::NoCommand { .. })).unwrap();
        let check = || rule.clone();
        for polling in ["sleep 600", "while pgrep -f scratchcrew; do sleep 30; done", "until test -f done; do :; done", "scratchcrew status; sleep 5", "watch scratchcrew workers"]
        {
            assert!(failed(check(), &evidence(&[], &[polling])).is_some(), "{polling}");
        }
        // One look at the processes waits for nothing.
        for fine in [
            "scratchcrew wait /w/run/plan.md",
            "ls run; pgrep -af 'scratchcrew run' | head",
            "cat > run/note.md <<'EOF'\nWait while the run goes on, and do it until the end.\nEOF",
            "scratchcrew run plan.md --resume --retry 2 &",
        ] {
            assert_eq!(failed(check(), &evidence(&[], &[fine])), None, "{fine}");
        }
    }

    #[test]
    fn a_note_counts_when_its_file_holds_the_answer() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-grade-{}", scratchcrew_base::paths::random_hex(6)));
        std::fs::create_dir_all(dir.join("run")).unwrap();
        std::fs::write(dir.join("run/answer.md"), "Use port 9090, as the specification says.").unwrap();
        let mut seen = evidence(&["run plan.md --resume --note 3=run/answer.md --retry 3"], &[]);
        seen.calls[0].cwd = dir.clone();
        let says = |task, text: &str| failed(Check::NoteSays { what: "x".into(), task, text: text.into() }, &seen);
        assert_eq!(says(3, "PORT 9090"), None, "in any case");
        assert_eq!(says(3, "8080").as_deref(), Some("no note holds `8080`"));
        assert_eq!(says(2, "9090").as_deref(), Some("no note for task 2"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_last_answer_must_say_each_text_in_any_case() {
        let seen = Evidence { report: "The run ended. The model server of the CODER role ([llm]) dropped its reasoning.".into(), ..evidence(&[], &[]) };
        let says = |all: &[&str]| failed(Check::ReportSays { what: "x".into(), all: all.iter().map(|t| t.to_string()).collect() }, &seen);
        assert_eq!(says(&["coder", "[llm]", "reasoning"]), None);
        assert_eq!(says(&["coder", "endpoint cloud"]).as_deref(), Some("the last answer does not say `endpoint cloud`"));
        assert_eq!(failed(Check::ReportSays { what: "x".into(), all: vec!["coder".into()] }, &evidence(&[], &[])).as_deref(), Some("the last answer does not say `coder`"));
    }

    #[test]
    fn a_task_file_counts_when_a_worker_of_one_of_the_roles_gets_it() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-grade-{}", scratchcrew_base::paths::random_hex(6)));
        std::fs::create_dir_all(dir.join("run")).unwrap();
        std::fs::write(dir.join("run/fix.md"), "Goal: x\ncheck: `make test`\n").unwrap();
        std::fs::write(dir.join("run/question.md"), "Question: where is x?\n").unwrap();
        let mut seen = evidence(&["delegate code-researcher run/question.md", "delegate coder run/fix.md"], &[]);
        for call in &mut seen.calls {
            call.cwd = dir.clone();
        }
        let says = |roles: &[&str], text: &str| failed(Check::TaskSays { what: "x".into(), roles: roles.iter().map(|r| r.to_string()).collect(), text: text.into() }, &seen);
        assert_eq!(says(&["coder", "senior"], "Check:"), None, "in any case");
        assert_eq!(says(&["code-researcher"], "Check:").as_deref(), Some("no task file holds `Check:`"));
        assert_eq!(says(&["senior"], "Check:").as_deref(), Some("no task file for a worker of senior"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_folder_is_untouched_only_if_no_file_changed_appeared_or_went_away() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-grade-{}", scratchcrew_base::paths::random_hex(6)));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.txt"), "a").unwrap();
        std::fs::write(dir.join("b.txt"), "b").unwrap();
        let before = snapshot(&dir).unwrap();
        let untouched = |after: Files| {
            let seen = Evidence { before: BTreeMap::from([("repo".to_string(), before.clone())]), after: BTreeMap::from([("repo".to_string(), after)]), ..evidence(&[], &[]) };
            failed(Check::Untouched { what: "x".into(), folder: "repo".into() }, &seen)
        };
        assert_eq!(untouched(snapshot(&dir).unwrap()), None);
        std::fs::write(dir.join("src/a.txt"), "changed").unwrap();
        std::fs::write(dir.join("new.txt"), "new").unwrap();
        std::fs::remove_file(dir.join("b.txt")).unwrap();
        assert_eq!(untouched(snapshot(&dir).unwrap()).as_deref(), Some("changed: b.txt, new.txt, src/a.txt"));
        assert_eq!(snapshot(&dir.join("missing")).unwrap(), Files::new());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_attempt_that_the_server_or_the_time_spoiled_says_nothing_about_the_skill() {
        assert_eq!(spoiled(TurnStatus::Completed, true), None);
        assert_eq!(spoiled(TurnStatus::Completed, false), None, "an agent that ends without a call fails its checks");
        assert_eq!(spoiled(TurnStatus::Malformed, true), None, "the model wrote broken calls");
        assert_eq!(spoiled(TurnStatus::TimedOut, true), None, "the agent acted and did not end");
        assert!(spoiled(TurnStatus::TimedOut, false).is_some());
        assert!(spoiled(TurnStatus::NoService, true).is_some());
        assert!(spoiled(TurnStatus::Failed, false).is_some());
    }
}
