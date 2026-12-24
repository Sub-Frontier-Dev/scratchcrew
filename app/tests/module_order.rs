//! The order of the module groups of the crate. A group uses the groups before it in `GROUPS`, and
//! never one after it, so that the code has layers and no cycle through the whole crate. This file
//! owns the list of the groups. `docs/development.md` names it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The groups from the bottom to the top, each with its modules of `app/src`.
const GROUPS: [(&str, &[&str]); 11] = [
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
            "gitignore",
            "label",
            "procs",
            "prompts",
            "scope",
            "shared_files",
            "steps",
            "testing",
            "thinking",
            "vars",
        ],
    ),
    ("sched", &["sched"]),
    ("plan text", &["design", "plan", "plan_marks", "report", "skeleton"]),
    ("settings", &["config", "git", "roles", "run_dir", "schedule", "user_hooks"]),
    ("plan check", &["plan_check", "plan_fix", "plan_fixes"]),
    ("web", &["browser", "fetch", "guard", "reach", "search", "source_fetch", "webcache"]),
    ("sandbox", &["fence", "own_cache", "room", "sandbox", "sandbox_containers", "sandbox_net", "sandbox_run"]),
    ("index", &["change", "docs", "index", "lookups", "providers", "server", "take", "web_note"]),
    ("worker", &["ask", "crewhand", "delegate", "events", "harness", "inspect", "plan_change", "review_task", "stages", "workers"]),
    ("planning", &["plan_facts", "plan_make", "plan_revise"]),
    ("run", &["cli", "commands", "ctl", "dash", "doctor", "offline", "run", "skill_eval"]),
];

/// The uses that point the wrong way today, as (module, module that it uses). Each one is to
/// remove. Add none: move what the module needs down, or let its caller pass it in.
const EXCEPTIONS: [(&str, &str); 12] = [
    ("config", "docs"),
    ("config", "index"),
    ("config", "sandbox"),
    ("delegate", "ctl"),
    ("reach", "index"),
    ("room", "index"),
    ("sandbox", "index"),
    ("stages", "run"),
    ("steps", "config"),
    ("testing", "config"),
    ("user_hooks", "crewhand"),
    ("webcache", "index"),
];

fn group_of(module: &str) -> Option<usize> {
    GROUPS.iter().position(|(_, modules)| modules.contains(&module))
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
fn no_module_uses_a_module_of_a_group_above_its_own() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let modules: BTreeSet<String> = std::fs::read_dir(&src).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().trim_end_matches(".rs").to_string()).collect();
    let modules: BTreeSet<&str> = modules.iter().map(String::as_str).filter(|m| !["lib", "main", "bin"].contains(m) && !m.contains('.')).collect();
    let listed: Vec<&str> = GROUPS.iter().flat_map(|(_, modules)| modules.iter().copied()).collect();
    let mut problems = Vec::new();
    for module in &modules {
        match listed.iter().filter(|m| *m == module).count() {
            0 => problems.push(format!("The module `{module}` is in no group. Add it to the group of GROUPS in app/tests/module_order.rs whose modules it works with.")),
            1 => {}
            _ => problems.push(format!("The module `{module}` is in more than one group of GROUPS. Keep one.")),
        }
    }
    problems.extend(listed.iter().filter(|m| !modules.contains(*m)).map(|m| format!("GROUPS names the module `{m}`, which app/src does not hold. Remove the name.")));
    let mut wrong: BTreeSet<(String, String)> = BTreeSet::new();
    for (module, used, file, line) in uses(&src) {
        let (Some(own), Some(other)) = (group_of(&module), group_of(&used)) else { continue };
        if other <= own {
            continue;
        }
        if !EXCEPTIONS.contains(&(module.as_str(), used.as_str())) {
            problems.push(format!(
                "app/src/{file}:{line}: the module `{module}` of the group `{}` uses `{used}` of the group `{}`, which is above it. \
                 Move what `{module}` needs into its own group or a group below it, or let the caller pass the value in.",
                GROUPS[own].0, GROUPS[other].0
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

#[test]
fn the_reader_finds_each_form_of_a_use() {
    assert_eq!(named("use crate::{plan, prompts};"), ["plan", "prompts"]);
    assert_eq!(named("    let x = crate::config::home()?.join(crate::index::NAME);"), ["config", "index"]);
    assert_eq!(named("pub online: crate::docs::Online,"), ["docs"]);
    assert!(named("use std::path::Path;").is_empty());
}
