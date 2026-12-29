//! C and C++: the headers of the compiler in use, the libraries that CMake, Meson, Conan and vcpkg download
//! with their sources, and the headers of the libraries of the system. There is no registry and no lock file
//! for all of them, so the provider reads what a build leaves behind, the files of pkg-config and the
//! packages of the distribution. Only with a build folder it runs a build tool or a package manager.

mod build;
mod cmake;
mod compiler;
mod conan;
mod conan_home;
mod conan_store;
mod database;
mod distribution;
mod external;
mod fetched;
mod first_look;
mod home;
mod inputs;
mod logins;
mod mentions;
mod packages;
mod patches;
mod pkgconfig;
mod proof;
mod sources;
mod standard;
mod system;
#[cfg(test)]
mod tests;
mod vcpkg;
mod versions;
mod wraps;
mod xmake;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use self::build::Facts;
use self::compiler::{Invocation, Search};
use self::distribution::Distribution;
use self::sources::Include;
use self::system::{System, Used};
use super::{Owners, Place, Provider, add_unlisted, files, origin, reads, set};
use scratchcrew_index::index::provider::{Library, Origin};

pub(crate) struct C;

/// The ecosystem of the libraries of both languages, as one library often serves both.
const ECOSYSTEM: &str = "c";

/// Folders without build files or code of the project itself.
const SKIP: [&str; 5] = ["node_modules", "target", "CMakeFiles", cmake::DEPS, vcpkg::INSTALLED];
/// What the provider reads of a build of the user.
const STATES: [&str; 2] = [database::NAME, cmake::CACHE];
/// Sources lie deeper than the build files that name them.
const SOURCE_DEPTH: usize = 8;

const BUILD_FILES: [&str; 25] = [
    "CMakeLists.txt",
    "*.cmake",
    "meson.build",
    "meson.options",
    "meson_options.txt",
    "*.wrap",
    "conanfile.*",
    "conandata.yml",
    "conan.lock",
    "vcpkg.json",
    "vcpkg-configuration.json",
    "configure.ac",
    "configure.in",
    "Makefile.am",
    xmake::FILE,
    "premake5.lua",
    proof::SHARED[0],
    proof::SHARED[1],
    proof::SHARED[2],
    proof::SHARED[3],
    proof::SHARED[4],
    proof::SHARED[5],
    proof::SHARED[6],
    proof::SHARED[7],
    database::NAME,
];

fn is_build_file(name: &str) -> bool {
    has_name(&BUILD_FILES, name)
}

fn has_name(patterns: &[&str], name: &str) -> bool {
    patterns.iter().any(|pattern| match pattern.split_once('*') {
        Some((start, end)) => name.len() > start.len() + end.len() && name.starts_with(start) && name.ends_with(end),
        None => name == *pattern,
    })
}

/// The files of a project in C or C++.
#[derive(Debug, Default)]
struct Project {
    tree: PathBuf,
    /// The build files that a person writes.
    build_files: Vec<PathBuf>,
    wraps: Vec<PathBuf>,
    databases: Vec<PathBuf>,
    patches: Vec<PathBuf>,
    /// The configured build folders of CMake.
    builds: Vec<PathBuf>,
    /// The code and the headers of the project itself.
    sources: Vec<PathBuf>,
}

impl Project {
    fn can_need_of_xmake(&self) -> Result<bool> {
        for path in self.build_files.iter().filter(|path| files::name(path) == xmake::FILE) {
            if xmake::can_need(&files::text(path)?) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// None for a project in another language: it has no build file of C or C++, or no code.
    fn of(tree: &Path) -> Result<Option<Project>> {
        let found = files::of_project_and_builds(tree, &SKIP, files::DEPTH, &|name| is_build_file(name) || name == cmake::CACHE, &STATES)?;
        let named = |name: &str| found.iter().filter(|path| files::name(path) == name).cloned().collect::<Vec<_>>();
        let mut databases = named(database::NAME);
        // Many projects have a link at the root to the file in the build folder.
        databases.extend(tree.join(database::NAME).canonicalize().ok().filter(|path| path.is_file() && !databases.contains(path)));
        let wraps: Vec<PathBuf> = found.iter().filter(|path| path.extension().is_some_and(|end| end == "wrap")).cloned().collect();
        let mut foreign: Vec<PathBuf> = wraps::of_meson(&wraps, tree)?.into_iter().map(|library| library.source).collect();
        let builds: Vec<PathBuf> = named(cmake::CACHE).iter().filter_map(|path| path.parent()).map(Path::to_path_buf).collect();
        // Another tool can write a database into its folder for builds. Next to a build file, it is that of a project.
        let has_build_file = |folder: &Path| found.iter().any(|path| path.parent() == Some(folder) && !STATES.contains(&files::name(path).as_str()));
        foreign.extend(databases.iter().filter_map(|path| path.parent()).filter(|folder| *folder != tree && !has_build_file(folder)).map(Path::to_path_buf));
        let is_own = |path: &PathBuf| !foreign.iter().any(|folder| path.starts_with(folder));
        let written = found.iter().filter(|path| is_own(path) && !STATES.contains(&files::name(path).as_str()));
        let build_files = proof::of_c(written.cloned().collect())?;
        if build_files.is_empty() && databases.is_empty() {
            return Ok(None);
        }
        let sources: Vec<PathBuf> = files::of_project(tree, &SKIP, SOURCE_DEPTH, &sources::is_source)?.into_iter().filter(is_own).collect();
        let patches = patches::of_project(tree)?.into_iter().filter(is_own).collect();
        Ok(Some(Project { tree: tree.to_path_buf(), build_files, patches, wraps, databases, builds, sources }).filter(|project| !project.sources.is_empty()))
    }

    fn cmake_texts(&self) -> Result<cmake::Texts> {
        let of_cmake: Vec<&PathBuf> = self.build_files.iter().filter(|path| ["txt", "cmake"].iter().any(|end| path.extension().is_some_and(|own| own == *end))).collect();
        let folders = of_cmake.iter().filter_map(|path| path.parent()).map(Path::to_path_buf).collect();
        Ok(cmake::Texts { tree: self.tree.clone(), folders, cmake: of_cmake.into_iter().map(|path| Ok(cmake::without_comments(&files::text(path)?))).collect::<Result<_>>()? })
    }

    /// The compiler of a project whose build is not known.
    fn usual_compiler(&self) -> Option<Invocation> {
        let is_cpp = |path: &PathBuf| sources::is_cpp(&files::name(path));
        Invocation::usual(self.sources.iter().any(|path| is_cpp(path) == Some(true)) || !self.sources.iter().any(|path| is_cpp(path) == Some(false)))
    }

    /// What the files of the project include and what is no file of the project.
    fn includes(&self) -> BTreeSet<Include> {
        let mut own: BTreeMap<String, Vec<&PathBuf>> = BTreeMap::new();
        for path in &self.sources {
            own.entry(files::name(path)).or_default().push(path);
        }
        let is_own = |include: &Include| {
            let path = Path::new(&include.path);
            let inside: PathBuf = path.components().filter(|part| matches!(part, std::path::Component::Normal(_))).collect();
            own.get(&files::name(path)).is_some_and(|files| files.iter().any(|file| file.ends_with(&inside)))
        };
        let all: BTreeSet<Include> = self.sources.iter().flat_map(|path| sources::included_by(path)).collect();
        all.into_iter().filter(|include| include.is_next || !is_own(include)).collect()
    }
}

/// The libraries of the system that a project uses.
#[derive(Default)]
struct OfSystem {
    used: Vec<Used>,
    /// The build has its own version of another one, and the list has no entry of that name.
    is_unnamed: bool,
}

/// What a project uses: the build facts, the compiler and why one of them is not known.
struct Seen {
    project: Project,
    facts: Option<Facts>,
    failure: Option<String>,
    is_cpp: bool,
    search: Result<(Invocation, Search), String>,
}

impl Seen {
    fn of(at: &Place) -> Result<Option<Seen>> {
        let Some(project) = Project::of(&at.tree)? else { return Ok(None) };
        let closed = scratchcrew_web::reach::refusal_for_unnamed_site().is_some();
        let (facts, failure) = build::facts(at, &project, closed)?;
        let call = facts.as_ref().and_then(|facts| facts.compiler.clone()).or_else(|| project.usual_compiler());
        let is_cpp = call.as_ref().is_none_or(|call| call.is_cpp);
        let kept = facts.as_ref().and_then(|facts| facts.search.clone());
        let search = match call {
            Some(call) => call.search(&at.tree, at.build_in.is_some()).map_err(|e| format!("{e:#}")).or_else(|why| kept.ok_or(why)).map(|search| (call, search)),
            None => Err("there is no C or C++ compiler on PATH".to_string()),
        };
        Ok(Some(Seen { project, facts, failure, is_cpp, search }))
    }

    /// The libraries of the system, for the folders that the compiler searches.
    fn packages(&self) -> Vec<pkgconfig::Package> {
        let Ok((_, search)) = &self.search else { return Vec::new() };
        let of_build = self.facts.iter().flat_map(|facts| &facts.includes).filter(|folder| !packages::is_of_manager(folder));
        let folders: Vec<PathBuf> = search.shared().chain(of_build).cloned().collect();
        pkgconfig::packages(&folders, &search.target)
    }

    fn system(&self) -> Result<OfSystem> {
        let Ok((_, search)) = &self.search else { return Ok(OfSystem::default()) };
        let shared: Vec<PathBuf> = search.shared().cloned().collect();
        let includes = self.facts.as_ref().filter(|facts| facts.compiler.is_some()).map(|facts| facts.includes.as_slice());
        let mut wanted = self.project.includes();
        // The folders of a build do not name a package that is not built, and without a build they name none. So
        // the header of such a library would seem to be that of the system.
        let hidden = |library: &fetched::Fetched| includes.is_none() || library.is_package;
        let held: Vec<PathBuf> = self.fetched()?.iter().filter(|library| hidden(library)).filter_map(|library| library.files().ok()).flatten().collect();
        wanted.retain(|include| !held.iter().any(|file| file.ends_with(&include.path)));
        let found = System::of(&self.packages(), &shared).used(&wanted, includes, &Distribution::of(Path::new("/")));
        // The build uses its own version, although nobody downloaded or installed it yet.
        let fetched = self.fetched()?;
        let absent: Vec<&str> = fetched.iter().filter(|library| library.is_package || !library.source.is_dir()).map(|library| library.name.as_str()).collect();
        let (calls, named) = match self.is_incomplete() || self.is_old() {
            true => (cmake::declared(&self.project.cmake_texts()?.cmake), packages::named(&self.project)?),
            false => Default::default(),
        };
        let has = |names: &[&str], used: &Used| used.names().any(|name| names.iter().any(|other| system::is_same_name(other, name)));
        let is_promised =
            |used: &Used| has(&named.iter().map(String::as_str).collect::<Vec<_>>(), used) || used.names().any(|name| calls.iter().any(|call| cmake::names(call, name)));
        let (of_build, used): (Vec<Used>, Vec<Used>) = found.into_iter().partition(|used| has(&absent, used) || is_promised(used));
        let is_unnamed = of_build.iter().any(|used| !has(&fetched.iter().map(|library| library.name.as_str()).collect::<Vec<_>>(), used));
        Ok(OfSystem { used, is_unnamed })
    }

    /// The libraries that the build downloads. Without a build of now, the wrap files of the project name theirs, and
    /// without any build its lock file too.
    fn fetched(&self) -> Result<Vec<fetched::Fetched>> {
        let without_build = || Ok::<_, anyhow::Error>(packages::joined(conan::locked(&self.project)?, vcpkg::installed(&self.project.tree.join(vcpkg::INSTALLED), &self.project)));
        let mut found = self.facts.as_ref().map_or_else(without_build, |facts| Ok(facts.fetched.clone()))?;
        for library in wraps::of_meson(&self.project.wraps, &self.project.tree)? {
            if !found.iter().any(|known| known.name == library.name) && (self.is_incomplete() || self.is_old() || library.source.is_dir()) {
                // Another build would fail in the same way.
                let missing = (self.failed() && !library.source.is_dir()).then(|| "the build failed before it had this library".to_string());
                found.push(fetched::Fetched { missing, ..library });
            }
        }
        Ok(found)
    }

    fn failed(&self) -> bool {
        self.failure.is_some() || self.facts.as_ref().is_some_and(|facts| facts.gap.is_some())
    }

    /// True if the build can use more libraries than it named.
    fn is_incomplete(&self) -> bool {
        self.facts.is_none() || self.failed()
    }

    /// True if the project changed since the last build.
    fn is_old(&self) -> bool {
        self.facts.as_ref().is_some_and(build::Facts::is_old)
    }

    /// Why the list can lack libraries that the build downloads.
    fn unknown(&self) -> Result<Option<Library>> {
        let entry = Library { ecosystem: ECOSYSTEM.into(), name: "dependencies".into(), version: "unresolved".into(), direct: true, ..Default::default() };
        let cmake::Texts { tree, folders, cmake } = self.project.cmake_texts()?;
        let calls = cmake::declared(&cmake);
        // A build that failed because of a patch works again after a change of it.
        let named = inputs::Inputs::named_by(&tree, &folders, &calls.join(" ")).paths;
        let entry = Library { inputs: named.into_iter().collect(), ..entry };
        let is_unseen = self.facts.is_none() || self.is_old();
        let gap = self.facts.as_ref().and_then(|facts| facts.gap.as_ref());
        let (missing, download) = match (&self.failure, gap) {
            (Some(why), _) if is_unseen => (why.clone(), None),
            (None, _) if is_unseen && self.can_download(&calls, &cmake)? => {
                let state = if self.is_old() { "the build files changed since the last build" } else { "the project is not configured" };
                let download = "run once in the repository: scratchcrew index --build".to_string();
                (format!("{state}, so the libraries that its build downloads are not known"), Some(download))
            }
            (_, Some((why, download))) => (why.clone(), download.clone()),
            _ => return Ok(None),
        };
        Ok(Some(Library { missing: Some(missing), download, ..entry }))
    }

    /// True if a build can have a library that the list does not name. `calls` are those of `cmake` that download one.
    fn can_download(&self, calls: &[String], cmake: &[String]) -> Result<bool> {
        let is_old = self.is_old();
        Ok(!calls.is_empty()
            || external::has_downloads(cmake)
            || build::is_of_xmake(&self.project) && self.project.can_need_of_xmake()?
            // The list has the packages of a lock file only while there is no build.
            || packages::has_manager(&self.project) && (is_old || conan::locked(&self.project)?.is_empty())
            || is_old && wraps::of_meson(&self.project.wraps, &self.project.tree)?.iter().any(|wrap| !wrap.source.is_dir())
            || self.system()?.is_unnamed)
    }
}

impl Provider for C {
    fn name(&self) -> &'static str {
        "c"
    }

    fn registry(&self) -> Option<&'static str> {
        None
    }

    fn build_files(&self) -> &'static [&'static str] {
        &BUILD_FILES
    }

    fn reads(&self, tree: &Path) -> Result<Vec<PathBuf>> {
        let from = files::of_project(tree, &SKIP, files::DEPTH, &|name| is_build_file(name) && !has_name(&proof::SHARED, name) && name != database::NAME)?;
        let mut found = reads::named(tree, &from, &reads::anywhere, &reads::is_data);
        if !from.is_empty() {
            found.extend(patches::places(tree)?);
        }
        Ok(found)
    }

    fn build_files_not_in(&self) -> &'static [&'static str] {
        &SKIP
    }

    fn build_states(&self) -> &'static [&'static str] {
        &STATES
    }

    fn names_uses(&self) -> bool {
        true
    }

    /// The headers of the libraries of the system: a build file need not name such a library.
    fn uses(&self, at: &Place) -> Result<Vec<String>> {
        let Some(project) = Project::of(&at.tree)? else { return Ok(Vec::new()) };
        let paths: BTreeSet<String> = project.includes().into_iter().map(|include| include.path).filter(|path| !standard::is_name(path)).collect();
        Ok(paths.into_iter().collect())
    }

    /// The folders of downloads that the builds of the user share, and the folder of vcpkg. The one of Conan is
    /// none of them: it also holds the packages that a build of the user or of a worker made.
    fn caches(&self) -> Result<Vec<PathBuf>> {
        Ok([build::CPM_CACHE, build::MESON_CACHE, vcpkg::ROOT, vcpkg::DOWNLOADS].iter().filter_map(|name| set(name)).map(PathBuf::from).collect())
    }

    fn list(&self, at: &Place) -> Result<Vec<Library>> {
        let Some(seen) = Seen::of(at)? else { return Ok(Vec::new()) };
        let mut found = vec![match &seen.search {
            Ok((call, search)) => standard::library(call, search, &at.tree)?,
            Err(why) => standard::missing(seen.is_cpp, why),
        }];
        found.extend(seen.unknown()?);
        found.extend(seen.fetched()?.iter().map(fetched::Fetched::library));
        found.extend(seen.system()?.used.into_iter().map(|used| used.library));
        for library in &mut found {
            library.of_tree |= library.source.as_ref().is_some_and(|source| source.starts_with(&at.tree));
        }
        let of_tools = seen.facts.iter().flat_map(|facts| facts.unlisted.iter().cloned());
        add_unlisted(self, &mut found, false, of_tools);
        Ok(found)
    }

    fn related(&self, _at: &Place, _owners: &Owners) -> Result<Vec<Library>> {
        Ok(Vec::new())
    }

    fn origin(&self, at: &Place, library: &Library) -> Result<Origin> {
        let Some(seen) = Seen::of(at)? else { return Ok(Origin::default()) };
        if library.signatures {
            let url = seen.system()?.used.into_iter().find(|used| used.library.name == library.name).and_then(|used| used.url);
            return Ok(origin::of(None, [url.as_deref(), None]));
        }
        let of_library = |found: &fetched::Fetched| found.library().project() == library.project();
        let url = seen.fetched()?.into_iter().find(of_library).and_then(|found| found.url);
        Ok(origin::of(url.as_deref(), [None, None]))
    }

    /// There is no registry that all projects share. A project in C or C++ gets that as the reason, and
    /// for any other project the answer of the other providers counts.
    fn resolve(&self, at: &Place, name: &str, _version: Option<&str>) -> Result<Option<Library>> {
        if Project::of(&at.tree)?.is_some() {
            if at.is_private() {
                bail!("C and C++ have no package registry. The project has {name}, so no registry of another language was asked for it");
            }
            bail!("C and C++ have no package registry");
        }
        Ok(None)
    }

    fn is_public(&self, _ecosystem: &str, _name: &str, _version: &str) -> Result<bool> {
        Ok(false)
    }

    fn fetch(&self, key: &str, target: &Path) -> Result<()> {
        standard::write(key, target)
    }
}
