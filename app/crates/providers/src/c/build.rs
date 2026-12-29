//! What a build tells about a project: its compiler, its folders of headers and its downloaded
//! libraries. A configured build folder of the project has it, and a call that may build runs CMake or
//! Meson in the state folder. The answer stays there for the calls that may not build.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use super::Project;
use super::cmake;
use super::compiler::{Invocation, Search};
use super::database::{self, Database};
use super::fetched::Fetched;
use super::inputs::Inputs;
use super::packages::{self, Packages};
use super::{external, first_look, wraps, xmake};
use crate::content;
use crate::{Place, build_failure, files, set, tool};
use scratchcrew_base::flock::{self, Held};
use scratchcrew_index::index::{read_json, write_json};

/// Raise it when a build gives more or other facts, so that an older answer is made anew.
const FORMAT: &str = "9";
const LOCK: &str = "build.lock";
/// The variables with the folder of downloads that all builds of the user share.
pub(super) const CPM_CACHE: &str = "CPM_SOURCE_CACHE";
pub(super) const MESON_CACHE: &str = "MESON_PACKAGE_CACHE_DIR";
/// How many answers stay. An index run copies the sources soon after its answer.
const ANSWERS: usize = 30;
/// How many work trees keep their build folder with its downloads.
const FOLDERS: usize = 4;
/// The folder with the build folders of the work trees.
const TREES: &str = "trees";
/// The folder with the sources that the answers name.
const KEPT: &str = "kept";
/// The build folder in the folder of a work tree.
const BUILD: &str = "build";
/// The folder of Meson for its libraries and their wrap files.
const SUBPROJECTS: &str = "subprojects";

/// What the last build told.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Facts {
    /// The work tree of the build.
    tree: PathBuf,
    /// The state of the build files and of the patches for this build.
    stamp: String,
    /// The build ran while the way to the web was closed, so it can lack a download.
    offline: bool,
    pub(super) compiler: Option<Invocation>,
    /// What the compiler said in a call that may build. Another call must not always start it.
    pub(super) search: Option<Search>,
    /// The folders of headers, in the order of the compiler calls.
    pub(super) includes: Vec<PathBuf>,
    pub(super) fetched: Vec<Fetched>,
    /// What else the package managers named, such as a tool of the build.
    #[serde(default)]
    pub(super) unlisted: Vec<String>,
    /// Why libraries can be missing, and what the user can run for them. The next build tries again.
    #[serde(default)]
    pub(super) gap: Option<(String, Option<String>)>,
    /// The build files or the patches are others now.
    #[serde(skip)]
    is_old: bool,
}

impl Facts {
    /// From a compile database of one of the build folders `builds`.
    fn read(database: &Path, builds: &[PathBuf], project: &Project) -> Result<Facts> {
        let calls = database::calls(database)?;
        let build = calls.build(builds).context("a compile database without a folder")?;
        let fetched = Facts::fetched_by(&build, project)?;
        let mut foreign: Vec<PathBuf> = fetched.iter().map(|library| library.source.clone()).collect();
        foreign.push(build.join(cmake::DEPS));
        let Database { compiler, includes } = database::of_project(calls, &foreign)?;
        let includes: Vec<PathBuf> = includes.into_iter().filter_map(|folder| folder.canonicalize().ok()).collect();
        let fetched = packages::joined(fetched, xmake::installed(&includes));
        // The path of such a package does not hold its name.
        let is_unnamed = |folder: &PathBuf| packages::is_of_conan(folder) || packages::is_of_vcpkg(folder);
        let gap = (is_of_xmake(project) && includes.iter().any(is_unnamed)).then(|| {
            ("xmake also has packages of Conan or vcpkg, and only xmake knows their names".to_string(), Some("run once in the repository: scratchcrew index --build".to_string()))
        });
        Ok(Facts { tree: project.tree.clone(), compiler, includes, fetched, gap, ..Facts::default() })
    }

    /// The libraries that the build in the folder `build` downloaded.
    fn fetched_by(build: &Path, project: &Project) -> Result<Vec<Fetched>> {
        let mut fetched = cmake::of_cmake(build, &project.cmake_texts()?)?;
        // Meson downloads a wrap only if the system does not have the library.
        fetched.extend(wraps::of_meson(&project.wraps, &project.tree)?.into_iter().filter(|library| library.source.is_dir()));
        Ok(packages::joined(fetched, packages::installed(project, &cmake::settings(build))))
    }

    /// From the newest build folder of the project itself, and whether it tells what a new build would. `content` is
    /// the state of the project, and `state` the folder of the provider.
    fn of_tree(project: &Project, content: &str, state: &Path) -> Option<(Facts, bool)> {
        let changed = |path: &PathBuf| path.metadata().and_then(|m| m.modified()).ok();
        let (mut facts, written, is_whole) = match project.databases.iter().max_by_key(|path| changed(path)) {
            // Another tool can still write the file. The project then counts as one that is not built.
            Some(database) => (Facts::read(database, &project.builds, project).inspect_err(|e| eprintln!("{e:#}")).ok()?, database.clone(), true),
            // CMake writes a compile database only on request. The build folder has the downloads all the same.
            None => {
                let build = project.builds.iter().max_by_key(|build| changed(&build.join(cmake::CACHE)))?;
                let fetched = Facts::fetched_by(build, project).inspect_err(|e| eprintln!("{e:#}")).ok()?;
                (Facts { tree: project.tree.clone(), fetched, ..Facts::default() }, build.join(cmake::CACHE), false)
            }
        };
        let is_newest = changed(&written) >= project.build_files.iter().chain(&project.patches).filter_map(changed).max();
        let is_current = first_look::is_unchanged(state, &written, is_newest, content);
        if !is_current {
            facts.become_stale();
        }
        let is_current = is_current && is_whole && facts.has_no_stale();
        Some((facts, is_current))
    }

    /// The project changed since the build. Its libraries stay, as they are mostly still those of the project.
    fn become_stale(&mut self) {
        self.is_old = true;
        self.fetched.iter_mut().for_each(|library| library.is_stale = true);
    }

    /// True if the project changed since the build, so it can have a library that the build did not know.
    pub(super) fn is_old(&self) -> bool {
        self.is_old
    }

    fn has_no_stale(&self) -> bool {
        self.fetched.iter().all(|library| !library.is_stale)
    }

    /// The files of the project that these facts are made from.
    fn inputs(&self) -> Vec<Inputs> {
        self.fetched.iter().map(|library| library.inputs.clone()).collect()
    }

    /// True if a new build of `tree` would tell the same, as far as anybody can see. An archive in the project, for
    /// one, can change while its build files stay. Without the web, a build cannot tell more than one of another tree.
    fn is_current(&self, tree: &Path, stamp: &str, closed: bool) -> bool {
        (self.tree == tree || closed)
            && self.stamp == stamp
            && self.gap.is_none()
            && (closed || !self.offline)
            && self.fetched.iter().all(|library| is_only_of_user(library) || library.is_named() && !library.is_stale && library.source.is_dir())
    }

    /// These facts with the sources that only a build of the user has.
    fn completed_by(mut self, of_user: &[Fetched]) -> Facts {
        for library in self.fetched.iter_mut().filter(|library| is_only_of_user(library)) {
            if let Some(found) = of_user.iter().find(|other| (&other.name, &other.url) == (&library.name, &library.url) && other.source.is_dir()) {
                *library = found.clone();
            }
        }
        self
    }

    /// These facts with the libraries of the package managers.
    fn with(mut self, packages: Packages) -> Facts {
        self.fetched = packages::joined(self.fetched, packages.fetched);
        self.unlisted.extend(packages.unlisted);
        if !packages.gaps.is_empty() {
            self.gap = Some((packages.gaps.join(". "), None));
        }
        self
    }

    /// These facts for the work tree `tree`, which has its own files of the project.
    fn seen_from(mut self, tree: &Path) -> Facts {
        let own = |path: &mut PathBuf| {
            if let Ok(below) = path.strip_prefix(&self.tree) {
                *path = tree.join(below);
            }
        };
        self.includes.iter_mut().chain(self.fetched.iter_mut().map(|library| &mut library.source)).for_each(own);
        self
    }
}

/// The answers of the builds of all work trees of a repository, the newest first, each for one state of the
/// build files and the patches of one tree.
#[derive(Default, Serialize, Deserialize)]
struct Answers {
    builds: Vec<Facts>,
}

impl Answers {
    /// The answer for these build files and patches, else the newest one. An answer of the tree itself comes first.
    /// The files of a package manager say more about their packages than the build of other files in another tree.
    fn of(&self, project: &Project, stamp: &str) -> Option<Facts> {
        let tree = project.tree.as_path();
        let counts = |facts: &&Facts| facts.stamp == stamp || facts.tree == tree || !packages::has_manager(project);
        let found = self.builds.iter().rev().filter(counts).max_by_key(|facts| (facts.stamp == stamp, facts.tree == tree))?;
        let mut facts = found.clone().seen_from(tree);
        if facts.stamp != stamp {
            facts.become_stale();
        }
        for library in &mut facts.fetched {
            library.is_stale |= !library.inputs.is_current(tree);
        }
        Some(facts)
    }

    /// The names of the libraries that the last build of this work tree made for these build files and patches.
    fn made_for(&self, tree: &Path, stamp: &str) -> Vec<String> {
        let last = self.builds.iter().find(|facts| facts.tree == tree).filter(|facts| facts.stamp == stamp);
        let is_current = |library: &&Fetched| !library.is_stale && library.inputs.is_current(tree);
        last.iter().flat_map(|facts| &facts.fetched).filter(is_current).map(|library| library.name.clone()).collect()
    }

    /// The headers of a package that another work tree had, for one that is missing in `library`. The sandbox of a
    /// worker hides the folder in which the user has the packages.
    fn lent(&self, library: Fetched) -> Fetched {
        let is_same = |other: &&Fetched| other.is_package && other.is_fixed && other.missing.is_none() && (&other.name, &other.version) == (&library.name, &library.version);
        let is_wanted = library.missing.is_some() && library.is_package && library.is_fixed;
        let other = self.builds.iter().filter(|_| is_wanted).flat_map(|facts| &facts.fetched).filter(is_same).find(|other| other.source.is_dir()).cloned();
        other.map_or(library.clone(), |other| Fetched { direct: library.direct, ..other })
    }

    fn file(state: &Path) -> PathBuf {
        state.join("build.json")
    }

    /// Keep `facts` with sources that no later build changes. The caller holds the lock of the build.
    fn keep(mut self, mut facts: Facts, state: &Path) -> Result<Facts> {
        let kept = state.join(KEPT);
        for library in facts.fetched.iter_mut().filter(|library| is_outside(library, &facts.tree, state)) {
            library.freeze(&kept)?;
        }
        self.builds.retain(|other| (&other.tree, &other.stamp) != (&facts.tree, &facts.stamp));
        self.builds.insert(0, facts.clone());
        self.builds.truncate(ANSWERS);
        write_json(&Answers::file(state), &self)?;
        let used = |folder: &PathBuf| self.builds.iter().flat_map(|facts| &facts.fetched).any(|library| library.source == *folder);
        files::entries(&kept, |_| true).iter().filter(|folder| !used(folder)).try_for_each(|folder| remove(folder))?;
        let mut trees: Vec<PathBuf> = Vec::new();
        for facts in &self.builds {
            let folder = folder_of(&facts.tree, state)?;
            if trees.len() < FOLDERS && !trees.contains(&folder) {
                trees.push(folder);
            }
        }
        files::entries(&state.join(TREES), |_| true).iter().filter(|folder| !trees.contains(folder)).try_for_each(|folder| remove(folder))?;
        Ok(facts)
    }
}

/// True for a download that scratchcrew does not get, as it only configures the project and compiles nothing.
fn is_only_of_user(library: &Fetched) -> bool {
    library.missing.is_some() && !library.is_package
}

/// True if no later call can count on the sources of a library: they are in no folder of the project or of the
/// provider, or a later build changes them.
fn is_outside(library: &Fetched, tree: &Path, state: &Path) -> bool {
    library.source.is_dir() && !library.source.starts_with(tree) && !library.source.starts_with(state.join(KEPT))
}

/// The folder of `state` for the builds of a work tree. Each tree has its own one, because a build can
/// change the sources that it downloaded, such as with a patch.
fn folder_of(tree: &Path, state: &Path) -> Result<PathBuf> {
    Ok(state.join(TREES).join(files::digest(&[&tree.to_string_lossy()], &[])?))
}

fn lock(at: &Place) -> Result<Held> {
    Held::wait(flock::open(&at.state.join(LOCK))?).context("cannot lock the build folder")
}

/// What is known of the build, and why the last build gave nothing. A file of the state folder that
/// cannot be read counts as no answer, and the next build writes it again.
pub(super) fn facts(at: &Place, project: &Project, closed: bool) -> Result<(Option<Facts>, Option<String>)> {
    // A call that waited here finds the answer of another call for the same work tree.
    let _held = at.build_in.as_ref().map(|_| lock(at)).transpose()?;
    let answers: Answers = read_json(&Answers::file(&at.state)).unwrap_or_default();
    let content = content_of(project)?;
    let stamp = stamp_of(&content)?;
    let saved = answers.of(project, &stamp);
    let own = Facts::of_tree(project, &content, &at.state);
    let of_user = own.as_ref().map(|(facts, _)| facts.fetched.clone()).unwrap_or_default();
    let (facts, why) = match &at.build_in {
        Some(folder) => {
            let build = Build { at, project, tool: Tool::of(project, folder), folder, closed, stamp: stamp.clone() };
            let (mut facts, why) = build.facts(answers, own, saved)?;
            // Somebody can work on the project while the build runs.
            if let Some(facts) = facts.as_mut().filter(|_| content_of(project).ok() != Some(content)) {
                facts.become_stale();
            }
            (facts, why)
        }
        None => (without_build(at, own, saved, stamp)?, None),
    };
    Ok((facts.map(|facts| facts.completed_by(&of_user)), why))
}

/// The state of the build files and of the patches of a project.
fn content_of(project: &Project) -> Result<String> {
    content::digest(&project.tree, &[project.build_files.as_slice(), &project.patches].concat())
}

/// The mark of an answer for a project with the state `content`.
fn stamp_of(content: &str) -> Result<String> {
    files::digest(&[FORMAT, content], &[])
}

/// The answer of a call that starts no program of the project.
fn without_build(at: &Place, own: Option<(Facts, bool)>, saved: Option<Facts>, stamp: String) -> Result<Option<Facts>> {
    let fits = saved.as_ref().is_some_and(|facts| facts.stamp == stamp);
    let Some((mut own, is_current)) = own.filter(|(_, is_current)| *is_current || !fits) else { return Ok(saved) };
    if let Some(saved) = saved {
        own.search = saved.search.filter(|_| saved.compiler == own.compiler);
        // A build of the user has only the headers of a package.
        let packages = saved.fetched.into_iter().filter(|library| fits && library.is_package).collect();
        own.fetched = packages::joined(own.fetched, packages);
        own.unlisted = saved.unlisted;
    }
    if own.fetched.iter().any(|library| is_outside(library, &at.tree, &at.state)) {
        // The build put them into a folder that a worker cannot read.
        let _held = lock(at)?;
        own.stamp = if is_current { stamp } else { format!("old {stamp}") };
        let answers: Answers = read_json(&Answers::file(&at.state)).unwrap_or_default();
        own = answers.keep(own, &at.state)?;
    }
    Ok(Some(own))
}

/// A call that may build. It holds the lock of the build.
struct Build<'a> {
    at: &'a Place,
    project: &'a Project,
    tool: Option<Tool>,
    /// The folder of the project in which the build may run.
    folder: &'a Path,
    closed: bool,
    stamp: String,
}

impl Build<'_> {
    fn facts(&self, answers: Answers, own: Option<(Facts, bool)>, saved: Option<Facts>) -> Result<(Option<Facts>, Option<String>)> {
        if let Some((facts, true)) = own {
            // The build of the user has the headers of each package, also of one without sources for scratchcrew.
            let mut packages = Packages { gaps: Vec::new(), ..self.packages()? };
            let mut facts = facts;
            if let Some(tool) = self.tool.as_ref().filter(|tool| tool.kind == Kind::Xmake) {
                facts.gap = None;
                match tool.xmake(self.at, self.folder, self.closed) {
                    Ok(Packages { fetched: required, unlisted, .. }) => {
                        facts.unlisted = unlisted;
                        // xmake says what is direct, and the build has the headers that xmake calls missing.
                        let (missing, found) = required.into_iter().partition(|library| library.missing.is_some());
                        facts.fetched = packages::joined(packages::joined(found, facts.fetched), missing);
                    }
                    Err(problem) => packages.gaps.push(format!("the packages of xmake are not known: {}", build_failure::told(&problem, self.folder))),
                }
            }
            let facts = facts.with(packages);
            return self.keep(answers, facts).map(|facts| (Some(facts), None));
        }
        if !self.at.at_once && saved.as_ref().is_some_and(|facts| facts.is_current(&self.at.tree, &self.stamp, self.closed)) {
            return Ok((saved, None));
        }
        let inputs = saved.as_ref().map(Facts::inputs).unwrap_or_default();
        let known = saved.clone().filter(|facts| facts.stamp == self.stamp).or(own.map(|(facts, _)| facts)).or(saved);
        if self.tool.is_none() && !packages::has_manager(self.project) {
            return known.map_or_else(|| Ok((None, None)), |facts| self.keep(answers, facts).map(|facts| (Some(facts), None)));
        }
        if let Some(why) = build_failure::held(self.at, &self.of_failure(&inputs)?, self.closed) {
            return Ok((known, Some(why)));
        }
        let (facts, why) = self.run(known.as_ref(), &answers.made_for(&self.at.tree, &self.stamp))?;
        match &why {
            Some(why) => {
                let inputs = facts.as_ref().map_or(inputs, Facts::inputs);
                build_failure::keep(&self.at.state, self.of_failure(&inputs)?, why, Vec::new(), self.closed);
                eprintln!("{why}");
            }
            None => build_failure::clear(&self.at.state)?,
        }
        let facts = facts.map(|facts| self.keep(answers, Facts { offline: self.closed, ..facts })).transpose()?;
        Ok((facts.or(known), why))
    }

    /// Runs the package managers and the build tool, and says why the answer lacks something.
    fn run(&self, known: Option<&Facts>, current: &[String]) -> Result<(Option<Facts>, Option<String>)> {
        let packages = self.packages()?;
        let built = match &self.tool {
            Some(tool) => {
                let cmake = self.project.cmake_texts()?.cmake;
                let downloads = Downloads { closed: self.closed, current, patched: cmake::patched(&cmake), has_files: external::has_downloads(&cmake) };
                tool.run(self.at, self.folder, &downloads, &packages)
            }
            None => Ok(Ran { facts: Facts { tree: self.at.tree.clone(), ..Facts::default() }, problem: None }),
        };
        let failed = |problem| format!("the build failed: {}", build_failure::told(&problem, self.folder));
        let facts = match built {
            Ok(Ran { facts, problem: None }) => facts.with(packages),
            Ok(Ran { facts, problem: Some(problem) }) => self.after_failure(failed(problem), facts, known, packages)?,
            Err(problem) if packages::has_manager(self.project) => self.after_failure(failed(problem), Facts::default(), known, packages)?,
            Err(problem) => return Ok((None, Some(failed(problem)))),
        };
        let why = facts.gap.as_ref().map(|(why, _)| why.clone());
        Ok((Some(facts), why))
    }

    /// What is known although the build tool failed with `why`: the packages, and the downloads up to the failure.
    fn after_failure(&self, why: String, now: Facts, known: Option<&Facts>, packages: Packages) -> Result<Facts> {
        let now = now.fetched;
        let before = known.iter().flat_map(|facts| &facts.fetched).filter(|library| !library.is_package).cloned().collect::<Vec<_>>();
        let is_new = |library: &Fetched| !now.iter().any(|other| other.name == library.name);
        let before: Vec<Fetched> = before.into_iter().filter(is_new).collect();
        let can_download = !cmake::declared(&self.project.cmake_texts()?.cmake).is_empty() || !self.project.wraps.is_empty();
        let gap = match &packages.unbuilt {
            // The packages have their sources, and only the build tool needs more.
            Some(_) if !can_download => None,
            Some(command) => Some((
                format!("packages of the project are not built on this computer, and this can be the reason that {why}"),
                Some(format!("run once in the repository: {command}")),
            )),
            None => Some((why, None)),
        };
        let facts = Facts { tree: self.at.tree.clone(), fetched: [now, before].concat(), gap, ..Facts::default() };
        Ok(facts.with(packages))
    }

    fn place(&self) -> Result<PathBuf> {
        folder_of(&self.at.tree, &self.at.state)
    }

    fn packages(&self) -> Result<Packages> {
        let own = self.place()?;
        Ok(packages::of(self.project, &packages::Run { folder: self.folder, own: &own, tool: self.tool.as_ref().map(|tool| tool.kind), closed: self.closed }))
    }

    /// The mark of a failure. A build also fails because of an archive or a script, which are no build files, and
    /// because of a package that is not built yet.
    fn of_failure(&self, known: &[Inputs]) -> Result<String> {
        let tree = &self.at.tree;
        let of_wraps = wraps::of_meson(&self.project.wraps, tree)?.into_iter().map(|library| library.inputs);
        let all: Vec<Inputs> = cmake::inputs(&self.place()?.join(BUILD), tree).into_iter().chain(known.iter().cloned()).chain(of_wraps).collect();
        let paths = all.iter().flat_map(|inputs| &inputs.paths).map(|path| tree.join(path)).collect();
        files::digest(&[&tree.to_string_lossy(), &self.stamp, &Inputs::of(tree, paths).digest, &packages::built(self.project)], &[])
    }

    fn keep(&self, answers: Answers, mut facts: Facts) -> Result<Facts> {
        facts.fetched = facts.fetched.into_iter().map(|library| answers.lent(library)).collect();
        let call = facts.compiler.clone().or_else(|| self.project.usual_compiler());
        facts.search = call.and_then(|call| call.search(&self.at.tree, true).inspect_err(|e| eprintln!("{e:#}")).ok());
        facts.stamp.clone_from(&self.stamp);
        facts.tree.clone_from(&self.at.tree);
        answers.keep(facts, &self.at.state)
    }
}

/// If a folder has the files of two tools, the first one here builds the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    CMake,
    Meson,
    Xmake,
}

/// True if xmake builds the project.
pub(super) fn is_of_xmake(project: &Project) -> bool {
    Tool::of(project, &project.tree).is_some_and(|tool| tool.kind == Kind::Xmake)
}

/// How a build gets the downloads of the project.
struct Downloads<'a> {
    closed: bool,
    /// The names of those that the build folder has as this build would make them.
    current: &'a [String],
    /// The calls in the build files that patch one.
    patched: Vec<String>,
    /// The build files download files that CMake notes nowhere.
    has_files: bool,
}

/// What a run of a build tool gave. With a `problem`, these are the downloads before it.
struct Ran {
    facts: Facts,
    problem: Option<anyhow::Error>,
}

/// A build tool with the folder of its first build file.
struct Tool {
    kind: Kind,
    folder: PathBuf,
}

impl Tool {
    /// The tool of the build file that is closest to the root.
    fn of(project: &Project, folder: &Path) -> Option<Tool> {
        let kind = |path: &Path| match files::name(path).as_str() {
            "CMakeLists.txt" => Some(Kind::CMake),
            "meson.build" => Some(Kind::Meson),
            xmake::FILE => Some(Kind::Xmake),
            _ => None,
        };
        let found = project.build_files.iter().filter_map(|path| kind(path).map(|kind| (path, kind))).min_by_key(|(path, kind)| (path.components().count(), *kind));
        found.and_then(|(path, kind)| Some(Tool { kind, folder: folder.join(path.parent()?.strip_prefix(&project.tree).ok()?).components().collect() }))
    }

    /// Configure the project in the state folder. Nothing is compiled, and nothing is written into the
    /// project.
    fn run(&self, at: &Place, run_in: &Path, downloads: &Downloads, packages: &Packages) -> Result<Ran> {
        let own = folder_of(&at.tree, &at.state)?;
        let build = own.join(BUILD);
        std::fs::create_dir_all(&build).with_context(|| format!("cannot make {}", build.display()))?;
        let mut kept = Vec::new();
        let (folder, mut command) = match self.kind {
            Kind::Xmake => {
                let facts = Facts { tree: at.tree.clone(), ..Facts::default() }.with(self.xmake(at, run_in, downloads.closed)?);
                return Ok(Ran { facts, problem: None });
            }
            Kind::CMake => {
                kept = cleaned(&build, downloads)?;
                (self.folder.clone(), self.cmake(&build, downloads)?)
            }
            Kind::Meson => meson(&self.folder, &own.join("source"), &build, downloads.closed, packages.unbuilt.is_some())?,
        };
        command.args(&packages.arguments);
        if self.kind == Kind::CMake && packages.unbuilt.is_some() {
            command.args(cmake::without_packages(&own, &packages.fetched)?);
        }
        let done = tool::run(&mut command)?;
        let lines = tool::lines(&done);
        // Without the packages, only the step after the downloads fails.
        let has_downloads = packages.unbuilt.is_some() && lines.iter().any(|line| line.contains(cmake::CONFIGURED));
        let marks: &[&str] = if self.kind == Kind::Meson { &["ERROR:"] } else { &["CMake Error", "error:"] };
        let problem = (!done.status.success() && !has_downloads).then(|| anyhow!(tool::reason(&lines, marks, 8)));
        // A tool that somebody stopped did not clean up a half download.
        if let Some(problem) = problem.as_ref().filter(|_| done.status.code().is_none()) {
            bail!("{problem}");
        }
        let mut project = Project::of(&folder)?.unwrap_or_default();
        project.tree.clone_from(&at.tree);
        if self.kind == Kind::Meson {
            project.wraps = files::entries(&folder.join(SUBPROJECTS), |name| name.ends_with(".wrap"));
        }
        let mut facts = match &problem {
            Some(_) => Facts { fetched: Facts::fetched_by(&build, &project)?, ..Facts::default() },
            None => Tool::configured(&build, &project)?,
        };
        // The folder of a wrap can lie in the project itself, and Meson then downloads nothing.
        for library in &mut facts.fetched {
            library.source = library.source.canonicalize().ok().filter(|real| real.starts_with(&at.tree)).unwrap_or_else(|| library.source.clone());
        }
        // Without the web, sources of before stay as they are.
        for library in facts.fetched.iter_mut().filter(|library| kept.contains(&library.name)) {
            library.is_stale |= !downloads.current.contains(&library.name);
        }
        Ok(Ran { facts, problem })
    }

    /// The answer of the build folder `build` in which the project is configured.
    fn configured(build: &Path, project: &Project) -> Result<Facts> {
        let database = build.join(database::NAME);
        // A project that compiles nothing, such as one of headers only, has no database.
        if !database.is_file() {
            std::fs::write(&database, "[]").with_context(|| format!("cannot write {}", database.display()))?;
        }
        Facts::read(&database, &[build.to_path_buf()], project)
    }

    /// The packages that xmake names for the project in `folder`.
    fn xmake(&self, at: &Place, folder: &Path, closed: bool) -> Result<Packages> {
        let below = self.folder.strip_prefix(folder).unwrap_or(Path::new(""));
        xmake::required(&self.folder, &folder_of(&at.tree, &at.state)?, &at.state, below, closed)
    }

    fn cmake(&self, build: &Path, downloads: &Downloads) -> Result<Command> {
        let mut command = program("cmake")?;
        // CPM asks Git for the state of a package, and Git would write into the shared folder of the user.
        command.env("GIT_OPTIONAL_LOCKS", "0");
        command.arg("-S").arg(&self.folder).arg("-B").arg(build).arg("-DCMAKE_EXPORT_COMPILE_COMMANDS=ON").current_dir(build);
        // A project can set a folder of its own for the downloads, and nothing goes into the project.
        command.arg(format!("-DFETCHCONTENT_BASE_DIR={}", build.join(cmake::DEPS).display()));
        // Without a generator, CMake takes make, and it fails if there is only Ninja.
        if tool::which("make").is_none() && tool::which("ninja").is_some() {
            command.args(["-G", "Ninja"]);
        }
        if downloads.closed {
            command.arg("-DFETCHCONTENT_FULLY_DISCONNECTED=ON");
        }
        if let Some(cache) = set(CPM_CACHE).map(PathBuf::from) {
            let own = build.with_file_name("cpm");
            // CPM names a package by the path of its patch, so the shared one can have another patch.
            let is_patched = |package: &Path| downloads.patched.iter().any(|call| cmake::names(call, &files::name(package)));
            for package in files::entries(&cache, |_| true).iter().filter(|package| package.is_dir() && !is_patched(package)) {
                let own = own.join(files::name(package));
                std::fs::create_dir_all(&own).with_context(|| format!("cannot make {}", own.display()))?;
                add_links(package, &own, |_| true)?;
            }
            command.env(CPM_CACHE, own);
        }
        Ok(command)
    }
}

/// Remove what a new run of CMake must not find in `build`. The answer has the names of the downloads that stay only
/// because the web is closed.
fn cleaned(build: &Path, downloads: &Downloads) -> Result<Vec<String>> {
    // They also name the libraries of earlier runs. The downloads beside them stay.
    for file in [cmake::CACHE, database::NAME] {
        scratchcrew_base::shared_files::remove_mark(build.join(file))?;
    }
    if downloads.has_files && !downloads.closed {
        cmake::forget_files(build)?;
    }
    cmake::forget(build, downloads.closed)
}

/// Links to the entries of `from` that `to` does not have. A build then has the downloads of the user, and it
/// writes only into its own folder.
pub(super) fn add_links(from: &Path, to: &Path, wanted: impl Fn(&Path) -> bool) -> Result<()> {
    for path in files::entries(from, |_| true).iter().filter(|path| path.exists() && wanted(path)) {
        let link = to.join(files::name(path));
        if !link.exists() {
            scratchcrew_base::shared_files::remove_mark(&link)?;
            std::os::unix::fs::symlink(path, &link).with_context(|| format!("cannot link {}", link.display()))?;
        }
    }
    Ok(())
}

pub(super) fn program(name: &str) -> Result<Command> {
    let mut command = Command::new(tool::which(name).with_context(|| format!("there is no {name} on PATH"))?);
    command.stdin(Stdio::null());
    Ok(command)
}

/// Meson unpacks its libraries into the source folder. So it gets a folder of links to the project in
/// `folder`, with a folder for the libraries that is its own. If packages are `unbuilt`, Meson cannot configure
/// the project, and it only downloads the libraries.
fn meson(folder: &Path, source: &Path, build: &Path, closed: bool, unbuilt: bool) -> Result<(PathBuf, Command)> {
    // The archives stay for the next run. The unpacked libraries do not, as Meson keeps an old one.
    const ARCHIVES: &str = "packagecache";
    let subprojects = source.join(SUBPROJECTS);
    std::fs::create_dir_all(&subprojects).with_context(|| format!("cannot make {}", subprojects.display()))?;
    let old = [files::entries(source, |name| name != SUBPROJECTS), files::entries(&subprojects, |name| name != ARCHIVES), files::entries(build, |_| true)];
    for path in old.iter().flatten() {
        remove(path)?;
    }
    let link = |from: &Path, to: &Path, skip: &str| -> Result<()> {
        for path in files::entries(from, |name| name != skip) {
            let to = to.join(files::name(&path));
            std::os::unix::fs::symlink(&path, &to).with_context(|| format!("cannot link {}", to.display()))?;
        }
        Ok(())
    };
    link(folder, source, SUBPROJECTS)?;
    link(&folder.join(SUBPROJECTS), &subprojects, ARCHIVES)?;
    if let Some(cache) = set(MESON_CACHE).map(PathBuf::from) {
        let own = subprojects.join(ARCHIVES);
        std::fs::create_dir_all(&own).with_context(|| format!("cannot make {}", own.display()))?;
        add_links(&cache, &own, |_| true)?;
    }
    let mut command = program("meson")?;
    command.env_remove(MESON_CACHE);
    if unbuilt && !closed {
        command.args(["subprojects", "download", "--sourcedir"]).arg(source).current_dir(build);
    } else {
        command.arg("setup").args(closed.then_some("--wrap-mode=nodownload")).arg(build).arg(source).current_dir(build);
    }
    Ok((source.to_path_buf(), command))
}

/// Remove a file, a link without its target, or a folder.
pub(super) fn remove(path: &Path) -> Result<()> {
    let is_folder = path.symlink_metadata().is_ok_and(|m| m.is_dir());
    if is_folder { scratchcrew_base::shared_files::remove_tree(path) } else { std::fs::remove_file(path) }.with_context(|| format!("cannot remove {}", path.display()))
}
