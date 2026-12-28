//! The note after a run of lookups: when the main agent of a worker that can start helpers looks up
//! many things in a row, in library code, the code graph or the web, a note asks it to give the rest
//! of the question to a helper. Each result of a lookup stays in the context of the agent and goes
//! again with every request, while a helper gives back only its answer. `scratchcrew hook lookups` runs the
//! rule as an `after_tool` hook that crewhand does not run for the helpers, as lookups are their job.
//!
//! This module is the one home of the rule. A hook is one process for each call, so the count of a
//! worker lives in its run folder (`RunDir::lookups_state`), under its lock, because crewhand can end
//! parallel calls of the agent at the same time.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::index::commands::{mcp_tool, reads_by_hand, uses_index};
use crate::index::notes::{Answer, Input};
use scratchcrew_base::run_dir::RunDir;
use scratchcrew_sandbox::cache_layout::Copy;

/// The lookups in a row that bring the first note.
pub const FIRST: u32 = 8;
/// After the first note, the note comes again after each `AGAIN` more lookups of the same run.
pub const AGAIN: u32 = 16;
/// The calls of other kinds that may come between two lookups of one run, such as a read of the
/// own file that the lookups are for.
const GAP: u32 = 1;

/// Whether a call looks something up outside the work of the agent: a page or a search of the web,
/// a call of the code graph that is not about a repository, a command of scratchcrew that looks a name
/// up, or library code that a command or the file tool reads by hand or in the copies of the code
/// index, which lie in `copies`.
pub fn is_lookup(tool: &str, arguments: &Value, copies: &[PathBuf]) -> bool {
    let command = arguments["command"].as_str().unwrap_or_default();
    let in_copies = |text: &str| copies.iter().any(|folder| text.contains(&*folder.to_string_lossy()));
    if mcp_tool(tool).is_some_and(|name| name.starts_with("web_")) {
        return true;
    }
    if mcp_tool(tool).is_some() && uses_index(tool, "") {
        // A search of the own repository is part of the work. One of all projects, without a
        // project, is a lookup.
        return arguments["project"].as_str().is_none_or(|project| Copy::of_project(project).is_some());
    }
    match tool {
        "bash" => uses_index(tool, command) || reads_by_hand(command) || in_copies(command),
        "read" => in_copies(&arguments.to_string()),
        _ => false,
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    lookups: u32,
    gap: u32,
}

impl Run {
    pub fn count(&mut self, lookup: bool) -> Option<u32> {
        if !lookup {
            self.gap += 1;
            if self.gap > GAP {
                *self = Run::default();
            }
            return None;
        }
        self.gap = 0;
        self.lookups += 1;
        let due = self.lookups == FIRST || (self.lookups > FIRST && (self.lookups - FIRST).is_multiple_of(AGAIN));
        due.then_some(self.lookups)
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct State {
    runs: BTreeMap<String, Run>,
}

/// The start tools of the helpers of a worker, from the part of its config of crewhand that names its
/// models and helpers. A worker without helpers gets an empty list.
pub fn helper_tools(models: &Path) -> Vec<String> {
    #[derive(Deserialize)]
    struct Models {
        helpers: Option<Helpers>,
    }
    #[derive(Deserialize)]
    struct Helpers {
        roles: Vec<Role>,
    }
    #[derive(Deserialize)]
    struct Role {
        tool: String,
    }
    let part: Option<Models> = std::fs::read_to_string(models).ok().and_then(|text| serde_json::from_str(&text).ok());
    part.and_then(|p| p.helpers).map(|h| h.roles.into_iter().map(|r| r.tool).collect()).unwrap_or_default()
}

/// The note after one tool call of the main agent of a worker, or None. `copies` are the folders
/// of the copies of the code index.
pub fn after_tool(run: &RunDir, worker_dir: &Path, copies: &[PathBuf], input: &Input) -> Result<Option<Answer>> {
    // A call that did not run brought nothing into the context.
    if !input.ran {
        return Ok(None);
    }
    let lookup = is_lookup(&input.tool, &input.arguments, copies);
    let due = {
        let _held = scratchcrew_base::flock::Held::wait(scratchcrew_base::flock::open(&run.lookups_lock())?).context("cannot take the lock of the runs of lookups")?;
        let path = run.lookups_state();
        let mut state: State = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).with_context(|| format!("cannot read the state {}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::default(),
            Err(e) => return Err(e).with_context(|| format!("cannot read the state {}", path.display())),
        };
        let due = state.runs.entry(input.session_id.clone()).or_default().count(lookup);
        scratchcrew_base::shared_files::write_whole(&path, serde_json::to_string(&state)?.as_bytes())?;
        due
    };
    let Some(count) = due else { return Ok(None) };
    let tools = helper_tools(&run.crewhand_models()).iter().map(|t| format!("`{t}`")).collect::<Vec<_>>().join(", ");
    let texts = scratchcrew_base::prompts::Parts::load(worker_dir, "lookups.md")?;
    Ok(Some(Answer { note: texts.get("burst", &[("COUNT", &count.to_string()), ("TOOLS", &tools)]) }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_run_of_lookups_gets_the_note_at_the_eighth_and_after_each_sixteen_more() {
        // A run of 41 lookups: the note comes at the 8th, then after each 16 more.
        let mut run = Run::default();
        let notes: Vec<u32> = (0..41).filter_map(|_| run.count(true)).collect();
        assert_eq!(notes, [8, 24, 40]);
        let mut short = Run::default();
        assert!((0..7).all(|_| short.count(true).is_none()), "seven lookups get no note");
    }

    #[test]
    fn one_other_call_keeps_a_run_and_two_end_it() {
        let mut run = Run::default();
        let mixed = [true, true, true, false, true, true, true, false, true, true];
        assert_eq!(mixed.iter().filter_map(|l| run.count(*l)).collect::<Vec<_>>(), [8], "a read of the own file between lookups");
        let mut ended = Run::default();
        let calls = [true, true, true, true, false, false, true, true, true, true];
        assert!(calls.iter().all(|l| ended.count(*l).is_none()), "two own calls end the run");
    }

    #[test]
    fn a_lookup_is_the_web_a_library_or_all_projects_and_not_the_own_repository() {
        let copies = [PathBuf::from("/c/scratchcrew/lib"), PathBuf::from("/c/scratchcrew/src")];
        let lookups = [
            ("mcp__web__web_fetch", json!({"url": "https://example.org/guide"})),
            ("mcp__web__web_search", json!({"query": "plugin task properties"})),
            ("mcp__web__get_code_snippet", json!({"project": "lib-maven-a.b-1", "qualified_name": "a.B"})),
            ("mcp__web__search_code", json!({"project": "src-github.com-o-r-v1", "text": "native"})),
            ("mcp__web__code_lookup", json!({"name": "JsonMapper"})),
            ("bash", json!({"command": "sed -n '240,400p' /c/scratchcrew/src/src-github.com-o-r-v1/Plugin.java"})),
            ("bash", json!({"command": "cd /tmp && unzip -q core-4.0.2-sources.jar"})),
            ("bash", json!({"command": "scratchcrew lookup QuarkusBuild"})),
            ("read", json!({"file_path": "/c/scratchcrew/lib/lib-maven-a.b-1/A.java"})),
            ("read", json!({"paths": ["/w/Own.kt", "/c/scratchcrew/src/src-x/B.java"]})),
        ];
        for (tool, arguments) in &lookups {
            assert!(is_lookup(tool, arguments, &copies), "{tool} {arguments}");
        }
        let own = [
            ("mcp__web__search_graph", json!({"project": "home-agent-work-repo", "name_pattern": "Tracker"})),
            ("bash", json!({"command": "./gradlew build"})),
            ("bash", json!({"command": "grep -rn Tracker src/main"})),
            ("read", json!({"file_path": "/w/src/main/Tracker.kt"})),
            ("edit", json!({"file_path": "/c/scratchcrew/src/x", "old_string": "a", "new_string": "b"})),
            ("ask_planner", json!({"question": "Which plugin?"})),
        ];
        for (tool, arguments) in &own {
            assert!(!is_lookup(tool, arguments, &copies), "{tool} {arguments}");
        }
    }

    #[test]
    fn the_note_names_the_helper_tools_and_the_count_survives_between_the_calls_of_the_hook() {
        let root = scratchcrew_testing::Folder::new("lookups");
        let run = RunDir(root.0.join("run"));
        std::fs::create_dir_all(&run.0).unwrap();
        std::fs::write(run.crewhand_models(), r#"{"agent": {"model": "m"}, "helpers": {"max_active": 2, "roles": [{"tool": "start_code_researcher"}, {"tool": "start_scout"}]}}"#)
            .unwrap();
        let worker_dir = root.0.join("worker");
        root.file("worker/prompts/lookups.md", "<!-- part burst -->\n{COUNT} lookups. Helpers: {TOOLS}.\n");
        let call = |session: &str, tool: &str| Input {
            session_id: session.into(),
            tool: tool.into(),
            arguments: json!({"url": "https://example.org"}),
            result: String::new(),
            is_error: false,
            ran: true,
        };
        let notes: Vec<String> = (0..8).filter_map(|_| after_tool(&run, &worker_dir, &[], &call("main", "mcp__web__web_fetch")).unwrap()).map(|a| a.note).collect();
        assert_eq!(notes, ["8 lookups. Helpers: `start_code_researcher`, `start_scout`."]);
        assert!(after_tool(&run, &worker_dir, &[], &call("other", "mcp__web__web_fetch")).unwrap().is_none(), "each session counts alone");
        let refused = Input { ran: false, ..call("main", "mcp__web__web_fetch") };
        assert!(after_tool(&run, &worker_dir, &[], &refused).unwrap().is_none());
        assert!(helper_tools(&root.0.join("none.json")).is_empty(), "a worker without the file has no helpers");
    }
}
