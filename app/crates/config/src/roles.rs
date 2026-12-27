//! The roles and the model settings of each one.

use std::collections::BTreeMap;

use anyhow::{Result, bail};
use serde::Deserialize;

use crate::config::Config;

/// The roles that scratchcrew knows without a table in `scratchcrew.toml`, each with an entry in `worker/prompts/roles.toml`.
pub const BUILT_IN: [&str; 12] =
    ["planner", "senior", "coder", "frontend", "researcher", "code-researcher", "scout", "reviewer", "plan-reviewer", "reviewer-alternative", "task-reviewer", "final-reviewer"];

/// The role of the second reviewer of a plan, which the setting `second_reviewer` of `[plan]`
/// turns on.
pub const SECOND_REVIEWER: &str = "reviewer-alternative";

/// The role that reviews the change of one task, and the one that reviews the whole product at the
/// end. The settings `task_reviews` and `final_review` of `[review]` turn them off.
pub const TASK_REVIEWER: &str = "task-reviewer";
pub const FINAL_REVIEWER: &str = "final-reviewer";

/// The context window of a role without the setting. crewhand takes the same size for a model without one.
const DEFAULT_CONTEXT_WINDOW: u32 = 131_072;
const DEFAULT_MAX_HELPERS: u32 = 8;

/// One `[roles.NAME]` table of `scratchcrew.toml`. Every entry is optional.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoleSettings {
    pub model: Option<String>,
    pub context_window: Option<u32>,
    pub max_tokens: Option<u32>,
    /// Reasoning effort to send, such as "high". Needs `efforts`.
    pub effort: Option<String>,
    /// Effort names of the harness, mapped to the words that the model knows.
    pub efforts: BTreeMap<String, String>,
    pub stand_ins: Option<Vec<String>>,
    /// Roles of the helpers that a planner, a senior or a reviewer can start. The first one is the
    /// usual one, and only it is announced to a scheduler.
    pub helper_roles: Option<Vec<String>>,
    pub max_helpers: Option<u32>,
    /// The planned time of one task of a worker of this role. At this time a note tells the
    /// worker the time, with no request to hurry. It does not stop the worker.
    pub time_limit_minutes: Option<u32>,
    /// If set, scratchcrew stops a worker of this role after this time. Its session stays, so
    /// that the orchestrator can continue it. Without it, only the orchestrator stops a worker.
    pub hard_limit_minutes: Option<u32>,
    /// How many workers of this role `scratchcrew run` starts at the same time.
    pub parallel: Option<u32>,
    /// The model server of the role, a table of `[endpoints]`. Without it, the one of `[llm]`.
    pub endpoint: Option<String>,
    /// Whether the reasoning of earlier answers goes back to the model. Without it, the default of
    /// the harness.
    pub reasoning_history: Option<ReasoningHistory>,
    /// The field that the reasoning of earlier answers goes back in, such as `reasoning_content`,
    /// or a list of fields. Without it, the field that the server used.
    pub reasoning_field: Option<ReasoningFields>,
    /// The request field of `max_tokens`. Without it, the field of the harness.
    pub max_tokens_field: Option<MaxTokensField>,
    /// At the end of a turn, a worker of this role compacts a history of more tokens, while the server
    /// still holds its prompt cache. Only a worker whose session goes on after a pause does it.
    pub compact_at_end_tokens: Option<u32>,
    /// The role that takes over a task that a worker of this role cannot finish: a role that a
    /// plan can name. An empty text or another word means none. Without it, the coder and the
    /// frontend worker hand over to the senior.
    pub hand_over_to: Option<String>,
}

/// The role that takes over a task of `role` that its workers cannot finish: by a request of the
/// worker, or when its reviews leave a must fix. None: such a task goes to the orchestrator.
pub fn hand_over_to(config: &Config, role: &str) -> Option<String> {
    let usual = matches!(role, "coder" | "frontend").then(|| "senior".to_string());
    let set = config.roles.get(role).and_then(|r| r.hand_over_to.clone());
    set.or(usual).filter(|to| to != role && scratchcrew_plan::plan::ROLES.contains(&to.as_str()))
}

/// The table of the settings file that names a model server, as a person writes it: the endpoint
/// that a role names, or `[llm]`.
pub fn server_table(endpoint: Option<&str>) -> String {
    match endpoint {
        Some(name) => format!("[endpoints.{name}]"),
        None => "[llm]".to_string(),
    }
}

/// Whether the history of a request holds the reasoning of the earlier answers, with the words of crewhand.
pub use crewhand_protocol::config::ReasoningHistory;
/// One field or a list of fields for the reasoning, and the field of the output limit, with the
/// words of crewhand.
pub use crewhand_protocol::config::{MaxTokensField, ReasoningFields};

#[derive(Debug, Clone, PartialEq)]
pub struct Role {
    pub name: String,
    pub model: String,
    pub context_window: u32,
    /// Longest answer. Without it, the harness uses its own limit.
    pub max_tokens: Option<u32>,
    pub effort: Option<String>,
    pub efforts: BTreeMap<String, String>,
    pub stand_ins: Vec<String>,
    /// Helper roles, and how many helpers can be alive. Only a planner, a senior and the reviewers have them, and
    /// None means no helper can start.
    pub helpers: Option<(Vec<String>, u32)>,
    pub time_limit_minutes: Option<u32>,
    pub hard_limit_minutes: Option<u32>,
    pub parallel: Option<u32>,
    pub endpoint: Option<String>,
    pub reasoning_history: Option<ReasoningHistory>,
    pub reasoning_field: Option<ReasoningFields>,
    pub max_tokens_field: Option<MaxTokensField>,
    pub compact_at_end_tokens: Option<u32>,
}

const LEVELS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];

impl Role {
    /// Use the context size that the model server really gives. The longest answer
    /// takes half of it at most, so that there is room for the question.
    pub fn serve_context(&mut self, size: u32) {
        self.context_window = size;
        self.max_tokens = self.max_tokens.map(|most| most.min(size / 2));
    }

    /// Raise the effort by one step, for a second try at a task. Without a set effort,
    /// take the highest one that `efforts` names. False: there is no higher level.
    pub fn raise_effort(&mut self) -> bool {
        let rank = |name: &str| LEVELS.iter().position(|l| *l == name);
        let mut named = LEVELS.iter().filter(|l| self.efforts.contains_key(**l));
        let next = match &self.effort {
            Some(now) => rank(now).and_then(|now| named.find(|l| rank(l) > Some(now))),
            None => named.next_back(),
        };
        let Some(next) = next else { return false };
        self.effort = Some(next.to_string());
        true
    }

    pub fn resolve(config: &Config, name: &str) -> Result<Role> {
        if !config.roles.contains_key(name) && !BUILT_IN.contains(&name) {
            bail!("unknown role \"{name}\". Roles: {}", BUILT_IN.join(", "));
        }
        if name == SECOND_REVIEWER && !config.plan.second_reviewer {
            bail!("the role {SECOND_REVIEWER} is off: the setting second_reviewer of [plan] in scratchcrew.toml is false. The reviewer reviews plans alone");
        }
        if name == TASK_REVIEWER && !config.review.task_reviews {
            bail!("the role {TASK_REVIEWER} is off: the setting task_reviews of [review] in scratchcrew.toml is false. A task is done when its check passes");
        }
        if name == FINAL_REVIEWER && !config.review.final_review {
            bail!("the role {FINAL_REVIEWER} is off: the setting final_review of [review] in scratchcrew.toml is false. The run ends after its last iteration");
        }
        // Without its own settings, the code researcher is the researcher with more tools, and
        // the reviewers of a plan, of a task and of the product are the reviewer. The alternative reviewer
        // takes the settings of the senior, so that it runs on another model than the reviewer
        // and the planner, and its blind spots differ from theirs.
        let like = match name {
            "code-researcher" => "researcher",
            "plan-reviewer" | "task-reviewer" | "final-reviewer" => "reviewer",
            "reviewer-alternative" => "senior",
            _ => name,
        };
        let set = config.roles.get(name).or_else(|| config.roles.get(like)).cloned().unwrap_or_default();
        if let Some(server) = set.endpoint.as_ref().filter(|s| !config.endpoints.contains_key(*s)) {
            bail!("the role {name} names the endpoint \"{server}\", which scratchcrew.toml does not hold. Add a table [endpoints.{server}] or remove the setting");
        }
        let usual: &[&str] = match name {
            "planner" => &["scout", "researcher", "code-researcher"],
            "senior" | "reviewer" | "plan-reviewer" | "reviewer-alternative" | "task-reviewer" | "final-reviewer" => &["scout", "researcher", "code-researcher"],
            _ => &[],
        };
        // `helpers = false` of [worker], an empty list of helper roles or max_helpers = 0 means no
        // helpers, and so no helper tools.
        let roles = set.helper_roles.unwrap_or_else(|| usual.iter().map(|r| r.to_string()).collect());
        let most = set.max_helpers.unwrap_or(DEFAULT_MAX_HELPERS);
        let helpers = (config.worker.helpers && !usual.is_empty() && !roles.is_empty() && most > 0).then_some((roles, most));
        Ok(Role {
            name: name.into(),
            // Without a setting of the role, the model of [llm] counts. Without that, the role
            // name is the model name. A router such as LiteLLM can offer models under these names.
            model: set.model.or_else(|| config.llm.model.clone()).unwrap_or_else(|| like.into()),
            context_window: set.context_window.unwrap_or(DEFAULT_CONTEXT_WINDOW),
            max_tokens: set.max_tokens,
            effort: set.effort,
            efforts: set.efforts,
            stand_ins: set.stand_ins.unwrap_or_default(),
            helpers,
            time_limit_minutes: set.time_limit_minutes,
            hard_limit_minutes: set.hard_limit_minutes,
            parallel: set.parallel,
            endpoint: set.endpoint,
            reasoning_history: set.reasoning_history,
            reasoning_field: set.reasoning_field,
            max_tokens_field: set.max_tokens_field,
            compact_at_end_tokens: set.compact_at_end_tokens,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn helpers(config: &Config, name: &str) -> Option<(Vec<String>, u32)> {
        Role::resolve(config, name).unwrap().helpers
    }

    #[test]
    fn a_reviewer_of_each_kind_can_start_researchers_and_a_coder_cannot() {
        let mut config = Config::default();
        config.plan.second_reviewer = true;
        let research = Some((vec!["scout".to_string(), "researcher".to_string(), "code-researcher".to_string()], 8));
        for name in ["reviewer", "plan-reviewer", "reviewer-alternative", "task-reviewer", "final-reviewer", "senior"] {
            assert_eq!(helpers(&config, name), research, "{name}");
        }
        assert_eq!(helpers(&config, "planner").map(|h| h.0.len()), Some(3), "the planner has the scout too");
        for name in ["coder", "frontend", "researcher", "code-researcher", "scout"] {
            assert_eq!(helpers(&config, name), None, "{name}");
        }
    }

    #[test]
    fn the_alternative_reviewer_runs_on_the_model_of_the_senior_unless_it_has_its_own() {
        let mut config = Config::default();
        config.plan.second_reviewer = true;
        config.roles.entry("reviewer".into()).or_default().model = Some("model-a".into());
        config.roles.entry("senior".into()).or_default().model = Some("model-b".into());
        let model = |config: &Config, name: &str| Role::resolve(config, name).unwrap().model;
        assert_eq!(model(&config, "reviewer-alternative"), "model-b", "another model than the reviewer");
        assert_eq!(model(&config, "task-reviewer"), "model-a", "the other reviewers stay with the reviewer");
        assert_eq!(model(&config, "plan-reviewer"), "model-a");
        config.roles.entry("reviewer-alternative".into()).or_default().model = Some("model-c".into());
        assert_eq!(model(&config, "reviewer-alternative"), "model-c");
        let mut bare = Config::default();
        bare.plan.second_reviewer = true;
        assert_eq!(model(&bare, "reviewer-alternative"), "senior", "without any setting, the name of the senior");
    }

    #[test]
    fn a_task_reviewer_and_a_final_reviewer_are_refused_while_their_reviews_are_off() {
        let mut config = Config::default();
        assert!(Role::resolve(&config, TASK_REVIEWER).is_ok() && Role::resolve(&config, FINAL_REVIEWER).is_ok(), "both reviews are on by default");
        config.review.task_reviews = false;
        let error = Role::resolve(&config, TASK_REVIEWER).unwrap_err().to_string();
        assert!(error.contains("task_reviews of [review]"), "{error}");
        assert!(Role::resolve(&config, FINAL_REVIEWER).is_ok(), "the final review stays on");
        config.review.final_review = false;
        let error = Role::resolve(&config, FINAL_REVIEWER).unwrap_err().to_string();
        assert!(error.contains("final_review of [review]"), "{error}");
        assert!(Role::resolve(&config, "reviewer").is_ok(), "the review of an iteration stays");
    }

    #[test]
    fn the_second_reviewer_is_refused_while_its_setting_is_off() {
        let mut config = Config::default();
        let error = Role::resolve(&config, SECOND_REVIEWER).unwrap_err().to_string();
        assert!(error.contains("second_reviewer of [plan]"), "{error}");
        config.roles.entry(SECOND_REVIEWER.into()).or_default().model = Some("m".into());
        assert!(Role::resolve(&config, SECOND_REVIEWER).is_err(), "a table of the role does not turn it on");
        config.plan.second_reviewer = true;
        assert!(Role::resolve(&config, SECOND_REVIEWER).is_ok());
        assert!(Role::resolve(&Config::default(), "reviewer").is_ok(), "the reviewer is always there");
    }

    #[test]
    fn the_settings_of_a_reviewer_take_its_helpers_away() {
        let mut config = Config::default();
        config.roles.entry("task-reviewer".into()).or_default().helper_roles = Some(vec![]);
        config.roles.entry("final-reviewer".into()).or_default().max_helpers = Some(0);
        assert_eq!(helpers(&config, "task-reviewer"), None);
        assert_eq!(helpers(&config, "final-reviewer"), None);
        assert!(helpers(&config, "reviewer").is_some());
    }

    #[test]
    fn one_setting_takes_the_helpers_away_from_every_role() {
        let mut config = Config::default();
        config.roles.entry("senior".into()).or_default().helper_roles = Some(vec!["scout".into()]);
        for role in ["planner", "senior", "reviewer", "task-reviewer"] {
            assert!(helpers(&config, role).is_some(), "{role} has helpers by default");
        }
        config.worker.helpers = false;
        for role in ["planner", "senior", "reviewer", "plan-reviewer", "task-reviewer", "final-reviewer", "coder"] {
            assert_eq!(helpers(&config, role), None, "{role}");
        }
    }

    #[test]
    fn a_coder_and_a_frontend_worker_hand_over_to_the_senior_unless_the_setting_says_otherwise() {
        let mut config = Config::default();
        assert_eq!(hand_over_to(&config, "coder").as_deref(), Some("senior"));
        assert_eq!(hand_over_to(&config, "frontend").as_deref(), Some("senior"));
        for role in ["senior", "planner", "task-reviewer", "researcher"] {
            assert_eq!(hand_over_to(&config, role), None, "{role}");
        }
        config.roles.entry("coder".into()).or_default().hand_over_to = Some(String::new());
        assert_eq!(hand_over_to(&config, "coder"), None, "an empty text turns it off");
        config.roles.entry("frontend".into()).or_default().hand_over_to = Some("coder".into());
        assert_eq!(hand_over_to(&config, "frontend").as_deref(), Some("coder"));
        config.roles.entry("senior".into()).or_default().hand_over_to = Some("senior".into());
        assert_eq!(hand_over_to(&config, "senior"), None, "a role does not hand over to itself");
        for no_worker_of_a_plan in ["reviewer", "planner", "seniour"] {
            config.roles.entry("coder".into()).or_default().hand_over_to = Some(no_worker_of_a_plan.into());
            assert_eq!(hand_over_to(&config, "coder"), None, "{no_worker_of_a_plan} cannot do a task of a plan");
        }
    }

    fn shipped() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker")
    }

    #[test]
    fn only_the_roles_that_change_code_write_files() {
        for role in BUILT_IN {
            let writes = matches!(role, "senior" | "coder" | "frontend");
            assert_eq!(scratchcrew_base::prompts::load(&shipped(), role).unwrap().files == scratchcrew_base::prompts::Files::Write, writes, "{role}");
        }
    }

    #[test]
    fn every_role_has_a_prompt() {
        for role in BUILT_IN {
            let persona = scratchcrew_base::prompts::load(&shipped(), role).unwrap();
            assert!(persona.text.starts_with("You are a"), "{role}: {}", persona.text.chars().take(40).collect::<String>());
            assert!(persona.text.contains("Status: done"), "{role} lacks the report rules");
            assert!(!persona.text.contains("<!--"), "{role} has a comment left");
        }
    }

    /// The run acts on the status of these roles, so they read what each status leads to.
    #[test]
    fn each_role_that_changes_code_and_no_other_reads_what_a_status_leads_to() {
        for role in BUILT_IN {
            let persona = scratchcrew_base::prompts::load(&shipped(), role).unwrap();
            let writes = persona.files == scratchcrew_base::prompts::Files::Write;
            for rule in [
                "`Status: partial`: work is left that your ticket allows",
                "`Status: blocked`: you did all that your ticket allows",
                "Report `blocked`, not `partial`",
                "ask the planner before you report `blocked`",
            ] {
                assert_eq!(persona.text.contains(rule), writes, "{role}: {rule}");
            }
        }
    }

    /// A small model loses the rule in a long sentence, and a reader of a change does too. The test
    /// reads each prompt as its role gets it.
    #[test]
    fn no_prompt_has_an_overlong_sentence_or_the_review_of_another_role() {
        let orchestrate = std::fs::read_to_string(shipped().join("../skills/orchestrate/SKILL.md")).unwrap();
        let roles = BUILT_IN.map(|role| (role, scratchcrew_base::prompts::load(&shipped(), role).unwrap().text));
        for (role, text) in roles.iter().chain([&("orchestrator", orchestrate)]) {
            let mut fences = scratchcrew_base::code_marks::Fences::default();
            for line in text.lines() {
                let code = fences.takes(line);
                let words = line.split_whitespace().count();
                assert!(code || words <= 100, "{role}: a paragraph of {words} words: {line}");
                let sentences = line.replace(". ", ".\n").replace(": ", ":\n").replace("? ", "?\n");
                for sentence in sentences.lines().filter(|_| !code) {
                    let words = sentence.split_whitespace().count();
                    assert!(words <= 40, "{role}: a sentence of {words} words: {sentence}");
                }
            }
            assert!(text.matches("## This review").count() <= 1, "{role} gets the instructions of two kinds of review");
        }
    }
}
