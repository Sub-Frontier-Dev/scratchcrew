//! What a repository says about its Lua code: the rocks that it names, their exact versions, the trees
//! of LuaRocks in it, and its version of Lua.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::data;
use super::rocks::{Rockspec, Tree, named};
use super::version::{Dependency, Version, split_revision};
use super::{files, is_name, is_version, tool};
use crate::version_managers::{self, Choice};

/// Code of others, installed rocks, and rockspecs that only a test reads.
pub(super) const SKIP: [&str; 13] =
    ["node_modules", "lua_modules", "vendor", "third_party", "deps", files::DEPS_OF_CMAKE, "target", "build", "spec", "test", "tests", "testdata", "fixtures"];
/// The folders beside the code where a project can keep its rockspecs. LuaRocks looks there too.
const ROCKSPEC_FOLDERS: [&str; 2] = ["rockspec", "rockspecs"];
pub(super) const LOCK: &str = "luarocks.lock";
const SETTINGS: &str = ".luarocks";
const SERVER_SETTINGS: &str = ".luarc.json";
/// The versions that this provider knows, oldest first.
const VERSIONS: [&str; 5] = ["5.1", "5.2", "5.3", "5.4", "5.5"];

/// A version of Lua. LuaJIT has the language of Lua 5.1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Runtime {
    pub(super) lua: String,
    pub(super) jit: bool,
}

impl Runtime {
    /// From the choice of a version manager, such as `5.4.7` or `luajit-2.1.0-beta3`.
    fn of_manager(version: &str) -> Option<Runtime> {
        let series = version.splitn(3, '.').take(2).collect::<Vec<_>>().join(".");
        Runtime::new(if version.to_lowercase().starts_with("luajit") { "LuaJIT" } else { &series })
    }

    /// From `5.4`, `Lua 5.4`, `5.4-1` or `LuaJIT`.
    fn new(text: &str) -> Option<Runtime> {
        let text = text.trim();
        if text == "LuaJIT" {
            return Some(Runtime { lua: "5.1".into(), jit: true });
        }
        let (number, _) = split_revision(text.strip_prefix("Lua ").unwrap_or(text));
        VERSIONS.contains(&number).then(|| Runtime { lua: number.into(), jit: false })
    }
}

impl std::fmt::Display for Runtime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.lua)?;
        if self.jit { f.write_str("-luajit") } else { Ok(()) }
    }
}

/// One folder of the repository with Lua code of its own.
#[derive(Debug)]
pub(super) struct Project {
    /// Its folder and those above it in the repository, the nearest first. LuaRocks goes up from the work
    /// folder to the settings and the installed rocks, so the packages of one repository can share them.
    folders: Vec<PathBuf>,
    /// The folder of the repository.
    root: PathBuf,
    /// The rockspec of each rock that the project makes, or why it cannot be read.
    pub(super) rockspecs: Vec<Result<Rockspec>>,
    /// The exact versions of the lock file, or why it cannot be read.
    pub(super) lock: Option<Result<BTreeMap<String, String>>>,
    /// The trees of all `folders`, in their order.
    pub(super) trees: Vec<Tree>,
}

/// The Lua projects of a repository. A Lua file alone makes none.
pub(super) fn all(root: &Path) -> Result<Vec<Project>> {
    let mut rockspecs: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
    for file in files::of_project(root, &SKIP, files::DEPTH, &|name| name.ends_with(".rockspec") || name == LOCK)? {
        let beside = file.parent().unwrap_or(root);
        let is_apart = beside != root && ROCKSPEC_FOLDERS.contains(&files::name(beside).as_str());
        let folder = if is_apart { beside.parent().unwrap_or(root) } else { beside };
        let known = rockspecs.entry(folder.into()).or_default();
        if files::name(&file) != LOCK {
            known.push(file);
        }
    }
    // The other marks of a project have no name that fits only Lua, so they count only at the top.
    rockspecs.entry(root.into()).or_default();
    let projects = rockspecs.into_iter().map(|(folder, rockspecs)| Project::read(root, &folder, &rockspecs));
    Ok(projects.filter(|p| !p.rockspecs.is_empty() || p.lock.is_some() || !p.trees.is_empty() || p.named_runtime().is_some()).collect())
}

impl Project {
    fn read(root: &Path, folder: &Path, rockspecs: &[PathBuf]) -> Project {
        let folders: Vec<PathBuf> = folder.ancestors().take_while(|above| above.starts_with(root)).map(PathBuf::from).collect();
        let lock = Some(folder.join(LOCK)).filter(|file| file.is_file()).map(|file| read_lock(&file));
        let trees = folders.iter().flat_map(|folder| files::entries(folder, |_| true)).flat_map(|tree| Tree::all(&tree)).collect();
        Project { rockspecs: newest(rockspecs).into_iter().map(|file| Rockspec::read(&file)).collect(), lock, trees, folders, root: root.into() }
    }

    /// The rocks that the rockspecs name. None without a rockspec that says it.
    pub(super) fn dependencies(&self) -> Option<Vec<&Dependency>> {
        let is_known = !self.rockspecs.is_empty() && self.rockspecs.iter().all(|spec| spec.as_ref().is_ok_and(|spec| spec.dependencies.is_some()));
        is_known.then(|| self.rockspecs.iter().flatten().flat_map(|spec| spec.dependencies.iter().flatten()).collect())
    }

    /// The version of Lua that the project names: in the settings of LuaRocks, in its lock file, in the
    /// settings of the Lua language server, or through the only version of its installed rocks.
    fn named_runtime(&self) -> Option<Runtime> {
        let configured = self.folders.iter().find_map(|folder| {
            let default = settings(folder, "default-lua-version.lua").and_then(|file| Runtime::new(file.returned?.text()?));
            default.or_else(|| VERSIONS.iter().rev().find(|v| folder.join(SETTINGS).join(format!("config-{v}.lua")).is_file()).and_then(|v| Runtime::new(v)))
        });
        let locked = || Runtime::new(self.lock.as_ref()?.as_ref().ok()?.get("lua")?);
        let server = self.folders.iter().find_map(|folder| server_runtime(folder));
        let installed = || Runtime::new(&self.trees.first().filter(|first| self.trees.iter().all(|tree| tree.lua == first.lua))?.lua);
        let runtime = configured.or_else(locked).or_else(|| server.clone()).or_else(installed)?;
        // LuaRocks counts LuaJIT as Lua 5.1. Its settings name the program, and those of the language server the version.
        let runs_jit = || {
            self.folders
                .iter()
                .find_map(|folder| settings(folder, "config-5.1.lua"))
                .is_some_and(|file| file.text("lua_interpreter").is_some_and(|program| program.starts_with("luajit")))
        };
        let jit = runtime.jit || runtime.lua == "5.1" && (server.is_some_and(|s| s.jit) || runs_jit());
        Some(Runtime { jit, ..runtime })
    }

    /// The folder of its files.
    pub(super) fn folder(&self) -> &Path {
        self.folders.first().unwrap_or(&self.root)
    }

    /// The version of Lua of the project. What version managers run counts after the files of Lua itself. If the
    /// project names only a range, the installed Lua counts if it is in the range, else the newest version of the
    /// range.
    pub(super) fn runtime(&self) -> Option<Runtime> {
        if let Some(named) = self.named_runtime() {
            return Some(named);
        }
        let chosen = |names: &[&str]| version_managers::chosen(&self.root, self.folder(), names);
        match chosen(&["lua"]) {
            Some(Choice::Version(version, _)) => return Runtime::of_manager(&version),
            Some(Choice::Unreadable(_)) => return None,
            // The plugin of asdf has capital letters.
            None if chosen(&["luajit", "luaJIT"]).is_some() => return Runtime::new("LuaJIT"),
            Some(Choice::Open) | None => {}
        }
        let ranges: Vec<&Dependency> = self.rockspecs.iter().flatten().filter_map(|spec| spec.lua.as_ref()).filter(|lua| !lua.is_open()).collect();
        choose(&ranges, installed_runtimes())
    }
}

/// A file of the settings of LuaRocks. One that is absent or broken names no version, and the next place counts.
fn settings(folder: &Path, name: &str) -> Option<data::File> {
    files::text(&folder.join(SETTINGS).join(name)).ok().and_then(|text| data::read(&text).ok())
}

fn choose(ranges: &[&Dependency], mut installed: impl Iterator<Item = Runtime>) -> Option<Runtime> {
    let fits = |version: &str| ranges.iter().all(|range| range.allows(version));
    let mut fitting = VERSIONS.iter().rev().filter(|v| fits(v));
    let newest = fitting.next().filter(|_| !ranges.is_empty()).and_then(|v| Runtime::new(v));
    if newest.is_some() && fitting.next().is_none() {
        return newest;
    }
    installed.find(|runtime| fits(&runtime.lua)).or(newest)
}

/// Each Lua on this computer, asked outside the repository, the one with the plain name first. Many systems have
/// only names with a version, because their packages of several versions can be there at the same time.
fn installed_runtimes() -> impl Iterator<Item = Runtime> {
    let with_version = VERSIONS.iter().rev().flat_map(|v| [format!("lua{v}"), format!("lua{}", v.replace('.', "")), format!("lua-{v}")]);
    let programs = ["lua", "luajit"].map(String::from).into_iter().chain(with_version);
    programs.filter_map(|name| Runtime::new(&tool::ask(&tool::which(&name)?, &["-e", "print(jit and 'LuaJIT' or _VERSION)"], &[("LUA_INIT", "")])))
}

/// The settings of the Lua language server, which many projects without LuaRocks have. The name of
/// a setting is one text or a path of tables.
#[derive(Deserialize)]
struct ServerSettings {
    #[serde(rename = "runtime.version", alias = "Lua.runtime.version")]
    version: Option<String>,
    runtime: Option<ServerRuntime>,
}

#[derive(Deserialize)]
struct ServerRuntime {
    version: Option<String>,
}

fn server_runtime(folder: &Path) -> Option<Runtime> {
    let text = files::text(&folder.join(SERVER_SETTINGS)).ok()?;
    // The language server also reads comments. Such a file names no version here.
    let settings: ServerSettings = serde_json::from_str(&text).ok()?;
    Runtime::new(&settings.version.or(settings.runtime.and_then(|runtime| runtime.version))?)
}

/// The newest rockspec of each rock, which is the one that LuaRocks takes. Many projects keep one for
/// each release.
fn newest(rockspecs: &[PathBuf]) -> Vec<PathBuf> {
    let mut found: BTreeMap<String, (Version, &PathBuf)> = BTreeMap::new();
    for file in rockspecs {
        let (name, version) = named(file).unwrap_or_default();
        let version = Version::new(&version);
        if found.get(&name).is_none_or(|(other, _)| other.compare(&version).is_lt()) {
            found.insert(name, (version, file));
        }
    }
    found.into_values().map(|(_, file)| file.clone()).collect()
}

/// The exact versions of a lock file. LuaRocks writes one table for each kind of dependency, and leaves
/// out the tables without an entry.
fn read_lock(path: &Path) -> Result<BTreeMap<String, String>> {
    let read = || format!("cannot read {LOCK}");
    let file = data::read(&files::text(path)?).with_context(read)?;
    let tables = file.returned.as_ref().and_then(data::Value::table).context("it returns no table").with_context(read)?;
    let mut found = BTreeMap::new();
    // The last table counts for a rock of several ones: the versions with which the code itself runs.
    for kind in ["build_dependencies", "test_dependencies", "dependencies"] {
        let Some(value) = tables.named.get(kind) else { continue };
        let locked = value.table().with_context(|| format!("the file computes its table `{kind}`")).with_context(read)?;
        let versions = locked.named.iter().filter_map(|(name, version)| Some((name.to_lowercase(), version.text()?.to_string())));
        found.extend(versions.filter(|(name, version)| is_name(name) && is_version(version)));
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    fn runtime(folder: &Folder) -> Option<String> {
        all(&folder.0).unwrap().first()?.named_runtime().map(|r| r.to_string())
    }

    #[test]
    fn the_settings_nearest_to_luarocks_name_the_version_of_lua() {
        let at = Folder::new("scratchcrew-lua");
        at.file("tool.lua", "return {}");
        assert_eq!(all(&at.0).unwrap().len(), 0, "one Lua file makes no project");
        at.file("env/lib/luarocks/rocks-5.2/x/1.0-1/rock_manifest", "");
        assert_eq!(runtime(&at).as_deref(), Some("5.2"));
        at.file(".luarc.json", r#"{"runtime": {"version": "LuaJIT"}, "diagnostics.globals": ["vim"]}"#);
        assert_eq!(runtime(&at).as_deref(), Some("5.1-luajit"));
        at.file(".luarc.json", r#"{"runtime.version": "Lua 5.3"}"#);
        assert_eq!(runtime(&at).as_deref(), Some("5.3"));
        at.file("luarocks.lock", "return { dependencies = { lua = \"5.4-1\" } }");
        assert_eq!(runtime(&at).as_deref(), Some("5.4"));
        at.file(".luarocks/config-5.1.lua", "lua_interpreter = \"luajit\"");
        assert_eq!(runtime(&at).as_deref(), Some("5.1-luajit"));
        at.file(".luarocks/default-lua-version.lua", "return \"5.5\"");
        assert_eq!(runtime(&at).as_deref(), Some("5.5"));
    }

    #[test]
    fn a_version_manager_names_the_version_before_the_range_of_the_rockspec() {
        for (version, wanted) in [("5.3.6", "5.3"), ("5.4", "5.4"), ("luajit-2.1.0-beta3", "5.1-luajit")] {
            let at = Folder::new("scratchcrew-lua");
            at.file("packages/a/a-1.0-1.rockspec", "dependencies = { 'lua >= 5.1' }");
            at.file("mise.toml", &format!("[tools]\nlua = '{version}'\n"));
            assert_eq!(all(&at.0).unwrap()[0].runtime().unwrap().to_string(), wanted);
            at.file(".luarc.json", r#"{"runtime.version": "Lua 5.2"}"#);
            assert_eq!(all(&at.0).unwrap()[0].runtime().unwrap().to_string(), "5.2");
        }
    }

    #[test]
    fn luajit_of_a_version_manager_is_the_lua_of_a_project() {
        for (file, text) in [("mise.toml", "[tools]\nluajit = '2.1'\n"), (".tool-versions", "luaJIT 2.1.0-beta3\n"), (".config/mise/config.toml", "[tools]\nluajit = 'latest'\n")] {
            let at = Folder::new("scratchcrew-lua");
            at.file("packages/a/a-1.0-1.rockspec", "dependencies = { 'lua >= 5.1' }");
            at.file(file, text);
            assert_eq!(all(&at.0).unwrap()[0].runtime().unwrap().to_string(), "5.1-luajit", "{file}");
        }
    }

    #[test]
    fn the_nearest_folder_with_settings_counts_for_a_project_in_a_subfolder() {
        let at = Folder::new("scratchcrew-lua");
        at.file("packages/a/a-1.0-1.rockspec", "dependencies = { 'lua >= 5.1' }");
        let runtime = || all(&at.0).unwrap().last().unwrap().named_runtime().map(|r| r.to_string());
        // Of a folder outside of the repository.
        at.file("packages/.luarc.json", r#"{"runtime.version": "Lua 5.2"}"#);
        assert_eq!(all(&at.0.join("packages/a")).unwrap().last().unwrap().named_runtime(), None);
        assert_eq!(runtime().as_deref(), Some("5.2"));
        at.file(".luarocks/config-5.1.lua", "lua_interpreter = \"luajit\"");
        assert_eq!(runtime().as_deref(), Some("5.1-luajit"));
        at.file(".luarocks/default-lua-version.lua", "return \"5.4\"");
        assert_eq!(runtime().as_deref(), Some("5.4"));
        at.file("packages/a/.luarocks/config-5.3.lua", "");
        assert_eq!(runtime().as_deref(), Some("5.3"));
    }

    #[test]
    fn a_range_of_versions_takes_the_installed_lua_or_the_newest() {
        let (wide, narrow, none) = (Dependency::new("lua >= 5.1, < 5.5").unwrap(), Dependency::new("lua ~> 5.3").unwrap(), Dependency::new("lua > 6").unwrap());
        let version = |ranges: &[&Dependency], installed: &str| choose(ranges, installed.split(',').filter_map(Runtime::new)).map(|r| r.to_string());
        assert_eq!(version(&[&wide], "Lua 5.2").as_deref(), Some("5.2"));
        assert_eq!(version(&[&wide], "LuaJIT").as_deref(), Some("5.1-luajit"));
        assert_eq!(version(&[&wide], "Lua 5.5").as_deref(), Some("5.4"));
        assert_eq!(version(&[&wide], "").as_deref(), Some("5.4"));
        assert_eq!(version(&[&wide, &narrow], "Lua 5.4").as_deref(), Some("5.3"));
        assert_eq!(version(&[&wide, &narrow], "Lua 5.5,Lua 5.4,Lua 5.3").as_deref(), Some("5.3"), "one that fits behind others");
        assert_eq!(version(&[&wide], "Lua 5.5,Lua 5.1").as_deref(), Some("5.1"));
        assert_eq!(version(&[&none], "Lua 5.4"), None);
        assert_eq!(version(&[], "Lua 5.4").as_deref(), Some("5.4"));
        assert_eq!(version(&[], ""), None);
    }

    #[test]
    fn a_project_with_many_rockspecs_has_the_newest_of_each_rock() {
        let at = Folder::new("scratchcrew-lua");
        for (file, needs) in [("shop-1.0-1", "old"), ("shop-1.10-1", "new"), ("shop-1.9-1", "middle"), ("pay-scm-1", "pay-needs"), ("pay-2.0-1", "pay-old")] {
            at.file(&format!("rockspecs/{file}.rockspec"), &format!("dependencies = {{ '{needs}' }}"));
        }
        at.file("vendor/other/other-1.0-1.rockspec", "dependencies = { 'foreign' }");
        at.file("parts/tool/tool-1.0-1.rockspec", "dependencies = {");
        let projects = all(&at.0).unwrap();
        assert_eq!(projects.len(), 2);
        assert_eq!(projects[0].dependencies().unwrap().iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["pay-needs", "new"]);
        assert!(projects[1].rockspecs[0].is_err() && projects[1].dependencies().is_none());
    }
}
