//! The groups of the modules of the workspace, and which group may use which. A group is one
//! responsibility, and it is or becomes one crate in `app/crates`. A module uses its own group and the
//! groups that its row allows, so that the code has layers and no cycle through the whole crate.
//! This file owns the table. `docs/development.md` names it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// One group: its name, its modules of `app/src`, and the groups that it may use.
type Group = (&'static str, &'static [&'static str], &'static [&'static str]);

/// The groups from the bottom to the top. A group may only name groups before it.
const GROUPS: [Group; 19] = [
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
    ("setup", &["setup"], &["base", "config", "index", "providers", "docs"]),
    ("serve", &["server"], &["base", "config", "web", "webcache", "index", "docs", "setup"]),
    (
        "worker",
        &["ask", "change", "crewhand", "delegate", "events", "harness", "inspect", "plan_change", "review_task", "stages", "take", "workers"],
        &["base", "plan", "config", "web", "webcache", "sandbox", "index", "setup"],
    ),
    ("planning", &["plan_facts", "plan_fixes", "plan_make", "plan_revise"], &["base", "plan", "config", "sandbox", "worker"]),
    ("run", &["run"], &["base", "plan", "config", "sandbox", "index", "setup", "worker"]),
    ("ops", &["ctl", "dash", "doctor"], &["base", "plan", "config", "webcache", "sandbox", "index", "setup", "worker", "run"]),
    ("skill-eval", &["skill_eval"], &["base", "plan", "config", "worker", "run"]),
    (
        "binary",
        &["cli", "commands", "offline"],
        &["base", "plan", "config", "sched", "web", "webcache", "sandbox", "index", "providers", "docs", "setup", "serve", "worker", "planning", "run", "ops", "skill-eval"],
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

/// The one module of a group whose crate is that module, such as `run`. None for a group of
/// several modules, whose crate names each module.
fn only_module(group: &str) -> Option<&'static str> {
    let (_, modules, _) = GROUPS.iter().find(|(name, _, _)| name.replace('-', "_") == group.replace('-', "_"))?;
    match modules {
        [one] => Some(one),
        _ => None,
    }
}

/// The names after `start` in a line: `NAME` of `start::NAME`, and each name of `start::{A, B}`.
fn after<'a>(line: &'a str, start: &str) -> Vec<&'a str> {
    let mut names = Vec::new();
    for (at, _) in line.match_indices(start) {
        // `crate::` is also the end of `scratchcrew::` and of the name of each crate.
        if line.get(..at).is_some_and(|before| before.ends_with(|c: char| c.is_alphanumeric() || c == '_')) {
            continue;
        }
        let rest = line.get(at + start.len()..).unwrap_or_default();
        match rest.strip_prefix('{') {
            Some(list) => names.extend(list.split('}').next().unwrap_or_default().split(',').map(|item| word(item.trim()))),
            None => names.push(word(rest)),
        }
    }
    names.into_iter().filter(|name| !name.is_empty()).collect()
}

/// The modules that a line names: `crate::NAME` and `scratchcrew::NAME`, and for a crate of the
/// workspace `scratchcrew_CRATE::NAME`, or the one module of that crate.
fn named(line: &str) -> Vec<String> {
    let mut names: Vec<String> = after(line, "crate::").into_iter().chain(after(line, "scratchcrew::")).map(String::from).collect();
    for (at, _) in line.match_indices("scratchcrew_") {
        let rest = line.get(at + "scratchcrew_".len()..).unwrap_or_default();
        let krate = word(rest);
        match only_module(krate) {
            Some(module) => names.push(module.to_string()),
            None => names.extend(after(rest, &format!("{krate}::")).into_iter().map(String::from)),
        }
    }
    names
}

/// The source folders of the workspace: that of the top crate, and that of each crate with its name.
fn sources() -> Vec<(Option<String>, PathBuf)> {
    let app = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = vec![(None, app.join("src"))];
    let mut crates: Vec<PathBuf> = std::fs::read_dir(app.join("crates")).into_iter().flatten().map(|entry| entry.unwrap().path()).filter(|path| path.is_dir()).collect();
    crates.sort();
    found.extend(crates.into_iter().map(|path| (Some(path.file_name().unwrap().to_string_lossy().into_owned()), path.join("src"))));
    found
}

/// The module of a file: the first part of its path in the source folder, or the one module of
/// its crate. None for the root file of a crate that names its modules.
fn module_of(krate: Option<&str>, inside: &Path) -> Option<String> {
    if let Some(module) = krate.and_then(only_module) {
        return Some(module.to_string());
    }
    let first = inside.components().next().unwrap().as_os_str().to_string_lossy().trim_end_matches(".rs").to_string();
    (!["lib", "main", "bin"].contains(&first.as_str())).then_some(first)
}

/// Each use of another module outside test code, as (module, used module, file, line).
fn uses() -> Vec<(String, String, String, usize)> {
    let app = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = Vec::new();
    for (krate, src) in sources() {
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        for file in files {
            let name = file.file_name().unwrap().to_string_lossy().into_owned();
            let Some(module) = module_of(krate.as_deref(), file.strip_prefix(&src).unwrap()) else { continue };
            if ["tests.rs", "properties.rs"].contains(&name.as_str()) {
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
                        found.push((module.clone(), used, file.strip_prefix(app).unwrap().display().to_string(), at + 1));
                    }
                }
            }
        }
    }
    found
}

/// The modules that the workspace holds, each with the crate that holds it. None is the top crate.
fn modules() -> Vec<(String, Option<String>)> {
    let mut found = Vec::new();
    for (krate, src) in sources() {
        if let Some(module) = krate.as_deref().and_then(only_module) {
            found.push((module.to_string(), krate));
            continue;
        }
        for entry in std::fs::read_dir(&src).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            if let Some(module) = module_of(krate.as_deref(), Path::new(&name)).filter(|module| !module.contains('.')) {
                found.push((module, krate.clone()));
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

/// The crates of the workspace that the crate `krate` depends on outside its tests.
fn dependencies(krate: &str) -> Vec<String> {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("crates").join(krate).join("Cargo.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let section = text.lines().skip_while(|line| *line != "[dependencies]").skip(1).take_while(|line| !line.starts_with('['));
    section.filter_map(|line| line.strip_prefix("scratchcrew-")).map(|rest| rest.split(['.', ' ', '=']).next().unwrap_or_default().to_string()).collect()
}

#[test]
fn each_module_uses_only_the_groups_that_its_own_group_allows() {
    let modules = modules();
    let listed: Vec<&str> = GROUPS.iter().flat_map(|(_, modules, _)| modules.iter().copied()).collect();
    let mut problems = Vec::new();
    for (module, _) in &modules {
        match listed.iter().filter(|m| *m == module).count() {
            0 => problems.push(format!("The module `{module}` is in no group. Add it to the group of GROUPS in app/tests/module_order.rs whose responsibility it shares.")),
            1 => {}
            _ => problems.push(format!("The module `{module}` is in more than one group of GROUPS. Keep one.")),
        }
    }
    problems.extend(
        listed
            .iter()
            .filter(|m| !modules.iter().any(|(module, _)| module == *m))
            .map(|m| format!("GROUPS names the module `{m}`, which the workspace does not hold. Remove the name.")),
    );
    for (at, (name, _, allowed)) in GROUPS.iter().enumerate() {
        let before: Vec<&str> = GROUPS.iter().take(at).map(|(name, _, _)| *name).collect();
        problems.extend(allowed.iter().filter(|a| !before.contains(*a)).map(|a| format!("The group `{name}` allows `{a}`, which is no group before it in GROUPS.")));
    }
    // A crate of the workspace is one group: it holds each module of the group and no other, and
    // its manifest names only the crates that the group may use.
    for (module, krate) in &modules {
        let (Some(krate), Some(group)) = (krate, group_of(module)) else { continue };
        if GROUPS[group].0 != krate {
            problems.push(format!("The crate `{krate}` holds the module `{module}` of the group `{}`. A crate holds the modules of the group of its name.", GROUPS[group].0));
        }
    }
    for (krate, _) in sources() {
        let Some(krate) = krate else { continue };
        let Some((name, group_modules, allowed)) = GROUPS.iter().find(|(name, _, _)| *name == krate) else {
            problems.push(format!("The crate `{krate}` in app/crates has no group of its name in GROUPS."));
            continue;
        };
        problems.extend(
            group_modules
                .iter()
                .filter(|m| !modules.contains(&(m.to_string(), Some(krate.clone()))))
                .map(|m| format!("The module `{m}` of the group `{name}` is not in the crate `{krate}`.")),
        );
        problems.extend(
            dependencies(&krate)
                .iter()
                .filter(|d| !allowed.contains(&d.as_str()))
                .map(|d| format!("app/crates/{krate}/Cargo.toml: the crate `{name}` depends on `{d}`, which the group `{name}` may not use.")),
        );
    }
    let mut wrong: BTreeSet<(String, String)> = BTreeSet::new();
    for (module, used, file, line) in uses() {
        let (Some(own), Some(other)) = (group_of(&module), group_of(&used)) else { continue };
        let ((own_name, _, allowed), (other_name, _, _)) = (GROUPS[own], GROUPS[other]);
        if own == other || allowed.contains(&other_name) {
            continue;
        }
        if !EXCEPTIONS.contains(&(module.as_str(), used.as_str())) {
            problems.push(format!(
                "app/{file}:{line}: the module `{module}` of the group `{own_name}` uses `{used}` of the group `{other_name}`, which `{own_name}` may not use. \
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
    assert!(problems.is_empty(), "the table of the groups does not hold:\n{}", problems.join("\n"));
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
    assert_eq!(named("    let x = crate::config::home()?.join(crate::index::NAME);"), ["config", "index"]);
    assert_eq!(named("pub online: scratchcrew::docs::Online,"), ["docs"]);
    assert_eq!(named("use scratchcrew_base::{flock, paths};"), ["flock", "paths"]);
    assert_eq!(named("let folder = scratchcrew_base::paths::home()?;"), ["paths"]);
    assert_eq!(named("scratchcrew_testing::script(&file, text)"), ["testing"], "a crate that is one module");
    assert!(named("use std::path::Path;").is_empty());
}
