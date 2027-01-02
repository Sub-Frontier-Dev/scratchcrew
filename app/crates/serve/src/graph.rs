//! Scoping, filtering, and refusal formatting for code graph tool calls of `scratchcrew serve`.
//! Owns `GRAPH_TOOLS`, `LISTED_BYTES`, and the project-membership rule for callers.
//! Users: `App` and `Handler` in `lib.rs`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rmcp::model::JsonObject;
use serde_json::{Value, json};

use crate::Texts;
use scratchcrew_base::scope::Caller;
use scratchcrew_index::index;

/// The tools of the graph program that a worker with the full code tools gets through scratchcrew. They
/// only read graphs. The ones that read a folder of the computer, such as `detect_changes`, stay
/// out, because scratchcrew runs them outside the sandbox of the worker.
pub(super) const GRAPH_TOOLS: [&str; 9] =
    ["search_graph", "query_graph", "trace_path", "get_code_snippet", "get_graph_schema", "get_architecture", "search_code", "list_projects", "index_status"];

/// The most bytes of the names of projects in a refusal. A task with many work trees and
/// libraries has a list of many kilobytes, and the harness would cut a refusal that long.
const LISTED_BYTES: usize = 1500;

pub(super) fn failed_text(worker_dir: &Path, caller: &Caller, error: anyhow::Error) -> String {
    let refused = error.chain().any(|e| e.downcast_ref::<index::memory::Refused>().is_some());
    let building = error.chain().find_map(|e| e.downcast_ref::<index::takeover::Building>());
    if let (Some(building), Caller::Repo(_)) = (building, caller) {
        return scratchcrew_base::prompts::note(worker_dir, "graph-building", &building.folder.display().to_string()).unwrap_or_else(|e| format!("{e:#}"));
    }
    if !refused || matches!(caller, Caller::Owner) {
        return format!("{error:#}");
    }
    tracing::warn!("{error:#}");
    scratchcrew_base::prompts::note(worker_dir, "index-refused", "").unwrap_or_else(|e| format!("{e:#}"))
}

/// The error of code_libraries or code_index for a repo that is no folder of a git repository. A
/// worker that names a project of the code graph there, or the folder of one, wants to search that
/// project, so it gets the tools that take it. `error` says what failed, or is empty for a repo that
/// is missing or no full path.
pub(super) fn repo_error(error: &str, repo: Option<&Path>, allowed: &BTreeSet<String>, note: impl Fn(&str, &str) -> String) -> String {
    match repo.and_then(Path::file_name).and_then(|name| name.to_str()).filter(|name| allowed.contains(*name)) {
        Some(project) => note("code-repo-project", project),
        None if error.is_empty() => note("code-repo", ""),
        None => format!("{error}. {}", note("code-repo", "")),
    }
}

/// The answer of scratchcrew in place of the graph program, or None if the call may run: a worker gets
/// the list of its own projects, and a call must name one of them. `note` gives a part of the notes.
pub(super) fn graph_rule(name: &str, arguments: &JsonObject, allowed: &BTreeSet<String>, note: impl Fn(&str, &str) -> String) -> Option<Result<String, String>> {
    if name == "list_projects" {
        return Some(Ok(note("graph-projects", &listed(allowed))));
    }
    let project = arguments.get("project").and_then(Value::as_str).unwrap_or_default();
    if project.is_empty() {
        return Some(Err(format!("{} {}", note("graph-no-project", ""), nearest(allowed, "", &note))));
    }
    other_project(project, allowed, note).map(Err)
}

/// The refusal of a project that is not one of the task, for the graph tools and the short lookup
/// tools alike. None for a project of the task.
pub(super) fn other_project(project: &str, allowed: &BTreeSet<String>, note: impl Fn(&str, &str) -> String) -> Option<String> {
    (!allowed.contains(project)).then(|| format!("{} {}", note("graph-other-project", project), nearest(allowed, project, &note)))
}

/// The projects of the task for a refusal: all of them if they fit into [`LISTED_BYTES`], or else
/// those nearest to the asked project, and the number of the others. A shared word counts by how
/// rare it is among the projects, so the name of a library outweighs a host or a prefix.
fn nearest(allowed: &BTreeSet<String>, asked: &str, note: &impl Fn(&str, &str) -> String) -> String {
    let all = listed(allowed);
    if all.len() <= LISTED_BYTES {
        return note("graph-projects", &all);
    }
    let words = |name: &str| name.split(['-', '_', '/']).filter(|w| !w.is_empty()).map(str::to_string).collect::<BTreeSet<_>>();
    let asked = words(asked);
    let named: Vec<(BTreeSet<String>, &String)> = allowed.iter().map(|p| (words(p), p)).collect();
    let mut users: BTreeMap<&str, usize> = BTreeMap::new();
    for word in named.iter().flat_map(|(words, _)| words.intersection(&asked)) {
        *users.entry(word.as_str()).or_default() += 1;
    }
    let weight = |words: &BTreeSet<String>| words.intersection(&asked).filter_map(|w| users.get(w.as_str())).map(|count| 1.0 / *count as f64).sum::<f64>();
    let mut ranked: Vec<(f64, &String)> = named.iter().map(|(words, p)| (weight(words), *p)).collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut shown = Vec::new();
    let mut bytes = 0;
    for (_, project) in ranked {
        let marked = code(project);
        if bytes + marked.len() + 2 > LISTED_BYTES {
            break;
        }
        bytes += marked.len() + 2;
        shown.push(marked);
    }
    note("graph-projects-some", &format!("{}, and {}", shown.join(", "), allowed.len() - shown.len()))
}

fn listed(allowed: &BTreeSet<String>) -> String {
    if allowed.is_empty() { "none yet".to_string() } else { allowed.iter().map(|p| code(p)).collect::<Vec<_>>().join(", ") }
}

/// A project name in code marks. Names often end in a version, such as `lib-x-3.46.1.3`, and a
/// model copies the period of a sentence that ends with a bare name into the next call.
pub(super) fn code(project: &str) -> String {
    format!("`{project}`")
}

/// The answer of the graph program without its list of all projects of this computer, which it
/// gives when it does not know a project.
pub(super) fn without_other_projects(text: &str, texts: &Texts) -> String {
    if !text.contains("available_projects") {
        return text.to_string();
    }
    let (before, json) = text.split_at(text.find('{').unwrap_or(0));
    match serde_json::from_str::<Value>(json) {
        Ok(Value::Object(mut answer)) => {
            answer.remove("available_projects");
            answer.remove("count");
            format!("{before}{}", Value::Object(answer))
        }
        _ => texts.say("tool-the-graph-program-does-not", &[]),
    }
}

/// The counts in the JSON answer of a search of the graph program. The program owns the format, so
/// each field may be missing.
#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct Found {
    total: Value,
    total_results: Value,
    files: Value,
}

/// True if a search of the graph program found nothing. An agent picks the form of the answer:
/// JSON, or the text form, which has a line such as "total: 0".
pub(super) fn found_nothing(name: &str, text: &str) -> bool {
    let answer: Found = serde_json::from_str(text).unwrap_or_default();
    let zero = |count: &Value, key: &str| *count == json!(0) || text.lines().any(|line| line.trim() == format!("{key}: 0"));
    match name {
        "search_graph" => zero(&answer.total, "total"),
        "search_code" => zero(&answer.total_results, "total_results") || answer.files == json!([]),
        _ => false,
    }
}

pub(super) fn found_any(lookup: &str) -> bool {
    lookup.starts_with("Code lookup") && (lookup.contains(" definition in ") || lookup.contains(" definitions in "))
}

/// The name that a search of the graph program asked for, without the marks of a regular
/// expression, such as `Foo` in `(?i).*Foo.*`.
pub(super) fn asked_name(arguments: &JsonObject) -> Option<String> {
    let raw = ["name_pattern", "query", "pattern", "qualified_name"].iter().find_map(|k| arguments.get(*k)?.as_str())?;
    let mut text = raw.replace("(?i)", " ");
    for mark in ["\\b", "\\w", "\\s", "\\d", "\\W", "\\S", "\\D"] {
        text = text.replace(mark, " ");
    }
    let text: String = text.chars().map(|c| if "\\^$.*+?()[]{}|@#".contains(c) { ' ' } else { c }).collect();
    text.split_whitespace()
        .find(|w| w.len() >= 3 && w.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && w.chars().all(|c| c.is_alphanumeric() || "_.:".contains(c)))
        .map(str::to_string)
}

/// The work tree that a call names, if it names one, and the repository of the caller. A worker reaches
/// only its own repository.
pub(super) fn repository(caller: &Caller, repo: Option<PathBuf>, texts: &Texts) -> Result<(Option<PathBuf>, PathBuf), String> {
    let tree = match repo.filter(|r| r.is_absolute()) {
        Some(repo) => Some(index::work_tree(&repo).map_err(|e| format!("{e:#}"))?),
        None => None,
    };
    let home = match (caller, &tree) {
        (Caller::Repo(home), _) => home.clone(),
        (Caller::Owner, Some(tree)) => index::git_home(tree).map_err(|e| format!("{e:#}"))?,
        (Caller::Owner, None) => return Err(texts.say("tool-give-repo-the-full-path", &[])),
    };
    if let Some(tree) = &tree
        && index::git_home(tree).ok().as_ref() != Some(&home)
    {
        return Err(texts.say("tool-is-not-a-work-tree", &[("DISPLAY", &tree.display())]));
    }
    Ok((tree, home))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TEXTS;
    use index::memory::Refused;

    fn texts() -> Texts {
        Texts::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker"), TEXTS).unwrap()
    }

    #[test]
    fn an_empty_search_is_found_in_the_json_and_in_the_text_form_of_the_answer() {
        // The JSON forms as the graph program gives them, with fields that this check does not read.
        assert!(found_nothing("search_graph", r#"{"total":0,"results":[],"has_more":false}"#));
        assert!(!found_nothing("search_graph", r#"{"total":2,"results":[{"name":"A"},{"name":"B"}],"has_more":false}"#));
        assert!(found_nothing("search_code", r#"{"total_results":0,"files":[]}"#) && found_nothing("search_code", r#"{"files":[]}"#));
        assert!(!found_nothing("search_code", r#"{"total_results":3,"files":[{"path":"a.rs"}]}"#));
        for odd in ["[]", "\"total: 1\"", "{\"total\":\"0\"}", "no json"] {
            assert!(!found_nothing("search_graph", odd), "{odd}");
        }
        assert!(!found_nothing("get_code_snippet", r#"{"total":0}"#), "another tool has no count to read");
    }

    #[test]
    fn a_repo_that_names_a_project_of_the_code_graph_gets_the_way_to_search_it() {
        let worker_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker");
        let note = |part: &str, text: &str| scratchcrew_base::prompts::note(&worker_dir, part, text).unwrap();
        let mine: BTreeSet<String> = ["lib-maven-g.a-2.0.0".to_string(), "src-github.com-o-r-1.0".to_string(), "repo-a".to_string()].into();
        for (given, project) in [
            ("lib-maven-g.a-2.0.0", "lib-maven-g.a-2.0.0"),
            ("src-github.com-o-r-1.0", "src-github.com-o-r-1.0"),
            ("/home/a/.cache/scratchcrew/src/src-github.com-o-r-1.0", "src-github.com-o-r-1.0"),
            ("/home/a/.cache/scratchcrew/lib/lib-maven-g.a-2.0.0/", "lib-maven-g.a-2.0.0"),
        ] {
            let error = repo_error("no git repository", Some(Path::new(given)), &mine, note);
            assert!(error.contains(&format!("`{project}` is a project of the code graph")) && error.contains("mcp__web__search_graph"), "{given}: {error}");
        }
        // Another path keeps its error and learns what repo is.
        for given in [Some("relative/folder"), Some("/tmp/x"), None] {
            let error = repo_error("no git repository", given.map(Path::new), &mine, note);
            assert!(error.starts_with("no git repository. ") && error.contains("the full path of the folder of a git repository"), "{given:?}: {error}");
        }
        assert_eq!(repo_error("", None, &mine, note), note("code-repo", ""), "a missing repo gets the note alone");
    }

    #[test]
    fn a_worker_reads_only_the_graph_projects_of_its_task() {
        let worker_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker");
        let note = |part: &str, text: &str| scratchcrew_base::prompts::note(&worker_dir, part, text).unwrap();
        let mine: BTreeSet<String> = ["lib-x".to_string(), "repo-a".to_string()].into();
        let args = |v: Value| v.as_object().cloned().unwrap();
        assert_eq!(graph_rule("list_projects", &args(json!({})), &mine, note).unwrap().unwrap(), "The projects of this task are: `lib-x`, `repo-a`.");
        assert!(graph_rule("search_graph", &args(json!({"project": "repo-a"})), &mine, note).is_none());
        let other = graph_rule("search_graph", &args(json!({"project": "other"})), &mine, note).unwrap().unwrap_err();
        let refused = "The project `other` does not belong to this task. If you have the tool mcp__web__code_index, you can add a library in any version, also one that the build does not use. Give this repository as repo and the name of the library as library, such as group:artifact:version or name@version. Then use the project that it names. The projects of this task are: `lib-x`, `repo-a`.";
        assert_eq!(other, refused);
        // The short lookup tools refuse with the same text.
        assert_eq!(other_project("other", &mine, note).unwrap(), refused);
        // A name that ends in a version stays apart from the period of its sentence.
        let versioned: BTreeSet<String> = ["lib-x-3.46.1.3".to_string()].into();
        let asked = other_project("lib-y-2.0.1", &versioned, note).unwrap();
        assert!(asked.contains("`lib-y-2.0.1` does not belong") && asked.ends_with("are: `lib-x-3.46.1.3`."), "{asked}");
        assert!(other_project("lib-x", &mine, note).is_none());
        for project in [json!(null), json!(""), json!(7)] {
            let none = graph_rule("search_code", &args(json!({"project": project})), &mine, note).unwrap().unwrap_err();
            assert!(none.starts_with("Name the project in the argument project."), "{none}");
        }
        let empty = BTreeSet::new();
        assert!(graph_rule("search_graph", &args(json!({"project": "repo-a"})), &empty, note).unwrap().is_err(), "no list, no project");
    }

    #[test]
    fn a_refusal_names_the_nearest_projects_of_a_long_list_within_its_budget() {
        let worker_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker");
        let note = |part: &str, text: &str| scratchcrew_base::prompts::note(&worker_dir, part, text).unwrap();
        let args = |v: Value| v.as_object().cloned().unwrap();
        let mut many: BTreeSet<String> = (0..120).map(|n| format!("home-agent-.cache-scratchcrew-worktrees-coder-{n:06x}")).collect();
        many.extend((0..60).map(|n| format!("lib-jvm-io.example-library-{n}-1.0")));
        let near = "src-github.com-quarkusio-quarkus-3.40.2-extensions-smallrye-openapi";
        many.insert(near.to_string());
        let asked = "src-github.com-quarkusio-quarkus-4.0.2-extensions-smallrye-openapi";
        let other = other_project(asked, &many, note).unwrap();
        let none = graph_rule("search_code", &args(json!({})), &many, note).unwrap().unwrap_err();
        let unknown = other_project("zzz", &many, note).unwrap();
        for refusal in [&other, &none, &unknown] {
            assert!(refusal.len() <= 2 * LISTED_BYTES, "a refusal stays short: {} bytes", refusal.len());
            assert!(refusal.contains("more. mcp__web__code_lookup searches all of them at once."), "{refusal}");
        }
        assert!(other.contains(&format!("are: `{near}`, ")), "the nearest project comes first: {other}");
        // A rare word counts for more than the words that many projects share.
        many.extend(
            ["core", "bom", "agroal", "jackson", "panache", "quartz", "scheduler", "devservices"].map(|e| format!("src-github.com-quarkusio-quarkus-4.0.2-extensions-{e}")),
        );
        let library = "lib-maven-io.quarkus.quarkus-smallrye-openapi-3.40.2";
        many.insert(library.to_string());
        let rare = other_project("src-github.com-quarkusio-quarkus-3.40.2-extensions-smallrye-openapi-x", &many, note).unwrap();
        assert!(rare.contains(&format!("`{near}`, `{library}`, ")), "the library with the rare words comes next: {rare}");
        let all = graph_rule("list_projects", &args(json!({})), &many, note).unwrap().unwrap();
        assert!(many.iter().all(|p| all.contains(p.as_str())));
    }

    #[test]
    fn graph_answers_lose_the_projects_of_the_computer_and_empty_searches_are_found() {
        let error = r#"{"error":"project not found","available_projects":["home-x-secret","repo-a"],"count":2}"#;
        let clean = without_other_projects(error, &texts());
        assert!(!clean.contains("secret") && clean.contains("project not found"), "{clean}");
        assert_eq!(without_other_projects("total: 3", &texts()), "total: 3");
        assert!(!without_other_projects("available_projects: [home-x-secret]", &texts()).contains("secret"));
        assert!(found_nothing("search_graph", "total: 0\nresults: 0"));
        assert!(found_nothing("search_code", r#"{"files":[],"total_results":0}"#));
        assert!(!found_nothing("search_graph", "total: 3\n"));
        // The text form of codebase-memory-mcp 0.13.0.
        assert!(found_nothing("search_graph", "results: 0  (cols: qn label file lines in out)\nhint: \"No results\"\ntotal: 0\nreturned: 0\n"));
        assert!(found_nothing("search_code", "results: 0  (cols: qn label file)\ntotal_grep_matches: 0\ntotal_results: 0\n"));
        assert!(!found_nothing("search_code", "results: 3  (cols: qn)\ntotal_results: 4\nresult_offset: 0\n"));
        assert!(!found_nothing("search_graph", "results: 6\n  @0+config.Config Struct src/config.rs 20-37 31 2\ntotal: 46\n"));
        assert!(found_any("Code lookup \"X\": 29 definitions in 1 of 1 projects, the closest first."));
        assert!(found_any("Code lookup \"X\": exact name\n2 definitions in lib-a."));
        assert!(!found_any("Code lookup \"X\": no definition and no text in the 1 projects of this repository."));
        let args = |v: Value| v.as_object().cloned().unwrap();
        assert_eq!(asked_name(&args(json!({"name_pattern": ".*ArcConfig.*"}))).as_deref(), Some("ArcConfig"));
        assert_eq!(asked_name(&args(json!({"pattern": "@ConfigMapping"}))).as_deref(), Some("ConfigMapping"));
        assert_eq!(asked_name(&args(json!({"name_pattern": "(?i)\\bfoo"}))).as_deref(), Some("foo"));
    }

    #[test]
    fn a_worker_gets_a_note_in_place_of_a_refused_index_job() {
        let worker_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker");
        let worker = Caller::Repo("/w/.git".into());
        let refused = || anyhow::Error::from(Refused("stop it with `codebase-memory-mcp daemon stop`".into()));
        let note = failed_text(&worker_dir, &worker, refused());
        assert!(note.starts_with("The code index cannot index more code") && !note.contains("daemon stop"), "{note}");
        // The refusal under a context, as a lookup that indexes a library first gives it.
        let wrapped = failed_text(&worker_dir, &worker, refused().context("indexing the library of Foo"));
        assert_eq!(wrapped, note);
        // The person who runs scratchcrew gets the whole refusal, and other errors stay as they are.
        assert!(failed_text(&worker_dir, &Caller::Owner, refused()).contains("daemon stop"));
        assert_eq!(failed_text(&worker_dir, &worker, anyhow::anyhow!("no such library")), "no such library");
        // A graph that is still being built is another answer than an empty result.
        let building = || anyhow::Error::from(index::takeover::Building { folder: "/w/tree".into() });
        let note = failed_text(&worker_dir, &worker, building());
        assert!(note.contains("the index of the folder /w/tree is still being built") && note.contains("not an empty result"), "{note}");
        assert!(failed_text(&worker_dir, &Caller::Owner, building()).contains("Ask again in a few minutes"));
    }
}
