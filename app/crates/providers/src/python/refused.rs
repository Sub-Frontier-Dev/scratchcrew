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

/// The ranges of each package, by its name in the form of [`plain`]. None is a requirement with a condition, or with an
/// address in place of a range.
type Ranges = BTreeMap<String, Vec<Option<String>>>;

pub(super) fn refused(tree: &Path, installed: &[Package]) -> Result<Refused> {
    let project = files::toml(&tree.join("pyproject.toml"));
    let (mut refused, locked, overridden) = (Refused::default(), locked(tree)?, overridden(&project));
    let (always, sometimes) = (always(tree, &project), sometimes(tree)?);
    for Package { name, exact, .. } in installed.iter().filter(|package| !package.own) {
        let versions: Vec<&str> = locked.get(name).into_iter().flatten().map(String::as_str).collect();
        refused.compare_locked(Form::Python, name, &exact.version, &versions);
        if let Some(ranges) = always.get(name).filter(|_| !overridden.contains(name)) {
            let all = ranges.iter().chain(sometimes.get(name).into_iter().flatten());
            refused.compare(Form::Python, name, &exact.version, all.map(Option::as_deref));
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

/// What an installation surely has to fit: the dependencies of the project, those of each package of a workspace of uv,
/// and `requirements.txt`. A lock file has one version for all groups of the project, so the groups then count too.
fn always(tree: &Path, project: &Table) -> Ranges {
    let members = files::toml(&tree.join("uv.lock")).remove("package").and_then(|list| list.as_array().cloned()).unwrap_or_default();
    let folder = |package: &Value| ["editable", "virtual"].iter().find_map(|key| package.get("source")?.get(key)?.as_str().map(PathBuf::from));
    let members =
        members.iter().filter_map(folder).filter(|folder| folder.is_relative() && folder != Path::new(".")).map(|folder| files::toml(&tree.join(folder).join("pyproject.toml")));
    let pipfile = files::toml(&tree.join(PIPFILE));
    let mut found = Ranges::new();
    let is_locked = ["uv.lock", "poetry.lock", "pdm.lock"].iter().any(|lock| tree.join(lock).is_file());
    for project in members.chain([project.clone()]) {
        add_project(&mut found, &project, is_locked);
    }
    ["packages", "dev-packages"].into_iter().filter_map(|table| below(&pipfile, &[table])).for_each(|table| add_table(&mut found, table));
    ["requirements.txt", "requirements.in"].into_iter().filter_map(|name| files::text(&tree.join(name)).ok()).for_each(|text| add(&mut found, text.lines()));
    found
}

fn add_project(found: &mut Ranges, project: &Table, with_groups: bool) {
    let lines = below(project, &["project"]).and_then(|project| project.get("dependencies")?.as_array());
    add(found, lines.into_iter().flatten().filter_map(Value::as_str));
    let mut tables = vec![below(project, &["tool", "poetry", "dependencies"])];
    if with_groups {
        let lists = [&["project", "optional-dependencies"][..], &["dependency-groups"]].into_iter().filter_map(|path| below(project, path)).flat_map(Table::values);
        add(found, lists.filter_map(Value::as_array).flatten().filter_map(Value::as_str));
        tables.push(below(project, &["tool", "poetry", "dev-dependencies"]));
        tables.extend(below(project, &["tool", "poetry", "group"]).into_iter().flat_map(Table::values).map(|group| group.get("dependencies")?.as_table()));
    }
    tables.into_iter().flatten().for_each(|table| add_table(found, table));
}

/// The other files and groups. Nobody knows if the installation comes from one of them, so they can allow a version, but
/// they do not refuse one alone.
fn sometimes(tree: &Path) -> Result<Ranges> {
    let mut found = Ranges::new();
    add_project(&mut found, &files::toml(&tree.join("pyproject.toml")), true);
    let of_others = Python.reads(tree)?.into_iter().filter(|file| is_text(&files::name(file)));
    let all: BTreeSet<PathBuf> = with_requirements(tree, &["setup.py", "setup.cfg"])?.into_iter().chain(of_others).collect();
    for file in all {
        let text = files::text(&file)?;
        if !file.ends_with("setup.py") {
            add(&mut found, text.lines());
        } else {
            static TEXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"["']([\w.-]+\s*(?:\[[^\]"']*\])?\s*(?:[<>~=!;@ ][^"']*)?)["']"#).expect("the pattern is valid"));
            add(&mut found, TEXT.captures_iter(&text).filter_map(|found| found.get(1)).map(|found| found.as_str()));
        }
    }
    Ok(found)
}

fn add<'a>(ranges: &mut Ranges, lines: impl Iterator<Item = &'a str>) {
    for (name, rest) in lines.filter_map(requirement) {
        ranges.entry(plain(name)).or_default().push(range_of(rest));
    }
}

/// The range in the rest of a requirement, such as `[extra] >=1.2 --hash=sha256:...`. None for an address and for a
/// requirement with a marker, such as `; python_version < "3.8"`.
fn range_of(rest: &str) -> Option<String> {
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('[').and_then(|rest| rest.split_once(']')).map_or(rest, |(_, rest)| rest);
    let line = [" #", " --", "\\"].iter().fold(rest, |rest, end| rest.split(end).next().unwrap_or(rest));
    let range = line.trim().trim_start_matches('(').trim_end_matches(')').trim();
    let is_range = range.is_empty() || [">", "<", "==", "~=", "!="].iter().any(|sign| range.starts_with(sign));
    (is_range && !range.contains(';')).then(|| range.to_string())
}

/// The ranges in a table of Poetry or Pipenv: `name = "^1.2"`, a table with the field `version`, or a list of these.
fn add_table(ranges: &mut Ranges, table: &Table) {
    // Each other field can be a condition or a place in place of a version.
    let is_plain = |field: &String| ["version", "extras", "optional", "index", "source"].contains(&field.as_str());
    let of_table = |table: &Table| table.keys().all(is_plain).then(|| table.get("version")?.as_str().map(String::from)).flatten();
    for (name, value) in table {
        let one = std::slice::from_ref(value);
        let found = value.as_array().map_or(one, Vec::as_slice).iter().map(|value| value.as_str().map(String::from).or_else(|| of_table(value.as_table()?)));
        ranges.entry(plain(name)).or_default().extend(found);
    }
}
