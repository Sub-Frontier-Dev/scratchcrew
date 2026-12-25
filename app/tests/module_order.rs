//! The groups of the modules of the crate, and which group may use which. A group is one
//! responsibility, and it becomes one crate of the workspace. A module uses its own group and the
//! groups that its row allows, so that the code has layers and no cycle through the whole crate.
//! This file owns the table. `docs/development.md` names it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// One group: its name, its modules of `app/src`, and the groups that it may use.
type Group = (&'static str, &'static [&'static str], &'static [&'static str]);

/// The groups from the bottom to the top. A group may only name groups before it.
const GROUPS: [Group; 18] = [
    (
        "base",
        &[
            "before_tool",
            "clock",
            "code_marks",
            "crewhand_outcome",
            "exit",
            "flock",
            "free_memory",
            "git",
            "gitignore",
            "guard",
            "paths",
            "procs",
            "prompts",
            "run_dir",
            "scope",
            "shared_files",
            "steps",
            "thinking",
            "vars",
        ],
        &[],
    ),
    ("testing", &["testing"], &["base"]),
    ("plan", &["design", "label", "plan", "plan_check", "plan_fix", "plan_marks", "report", "skeleton"], &["base"]),
    ("config", &["config", "roles", "schedule", "user_hooks"], &["base", "plan"]),
    ("sched", &["sched"], &["base"]),
    ("web", &["browser", "fetch", "reach", "search"], &["base", "config"]),
    ("webcache", &["source_fetch", "webcache"], &["base", "config"]),
    ("sandbox", &["cache_layout", "fence", "own_cache", "room", "sandbox", "sandbox_containers", "sandbox_net", "sandbox_run"], &["base", "config"]),
    ("index", &["index", "lookups", "web_note"], &["base", "config", "web", "sandbox"]),
    ("providers", &["providers"], &["base", "config", "web", "index"]),
    ("docs", &["docs"], &["base", "config", "web", "index", "providers"]),
    ("serve", &["server"], &["base", "config", "web", "webcache", "index", "providers", "docs"]),
    (
        "worker",
        &["ask", "change", "crewhand", "delegate", "events", "harness", "inspect", "plan_change", "review_task", "stages", "take", "workers"],
        &["base", "plan", "config", "web", "webcache", "sandbox", "index", "providers"],
    ),
    ("planning", &["plan_facts", "plan_fixes", "plan_make", "plan_revise"], &["base", "plan", "config", "sandbox", "worker"]),
    ("run", &["run"], &["base", "plan", "config", "sandbox", "index", "providers", "worker"]),
    ("ops", &["ctl", "dash", "doctor"], &["base", "plan", "config", "webcache", "sandbox", "index", "providers", "docs", "worker", "run"]),
    ("skill-eval", &["skill_eval"], &["base", "plan", "config", "worker", "run"]),
    (
        "binary",
        &["cli", "commands", "offline"],
        &["base", "plan", "config", "sched", "web", "webcache", "sandbox", "index", "providers", "docs", "serve", "worker", "planning", "run", "ops", "skill-eval"],
    ),
];

/// Uses that the table does not allow, as (module, module that it uses). The list is empty, and it
/// stays empty: move what a module needs into a group that it may use, or let its caller pass it in.
const EXCEPTIONS: [(&str, &str); 0] = [];

fn group_of(module: &str) -> Option<usize> {
    GROUPS.iter().position(|(_, modules, _)| modules.contains(&module))
}

fn rust_files(folder: &Path, found: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            rust_files(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.push(path);
        }
    }
}

fn word(text: &str) -> &str {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_')).next().unwrap_or_default()
}

/// The modules of the crate root that a line names: `crate::NAME` and the names in `crate::{A, B}`.
fn named(line: &str) -> Vec<&str> {
    let mut names = Vec::new();
    for rest in line.split("crate::").skip(1) {
        match rest.strip_prefix('{') {
            Some(list) => names.extend(list.split('}').next().unwrap_or_default().split(',').map(|item| word(item.trim()))),
            None => names.push(word(rest)),
        }
    }
    names.into_iter().filter(|name| !name.is_empty()).collect()
}

/// Each use of a module of the crate root outside test code, as (module, used module, file, line).
fn uses(src: &Path) -> Vec<(String, String, String, usize)> {
    let mut files = Vec::new();
    rust_files(src, &mut files);
    let mut found = Vec::new();
    for file in files {
        let inside = file.strip_prefix(src).unwrap();
        let first = inside.components().next().unwrap().as_os_str().to_string_lossy().into_owned();
        let module = first.trim_end_matches(".rs").to_string();
        let name = inside.file_name().unwrap().to_string_lossy().into_owned();
        if ["lib", "main", "bin"].contains(&module.as_str()) || ["tests.rs", "properties.rs"].contains(&name.as_str()) {
            continue;
        }
        let text = std::fs::read_to_string(&file).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        for (at, line) in lines.iter().enumerate() {
            // The tests of a file are its last part, and they may use each module.
            if line.starts_with("#[cfg(test)]") && lines.get(at + 1).is_some_and(|next| next.contains("mod ") && next.ends_with('{')) {
                break;
            }
            if line.trim_start().starts_with("//") {
                continue;
            }
            for used in named(line) {
                if used != module {
                    found.push((module.clone(), used.to_string(), inside.display().to_string(), at + 1));
                }
            }
        }
    }
    found
}

#[test]
fn each_module_uses_only_the_groups_that_its_own_group_allows() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let modules: BTreeSet<String> = std::fs::read_dir(&src).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().trim_end_matches(".rs").to_string()).collect();
    let modules: BTreeSet<&str> = modules.iter().map(String::as_str).filter(|m| !["lib", "main", "bin"].contains(m) && !m.contains('.')).collect();
    let listed: Vec<&str> = GROUPS.iter().flat_map(|(_, modules, _)| modules.iter().copied()).collect();
    let mut problems = Vec::new();
    for module in &modules {
        match listed.iter().filter(|m| *m == module).count() {
            0 => problems.push(format!("The module `{module}` is in no group. Add it to the group of GROUPS in app/tests/module_order.rs whose responsibility it shares.")),
            1 => {}
            _ => problems.push(format!("The module `{module}` is in more than one group of GROUPS. Keep one.")),
        }
    }
    problems.extend(listed.iter().filter(|m| !modules.contains(*m)).map(|m| format!("GROUPS names the module `{m}`, which app/src does not hold. Remove the name.")));
    for (at, (name, _, allowed)) in GROUPS.iter().enumerate() {
        let before: Vec<&str> = GROUPS.iter().take(at).map(|(name, _, _)| *name).collect();
        problems.extend(allowed.iter().filter(|a| !before.contains(*a)).map(|a| format!("The group `{name}` allows `{a}`, which is no group before it in GROUPS.")));
    }
    let mut wrong: BTreeSet<(String, String)> = BTreeSet::new();
    for (module, used, file, line) in uses(&src) {
        let (Some(own), Some(other)) = (group_of(&module), group_of(&used)) else { continue };
        let ((own_name, _, allowed), (other_name, _, _)) = (GROUPS[own], GROUPS[other]);
        if own == other || allowed.contains(&other_name) {
            continue;
        }
        if !EXCEPTIONS.contains(&(module.as_str(), used.as_str())) {
            problems.push(format!(
                "app/src/{file}:{line}: the module `{module}` of the group `{own_name}` uses `{used}` of the group `{other_name}`, which `{own_name}` may not use. \
                 Move what `{module}` needs into a group that it may use, or let the caller pass the value in."
            ));
        }
        wrong.insert((module, used));
    }
    for (module, used) in EXCEPTIONS {
        if !wrong.contains(&(module.to_string(), used.to_string())) {
            problems.push(format!("`{module}` does not use `{used}` any more. Remove this pair from EXCEPTIONS in app/tests/module_order.rs."));
        }
    }
    assert!(problems.is_empty(), "the order of the module groups does not hold:\n{}", problems.join("\n"));
}

/// The row of a group in the table of `docs/development.md`.
fn row((name, modules, allowed): &Group) -> String {
    let allowed = if allowed.is_empty() { "none".to_string() } else { allowed.join(", ") };
    format!("| `{name}` | {} | {allowed} |", modules.join(", "))
}

#[test]
fn the_documentation_shows_the_table_of_this_file() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/development.md");
    let text = std::fs::read_to_string(&file).unwrap();
    let section: Vec<&str> = text.lines().skip_while(|line| *line != "## The groups of the modules").skip(1).take_while(|line| !line.starts_with("## ")).collect();
    let missing: Vec<String> = GROUPS.iter().map(row).filter(|row| !section.contains(&row.as_str())).collect();
    assert!(missing.is_empty(), "docs/development.md does not show these rows of GROUPS. Put them into its table of the groups:\n{}", missing.join("\n"));
    let rows = section.iter().filter(|line| line.starts_with("| `")).count();
    assert_eq!(rows, GROUPS.len(), "docs/development.md has a row of a group that GROUPS does not hold");
}

#[test]
fn the_reader_finds_each_form_of_a_use() {
    assert_eq!(named("use crate::{plan, prompts};"), ["plan", "prompts"]);
    assert_eq!(named("    let x = crate::paths::home()?.join(crate::index::NAME);"), ["paths", "index"]);
    assert_eq!(named("pub online: crate::docs::Online,"), ["docs"]);
    assert!(named("use std::path::Path;").is_empty());
}
