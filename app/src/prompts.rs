//! The system prompt and the skills of each role, from the files in `worker/prompts` and `worker/skills`.
//!
//! `worker/prompts/roles.toml` lists the files of each role.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Recipe {
    prompt: Vec<String>,
    #[serde(default)]
    skills: Vec<String>,
    #[serde(default)]
    code: Code,
    #[serde(default)]
    files: Files,
    helper_use: Option<String>,
}

/// What the file tools of a role may do. A role that the file does not name only reads, so a new
/// role changes no file until it says so.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Files {
    #[default]
    Read,
    Write,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Code {
    #[default]
    Full,
    /// The tools that find and read code, without those that list graphs or query their structure.
    Basic,
    /// A few short lookup tools of `scratchcrew`, for a model with little room.
    Short,
    None,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Persona {
    pub role: String,
    pub text: String,
    pub skills: Vec<String>,
    pub code: Code,
    pub files: Files,
    pub helper_use: Option<String>,
}

/// Remove HTML comments. They are notes for the people who edit the files.
fn strip_comments(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        match rest[start..].find("-->") {
            Some(end) => rest = &rest[start + end + 3..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

fn strip_front_matter(text: &str) -> &str {
    let Some(body) = text.strip_prefix("---\n") else { return text };
    match body.find("\n---\n") {
        Some(end) => &body[end + 5..],
        None => text,
    }
}

fn skill_file(worker_dir: &Path, name: &str) -> PathBuf {
    worker_dir.join("skills").join(name).join("SKILL.md")
}

fn read(path: &Path) -> Result<String> {
    fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))
}

pub fn load(worker_dir: &Path, role: &str) -> Result<Persona> {
    let manifest = worker_dir.join("prompts").join("roles.toml");
    let recipes: BTreeMap<String, Recipe> = toml::from_str(&read(&manifest)?).with_context(|| format!("invalid {}", manifest.display()))?;
    let Some(recipe) = recipes.get(role) else {
        bail!("{} has no entry for the role \"{role}\"", manifest.display());
    };
    let mut parts = Vec::new();
    for part in &recipe.prompt {
        let text = match part.strip_prefix("skill:") {
            Some(name) => strip_front_matter(&read(&skill_file(worker_dir, name))?).to_string(),
            None => read(&worker_dir.join("prompts").join(part))?,
        };
        let text = strip_comments(&text);
        let text = text.trim();
        if !text.is_empty() {
            parts.push(text.to_string());
        }
    }
    for name in &recipe.skills {
        let path = skill_file(worker_dir, name);
        if !path.is_file() {
            bail!("the role \"{role}\" names the skill \"{name}\", but {} does not exist", path.display());
        }
    }
    Ok(Persona { role: role.to_string(), text: parts.join("\n\n"), skills: recipe.skills.clone(), code: recipe.code, files: recipe.files, helper_use: recipe.helper_use.clone() })
}

/// Fill `dir` with links to the skills in `show`, and with stubs that hide the skills in `hide`.
/// A stub has the name of a skill and cannot be loaded, so it covers a skill of the same name
/// that the harness offers to everyone.
pub fn skill_folder(worker_dir: &Path, dir: &Path, show: &[String], hide: &[String]) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let source = fs::canonicalize(worker_dir.join("skills")).context("cannot find the skills folder")?;
    for name in show {
        let link = dir.join(name);
        std::os::unix::fs::symlink(source.join(name), &link).with_context(|| format!("cannot create {}", link.display()))?;
    }
    for name in hide {
        let stub = dir.join(name);
        fs::create_dir_all(&stub)?;
        fs::write(stub.join("SKILL.md"), format!("---\nname: {name}\ndescription: Not for this agent.\ndisable-model-invocation: true\nuser-invocable: false\n---\n"))?;
    }
    Ok(())
}

pub fn parts(template: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut rest = template;
    while let Some(at) = rest.find("<!-- part ") {
        let after = &rest[at + "<!-- part ".len()..];
        let Some(close) = after.find("-->") else { break };
        let name = after[..close].trim();
        let body_start = &after[close + 3..];
        let end = body_start.find("<!-- part ").unwrap_or(body_start.len());
        out.push((name, &body_start[..end]));
        rest = &body_start[end..];
    }
    out
}

/// Put each value at its `{NAME}` in the template, once. A value is never searched again, so a
/// task that holds `{REPORT}` stays as it is.
pub fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}').map(|close| (&after[..close], close)).and_then(|(name, close)| values.iter().find(|(n, _)| *n == name).map(|(_, v)| (v, close))) {
            Some((value, close)) => {
                out.push_str(value);
                rest = &after[close + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

pub struct Parts {
    parts: Vec<(String, String)>,
}

impl Parts {
    pub fn load(worker_dir: &Path, name: &str) -> Result<Parts> {
        let file = worker_dir.join("prompts").join(name);
        let text = std::fs::read_to_string(&file).with_context(|| format!("cannot read {}", file.display()))?;
        Ok(Parts { parts: parts(&text).into_iter().map(|(n, b)| (n.to_string(), b.trim().to_string())).collect() })
    }

    pub fn get(&self, name: &str, values: &[(&str, &str)]) -> String {
        let body = self.parts.iter().find(|(n, _)| n == name).map_or("", |(_, b)| b.as_str());
        fill(body, values).trim().to_string()
    }
}

/// The part `name` of `worker/prompts/notes.md`, with `text` at its `{TEXT}`.
pub fn note(worker_dir: &Path, name: &str, text: &str) -> Result<String> {
    let file = worker_dir.join("prompts/notes.md");
    let notes = std::fs::read_to_string(&file).with_context(|| format!("cannot read {}", file.display()))?;
    let (_, body) = parts(&notes).into_iter().find(|(n, _)| *n == name).with_context(|| format!("no note {name} in {}", file.display()))?;
    Ok(fill(body, &[("TEXT", text.trim())]).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_note_comes_from_the_notes_file_with_its_value() {
        let worker_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../worker");
        assert!(note(&worker_dir, "tool-as-text", "web_search").unwrap().contains("There is no tool named `web_search`."));
        let fix = note(&worker_dir, "review-fix", "must fix: x {TEXT}").unwrap();
        assert!(fix.ends_with("Status line.\n\nmust fix: x {TEXT}"), "{fix}");
        assert!(!note(&worker_dir, "report-gate", "").unwrap().contains("<!--"));
        assert!(note(&worker_dir, "no-such-note", "").is_err());
    }

    fn shipped() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../worker")
    }

    #[test]
    fn only_the_roles_that_change_code_write_files() {
        for role in crate::roles::BUILT_IN {
            let writes = matches!(role, "senior" | "coder" | "frontend");
            assert_eq!(load(&shipped(), role).unwrap().files == Files::Write, writes, "{role}");
        }
    }

    #[test]
    fn every_role_has_a_prompt() {
        for role in crate::roles::BUILT_IN {
            let persona = load(&shipped(), role).unwrap();
            assert!(persona.text.starts_with("You are a"), "{role}: {}", &persona.text[..40]);
            assert!(persona.text.contains("Status: done"), "{role} lacks the report rules");
            assert!(!persona.text.contains("<!--"), "{role} has a comment left");
        }
    }

    #[test]
    fn code_tools_of_the_shipped_roles() {
        let code = |role: &str| load(&shipped(), role).unwrap().code;
        assert_eq!(code("scout"), Code::Short);
        assert_eq!(code("researcher"), Code::Full);
        assert_eq!(code("code-researcher"), Code::Full);
        assert_eq!(code("coder"), Code::Basic);
        assert!(load(&shipped(), "researcher").unwrap().text.contains("## Code index"));
        assert!(load(&shipped(), "code-researcher").unwrap().text.contains("## Code index"));
        for role in ["scout", "researcher", "code-researcher"] {
            assert!(load(&shipped(), role).unwrap().helper_use.is_some(), "{role}");
        }
    }

    #[test]
    fn main_jobs_are_inline() {
        let reviewer = load(&shipped(), "reviewer").unwrap();
        assert!(reviewer.text.contains("# Reviewing a change"));
        assert!(!reviewer.text.contains("name: reviewing-changes"));
        assert!(reviewer.skills.is_empty());
        let task = load(&shipped(), "task-reviewer").unwrap();
        assert!(task.text.contains("# Reviewing a change") && !task.text.contains("## This review"), "the task of a task reviewer says what it checks");
        let last = load(&shipped(), "final-reviewer").unwrap();
        assert!(last.text.contains("# Reviewing a change") && last.text.contains("## This review: the final review") && last.text.contains("## Run the product"));
        assert!(reviewer.text.contains("## This review: the merged work of an iteration"));
        for name in ["plan-reviewer", "reviewer-alternative"] {
            assert!(load(&shipped(), name).unwrap().text.contains("## This review: a plan"), "{name}");
        }
    }

    #[test]
    fn a_plan_reviewer_reads_and_asks_for_a_fact_while_the_reviewers_of_code_run_the_code() {
        const RULE: &str = "You review by reading and reasoning";
        for name in ["plan-reviewer", "reviewer-alternative"] {
            let text = load(&shipped(), name).unwrap().text;
            assert!(text.contains(RULE) && text.contains("ask for a row in `## Facts to prove`"), "{name}");
        }
        for name in ["task-reviewer", "reviewer", "final-reviewer"] {
            assert!(!load(&shipped(), name).unwrap().text.contains(RULE), "{name} runs the change that it reviews");
        }
    }

    /// A small model loses the rule in a long sentence, and a reader of a change does too. The test
    /// reads each prompt as its role gets it.
    #[test]
    fn no_prompt_has_an_overlong_sentence_or_the_review_of_another_role() {
        let orchestrate = fs::read_to_string(shipped().join("../skills/orchestrate/SKILL.md")).unwrap();
        let roles = crate::roles::BUILT_IN.map(|role| (role, load(&shipped(), role).unwrap().text));
        for (role, text) in roles.iter().chain([&("orchestrator", orchestrate)]) {
            let mut code = false;
            for line in text.lines() {
                code ^= line.trim_start().starts_with("```");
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

    #[test]
    fn an_unknown_role_fails_and_braces_stay_as_written() {
        assert!(load(&shipped(), "nobody").is_err());
        let dir = std::env::temp_dir().join(format!("scratchcrew-prompts-{}", std::process::id()));
        fs::create_dir_all(dir.join("prompts")).unwrap();
        fs::write(dir.join("prompts/roles.toml"), "[x]\nprompt = [\"x.md\"]\n").unwrap();
        fs::write(dir.join("prompts/x.md"), "Hello {{name}} and {persona}").unwrap();
        let text = load(&dir, "x").unwrap().text;
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(text, "Hello {{name}} and {persona}", "crewhand puts the persona into its prompt as it is");
    }

    #[test]
    fn skill_folder_links_and_hides() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-skills-{}", std::process::id()));
        skill_folder(&shipped(), &dir, &["debugging".into()], &["planning".into()]).unwrap();
        let linked = fs::read_to_string(dir.join("debugging/SKILL.md")).unwrap();
        let stub = fs::read_to_string(dir.join("planning/SKILL.md")).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert!(linked.contains("name: debugging"));
        assert!(stub.contains("disable-model-invocation: true"));
    }

    #[test]
    fn comments_and_front_matter_go() {
        assert_eq!(strip_comments("a<!-- x\ny -->b<!-- z -->c"), "abc");
        assert_eq!(strip_comments("a<!-- open"), "a");
        assert_eq!(strip_front_matter("---\nname: x\n---\nbody\n"), "body\n");
        assert_eq!(strip_front_matter("no front matter"), "no front matter");
    }
}
