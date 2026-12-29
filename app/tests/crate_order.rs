//! The crates of the workspace, and which crate may use which. A crate is one responsibility: a
//! group of modules in `app/crates/NAME`, with the name `scratchcrew-NAME`. The package of `app`
//! itself is the group of the command line. Cargo refuses a cycle between crates. This test
//! refuses a dependency that is no cycle but that the table does not allow, such as the plan
//! format on the settings. This file owns the table. `docs/development.md` shows it.

use std::path::{Path, PathBuf};

/// One group: its name, which is the name of its crate, its modules, and the groups that it may use.
type Group = (&'static str, &'static [&'static str], &'static [&'static str]);

/// The group of the package of `app`, which builds the program.
const BINARY: &str = "binary";

/// The groups from the bottom to the top. A group may only name groups before it.
const GROUPS: [Group; 19] = [
    (
        "base",
        &[
            "before_tool",
            "child_text",
            "clock",
            "closed_folders",
            "code_marks",
            "crewhand_outcome",
            "engine",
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
    ("plan", &["design", "label", "plan", "plan_check", "plan_fix", "plan_marks", "report", "skeleton", "texts"], &["base"]),
    ("config", &["config", "roles", "schedule", "user_hooks"], &["base", "plan"]),
    ("sched", &["sched"], &["base"]),
    ("web", &["browser", "fetch", "reach", "search"], &["base", "config"]),
    ("webcache", &["source_fetch", "webcache"], &["base", "config"]),
    (
        "sandbox",
        &[
            "cache_layout",
            "fence",
            "luarocks",
            "named",
            "nuget",
            "own_cache",
            "python",
            "room",
            "rubygems",
            "sandbox",
            "sandbox_containers",
            "sandbox_net",
            "sandbox_run",
            "tree_folders",
        ],
        &["base", "config"],
    ),
    ("index", &["index", "lookups", "web_note"], &["base", "config", "web", "sandbox"]),
    ("providers", &["providers"], &["base", "config", "web", "sandbox", "index"]),
    ("docs", &["docs"], &["base", "config", "web", "index", "providers"]),
    ("setup", &["setup"], &["base", "config", "index", "providers", "docs"]),
    ("serve", &["server"], &["base", "config", "web", "webcache", "index", "docs", "setup"]),
    (
        "worker",
        &["ask", "change", "crewhand", "delegate", "events", "harness", "inspect", "plan_change", "replay", "review_task", "stages", "take", "workers"],
        &["base", "plan", "config", "web", "webcache", "sandbox", "index", "setup"],
    ),
    ("planning", &["plan_facts", "plan_fixes", "plan_make", "plan_revise"], &["base", "plan", "config", "sandbox", "worker"]),
    ("run", &["run"], &["base", "plan", "config", "sandbox", "index", "setup", "worker"]),
    ("ops", &["container_program", "ctl", "dash", "doctor"], &["base", "plan", "config", "webcache", "sandbox", "index", "setup", "worker", "run"]),
    ("skill-eval", &["skill_eval"], &["base", "plan", "config", "worker", "run"]),
    (
        BINARY,
        &["cli", "commands", "offline"],
        &["base", "plan", "config", "sched", "web", "webcache", "sandbox", "index", "providers", "docs", "setup", "serve", "worker", "planning", "run", "ops", "skill-eval"],
    ),
];

fn app() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// The crates of the workspace that a manifest names outside its tests.
fn dependencies(manifest: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(manifest).unwrap();
    let section = text.lines().skip_while(|line| *line != "[dependencies]").skip(1).take_while(|line| !line.starts_with('['));
    section.filter_map(|line| line.strip_prefix("scratchcrew-")).map(|rest| rest.split(['.', ' ', '=']).next().unwrap_or_default().to_string()).collect()
}

/// The source folder and the manifest of a group: `app/crates/NAME`, or `app` itself for the binary.
fn place(name: &str) -> (PathBuf, PathBuf) {
    let folder = if name == BINARY { app().to_path_buf() } else { app().join("crates").join(name) };
    (folder.join("src"), folder.join("Cargo.toml"))
}

/// True if the source folder holds the module: as a file, as a folder, or as the root of a crate
/// that is this one module.
fn holds(src: &Path, module: &str, only: bool) -> bool {
    src.join(format!("{module}.rs")).is_file() || src.join(module).is_dir() || (only && src.join("lib.rs").is_file())
}

#[test]
fn each_crate_is_one_group_and_names_only_the_crates_that_its_group_may_use() {
    let mut problems = Vec::new();
    for (at, (name, modules, allowed)) in GROUPS.iter().enumerate() {
        let before: Vec<&str> = GROUPS.iter().take(at).map(|(name, _, _)| *name).collect();
        problems.extend(allowed.iter().filter(|a| !before.contains(*a)).map(|a| format!("The group `{name}` allows `{a}`, which is no group before it in GROUPS.")));
        let (src, manifest) = place(name);
        if !manifest.is_file() {
            problems.push(format!("The group `{name}` has no crate: {} is missing.", manifest.display()));
            continue;
        }
        let only = modules.len() == 1 && *name != BINARY;
        problems.extend(modules.iter().filter(|m| !holds(&src, m, only)).map(|m| format!("The crate of the group `{name}` does not hold the module `{m}`.")));
        // A module of a crate that the group does not name belongs to another group, or to none.
        let listed = |entry: &str| modules.contains(&entry) || ["lib", "main", "bin"].contains(&entry) || only;
        for entry in std::fs::read_dir(&src).unwrap() {
            let entry = entry.unwrap().file_name().to_string_lossy().into_owned();
            let module = entry.trim_end_matches(".rs");
            if (entry.ends_with(".rs") || src.join(&entry).is_dir()) && !listed(module) {
                problems.push(format!(
                    "{}: the module `{module}` is not in the group `{name}` of GROUPS in app/tests/crate_order.rs. Put it into the crate of the group whose responsibility it shares, and name it there.",
                    src.join(&entry).strip_prefix(app()).unwrap().display()
                ));
            }
        }
        problems.extend(dependencies(&manifest).iter().filter(|d| !allowed.contains(&d.as_str())).map(|d| {
            format!(
                "{}: the crate `{name}` depends on `{d}`, which the group `{name}` may not use. Move what it needs into a crate that it may use, or let the caller pass the value in.",
                manifest.strip_prefix(app()).unwrap().display()
            )
        }));
    }
    for entry in std::fs::read_dir(app().join("crates")).unwrap() {
        let entry = entry.unwrap().file_name().to_string_lossy().into_owned();
        if !GROUPS.iter().any(|(name, _, _)| *name == entry) {
            problems.push(format!("The crate app/crates/{entry} has no group of its name in GROUPS in app/tests/crate_order.rs."));
        }
    }
    assert!(problems.is_empty(), "the table of the crates does not hold:\n{}", problems.join("\n"));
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
    let section: Vec<&str> = text.lines().skip_while(|line| *line != "## The crates").skip(1).take_while(|line| !line.starts_with("## ")).collect();
    let missing: Vec<String> = GROUPS.iter().map(row).filter(|row| !section.contains(&row.as_str())).collect();
    assert!(missing.is_empty(), "docs/development.md does not show these rows of GROUPS. Put them into its table of the crates:\n{}", missing.join("\n"));
    let rows = section.iter().filter(|line| line.starts_with("| `")).count();
    assert_eq!(rows, GROUPS.len(), "docs/development.md has a row of a group that GROUPS does not hold");
}
