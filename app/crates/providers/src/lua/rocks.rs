//! The files that LuaRocks keeps for a rock: its rockspec, and its place in a tree of installed rocks.
//! All rocks of a tree put their modules into one folder, and the `rock_manifest` of each one says
//! which files are its own.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use ring::digest::{Context as Digest, SHA256};

use super::data::{self, Table, Value};
use super::version::{Dependency, newest};
use super::{files, is_name, is_version};
use crate::registry::{LARGEST_SOURCE, hex};

/// What a rockspec says, as far as it can be read without running it.
#[derive(Debug, Default)]
pub(super) struct Rockspec {
    /// The name in small letters, from the name of the file if Lua computes it.
    pub(super) package: Option<String>,
    /// The rocks that the code and its tests use, without Lua itself. None if the file computes them.
    pub(super) dependencies: Option<Vec<Dependency>>,
    /// The line of the dependencies for Lua itself.
    pub(super) lua: Option<Dependency>,
    /// The address of the code, and the tag or branch there.
    pub(super) code: Option<String>,
    pub(super) reference: Option<String>,
    /// The MD5 checksum of the file at the address.
    pub(super) md5: Option<String>,
    /// True if only Lua can give one of these fields.
    pub(super) is_computed: bool,
    pub(super) homepage: Option<String>,
}

impl Rockspec {
    pub(super) fn read(path: &Path) -> Result<Rockspec> {
        let spec = Rockspec::parse(&files::text(path)?).with_context(|| format!("cannot read {}", path.display()))?;
        Ok(Rockspec { package: spec.package.or_else(|| Some(named(path)?.0)), ..spec })
    }

    fn parse(text: &str) -> Result<Rockspec> {
        let file = data::read(text)?;
        let (used, tests) = (lines(file.globals.get("dependencies")), lines(file.globals.get("test_dependencies")));
        let mut dependencies = used.zip(tests).map(|(used, tests)| used.into_iter().chain(tests).collect::<Vec<_>>());
        let lua = dependencies.iter().flatten().find(|d| d.name == "lua").cloned();
        if let Some(dependencies) = &mut dependencies {
            dependencies.retain(|d| d.name != "lua");
        }
        let of = |table: &str, name: &str| file.table(table).and_then(|t| t.text(name)).map(String::from);
        let is_literal = |name: &str| match file.table("source").and_then(|source| source.named.get(name)) {
            Some(value) => matches!(value, Value::Text(_) | Value::Nil),
            None => file.globals.get("source").is_none_or(|source| source.table().is_some()),
        };
        Ok(Rockspec {
            is_computed: !["url", "tag", "branch", "md5"].into_iter().all(is_literal),
            package: file.text("package").map(str::to_lowercase),
            dependencies,
            lua,
            code: of("source", "url"),
            reference: of("source", "tag").or_else(|| of("source", "branch")),
            md5: of("source", "md5"),
            homepage: of("description", "homepage"),
        })
    }
}

/// The names that LuaRocks has for this system, in the order in which it reads their fields.
const PLATFORMS: &[&str] = if cfg!(target_os = "macos") { &["unix", "bsd", "macosx"] } else { &["unix", "linux"] };

/// The dependencies in a field of a rockspec. None if Lua computes one of them, or if a place in the list
/// is empty: then LuaRocks itself can stop there or go on. The part for a platform replaces the line at the
/// same place, and LuaRocks reads no field with another name.
fn lines(field: Option<&Value>) -> Option<Vec<Dependency>> {
    let Some(field) = field else { return Some(Vec::new()) };
    let table = field.table()?;
    let mut places = numbered(table);
    if let Some(platforms) = table.named.get("platforms") {
        let platforms = platforms.table()?;
        for part in PLATFORMS.iter().filter_map(|name| platforms.named.get(*name)) {
            places.extend(numbered(part.table()?));
        }
    }
    if !places.keys().copied().eq(1..=places.len()) {
        return None;
    }
    places.into_values().map(|line| Dependency::new(line.text()?)).collect()
}

/// The values of a list by their places, also those that the file writes as `[2] = value`.
fn numbered(table: &Table) -> BTreeMap<usize, &Value> {
    let named = table.named.iter().filter_map(|(name, value)| Some((name.parse().ok()?, value)));
    named.chain(table.list.iter().enumerate().map(|(at, value)| (at + 1, value))).collect()
}

/// The name and the version in the name of a rockspec, `name-version-revision.rockspec`.
pub(super) fn named(rockspec: &Path) -> Option<(String, String)> {
    let stem = files::name(rockspec).strip_suffix(".rockspec")?.to_string();
    let (rest, revision) = stem.rsplit_once('-')?;
    let (name, version) = rest.rsplit_once('-')?;
    Some((name.to_lowercase(), format!("{version}-{revision}")))
}

/// The rocks of one version of Lua in a tree of LuaRocks.
#[derive(Debug, Clone)]
pub(super) struct Tree {
    root: PathBuf,
    /// The version of Lua, such as `5.4`.
    pub(super) lua: String,
}

/// A rock in a tree.
#[derive(Debug, Clone)]
pub(super) struct Installed {
    pub(super) tree: Tree,
    /// The name of its folder, without a namespace.
    pub(super) short: String,
    pub(super) version: String,
}

/// The files of a rock that a tree holds.
#[derive(Debug, Default)]
pub(super) struct Modules {
    /// The folder of modules of the tree.
    pub(super) folder: PathBuf,
    /// The Lua files below it.
    pub(super) lua: Vec<PathBuf>,
    pub(super) has_compiled: bool,
    /// LuaRocks renamed one of the files, so its path does not give the name of the module.
    pub(super) has_renamed: bool,
}

const ROCKS: &str = "lib/luarocks";
const MODULES: &str = "share/lua";

/// The folders of a tree that this provider reads.
pub(super) fn folders_of(root: &Path) -> [PathBuf; 2] {
    [root.join(ROCKS), root.join(MODULES)]
}

impl Tree {
    /// The tree with this root folder for one version of Lua. It can hold no rock.
    pub(super) fn at(root: &Path, lua: &str) -> Tree {
        Tree { root: root.to_path_buf(), lua: lua.into() }
    }

    /// The trees with this root folder, one for each version of Lua.
    pub(super) fn all(root: &Path) -> Vec<Tree> {
        let versions = files::entries(&root.join(ROCKS), |name| name.starts_with("rocks-"));
        versions.iter().filter_map(|folder| Some(Tree { root: root.to_path_buf(), lua: files::name(folder).strip_prefix("rocks-")?.to_string() })).collect()
    }

    fn rocks(&self) -> PathBuf {
        self.root.join(ROCKS).join(format!("rocks-{}", self.lua))
    }

    pub(super) fn modules(&self) -> PathBuf {
        self.root.join(MODULES).join(&self.lua)
    }

    pub(super) fn installed(&self) -> Vec<Installed> {
        let names = files::entries(&self.rocks(), is_name).into_iter().filter(|folder| folder.is_dir());
        names.flat_map(|folder| self.versions(&files::name(&folder))).collect()
    }

    /// The versions of a rock in this tree. The name can have a namespace, which must then be that of the rock.
    pub(super) fn versions(&self, name: &str) -> Vec<Installed> {
        let short = name.rsplit('/').next().unwrap_or(name);
        let folders = files::entries(&self.rocks().join(short), is_version).into_iter().filter(|folder| folder.is_dir());
        let rocks = folders.map(|folder| Installed { tree: self.clone(), short: short.into(), version: files::name(&folder) });
        rocks.filter(|rock| !name.contains('/') || rock.name() == name).collect()
    }

    /// The newest version of a rock that is `wanted`.
    pub(super) fn newest(&self, name: &str, wanted: impl Fn(&str) -> bool) -> Option<Installed> {
        let versions = self.versions(name);
        let best = newest(versions.iter().map(|rock| rock.version.as_str()).filter(|version| wanted(version)))?.to_string();
        versions.into_iter().find(|rock| rock.version == best)
    }

    /// The manifest that LuaRocks writes for the whole tree. Without one, LuaRocks itself does not know the
    /// rocks of the tree.
    pub(super) fn manifest(&self) -> Result<data::File> {
        let path = self.rocks().join("manifest");
        if !path.exists() {
            return Ok(data::File::default());
        }
        data::read(&files::text(&path)?).with_context(|| format!("cannot read {}", path.display()))
    }

    /// What the rocks of this tree use: the name of a rock, its version and the names that it needs. A
    /// manifest that cannot be read says nothing, and the list names it.
    pub(super) fn uses(&self) -> Vec<(String, String, Vec<String>)> {
        let file = self.manifest().unwrap_or_default();
        let names = |needed: &Table| needed.list.iter().filter_map(|one| one.table()?.text("name").map(str::to_lowercase)).filter(|name| name != "lua").collect();
        let rocks = file.table("dependencies").map(|rocks| &rocks.named).into_iter().flatten();
        rocks
            .flat_map(|(name, versions)| {
                versions.table().map(|v| &v.named).into_iter().flatten().filter_map(move |(version, needed)| Some((name.clone(), version.clone(), names(needed.table()?))))
            })
            .collect()
    }
}

impl Installed {
    fn folder(&self) -> PathBuf {
        self.tree.rocks().join(&self.short).join(&self.version)
    }

    /// The name with the namespace of the server of LuaRocks that the rock came from, if it has one.
    pub(super) fn name(&self) -> String {
        match files::text(&self.folder().join("rock_namespace")) {
            Ok(namespace) if is_name(namespace.trim()) => format!("{}/{}", namespace.trim(), self.short),
            _ => self.short.clone(),
        }
    }

    pub(super) fn rockspec(&self) -> PathBuf {
        self.folder().join(format!("{}-{}.rockspec", self.short, self.version))
    }

    /// The files that belong to this rock, from its `rock_manifest`.
    pub(super) fn modules(&self) -> Result<Modules> {
        let path = self.folder().join("rock_manifest");
        let file = data::read(&files::text(&path)?).with_context(|| format!("cannot read {}", path.display()))?;
        let manifest = file.table("rock_manifest").with_context(|| format!("{} holds no rock_manifest", path.display()))?;
        let mut lua = Vec::new();
        if let Some(table) = manifest.table("lua") {
            collect(table, Path::new(""), &mut lua);
        }
        let folder = self.tree.modules();
        let present: Vec<PathBuf> = lua.iter().filter_map(|file| [self.beside(file), file.clone()].into_iter().find(|f| folder.join(f).is_file())).collect();
        let has_renamed = present.iter().any(|file| !lua.contains(file));
        Ok(Modules { folder, lua: present, has_renamed, has_compiled: manifest.table("lib").is_some_and(|lib| !lib.named.is_empty()) })
    }

    /// The place of a module file while another rock, or another version of this one, has the file of
    /// the same name. LuaRocks then puts the name and the version of the rock in front of the path.
    fn beside(&self, file: &Path) -> PathBuf {
        let rock = format!("{}_{}", self.short, self.version).replace(['-', '.'], "_");
        PathBuf::from(format!("{rock}-{}", file.display()))
    }
}

impl Modules {
    /// The checksum of the paths and the bytes of the Lua files. The checksums of the `rock_manifest` do not
    /// count: they are of the time when LuaRocks installed the rock.
    pub(super) fn content(&self) -> Result<String> {
        let mut digest = Digest::new(&SHA256);
        for file in &self.lua {
            let path = self.folder.join(file);
            let read = || format!("cannot read {}", path.display());
            let mut bytes = Vec::new();
            // The index takes no larger file, so what follows makes no other library.
            std::fs::File::open(&path).with_context(read)?.take(LARGEST_SOURCE).read_to_end(&mut bytes).with_context(read)?;
            for part in [file.as_os_str().as_encoded_bytes(), &bytes] {
                digest.update(&part.len().to_le_bytes());
                digest.update(part);
            }
        }
        Ok(hex(digest.finish().as_ref()))
    }
}

/// The files of a folder in a `rock_manifest`: a table is a folder, and a text is the checksum of a file.
fn collect(table: &Table, folder: &Path, found: &mut Vec<PathBuf>) {
    for (name, value) in &table.named {
        if name.contains('/') || matches!(name.as_str(), "" | "." | "..") {
            continue;
        }
        match value {
            Value::Table(inner) => collect(inner, &folder.join(name), found),
            Value::Text(_) => found.push(folder.join(name)),
            Value::Number(_) | Value::Flag(_) | Value::Nil | Value::Computed => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The default branch of the repository would be another code.
    #[test]
    fn a_tag_that_only_lua_can_give_is_no_missing_tag() {
        let source = |fields: &str| Rockspec::parse(&format!("version = '1.0-2'\nsource = {fields}")).unwrap();
        for computed in ["{ url = 'a', tag = os.date() }", "{ url = 'a', branch = f(version) }", "{ url = f() }", "{ url = 'a', tag = 1.0 }", "f()"] {
            assert!(source(computed).is_computed, "{computed}");
        }
        for (literal, reference) in
            [("{ url = 'a' }", None), ("{ url = 'a', tag = nil, branch = 'b' }", Some("b")), ("{ url = 'a', tag = 'v' .. version:match('^(.-)-') }", Some("v1.0"))]
        {
            let spec = source(literal);
            assert_eq!((spec.is_computed, spec.reference.as_deref()), (false, reference), "{literal}");
        }
        assert!(!Rockspec::parse("package = 'a'").unwrap().is_computed);
    }

    #[test]
    fn a_rockspec_with_functions_still_gives_its_fields() {
        let spec = Rockspec::parse(
            "package = \"LuaSocket\"\nversion = \"3.1.0-1\"\nlocal function make(plat) return { modules = plat } end\nsource = { url = \"git+https://github.com/lunarmodules/luasocket.git\", tag = \"v3.1.0\" }\nbuild = { platforms = { unix = make('unix') } }\ndescription = { homepage = \"https://example.org\" }\ndependencies = { \"lua >= 5.1\", \"LPeg ~> 1.0\" }\ntest_dependencies = { \"busted\" }\n",
        )
        .unwrap();
        assert_eq!(spec.package.as_deref(), Some("luasocket"));
        assert_eq!((spec.code.as_deref(), spec.reference.as_deref()), (Some("git+https://github.com/lunarmodules/luasocket.git"), Some("v3.1.0")));
        assert_eq!(spec.homepage.as_deref(), Some("https://example.org"));
        assert_eq!(spec.dependencies.unwrap().iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["lpeg", "busted"]);
        assert!(spec.lua.unwrap().allows("5.4"));
    }

    #[test]
    fn dependencies_with_numbers_or_platforms_are_read_as_luarocks_does() {
        let names = |fields: &str| {
            Rockspec::parse(&format!("dependencies = {{ {fields} }}")).unwrap().dependencies.map(|all| all.into_iter().map(|d| d.name).collect::<Vec<_>>().join(" "))
        };
        for (fields, wanted) in [
            ("[1] = 'one', [2] = 'two'", Some("one two")),
            ("[2] = 'two', 'one'", Some("one two")),
            ("'one', platforms = { unix = { [2] = 'posix' }, windows = { [2] = 'winapi' } }", Some("one posix")),
            ("'one', 'two', platforms = { unix = { 'posix' } }", Some("posix two")),
            ("'one', platforms = { windows = make() }", Some("one")),
            ("'one', platforms = make()", None),
            ("'one', platforms = { unix = make() }", None),
            ("'one', platforms = { unix = { [2] = make() } }", None),
            ("'one', [3] = 'three'", None),
            ("'one', other = 'two'", Some("one")),
        ] {
            assert_eq!(names(fields).as_deref(), wanted, "{fields}");
        }
    }

    #[test]
    fn dependencies_that_lua_computes_are_unknown_and_not_empty() {
        for computed in
            ["dependencies = make()", "dependencies = { 'lpeg', 'x' .. y }", "dependencies = { 'lpeg' } table.insert(dependencies, 'x')", "dependencies = { 'no valid ~~ line' }"]
        {
            assert!(Rockspec::parse(computed).unwrap().dependencies.is_none(), "{computed}");
        }
        assert_eq!(Rockspec::parse("package = 'x'").unwrap().dependencies, Some(Vec::new()));
    }

    #[test]
    fn the_name_of_a_rockspec_holds_the_name_and_the_version() {
        assert_eq!(named(Path::new("a/lua-cjson-2.1.0.10-1.rockspec")), Some(("lua-cjson".into(), "2.1.0.10-1".into())));
        assert_eq!(named(Path::new("rockspec")), None);
        assert_eq!(named(Path::new("shop.rockspec")), None);
    }
}
