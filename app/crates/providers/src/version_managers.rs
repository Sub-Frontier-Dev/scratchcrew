//! Which version of a language or a build tool a project chooses with a version manager of many tools: mise or asdf.
//! A file for one language alone, such as `.java-version`, belongs to the provider of this language, and counts after
//! these files, because both managers leave it out unless the user turns it on.
//!
//! This module reads the files and starts neither manager. mise refuses many files unless the user trusts them, and the
//! sandbox of a worker does not show what the user trusts. A trusted file can also run programs. The order here is
//! that of mise.

use std::path::{Path, PathBuf};

use anyhow::Result;
use toml::{Table, Value};

use crate::{files, home_or, is_word, numbers, set};

/// The file of asdf, which mise reads too, after its own ones.
const TOOL_VERSIONS: &str = ".tool-versions";
/// The files of mise in a folder of a project, the strongest first: their folder and the start of their name.
const PLACES: [(&str, &str); 7] = [("", ".mise"), ("", "mise"), ("mise", "config"), (".mise", "config"), (".config", "mise"), (".config/mise", "mise"), (".config/mise", "config")];
/// The same places in the order that mise has for the files of an environment, such as `mise.ci.toml`.
const PLACES_OF_ENVIRONMENT: [(&str, &str); 6] = [("", ".mise"), (".mise", "config"), ("", "mise"), ("mise", "config"), (".config", "mise"), (".config/mise", "config")];
/// The folder of further files beside a file with the name `config.toml`.
const PARTS: &str = "conf.d";
/// The files that name the environments of a folder and of all below it, the strongest first.
const ENVIRONMENTS: [&str; 3] = [".miserc.local.toml", ".miserc.toml", ".config/miserc.toml"];

/// What the files choose for a tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Choice {
    /// The program of the computer, or the newest version while none is installed.
    Open,
    /// Only the manager itself can tell the version of this value.
    Unreadable(String),
    /// A version, such as `3.4.1`, `21` or `temurin-21.0.5+11.0.LTS`, and the folder of its installation.
    Version(String, Option<PathBuf>),
}

impl Choice {
    pub(crate) fn version(&self) -> Option<&str> {
        if let Choice::Version(version, _) = self { Some(version) } else { None }
    }

    fn home(&self) -> Option<&Path> {
        if let Choice::Version(_, home) = self { home.as_deref() } else { None }
    }

    /// The program `name` of the installation. Some plugins keep the folder of the archive around it.
    pub(crate) fn program(&self, name: &str) -> Option<PathBuf> {
        let home = self.home()?;
        let inside = files::entries(home, |_| true).into_iter().map(|folder| folder.join("bin"));
        [home.join("bin"), home.to_path_buf()].into_iter().chain(inside).map(|folder| folder.join(name)).find(|program| program.is_file())
    }

    /// Why a library of the language has no code, if the version is chosen and not here.
    pub(crate) fn missing(&self, language: &str) -> String {
        match self {
            Choice::Open => format!("the project takes any {language}, and none is installed"),
            Choice::Unreadable(value) => format!("only the version manager of the project can tell which {language} it means with {value}"),
            Choice::Version(version, _) => format!("the version manager of the project asks for {language} {version}, which is not installed"),
        }
    }
}

/// The choice for the code in `folder`, which is `tree` or lies in it. The nearest folder with a choice counts. `names`
/// are those of the tool: asdf has another one than mise for some.
pub(crate) fn chosen(tree: &Path, folder: &Path, names: &[&str]) -> Option<Choice> {
    let has = |manager: Result<PathBuf>| manager.is_ok_and(|folder| folder.is_dir());
    let is_asdf_alone = has(asdf()) && !has(mise()) && !Path::new(MISE_OF_SYSTEM).is_dir();
    chosen_of(tree, folder, names, &installs(names).unwrap_or_default(), is_asdf_alone)
}

/// `installed`: the folders of the installations of the tool. `is_asdf_alone`: no mise is here to read its files.
fn chosen_of(tree: &Path, folder: &Path, names: &[&str], installed: &[PathBuf], is_asdf_alone: bool) -> Option<Choice> {
    let environments = environments(tree, folder);
    let files = inside(tree, folder).flat_map(|above| files_in(above, &environments));
    let read: Vec<Read> = files.filter(|file| !is_asdf_alone || file.lock.is_none()).filter_map(Read::of).collect();
    let is_enabled = read.iter().find_map(|file| file.setting("enable_tools")?.as_array()).is_none_or(|enabled| holds(enabled, names));
    if !is_enabled || read.iter().any(|file| file.setting("disable_tools").and_then(Value::as_array).is_some_and(|disabled| holds(disabled, names))) {
        return Some(Choice::Open);
    }
    let has_locks = read.iter().find_map(|file| file.setting("lockfile")?.as_bool()).unwrap_or(true);
    let (file, values) = read.iter().find_map(|file| Some((file, file.values(names)?)))?;
    let choice = |value: &String| {
        let value = real_name(&read, names, value);
        let locked = if has_locks { file.locked(names, &value) } else { Vec::new() };
        resolved(&value, &locked, installed)
    };
    let choices: Vec<Choice> = values.iter().map(choice).collect();
    // A manager takes the first of several versions that is here, and `system` always is.
    choices.iter().find(|choice| **choice == Choice::Open || choice.home().is_some()).or(choices.first()).cloned()
}

/// The files that [`chosen`] asks for the code in `folders`. One that is not there counts too: it can come later.
pub(crate) fn reads<'a>(tree: &Path, folders: impl IntoIterator<Item = &'a Path>) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for folder in folders {
        let environments = environments(tree, folder);
        for above in inside(tree, folder) {
            let mut asked: Vec<PathBuf> = ENVIRONMENTS.iter().map(|name| above.join(name)).collect();
            asked.extend(with_parts().map(|place| above.join(place).join(PARTS)));
            asked.extend(files_in(above, &environments).into_iter().flat_map(|file| [Some(file.path), file.lock]).flatten());
            found.extend(asked.into_iter().map(|file| or_folder(above, file)));
        }
    }
    found.sort();
    found.dedup();
    found
}

/// The file, or the uppermost folder between it and `above` that is not there, so that one path stands for many files.
fn or_folder(above: &Path, file: PathBuf) -> PathBuf {
    let absent = file.ancestors().skip(1).take_while(|folder| *folder != above && !folder.is_dir()).last();
    absent.map(Path::to_path_buf).unwrap_or(file)
}

/// The folder of mise for all users of a computer.
const MISE_OF_SYSTEM: &str = "/usr/local/share/mise";

fn mise() -> Result<PathBuf> {
    Ok(match set("MISE_DATA_DIR") {
        Some(folder) => folder.into(),
        None => home_or("XDG_DATA_HOME", ".local/share")?.join("mise"),
    })
}

fn asdf() -> Result<PathBuf> {
    home_or("ASDF_DATA_DIR", ".asdf")
}

/// The folders in which the managers install a tool, with one folder for each version.
pub(crate) fn installs(names: &[&str]) -> Result<Vec<PathBuf>> {
    let managers = [mise()?, MISE_OF_SYSTEM.into(), asdf()?];
    Ok(managers.iter().flat_map(|manager| names.iter().map(|name| manager.join("installs").join(name))).collect())
}

/// The program `name` of the newest installation of a tool.
pub(crate) fn newest(names: &[&str], name: &str) -> Option<PathBuf> {
    let homes = installs(names).ok()?.into_iter().flat_map(|folder| files::entries(&folder, |_| true));
    let home = homes.max_by_key(|home| numbers(&files::name(home)))?;
    Choice::Version(String::new(), Some(home)).program(name)
}

/// `folder` and those above it in the project, the nearest first.
fn inside<'a>(tree: &'a Path, folder: &'a Path) -> impl Iterator<Item = &'a Path> {
    folder.ancestors().take_while(move |above| above.starts_with(tree))
}

/// The environments that the nearest file with such a list names. mise also has a variable for them, which is left out
/// here, because it belongs to one shell and not to the project.
fn environments(tree: &Path, folder: &Path) -> Vec<String> {
    let of = |file: PathBuf| Some(files::toml(&file).get("env")?.as_array()?.iter().filter_map(Value::as_str).map(String::from).collect());
    inside(tree, folder).flat_map(|above| ENVIRONMENTS.iter().map(|name| above.join(name))).find_map(of).unwrap_or_default()
}

/// The places that have further files in a folder of their own.
fn with_parts() -> impl Iterator<Item = &'static str> {
    PLACES.iter().filter(|(_, start)| *start == "config").map(|(place, _)| *place)
}

/// A file that can choose versions, and the lock file with the exact ones.
struct File {
    path: PathBuf,
    lock: Option<PathBuf>,
}

/// The files of one folder, the strongest first, also those that are not there.
fn files_in(folder: &Path, environments: &[String]) -> Vec<File> {
    let of = |(place, start): &(&str, &str), middle: &str| {
        let place = folder.join(place);
        File { path: place.join(format!("{start}{middle}.toml")), lock: Some(place.join(format!("mise{middle}.lock"))) }
    };
    let environments: Vec<String> = environments.iter().rev().map(|name| format!(".{name}")).collect();
    let mut found: Vec<File> = Vec::new();
    for name in &environments {
        found.extend(PLACES_OF_ENVIRONMENT.iter().map(|place| of(place, &format!("{name}.local"))));
    }
    found.extend(PLACES.iter().map(|place| of(place, ".local")));
    for name in &environments {
        found.extend(PLACES_OF_ENVIRONMENT.iter().map(|place| of(place, name)));
    }
    for place in &PLACES {
        found.push(of(place, ""));
        if place.1 == "config" {
            let parts = files::entries(&folder.join(place.0).join(PARTS), |name| name.ends_with(".toml") && !name.starts_with('.'));
            found.extend(parts.into_iter().rev().map(|path| File { path, lock: Some(folder.join(place.0).join("mise.lock")) }));
        }
    }
    found.push(File { path: folder.join(TOOL_VERSIONS), lock: None });
    found
}

/// A file that is there.
enum Read {
    Mise(Table, Option<PathBuf>),
    Asdf(String),
}

impl Read {
    fn of(file: File) -> Option<Read> {
        let text = files::text(&file.path).ok()?;
        // mise reads nothing of a file that is no TOML.
        if files::name(&file.path) == TOOL_VERSIONS { Some(Read::Asdf(text)) } else { Some(Read::Mise(text.parse().ok()?, file.lock)) }
    }

    fn setting(&self, name: &str) -> Option<&Value> {
        if let Read::Mise(table, _) = self { table.get("settings")?.get(name) } else { None }
    }

    /// The values for a tool as the file writes them, the first choice first.
    fn values(&self, names: &[&str]) -> Option<Vec<String>> {
        let values: Vec<String> = match self {
            // One line for each tool: its name, and then its versions.
            Read::Asdf(text) => {
                let mut lines = text.lines().map(|line| line.split('#').next().unwrap_or(line).split_whitespace());
                lines.find_map(|mut words| words.next().filter(|name| names.contains(name)).map(|_| words.map(String::from).collect()))?
            }
            Read::Mise(table, _) => {
                let (_, value) = table.get("tools")?.as_table()?.iter().find(|(name, _)| names.contains(&short(name)))?;
                let all = if let Value::Array(all) = value { all.as_slice() } else { std::slice::from_ref(value) };
                all.iter().filter_map(value_of).collect()
            }
        };
        (!values.is_empty()).then_some(values)
    }

    /// The exact versions that the lock file has for `value`. An entry names the values that it was made for, and it
    /// says nothing about another one. The first form of the file has no such names.
    fn locked(&self, names: &[&str], value: &str) -> Vec<String> {
        let Read::Mise(_, Some(lock)) = self else { return Vec::new() };
        let lock = files::toml(lock);
        let is_for_value = |entry: &&Value| {
            let made_for = entry.get("specifiers").and_then(Value::as_array).filter(|_| lock.contains_key("lockfile_version"));
            made_for.is_none_or(|made_for| holds(made_for, &[value]))
        };
        let tools = lock.get("tools").and_then(Value::as_table).into_iter().flatten().filter(|(name, _)| names.contains(&short(name)));
        let entries = tools.flat_map(|(_, entries)| entries.as_array().into_iter().flatten());
        entries.filter(is_for_value).filter_map(|entry| entry.get("version")?.as_str().map(String::from)).collect()
    }
}

/// True if a list of a file has one of the `names`.
fn holds(list: &[Value], names: &[&str]) -> bool {
    list.iter().filter_map(Value::as_str).any(|name| names.contains(&name))
}

/// The name of a tool without its source, as in `core:ruby`.
fn short(name: &str) -> &str {
    name.split_once(':').map_or(name, |(_, name)| name)
}

/// The version in one value of a file of mise. None if it is for another system.
fn value_of(value: &Value) -> Option<String> {
    match value {
        Value::String(version) => Some(version.clone()),
        Value::Integer(number) => Some(number.to_string()),
        Value::Float(number) => Some(number.to_string()),
        Value::Table(options) => {
            let systems = options.get("os").and_then(Value::as_array);
            let is_here = |system: &Value| system.as_str().is_some_and(|name| name.split('/').next() == Some(std::env::consts::OS));
            if systems.is_some_and(|systems| !systems.iter().any(is_here)) {
                return None;
            }
            let kinds = ["version", "prefix", "ref", "path"].iter().find_map(|kind| Some((*kind, options.get(*kind)?.as_str()?)));
            kinds.map(|(kind, text)| if kind == "version" { text.into() } else { format!("{kind}:{text}") })
        }
        Value::Boolean(_) | Value::Datetime(_) | Value::Array(_) => None,
    }
}

/// The version behind a name that a file gives it, or `value` itself.
fn real_name(read: &[Read], names: &[&str], value: &str) -> String {
    let of = |table: &Table| {
        let tables = ["tool_alias", "alias"].iter().filter_map(|key| table.get(*key)?.as_table());
        let tools = tables.flatten().filter(|(name, _)| names.contains(&short(name))).map(|(_, aliases)| aliases);
        // The older form has no table `versions`.
        tools.filter_map(|aliases| aliases.get("versions").unwrap_or(aliases).get(value)?.as_str().map(String::from)).next()
    };
    let known = read.iter().find_map(|file| if let Read::Mise(table, _) = file { of(table) } else { None });
    known.unwrap_or_else(|| value.to_string())
}

/// The choice that `value` stands for: the version of the lock file, else the one that is installed.
fn resolved(value: &str, locked: &[String], installed: &[PathBuf]) -> Choice {
    let wanted = value.strip_prefix("prefix:").unwrap_or(value).trim();
    if wanted == "system" || wanted.is_empty() {
        return Choice::Open;
    }
    let is_newest = ["latest", "lts"].contains(&wanted);
    let locked = if is_newest { locked.iter().max_by_key(|version| numbers(version)) } else { locked.iter().find(|version| fits(version, wanted)) };
    let wanted = locked.map_or(wanted, String::as_str);
    // The name of one folder below that of the installations. A path could lead to programs of the project.
    if !is_word(wanted, "", "._+-") {
        return Choice::Unreadable(wanted.to_string());
    }
    match installed.iter().find_map(|folder| installation(folder, wanted)) {
        Some((version, home)) => Choice::Version(version, Some(home)),
        None if is_newest && locked.is_none() => Choice::Open,
        None => Choice::Version(wanted.to_string(), None),
    }
}

/// True for `3.4.1` if `3.4` is wanted, but not if `3` and `41` are different numbers of one version.
fn fits(version: &str, wanted: &str) -> bool {
    version.strip_prefix(wanted).is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '-', '+', '_']))
}

/// The version and the folder of the installation in `folder` that fits. mise makes a link such as `3.4` or `latest` to
/// the version beside it, and the folder of a version can be a link to another place.
fn installation(folder: &Path, wanted: &str) -> Option<(String, PathBuf)> {
    let beside = |name: &str| Some(files::name(&std::fs::read_link(folder.join(name)).ok().filter(|to| to.parent() == Some(Path::new(".")))?));
    let named = beside(wanted).unwrap_or_else(|| wanted.to_string());
    let fitting = || files::entries(folder, |name| fits(name, wanted) && beside(name).is_none()).iter().map(|home| files::name(home)).max_by_key(|name| numbers(name));
    let version = Some(named).filter(|name| folder.join(name).is_dir()).or_else(fitting)?;
    let home = folder.join(&version);
    home.is_dir().then_some((version, home))
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    fn text(choice: Choice) -> String {
        match choice {
            Choice::Open => "open".into(),
            Choice::Unreadable(value) => format!("? {value}"),
            Choice::Version(version, _) => version,
        }
    }

    fn of(at: &Folder, folder: &str) -> Option<String> {
        chosen_of(&at.0, &at.join(folder), &["ruby"], &[], false).map(text)
    }

    #[test]
    fn each_form_of_a_choice_names_the_version() {
        let other = if cfg!(target_os = "linux") { "macos" } else { "linux" };
        let elsewhere = format!("[tools]\nruby = [{{ version = '3.1.0', os = ['{other}'] }}, {{ version = '3.4.8', os = ['{}/x64'] }}]\n", std::env::consts::OS);
        for (file, text, version) in [
            ("mise.toml", "[tools]\nnode = '22'\nruby = \"3.4.8\"\n", Some("3.4.8")),
            (".mise.toml", "[tools]\nruby = ['3.4.8', '3.3']\n", Some("3.4.8")),
            (".config/mise.toml", "[tools]\nruby = { version = 'prefix:3.4', postinstall = 'x' }\n", Some("3.4")),
            (".config/mise.toml", "[tools]\nruby = { prefix = '3.4' }\n", Some("3.4")),
            (".mise/config.toml", "[tools.\"core:ruby\"]\nversion = 'jruby-10.0.2.0'\n", Some("jruby-10.0.2.0")),
            ("mise.local.toml", "[tools]\nruby = 3.4\n", Some("3.4")),
            ("mise.toml", "[tools]\nruby = 'ours'\n[tool_alias.ruby.versions]\nours = '3.3.1'\n", Some("3.3.1")),
            ("mise.toml", "[tools]\nruby = 'ours'\n[alias.ruby]\nours = '3.3.1'\n", Some("3.3.1")),
            ("mise.toml", &elsewhere, Some("3.4.8")),
            ("mise.toml", "[tools]\nruby = 'latest'\n", Some("open")),
            ("mise.toml", "[tools]\nruby = '3.4.8'\n[settings]\ndisable_tools = ['ruby']\n", Some("open")),
            ("mise.toml", "[tools]\nruby = '3.4.8'\n[settings]\nenable_tools = ['go']\n", Some("open")),
            ("mise.toml", "[tools]\nruby = '3.4.8'\n[settings]\nenable_tools = ['go', 'ruby']\n", Some("3.4.8")),
            ("mise.toml", "[tools]\nruby = '{{ vars.ruby }}'\n", Some("? {{ vars.ruby }}")),
            ("mise.toml", "[tools]\nruby = { ref = 'master' }\n", Some("? ref:master")),
            ("mise.toml", "[tools]\n'ubi:some/ruby' = '1'\n", None),
            ("mise.toml", "[env]\nruby = '3.4.8'\n", None),
            ("mise.toml", "no toml", None),
            (".tool-versions", "nodejs 22.1.0\nruby   3.4.1 3.3.0 # ours\n", Some("3.4.1")),
            (".tool-versions", "# ruby 3.3.0\nruby system\n", Some("open")),
            (".tool-versions", "ruby 3.2.1 system\n", Some("open")),
            (".tool-versions", "ruby path:/opt/ruby\n", Some("? path:/opt/ruby")),
            (".tool-versions", "rubyfmt 1.0\n", None),
        ] {
            let at = Folder::new("scratchcrew-managers");
            at.file(file, text);
            assert_eq!(of(&at, "").as_deref(), version, "{file}: {text}");
        }
    }

    /// The order that `mise ls --current` gives if each file names another version and the winner goes away.
    #[test]
    fn the_files_count_in_the_order_of_mise() {
        let order = [
            "mise.dev.local.toml",
            ".mise.ci.local.toml",
            ".mise/config.ci.local.toml",
            "mise.ci.local.toml",
            "mise/config.ci.local.toml",
            ".config/mise.ci.local.toml",
            ".config/mise/config.ci.local.toml",
            ".mise.local.toml",
            "mise.local.toml",
            "mise/config.local.toml",
            ".mise/config.local.toml",
            ".config/mise.local.toml",
            ".config/mise/mise.local.toml",
            ".config/mise/config.local.toml",
            "mise.dev.toml",
            ".mise.ci.toml",
            ".mise/config.ci.toml",
            "mise.ci.toml",
            "mise/config.ci.toml",
            ".config/mise.ci.toml",
            ".config/mise/config.ci.toml",
            ".mise.toml",
            "mise.toml",
            "mise/config.toml",
            "mise/conf.d/a.toml",
            "mise/conf.d/a.local.toml",
            ".mise/config.toml",
            ".mise/conf.d/a.toml",
            ".config/mise.toml",
            ".config/mise/mise.toml",
            ".config/mise/config.toml",
            ".config/mise/conf.d/b.toml",
            ".config/mise/conf.d/a.toml",
            ".tool-versions",
        ];
        let at = Folder::new("scratchcrew-managers");
        at.file(".miserc.toml", "env = ['ci', 'dev']\n");
        for (number, file) in order.iter().enumerate() {
            at.file(file, &if *file == TOOL_VERSIONS { format!("ruby 0.0.{number}\n") } else { format!("[tools]\nruby = '0.0.{number}'\n") });
        }
        let read = reads(&at.0, [at.0.as_path()]);
        for (number, file) in order.iter().enumerate() {
            assert_eq!(of(&at, "").as_deref(), Some(format!("0.0.{number}").as_str()), "{file}");
            assert!(read.iter().any(|path| at.join(file).starts_with(path)), "{file}: {read:?}");
            std::fs::remove_file(at.join(file)).unwrap();
        }
        assert_eq!(of(&at, ""), None);
    }

    #[test]
    fn the_nearest_folder_of_the_project_counts() {
        let at = Folder::new("scratchcrew-managers");
        at.file("mise.local.toml", "[tools]\nruby = '3.4.1'\n");
        at.file("app/one/x", "");
        assert_eq!(of(&at, "app/one").as_deref(), Some("3.4.1"));
        at.file("app/.tool-versions", "ruby 3.3.1\n");
        assert_eq!(of(&at, "app/one").as_deref(), Some("3.3.1"));
        assert_eq!(chosen(&at.join("app/one"), &at.join("app/one"), &["ruby"]), None, "a file outside of the project");
    }

    #[test]
    fn asdf_alone_reads_only_its_own_file() {
        let at = Folder::new("scratchcrew-managers");
        at.file("mise.toml", "[tools]\nruby = '3.4.1'\n[settings]\ndisable_tools = ['ruby']\n");
        assert_eq!(chosen_of(&at.0, &at.0, &["ruby"], &[], true), None);
        at.file(".tool-versions", "ruby 3.3.1\n");
        assert_eq!(chosen_of(&at.0, &at.0, &["ruby"], &[], true).map(text).as_deref(), Some("3.3.1"));
    }

    #[test]
    fn a_lock_file_names_the_exact_version() {
        let lock = |versions: &[&str]| versions.iter().map(|version| format!("[[tools.ruby]]\nversion = '{version}'\n")).collect::<String>();
        for (file, beside) in [
            (".mise.toml", "mise.lock"),
            ("mise.local.toml", "mise.local.lock"),
            (".mise/config.toml", ".mise/mise.lock"),
            (".config/mise.toml", ".config/mise.lock"),
            (".config/mise/conf.d/a.toml", ".config/mise/mise.lock"),
        ] {
            let at = Folder::new("scratchcrew-managers");
            at.file(file, "[tools]\nruby = '3.4'\n");
            at.file(beside, &lock(&["3.3.9", "3.4.1", "3.4.2"]));
            assert_eq!(of(&at, "").as_deref(), Some("3.4.1"), "{file}");
            at.file(file, "[tools]\nruby = 'latest'\n");
            assert_eq!(of(&at, "").as_deref(), Some("3.4.2"), "{file}");
            at.file(file, "[tools]\nruby = '3.2'\n");
            assert_eq!(of(&at, "").as_deref(), Some("3.2"), "{file}: the lock file is older");
            assert!(reads(&at.0, [at.0.as_path()]).contains(&at.join(beside)));
        }
    }

    #[test]
    fn a_lock_file_counts_only_for_what_it_was_made_for() {
        let entry = |version: &str, made_for: &str| format!("[[tools.ruby]]\nversion = '{version}'\nspecifiers = ['{made_for}']\n");
        let lock = format!("lockfile_version = 5\n{}{}", entry("3.4.1", "3.4"), entry("3.3.9", "latest"));
        for (value, settings, lock, version) in [
            ("3.4", "", lock.as_str(), "3.4.1"),
            ("3", "", &lock, "3"),
            ("latest", "", &lock, "3.3.9"),
            ("3", "", &entry("3.4.1", "3.4"), "3.4.1"),
            ("3.4", "[settings]\nlockfile = false\n", &lock, "3.4"),
            ("3.4", "[settings]\nlockfile = true\n", &lock, "3.4.1"),
        ] {
            let at = Folder::new("scratchcrew-managers");
            at.file("mise.toml", &format!("[tools]\nruby = '{value}'\n"));
            at.file("mise.local.toml", settings);
            at.file("mise.lock", lock);
            assert_eq!(of(&at, "").as_deref(), Some(version), "{value}: {settings}{lock}");
        }
    }

    /// The project names the version, and the provider starts programs of the installation.
    #[test]
    fn a_version_leads_to_no_folder_of_the_project() {
        let at = Folder::new("scratchcrew-managers");
        at.file("mise/3.4.8/bin/ruby", "");
        at.file("project/evil/bin/ruby", "");
        let absolute = at.join("project/evil").display().to_string();
        for path in [absolute.as_str(), "../project/evil", "3.4.8/../../project/evil", "..", ".", "./3.4.8"] {
            for (file, text, lock) in [
                ("mise.toml", format!("[tools]\nruby = '{path}'\n"), None),
                ("mise.toml", format!("[tools]\nruby = {{ prefix = '{path}' }}\n"), None),
                ("mise.toml", format!("[tools]\nruby = 'ours'\n[tool_alias.ruby.versions]\nours = '{path}'\n"), None),
                ("mise.toml", "[tools]\nruby = 'latest'\n".to_string(), Some(format!("[[tools.ruby]]\nversion = '{path}'\n"))),
                (".tool-versions", format!("ruby {path}\n"), None),
            ] {
                let project = at.join("project");
                at.file(&format!("project/{file}"), &text);
                if let Some(lock) = &lock {
                    at.file("project/mise.lock", lock);
                }
                let choice = chosen_of(&project, &project, &["ruby"], &[at.join("mise")], false).unwrap();
                assert!(matches!(choice, Choice::Unreadable(_)) && choice.program("ruby").is_none(), "{file}: {text}{lock:?}: {choice:?}");
                std::fs::remove_file(project.join(file)).unwrap();
            }
            std::fs::remove_file(at.join("project/mise.lock")).unwrap();
        }
    }

    #[test]
    fn a_choice_finds_its_installation() {
        let at = Folder::new("scratchcrew-managers");
        for version in ["1.9.0", "1.10.2", "1.10.11", "2.0.0"] {
            at.file(&format!("mise/{version}/bin/tool"), "");
        }
        at.file("root/tool", "");
        std::os::unix::fs::symlink("./1.10.2", at.join("mise/1.10")).unwrap();
        std::os::unix::fs::symlink(at.join("root"), at.join("mise/3.0.0")).unwrap();
        std::os::unix::fs::symlink("./3.0.0", at.join("mise/latest")).unwrap();
        at.file("asdf/4.0.0/archive/bin/tool", "");
        let installed = [at.join("mise"), at.join("asdf")];
        for (value, version, program) in [
            ("1.9.0", "1.9.0", Some("mise/1.9.0/bin/tool")),
            ("1.10", "1.10.2", Some("mise/1.10.2/bin/tool")),
            ("prefix:1", "1.10.11", Some("mise/1.10.11/bin/tool")),
            ("latest", "3.0.0", Some("mise/3.0.0/tool")),
            ("4", "4.0.0", Some("asdf/4.0.0/archive/bin/tool")),
            ("1.1", "1.1", None),
        ] {
            let choice = resolved(value, &[], &installed);
            assert_eq!((choice.version(), choice.program("tool")), (Some(version), program.map(|program| at.join(program))), "{value}");
        }
    }
}
