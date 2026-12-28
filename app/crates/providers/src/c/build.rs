//! What a build tells about a project: its compiler, its folders of headers and its downloaded
//! libraries. A configured build folder of the project has it, and a call that may build runs CMake or
//! Meson in the state folder. The answer stays there for the calls that may not build.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use super::Project;
use super::compiler::{Invocation, Search};
use super::database::{self, Database};
use super::fetched::{self, Fetched};
use crate::{Place, build_failure, files, tool};
use scratchcrew_base::flock::{self, Held};
use scratchcrew_index::index::{read_json, write_json};

/// Raise it when a build gives more or other facts, so that an older answer is made anew.
const FORMAT: &str = "2";
/// How many answers stay. An index run copies the sources soon after its answer.
const ANSWERS: usize = 30;
/// The folder of Meson for its libraries and their wrap files.
const SUBPROJECTS: &str = "subprojects";

/// What the last build told.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Facts {
    stamp: String,
    /// The build ran while the way to the web was closed, so it can lack a download.
    offline: bool,
    pub(super) compiler: Option<Invocation>,
    /// What the compiler said in a call that may build. Another call must not always start it.
    pub(super) search: Option<Search>,
    /// The folders of headers, in the order of the compiler calls.
    pub(super) includes: Vec<PathBuf>,
    pub(super) fetched: Vec<Fetched>,
}

impl Facts {
    /// From the build folder `build` with its compile database.
    fn read(database: &Path, build: &Path, project: &Project) -> Result<Facts> {
        let mut fetched = fetched::of_cmake(build, &project.cmake_texts()?)?;
        // Meson downloads a wrap only if the system does not have the library.
        fetched.extend(fetched::of_meson(&project.wraps)?.into_iter().filter(|library| library.source.is_dir()));
        let mut foreign: Vec<PathBuf> = fetched.iter().map(|library| library.source.clone()).collect();
        foreign.push(build.join(fetched::DEPS));
        let Database { compiler, includes } = database::read(database, &foreign)?;
        let includes = includes.into_iter().filter_map(|folder| folder.canonicalize().ok()).collect();
        Ok(Facts { compiler, includes, fetched, ..Facts::default() })
    }

    /// From the newest build folder of the project itself, and whether it is newer than all build files.
    fn of_tree(project: &Project) -> Option<(Facts, bool)> {
        let changed = |path: &PathBuf| path.metadata().and_then(|m| m.modified()).ok();
        let database = project.databases.iter().max_by_key(|path| changed(path))?;
        let is_current = changed(database) >= project.build_files.iter().filter_map(changed).max();
        let build = database.parent()?;
        // Another tool can still write the file. The project then counts as one that is not built.
        let facts = Facts::read(database, build, project).inspect_err(|e| eprintln!("{e:#}")).ok()?;
        Some((facts, is_current))
    }

    /// True if a new build would tell the same.
    fn is_current(&self, stamp: &str, closed: bool) -> bool {
        self.stamp == stamp && (closed || !self.offline) && self.fetched.iter().all(|library| library.source.is_dir())
    }
}

/// The answers of the builds, the newest first, each for one state of the build files. The work trees of a
/// repository share them, and two trees can name two versions of a library.
#[derive(Default, Serialize, Deserialize)]
struct Answers {
    builds: Vec<Facts>,
}

impl Answers {
    /// The answer for these build files, else the newest one.
    fn of(&self, stamp: &str) -> Option<&Facts> {
        self.builds.iter().find(|facts| facts.stamp == stamp).or(self.builds.first())
    }

    fn file(state: &Path) -> PathBuf {
        state.join("build.json")
    }

    /// Keep `facts` with sources that no later build changes. The caller holds the lock of the build.
    fn keep(mut self, mut facts: Facts, state: &Path) -> Result<Facts> {
        let kept = state.join("kept");
        for library in facts.fetched.iter_mut().filter(|library| library.source.starts_with(state) && !library.source.starts_with(&kept)) {
            library.freeze(&kept)?;
        }
        self.builds.retain(|other| other.stamp != facts.stamp);
        self.builds.insert(0, facts.clone());
        self.builds.truncate(ANSWERS);
        write_json(&Answers::file(state), &self)?;
        let used = |folder: &PathBuf| self.builds.iter().flat_map(|facts| &facts.fetched).any(|library| library.source == *folder);
        files::entries(&kept, |_| true).iter().filter(|folder| !used(folder)).try_for_each(|folder| remove(folder))?;
        Ok(facts)
    }
}

/// What is known of the build, and why the last build gave nothing. A file of the state folder that
/// cannot be read counts as no answer, and the next build writes it again.
pub(super) fn facts(at: &Place, project: &Project, closed: bool) -> Result<(Option<Facts>, Option<String>)> {
    // The work trees of a repository share the build folder. A call that waited here finds the answer of
    // the other one.
    let _held = match &at.build_in {
        Some(_) => Some(Held::wait(flock::open(&at.state.join("build.lock"))?).context("cannot lock the build folder")?),
        None => None,
    };
    let answers: Answers = read_json(&Answers::file(&at.state)).unwrap_or_default();
    let stamp = files::digest(&[FORMAT], &project.build_files)?;
    let saved = answers.of(&stamp).cloned();
    let own = Facts::of_tree(project);
    let Some(folder) = &at.build_in else {
        let fits = saved.as_ref().is_some_and(|facts| facts.stamp == stamp);
        let Some((mut own, _)) = own.filter(|(_, is_current)| *is_current || !fits) else { return Ok((saved, None)) };
        own.search = saved.filter(|facts| facts.compiler == own.compiler).and_then(|facts| facts.search);
        return Ok((Some(own), None));
    };
    let keep = |mut facts: Facts| -> Result<Facts> {
        facts.search = facts.compiler.clone().or_else(|| project.usual_compiler()).and_then(|call| call.search(&at.tree, true).inspect_err(|e| eprintln!("{e:#}")).ok());
        facts.stamp.clone_from(&stamp);
        answers.keep(facts, &at.state)
    };
    if let Some((facts, true)) = own {
        return keep(facts).map(|facts| (Some(facts), None));
    }
    if saved.as_ref().is_some_and(|facts| facts.is_current(&stamp, closed)) {
        return Ok((saved, None));
    }
    let known = own.map(|(facts, _)| facts).or(saved);
    let Some(tool) = Tool::of(project, folder) else { return known.map_or_else(|| Ok((None, None)), |facts| keep(facts).map(|facts| (Some(facts), None))) };
    let why = match build_failure::held(&at.state, &stamp, closed) {
        Some(kept) => kept,
        None => match tool.run(at, closed) {
            Ok(facts) => {
                build_failure::clear(&at.state)?;
                return keep(Facts { offline: closed, ..facts }).map(|facts| (Some(facts), None));
            }
            Err(problem) => {
                let text = build_failure::told(&problem, folder);
                build_failure::keep(&at.state, stamp, &text, closed);
                text
            }
        },
    };
    let why = format!("the build failed: {why}");
    eprintln!("{why}");
    Ok((known, Some(why)))
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    CMake,
    Meson,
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
            _ => None,
        };
        let found = project.build_files.iter().filter_map(|path| kind(path).map(|kind| (path, kind))).min_by_key(|(path, _)| path.components().count());
        found.and_then(|(path, kind)| Some(Tool { kind, folder: folder.join(path.parent()?.strip_prefix(&project.tree).ok()?).components().collect() }))
    }

    /// Configure the project in the state folder. Nothing is compiled, and nothing is written into the
    /// project.
    fn run(&self, at: &Place, closed: bool) -> Result<Facts> {
        let build = at.state.join("build");
        std::fs::create_dir_all(&build).with_context(|| format!("cannot make {}", build.display()))?;
        let (folder, command) = match self.kind {
            Kind::CMake => (self.folder.clone(), self.cmake(&build, closed)?),
            Kind::Meson => meson(&self.folder, &at.state.join("source"), &build, closed)?,
        };
        let done = tool::run(&mut { command })?;
        if !done.status.success() {
            let lines = tool::lines(&done);
            bail!(
                "{}",
                lines.iter().skip(lines.iter().position(|line| line.contains("rror")).unwrap_or(lines.len().saturating_sub(4))).take(8).cloned().collect::<Vec<_>>().join("\n")
            );
        }
        let mut project = Project::of(&folder)?.unwrap_or_default();
        if self.kind == Kind::Meson {
            project.wraps = files::entries(&folder.join(SUBPROJECTS), |name| name.ends_with(".wrap"));
        }
        let database = build.join(database::NAME);
        // A project that compiles nothing, such as one of headers only, has no database.
        if !database.is_file() {
            std::fs::write(&database, "[]").with_context(|| format!("cannot write {}", database.display()))?;
        }
        Facts::read(&database, &build, &project)
    }

    fn cmake(&self, build: &Path, closed: bool) -> Result<Command> {
        // The settings of an earlier run name its source folder, which can be another work tree. The
        // downloads beside them stay.
        for file in ["CMakeCache.txt", database::NAME] {
            scratchcrew_base::shared_files::remove_mark(build.join(file))?;
        }
        let mut command = program("cmake")?;
        command.arg("-S").arg(&self.folder).arg("-B").arg(build).arg("-DCMAKE_EXPORT_COMPILE_COMMANDS=ON").current_dir(build);
        // Without a generator, CMake takes make, and it fails if there is only Ninja.
        if tool::which("make").is_none() && tool::which("ninja").is_some() {
            command.args(["-G", "Ninja"]);
        }
        if closed {
            command.arg("-DFETCHCONTENT_FULLY_DISCONNECTED=ON");
        }
        Ok(command)
    }
}

fn program(name: &str) -> Result<Command> {
    let mut command = Command::new(tool::which(name).with_context(|| format!("there is no {name} on PATH"))?);
    command.stdin(Stdio::null());
    Ok(command)
}

/// Meson unpacks its libraries into the source folder. So it gets a folder of links to the project in
/// `folder`, with a folder for the libraries that is its own.
fn meson(folder: &Path, source: &Path, build: &Path, closed: bool) -> Result<(PathBuf, Command)> {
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
    let mut command = program("meson")?;
    command.arg("setup").args(closed.then_some("--wrap-mode=nodownload")).arg(build).arg(source).current_dir(build);
    Ok((source.to_path_buf(), command))
}

/// Remove a file, a link without its target, or a folder.
fn remove(path: &Path) -> Result<()> {
    let is_folder = path.symlink_metadata().is_ok_and(|m| m.is_dir());
    if is_folder { scratchcrew_base::shared_files::remove_tree(path) } else { std::fs::remove_file(path) }.with_context(|| format!("cannot remove {}", path.display()))
}
