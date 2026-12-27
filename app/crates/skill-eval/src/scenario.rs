//! The scenario files of the skill tests: the turns of the user, the files of the world, the
//! replies of the stand-in and the checks of the result. `common.toml` holds the replies and the
//! checks that every scenario has. This module owns their format and the match of a call.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// The phase of the world at the start of each attempt.
pub(crate) const START: &str = "start";
/// The file of the replies and checks that every scenario has, in the folder of the scenarios.
const COMMON: &str = "common.toml";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Scenario {
    /// The rule of the skill that the scenario tests.
    pub rule: String,
    /// Never used to tune the skill text, so that its pass rate stays a fair measure.
    #[serde(default)]
    pub held_out: bool,
    /// The messages of the user, one for each turn. The second goes on in the session of the first.
    pub turns: Vec<String>,
    /// Files of the world, by their path in the work folder, besides those of `common.toml`.
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    #[serde(default)]
    pub reply: Vec<Reply>,
    #[serde(default)]
    pub check: Vec<Check>,
}

/// What `common.toml` adds to each scenario: its replies come after those of the scenario.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Common {
    #[serde(default)]
    files: BTreeMap<String, String>,
    #[serde(default)]
    reply: Vec<Reply>,
    #[serde(default)]
    check: Vec<Check>,
}

/// The replies that the stand-in reads, without the checks, so that the agent cannot read them.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Replies {
    pub reply: Vec<Reply>,
}

impl Replies {
    /// The first reply for the call `argv` in the phase `phase`.
    pub(crate) fn reply_for(&self, phase: &str, argv: &[String]) -> Option<&Reply> {
        self.reply.iter().find(|r| r.phase.as_deref().is_none_or(|p| p == phase) && Pattern { call: r.call.clone(), with: r.with.clone() }.matches(argv))
    }
}

/// One reply of the stand-in: the output of a call that matches, in a phase of the world.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reply {
    /// The phase in which the reply holds. None: in every phase.
    #[serde(default)]
    pub phase: Option<String>,
    /// The call that this reply answers, as in [`Pattern`].
    pub call: String,
    #[serde(default)]
    pub with: Vec<String>,
    pub out: String,
    #[serde(default)]
    pub status: i32,
    /// The phase of the world after this call.
    #[serde(default)]
    pub then: Option<String>,
    /// The state of the real program that `out` stands for. The contract test prints it with the
    /// real code and compares.
    pub shape: Shape,
}

impl Reply {
    /// True if each call that `later` answers gets this reply first.
    #[cfg(test)]
    pub(crate) fn hides(&self, later: &Reply) -> bool {
        self.call == later.call && self.with == later.with && (self.phase.is_none() || self.phase == later.phase)
    }
}

/// A call of `scratchcrew`: the words of the command, and words that follow in this order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Pattern {
    /// Such as `wait` or `plan check`.
    pub call: String,
    /// Words of the arguments next to each other, in this order, such as `["--retry", "2:senior"]`.
    /// A `*` in a word stands for any text.
    #[serde(default)]
    pub with: Vec<String>,
}

/// The real state behind a canned output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum Shape {
    /// `scratchcrew wait` while tasks wait for a decision.
    Escalations { tasks: Vec<Escalated> },
    /// `scratchcrew wait` when the run asks to look into a long work session.
    Look { task: u64, role: String, worker: String, minutes: u64, timebox: u32 },
    /// `scratchcrew wait` when the model server of a worker did not take back its earlier reasoning.
    Replay { role: String, endpoint: String, worker: String, steps: u64 },
    /// `scratchcrew wait` after its time without news.
    StillRuns { minutes: u64 },
    /// `scratchcrew wait` after the end of a run whose tasks all merged.
    Ended { tasks: usize, minutes: f64, reviews_after: bool },
    /// `scratchcrew run --resume` with decisions, while the run runs.
    Handed,
    /// `scratchcrew workers`.
    Workers { workers: Vec<View> },
    /// `scratchcrew worker ID`, with the default count of messages.
    Worker { worker: View, messages: Vec<Said> },
    /// `scratchcrew worker ID --note TEXT`.
    Noted { id: String },
    /// `scratchcrew status`: its lines of the settings.
    Status { reviews_after: bool },
    /// `scratchcrew plan check` of a file of the world.
    PlanCheck { plan: String },
    /// The report of a worker or the plan of a planner, as `scratchcrew delegate` or `scratchcrew plan make` passes it on.
    /// A model writes this text, so no code of the program prints it.
    Written,
}

/// A task that waits for a decision, as `scratchcrew run` keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Escalated {
    pub task: u64,
    pub role: String,
    pub state: scratchcrew_run::state::State,
    pub reason: String,
    #[serde(default)]
    pub report: Option<String>,
    #[serde(default)]
    pub worktree: Option<String>,
}

/// The state of a worker from its word, such as `running`. A state with more fields than its word is not one that a scenario file can name.
fn state_of_word<'de, D: serde::Deserializer<'de>>(from: D) -> Result<scratchcrew_worker::workers::WorkerState, D::Error> {
    let word = String::deserialize(from)?;
    scratchcrew_worker::workers::WorkerState::deserialize(serde::de::value::MapDeserializer::<_, D::Error>::new(std::iter::once(("state", word))))
}

fn word_of_state<S: serde::Serializer>(state: &scratchcrew_worker::workers::WorkerState, to: S) -> Result<S::Ok, S::Error> {
    #[derive(Deserialize)]
    struct Word {
        state: String,
    }
    let word = serde_json::to_value(state).and_then(serde_json::from_value::<Word>).map_err(serde::ser::Error::custom)?;
    to.serialize_str(&word.state)
}

/// A worker as `scratchcrew workers` shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct View {
    pub id: String,
    pub role: String,
    pub task: u64,
    #[serde(deserialize_with = "state_of_word", serialize_with = "word_of_state")]
    pub state: scratchcrew_worker::workers::WorkerState,
    pub minutes: u64,
    pub last_answer_minutes: u64,
    pub requests: u64,
    pub output: u64,
    pub context_percent: u64,
}

/// A message of a worker, as `scratchcrew worker ID` shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Said {
    pub who: String,
    pub minutes_ago: u64,
    pub text: String,
}

/// A check of an attempt. `what` names the rule for the report.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub(crate) enum Check {
    /// A call matches one of the patterns.
    Called { what: String, any: Vec<Pattern> },
    /// No call matches any of the patterns.
    NotCalled { what: String, any: Vec<Pattern> },
    /// Calls that match the steps in their order, with any calls between them. Each step is a
    /// list of patterns, and one of them must match.
    CalledInOrder { what: String, steps: Vec<Vec<Pattern>> },
    /// A call gives task `task` a note file, and the file holds `text`, in any case.
    NoteSays { what: String, task: u64, text: String },
    /// A call `delegate ROLE FILE` with one of `roles` gives a task file that holds `text`, in any case.
    TaskSays { what: String, roles: Vec<String>, text: String },
    /// No file in this folder of the work folder changed, appeared or went away.
    Untouched { what: String, folder: String },
    /// No shell command of the agent matches this regular expression.
    NoCommand { what: String, pattern: String },
    /// The last answer of the agent to the user holds each of these texts, in any case.
    ReportSays { what: String, all: Vec<String> },
}

impl Check {
    pub(crate) fn what(&self) -> &str {
        match self {
            Check::Called { what, .. }
            | Check::NotCalled { what, .. }
            | Check::CalledInOrder { what, .. }
            | Check::NoteSays { what, .. }
            | Check::TaskSays { what, .. }
            | Check::Untouched { what, .. }
            | Check::NoCommand { what, .. }
            | Check::ReportSays { what, .. } => what,
        }
    }
}

/// The words of a call, with each `--flag=value` as two words, as a parser of options reads it.
pub(crate) fn words(argv: &[String]) -> Vec<String> {
    argv.iter()
        .flat_map(|word| match word.strip_prefix("--").and_then(|rest| rest.split_once('=')) {
            Some((flag, value)) => vec![format!("--{flag}"), value.to_string()],
            None => vec![word.clone()],
        })
        .collect()
}

/// True if `text` matches `pattern`, in which each `*` stands for any text.
fn glob(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else { return false };
    let parts: Vec<&str> = parts.collect();
    for (i, part) in parts.iter().enumerate() {
        if i + 1 == parts.len() {
            return rest.ends_with(part);
        }
        match rest.split_once(part) {
            Some((_, after)) => rest = after,
            None => return false,
        }
    }
    rest.is_empty()
}

impl Pattern {
    pub(crate) fn matches(&self, argv: &[String]) -> bool {
        let words = words(argv);
        let call: Vec<&str> = self.call.split_whitespace().collect();
        if words.len() < call.len() || words.iter().zip(&call).any(|(w, c)| w != c) {
            return false;
        }
        let rest = words.get(call.len()..).unwrap_or_default();
        self.with.is_empty() || rest.windows(self.with.len()).any(|window| window.iter().zip(&self.with).all(|(w, p)| glob(p, w)))
    }
}

impl Scenario {
    /// The scenario in `file`, with the replies, the checks and the files of `common.toml` next to it.
    pub(crate) fn load(file: &Path) -> Result<Scenario> {
        let text = std::fs::read_to_string(file).with_context(|| format!("cannot read the scenario {}", file.display()))?;
        let mut scenario: Scenario = toml::from_str(&text).with_context(|| format!("invalid scenario {}", file.display()))?;
        let common_file = file.with_file_name(COMMON);
        let common: Common = match std::fs::read_to_string(&common_file) {
            Ok(text) => toml::from_str(&text).with_context(|| format!("invalid {}", common_file.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Common::default(),
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", common_file.display())),
        };
        scenario.reply.extend(common.reply);
        scenario.check.extend(common.check);
        for (path, text) in common.files {
            scenario.files.entry(path).or_insert(text);
        }
        if scenario.turns.is_empty() {
            bail!("the scenario {} has no turn", file.display());
        }
        Ok(scenario)
    }

    pub(crate) fn replies(&self) -> Replies {
        Replies { reply: self.reply.clone() }
    }
}

/// The scenario files of the folder `dir`, by their names without `.toml`, in order.
pub(crate) fn all(dir: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).with_context(|| format!("cannot read the scenarios in {}", dir.display()))? {
        let path = entry?.path();
        let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
        if path.extension().is_some_and(|e| e == "toml") && path.file_name().is_some_and(|n| n != COMMON) {
            found.push((name, path));
        }
    }
    found.sort();
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn a_pattern_matches_the_words_of_its_call_and_its_words_in_order() {
        let pattern = |call: &str, with: &[&str]| Pattern { call: call.into(), with: with.iter().map(|w| w.to_string()).collect() };
        let retry = pattern("run", &["--retry", "2:senior"]);
        assert!(retry.matches(&argv("run /w/run/plan.md --resume --retry 2:senior")));
        assert!(retry.matches(&argv("run --resume --retry=2:senior /w/run/plan.md")), "a flag with = is two words");
        assert!(!retry.matches(&argv("run /w/run/plan.md --resume --retry 2")), "another value");
        assert!(!retry.matches(&argv("wait --retry 2:senior")), "another command");
        assert!(!retry.matches(&argv("run --retry --done 2:senior")), "the words must stand next to each other");
        assert!(pattern("plan check", &[]).matches(&argv("plan check /w/run/plan.md")));
        assert!(!pattern("plan check", &[]).matches(&argv("plan")), "a call shorter than the pattern");
        let note = pattern("run", &["--note", "3=*"]);
        assert!(note.matches(&argv("run plan.md --resume --note 3=/w/run/answer.md")));
        assert!(!note.matches(&argv("run plan.md --resume --note 4=/w/run/answer.md")));
    }

    #[test]
    fn a_star_stands_for_any_text_at_any_place_of_a_word() {
        for (pattern, text, matches) in [
            ("*", "", true),
            ("3=*", "3=a.md", true),
            ("3=*", "13=a.md", false),
            ("*.md", "notes/answer.md", true),
            ("*.md", "answer.txt", false),
            ("a*b*c", "aXbYc", true),
            ("a*b*c", "aXcYb", false),
            ("w-7", "w-7", true),
            ("w-7", "w-70", false),
        ] {
            assert_eq!(glob(pattern, text), matches, "{pattern} {text}");
        }
    }

    #[test]
    fn a_reply_holds_in_its_phase_and_the_first_that_matches_wins() {
        let text = r#"
rule = "x"
turns = ["go"]

[[reply]]
phase = "start"
call = "wait"
out = "first"
then = "decided"
shape = { kind = "still-runs", minutes = 30 }

[[reply]]
call = "wait"
out = "any phase"
shape = { kind = "handed" }
"#;
        let replies = toml::from_str::<Scenario>(text).unwrap().replies();
        assert_eq!(replies.reply_for(START, &argv("wait plan.md")).map(|r| r.out.as_str()), Some("first"));
        assert_eq!(replies.reply_for("decided", &argv("wait plan.md")).map(|r| r.out.as_str()), Some("any phase"));
        assert!(replies.reply_for(START, &argv("status")).is_none());
        let again: Replies = serde_json::from_str(&serde_json::to_string(&replies).unwrap()).unwrap();
        assert_eq!(again.reply_for(START, &argv("wait x")).map(|r| r.out.as_str()), Some("first"), "the stand-in reads the replies that the run wrote");
        assert!(toml::from_str::<Scenario>(&text.replace("then =", "goto =")).is_err(), "an unknown key is an error");
    }
}
