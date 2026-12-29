//! The packages of `.venv` that no longer fit the lock files or the requirements of the project, because nobody
//! installed them again. Only the files in the root of the project tell about its `.venv`, and with uv also the
//! packages of its workspace.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::Result;
use regex::Regex;
use serde::Deserialize;
use toml::{Table, Value};

use super::installed::Package;
use super::{PIPFILE, Python, is_text, locks, plain, requirement, with_requirements};
use crate::asked::{Form, Refused};
use crate::{Provider as _, files};

/// The ranges of each package, by its name in the form of [`plain`].
type Ranges = BTreeMap<String, Vec<String>>;

pub(super) fn refused(tree: &Path, installed: &[Package]) -> Result<Refused> {
    let project = files::toml(&tree.join("pyproject.toml"));
    let (mut refused, locked, overridden) = (Refused::default(), locked(tree)?, overridden(&project));
    let (always, sometimes) = (always(tree, &project), sometimes(tree, &project)?);
    for Package { name, exact, .. } in installed.iter().filter(|package| !package.own) {
        let versions: Vec<&str> = locked.get(name).into_iter().flatten().map(String::as_str).collect();
        refused.compare_locked(name, &exact.version, &versions);
        if overridden.contains(name) {
            continue;
        }
        for ranges in always.iter().chain([&sometimes]).filter_map(|ranges| ranges.get(name)) {
            refused.compare(Form::Python, name, &exact.version, ranges.iter().map(String::as_str));
        }
    }
    Ok(refused)
}

/// The versions in all lock files together, since a project can keep the lock file of an earlier tool.
fn locked(tree: &Path) -> Result<BTreeMap<String, BTreeSet<String>>> {
    #[derive(Deserialize)]
    struct Pinned {
        version: Option<String>,
    }
    let is_lock = |name: &str| locks::LOCKS.contains(&name) || name == "pdm.lock" || (name.starts_with("pylock.") && name.ends_with(".toml"));
    let mut found: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for package in files::entries(tree, is_lock).iter().flat_map(|lock| locks::packages(lock)).filter(|package| !package.version.is_empty()) {
        found.entry(plain(&package.name)).or_default().insert(package.version);
    }
    let of_pipenv = files::text(&tree.join(locks::PIPENV)).ok().and_then(|text| serde_json::from_str::<BTreeMap<String, serde_json::Value>>(&text).ok());
    for group in of_pipenv.into_iter().flatten().filter(|(group, _)| group != "_meta").map(|(_, group)| group) {
        for (name, Pinned { version }) in serde_json::from_value::<BTreeMap<String, Pinned>>(group).unwrap_or_default() {
            found.entry(plain(&name)).or_default().extend(version.map(|version| version.trim_start_matches('=').to_string()));
        }
    }
    Ok(found)
}

fn below<'a>(table: &'a Table, path: &[&str]) -> Option<&'a Table> {
    path.iter().try_fold(table, |table, name| table.get(*name)?.as_table())
}

/// The packages for which uv takes another version than the requirements ask for.
fn overridden(project: &Table) -> BTreeSet<String> {
    let uv = below(project, &["tool", "uv"]).and_then(|uv| uv.get("override-dependencies")?.as_array());
    uv.into_iter().flatten().filter_map(Value::as_str).filter_map(|line| Some(plain(requirement(line)?.0))).collect()
}

/// What each installation has: the dependencies of the project itself, and those of each package of a workspace of uv.
fn always(tree: &Path, project: &Table) -> Vec<Ranges> {
    let members = files::toml(&tree.join("uv.lock")).remove("package").and_then(|list| list.as_array().cloned()).unwrap_or_default();
    let folder = |package: &Value| ["editable", "virtual"].iter().find_map(|key| package.get("source")?.get(key)?.as_str().map(PathBuf::from));
    let members =
        members.iter().filter_map(folder).filter(|folder| folder.is_relative() && folder != Path::new(".")).map(|folder| files::toml(&tree.join(folder).join("pyproject.toml")));
    let pipfile = files::toml(&tree.join(PIPFILE));
    let mut found: Vec<Ranges> = members.map(|member| own(&member)).collect();
    found.push(own(project));
    found.push(tables([below(&pipfile, &["packages"])]));
    found
}

fn own(project: &Table) -> Ranges {
    let mut found = tables([below(project, &["tool", "poetry", "dependencies"])]);
    let lines = below(project, &["project"]).and_then(|project| project.get("dependencies")?.as_array());
    add(&mut found, lines.into_iter().flatten().filter_map(Value::as_str));
    found
}

/// The other files and groups. An installation can be without some of them, and two of them can ask for two versions.
fn sometimes(tree: &Path, project: &Table) -> Result<Ranges> {
    let groups = below(project, &["tool", "poetry", "group"]).into_iter().flat_map(Table::values).map(|group| group.get("dependencies")?.as_table());
    let pipfile = files::toml(&tree.join(PIPFILE));
    let mut found = tables(groups.chain([below(project, &["tool", "poetry", "dev-dependencies"]), below(&pipfile, &["dev-packages"])]));
    let lists = [&["project", "optional-dependencies"][..], &["dependency-groups"]].into_iter().filter_map(|path| below(project, path)).flat_map(Table::values);
    add(&mut found, lists.filter_map(Value::as_array).flatten().filter_map(Value::as_str));
    let is_of_root = |file: &PathBuf| file.parent().is_some_and(|folder| folder == tree || folder == tree.join("requirements"));
    let of_others = Python.reads(tree)?.into_iter().filter(|file| is_text(&files::name(file)));
    let all: BTreeSet<PathBuf> = with_requirements(tree, &["setup.py", "setup.cfg"])?.into_iter().filter(is_of_root).chain(of_others).collect();
    for file in all {
        let text = files::text(&file)?;
        if !file.ends_with("setup.py") {
            add(&mut found, text.lines());
        } else {
            static TEXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"["']([\w.-]+\s*(?:\[[^\]"']*\])?\s*(?:[<>~=!]=|<|>)[^"']*)["']"#).expect("the pattern is valid"));
            add(&mut found, TEXT.captures_iter(&text).filter_map(|found| found.get(1)).map(|found| found.as_str()));
        }
    }
    // A name alone in one of the files allows no other version than the rest of them.
    found.values_mut().for_each(|ranges| ranges.retain(|range| !range.is_empty()));
    Ok(found)
}

fn add<'a>(ranges: &mut Ranges, lines: impl Iterator<Item = &'a str>) {
    for (name, rest) in lines.filter_map(requirement) {
        if let Some(range) = range_of(rest) {
            ranges.entry(plain(name)).or_default().push(range);
        }
    }
}

/// The range in the rest of a requirement, such as `[extra] >=1.2 ; python_version >= "3.9" --hash=sha256:...`. None for
/// an address and for a requirement of one system, which can be another one than this.
fn range_of(rest: &str) -> Option<String> {
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('[').and_then(|rest| rest.split_once(']')).map_or(rest, |(_, rest)| rest);
    let line = [" #", " --", "\\"].iter().fold(rest, |rest, end| rest.split(end).next().unwrap_or(rest));
    let (range, marker) = line.split_once(';').unwrap_or((line, ""));
    let range = range.trim().trim_start_matches('(').trim_end_matches(')').trim();
    let is_range = range.is_empty() || [">", "<", "==", "~=", "!="].iter().any(|sign| range.starts_with(sign));
    let is_of_system = ["sys_platform", "platform_", "os_name", "implementation", "extra"].iter().any(|word| marker.contains(word));
    (is_range && !is_of_system).then(|| range.to_string())
}

/// The ranges in the tables of Poetry and Pipenv: `name = "^1.2"`, a table with the field `version`, or a list of these.
fn tables<'a>(tables: impl IntoIterator<Item = Option<&'a Table>>) -> Ranges {
    let mut found = Ranges::new();
    for (name, value) in tables.into_iter().flatten().flatten() {
        let one = std::slice::from_ref(value);
        let ranges = value.as_array().map_or(one, Vec::as_slice).iter().filter_map(|value| value.as_str().or_else(|| value.get("version")?.as_str()));
        found.entry(plain(name)).or_default().extend(ranges.map(String::from));
    }
    found
}
