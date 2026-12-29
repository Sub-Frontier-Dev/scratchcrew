//! Lua: the rocks of LuaRocks that a project names or has installed, and the signatures of the
//! standard library. The files of LuaRocks are Lua code. This provider reads them as data (`data`) and
//! never runs them, and it does not run LuaRocks.

mod budget;
mod code;
mod data;
mod pattern;
mod project;
mod rocks;
mod signatures;
mod site;
mod system;
pub(crate) mod tokens;
mod version;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use self::project::{LOCK, Project, Runtime};
use self::rocks::{Installed, Modules, Rockspec, Tree};
use self::site::Published;
use self::version::Dependency;
use super::exact::{Exact, has_content, released};
use super::{Owners, Place, Provider, files, is_word, origin, tool, version_managers};
use scratchcrew_index::index::provider::{Library, Origin, without_mark as plain};

pub(crate) struct Lua {
    /// The root folders where the computer has Lua code for all users, in the order in which Lua looks.
    system: &'static [&'static str],
}

impl Lua {
    pub(crate) const HERE: Lua = Lua { system: &["/usr/local", "/usr"] };

    /// The roots of the trees that all projects of this computer share: that of the user comes first.
    fn shared_roots(&self) -> Result<Vec<PathBuf>> {
        Ok(std::iter::once(scratchcrew_base::paths::home()?.join(".luarocks")).chain(self.system.iter().map(PathBuf::from)).collect())
    }
}

/// The name of a rock, with or without the namespace of a user: `name` or `user/name`.
fn is_name(name: &str) -> bool {
    let part = |p: &str| is_word(p, "_", "._-");
    name.split_once('/').map_or_else(|| part(name), |(user, name)| part(user) && part(name))
}

fn is_version(version: &str) -> bool {
    is_word(version, "", "._+-")
}

/// The version of a rock with this content, which is a checksum in hexadecimal digits.
fn marked(version: &str, content: &str) -> Exact {
    // The content is known, so neither an address nor a work tree counts.
    Exact::marked(version, Some(content), "", Path::new(""))
}

fn library(name: &str, version: &str) -> Library {
    Library { ecosystem: "luarocks".into(), name: name.into(), version: version.into(), import: Some("require(\"{module=init}\")".into()), ..Default::default() }
}

fn absent(name: &str, version: &str, why: String) -> Library {
    Library { missing: Some(why), download: Some("install the dependencies of the project".into()), ..library(name, version) }
}

/// An entry that says why the rocks of the project are not known.
fn unread(why: String) -> Library {
    Library { direct: true, missing: Some(why), ..library("dependencies", "unresolved") }
}

/// A rock of a tree, with the files that are its own. `luarocks make` installs the code of a folder, so
/// two trees can have other code under the same version. LuaRocks does not note where a rock came from, and
/// a lock file names only versions. So no work tree can take over a rock from the list of another one.
fn of_tree(rock: &Installed) -> Library {
    let bare = library(&rock.name(), &rock.version);
    let exact = |modules: &Modules| -> Result<Exact> { Ok(Exact { of_tree: true, ..marked(&rock.version, &modules.content()?) }) };
    let modules = rock.modules().and_then(|modules| Ok((exact(&modules)?, modules)));
    match modules {
        Err(e) => Library { missing: Some(format!("{e:#}")), ..bare },
        Ok((_, modules)) if modules.lua.is_empty() => {
            let why = if modules.has_compiled { "only its compiled modules are installed" } else { "it installs no modules" };
            Library { without_code: true, missing: Some(why.into()), ..bare }
        }
        Ok((Exact { version, of_tree, .. }, modules)) => {
            Library { version, of_tree, source: Some(modules.folder), parts: modules.lua, import: bare.import.filter(|_| !modules.has_renamed), ..bare }
        }
    }
}

/// The trees that Lua looks into for a project, in this order, for its version of Lua.
struct Trees {
    own: Vec<Tree>,
    shared: Vec<Tree>,
    /// The Lua files of the computer that belong to no rock.
    loose: Vec<Library>,
}

impl Trees {
    fn of(here: &Lua, project: &Project) -> Result<Trees> {
        let Some(Runtime { lua, .. }) = project.runtime() else { return Ok(Trees { own: project.trees.clone(), shared: Vec::new(), loose: Vec::new() }) };
        let fits = |tree: &Tree| tree.lua == lua;
        let shared = here.shared_roots()?.iter().flat_map(|root| Tree::all(root)).filter(fits).collect();
        let loose = here.system.iter().filter_map(|root| system::modules(Path::new(root), &lua).transpose()).collect::<Result<_>>()?;
        Ok(Trees { own: project.trees.iter().filter(|tree| fits(tree)).cloned().collect(), shared, loose })
    }

    /// The first tree that has a wanted version of the rock counts, as for Lua.
    fn find(&self, name: &str, wanted: impl Fn(&str) -> bool) -> Option<Installed> {
        self.each(name, wanted).next()
    }

    /// The wanted version of a rock in each tree that has one.
    fn each(&self, name: &str, wanted: impl Fn(&str) -> bool) -> impl Iterator<Item = Installed> {
        self.own.iter().chain(&self.shared).filter_map(move |tree| tree.newest(name, &wanted))
    }
}

/// The name of a rock without its namespace.
fn short(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

/// Which rocks are direct: those that the rockspecs name. Without a rockspec that says it, those that no
/// other rock of the trees needs.
fn is_direct(project: &Project, trees: &Trees) -> impl Fn(&str) -> bool {
    let named: Option<BTreeSet<String>> = project.dependencies().map(|all| all.iter().map(|d| short(&d.name).to_string()).collect());
    let needed: BTreeSet<String> = trees.own.iter().flat_map(Tree::uses).flat_map(|(_, _, names)| names).collect();
    move |name| named.as_ref().map_or_else(|| !needed.contains(short(name)), |named| named.contains(short(name)))
}

/// The rocks of a project, each with its place in a tree. The lock file has the exact versions. It can lack
/// a rock that the rockspec names, such as one for tests. Then, and without a lock file, the installed rocks
/// are the truth.
fn listed(here: &Lua, project: &Project, own: &BTreeSet<String>) -> Result<Vec<(Library, Option<Installed>)>> {
    let trees = Trees::of(here, project)?;
    let not_installed = || match trees.loose.iter().map(|library| library.name.as_str()).collect::<Vec<_>>().join(" and ") {
        names if names.is_empty() => "not installed".to_string(),
        names => format!("not installed as a rock. If a package of the system installed it, its code is in {names}"),
    };
    let is_direct = is_direct(project, &trees);
    let present = |rock: Installed| (of_tree(&rock), Some(rock));
    let mut found: BTreeMap<String, (Library, Option<Installed>)> = BTreeMap::new();
    let lock = project.lock.as_ref().and_then(|lock| lock.as_ref().ok());
    for (name, version) in lock.into_iter().flatten().filter(|(name, _)| *name != "lua" && !own.contains(short(name))) {
        let rock = trees.find(name, |v| v == version);
        found.insert(short(name).into(), rock.map_or_else(|| (absent(name, version, not_installed()), None), present));
    }
    let dependencies = project.dependencies().unwrap_or_default();
    for name in dependencies.iter().map(|d| &d.name).filter(|name| !own.contains(short(name))) {
        if found.contains_key(short(name)) {
            continue;
        }
        let fits = |version: &str| dependencies.iter().filter(|d| d.name == *name).all(|d| d.allows(version));
        let entry = match (trees.find(name, fits), trees.find(name, |_| true)) {
            (Some(rock), _) => present(rock),
            (None, Some(other)) => (absent(name, "missing", format!("the installed version {} does not fit the rockspec", other.version)), None),
            (None, None) => (absent(name, "missing", not_installed()), None),
        };
        found.insert(short(name).into(), entry);
    }
    if lock.is_none() {
        for tree in &trees.own {
            for name in tree.installed().into_iter().map(|rock| rock.short).filter(|name| !own.contains(name)) {
                if !found.contains_key(&name) {
                    found.extend(tree.newest(&name, |_| true).map(|rock| (name, present(rock))));
                }
            }
        }
    }
    let is_whole = found.values().all(|(library, _)| library.missing.is_none()) && (lock.is_some() || project.dependencies().is_some());
    let rocks = found.into_iter().map(|(name, (library, rock))| (Library { direct: is_direct(&name), ..library }, rock));
    // Nothing else says that the project uses these files, so they count only while something is not known.
    Ok(rocks.chain(trees.loose.iter().filter(|_| !is_whole).map(|library| (library.clone(), None))).collect())
}

/// The rocks that the repository makes itself. `luarocks make` puts them into the tree of the project.
fn own_rocks(projects: &[Project]) -> BTreeSet<String> {
    projects.iter().flat_map(|p| p.rockspecs.iter().flatten()).filter_map(|spec| spec.package.clone()).collect()
}

/// Why the rocks of a project are not fully known, if files cannot be read.
fn problem(project: &Project, has_rocks: bool) -> Option<String> {
    let manifests: Vec<_> = project.trees.iter().filter_map(|tree| tree.manifest().err()).collect();
    let broken = project.lock.iter().filter_map(|lock| lock.as_ref().err()).chain(project.rockspecs.iter().filter_map(|spec| spec.as_ref().err())).chain(&manifests);
    match broken.map(|e| format!("{e:#}")).collect::<Vec<_>>().join(", and ") {
        all if !all.is_empty() => Some(all),
        _ if !has_rocks && !project.rockspecs.is_empty() && project.dependencies().is_none() => {
            Some(format!("the rockspec does not list its dependencies as plain values, and there is no {LOCK} and no installed rock"))
        }
        _ => None,
    }
}

fn standard(projects: &[Project], at: &Place) -> Result<Library> {
    let entry = |version: &str| Library { ecosystem: "lua".into(), name: "std".into(), version: version.into(), standard: true, direct: true, ..Default::default() };
    let Some(runtime) = projects.iter().find_map(Project::runtime) else {
        return Ok(Library { missing: Some("the project names no version of Lua, and no Lua is installed".into()), ..entry("unknown") });
    };
    if signatures::key(&at.cache, &runtime).is_none()
        && at.build_in.is_some()
        && let Err(e) = signatures::download(&at.cache)
    {
        eprintln!("cannot get the signatures of the standard library: {e:#}");
    }
    let bare = entry(&runtime.to_string());
    let Some(key) = signatures::key(&at.cache, &runtime) else {
        let download = "run once in the repository: scratchcrew index --build, which gets them from the Lua language server";
        return Ok(Library { missing: Some("its signatures are not here".into()), download: Some(download.into()), ..bare });
    };
    let fetch = serde_json::to_string(&key).context("a path of the cache is not UTF-8")?;
    Ok(Library { fetch: Some(fetch), ..bare })
}

impl Provider for Lua {
    fn name(&self) -> &'static str {
        "lua"
    }

    fn registry(&self) -> Option<&'static str> {
        Some("luarocks")
    }

    fn build_files(&self) -> &'static [&'static str] {
        &["*.rockspec", "luarocks.lock", ".luarocks/config-5.*.lua", ".luarocks/default-lua-version.lua", ".luarc.json"]
    }

    fn reads(&self, tree: &Path) -> Result<Vec<PathBuf>> {
        Ok(version_managers::reads(tree, project::all(tree)?.iter().map(Project::folder)))
    }

    fn build_files_not_in(&self) -> &'static [&'static str] {
        &project::SKIP
    }

    fn caches(&self) -> Result<Vec<PathBuf>> {
        Ok(self.shared_roots()?.iter().flat_map(|root| rocks::folders_of(root)).collect())
    }

    fn list(&self, at: &Place) -> Result<Vec<Library>> {
        let projects = project::all(&at.tree)?;
        if projects.is_empty() {
            return Ok(Vec::new());
        }
        let own = own_rocks(&projects);
        let mut found: BTreeMap<(String, String), Library> = BTreeMap::new();
        let mut unknown = Vec::new();
        for project in &projects {
            let rocks = listed(self, project, &own)?;
            unknown.extend(problem(project, !rocks.is_empty()).map(unread));
            for (library, _) in rocks {
                let known = found.entry((library.name.clone(), library.version.clone())).or_insert(library.clone());
                known.direct |= library.direct;
            }
        }
        if at.build_in.is_some()
            && !found.is_empty()
            && let Err(e) = Published::now(at)
        {
            eprintln!("cannot tell which rocks are public: {e:#}");
        }
        let published = Published::kept(at);
        let rocks = found.into_values().map(|library| Library { public: published.proves(&library.name, Some(plain(&library.version))), ..library });
        let found: Vec<Library> = [standard(&projects, at)?].into_iter().chain(unknown).chain(rocks).collect();
        Ok(found)
    }

    /// The rocks that these need, as far as they are installed too.
    fn related(&self, at: &Place, owners: &Owners) -> Result<Vec<Library>> {
        let projects = project::all(&at.tree)?;
        let own = own_rocks(&projects);
        let (mut told, mut found) = (BTreeSet::new(), Vec::new());
        for project in &projects {
            let listed = listed(self, project, &own)?;
            let (direct, others): (Vec<_>, Vec<_>) = listed.iter().partition(|(library, _)| library.direct);
            let named: BTreeSet<String> = direct.iter().map(|(library, _)| short(&library.name).to_string()).collect();
            let held = listed.iter().filter(|(library, _)| owners.hold(&library.name, released(&library.version), library.direct));
            for (library, rock) in held.filter_map(|(library, rock)| Some((library, rock.as_ref()?))) {
                let needed = rock.tree.uses().into_iter().find(|(name, version, _)| *name == rock.short && *version == rock.version);
                for name in needed.into_iter().flat_map(|(_, _, names)| names).filter(|name| !named.contains(name)) {
                    // The version of the project counts. A rock of a shared tree can need one that the project does not list.
                    let listed = others.iter().find(|(other, _)| short(&other.name) == name).map(|(other, _)| other.clone());
                    let Some(other) = listed.or_else(|| rock.tree.newest(&name, |_| true).map(|rock| of_tree(&rock))) else { continue };
                    if told.insert((other.name.clone(), other.version.clone())) {
                        found.push(Library { direct: false, near: Some(library.name.clone()), ..other });
                    }
                }
            }
        }
        Ok(found)
    }

    fn origin(&self, at: &Place, library: &Library) -> Result<Origin> {
        if library.standard {
            return Ok(Origin::default());
        }
        let mut installed = Vec::new();
        for project in project::all(&at.tree)? {
            installed.extend(Trees::of(self, &project)?.find(&library.name, |v| v == plain(&library.version)).map(|rock| rock.rockspec()));
        }
        let kept = site::rockspecs(at, &library.name, &library.version);
        let Some(path) = installed.into_iter().chain(kept).find(|path| path.is_file()) else { return Ok(Origin::default()) };
        let spec = Rockspec::read(&path)?;
        Ok(origin::of(spec.code.as_deref(), [spec.homepage.as_deref(), None]))
    }

    /// The whole list of the server answers, so that it learns no name.
    fn is_public(&self, ecosystem: &str, name: &str, version: &str) -> Result<bool> {
        let is_asked = ecosystem == "luarocks" && is_name(name) && is_version(plain(version)) && site::is_public();
        Ok(is_asked && Published::once()?.has(&name.to_lowercase(), Some(plain(version))))
    }

    /// The installed rock, else the source rock of luarocks.org. The name is `name` or `user/name`.
    /// A version without its revision means the newest revision.
    fn resolve(&self, at: &Place, name: &str, version: Option<&str>) -> Result<Option<Library>> {
        let (name, asked) = (name.to_lowercase(), version);
        let version = asked.map(plain);
        if !is_name(&name) {
            return Ok(None);
        }
        if let Some(version) = version.filter(|v| !is_version(v)) {
            bail!("give a version of {name} such as 3.1.0-1 or 3.1.0, not {version}");
        }
        let projects = project::all(&at.tree)?;
        let locked = projects.iter().find_map(|p| p.lock.as_ref()?.as_ref().ok()?.get(short(&name)).cloned());
        let wanted = version.map(String::from).or(locked);
        let of = |project: &Project| -> Vec<Dependency> { project.dependencies().into_iter().flatten().filter(|d| short(&d.name) == short(&name)).cloned().collect() };
        // Two projects of a repository can need versions that exclude each other.
        let needed = projects.iter().map(of).find(|needed| !needed.is_empty()).unwrap_or_default();
        let fits = |have: &str| match &wanted {
            Some(wanted) => have == wanted || version::split_revision(have).0 == wanted,
            None => needed.iter().all(|d| d.allows(have)),
        };
        for project in &projects {
            // A rock with only compiled modules has its code in its source rock.
            let is_meant = |library: &Library| library.missing.is_none() && asked.is_none_or(|asked| has_content(asked, &library.version));
            if let Some(library) = Trees::of(self, project)?.each(&name, fits).map(|rock| of_tree(&rock)).find(is_meant) {
                return Ok(Some(library));
            }
        }
        // The list of the server can say that a rock of the project is public.
        let published = at.is_private().then(|| Published::now(at).with_context(|| format!("nothing says that {name} {} is public", asked.unwrap_or_default()))).transpose()?;
        if published.as_ref().is_some_and(|published| !published.has(&name, None)) {
            at.may_ask(&name)?;
        }
        // A rock can have a mark on the server too: its code can come from the address in its rockspec, and a
        // version in development moves on. So `resolved` compares the mark with what the server gives.
        let lua = projects.iter().find_map(Project::runtime).map(|runtime| runtime.lua);
        let served = site::version(&name, wanted.as_deref(), &needed, lua.as_deref()).and_then(|version| {
            // The project can have a rock of its own under the name of a public one.
            if published.is_some_and(|published| !published.has(&name, Some(&version))) {
                bail!("luarocks.org has no {name} {version}");
            }
            site::get(at, &name, &version)
        });
        match asked {
            Some(asked) => served.with_context(|| format!("no rock that is installed here is {name} {asked}")).map(Some),
            None => served.map(Some),
        }
    }

    /// Writes the signatures of the standard library.
    fn fetch(&self, key: &str, target: &Path) -> Result<()> {
        signatures::write(&serde_json::from_str(key).context("the key names no version of Lua")?, target)
    }
}

#[cfg(test)]
mod tests;
