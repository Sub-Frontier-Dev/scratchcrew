//! The libraries that Gradle or Maven resolves, and the answer of the last build. The provider keeps
//! it in the state folder of the repository, as a build can take minutes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Deserializer, Serialize};

use super::archives::Archives;
use super::filled::filled;
use super::java::{self, Java};
use super::silent::{self, Silent};
use super::{Tool, build_files, catalog, content, maven, safe, toolchain};
use crate::last_build::{Mark, Watch};
use crate::{Place, build_failure, files, set, tool, xml};
use scratchcrew_index::index::source::servers_only;

/// The script that makes Gradle print its libraries, their archives and its JDK.
const SCRIPT: &str = include_str!("sources.gradle");
/// Raise it when a build gives more or other facts, so that an older answer is made anew.
const FORMAT: &str = "5";

/// The name of a library in a Maven repository.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct Coordinate {
    pub group: String,
    pub artifact: String,
    pub version: String,
}

impl std::fmt::Display for Coordinate {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}:{}:{}", self.group, self.artifact, self.version)
    }
}

impl Coordinate {
    /// None if a part cannot be a part of a path.
    pub(crate) fn new(group: &str, artifact: &str, version: &str) -> Option<Coordinate> {
        [group, artifact, version].iter().all(|f| safe(f)).then(|| Coordinate { group: group.into(), artifact: artifact.into(), version: version.into() })
    }

    /// From an element of a pom file with `groupId`, `artifactId` and `version`.
    pub(crate) fn of(node: roxmltree::Node) -> Option<Coordinate> {
        Coordinate::new(&xml::text(node, "groupId"), &xml::text(node, "artifactId"), &xml::text(node, "version"))
    }

    /// From `group:artifact:version`.
    fn from_line(line: &str) -> Option<Coordinate> {
        match line.split(':').collect::<Vec<_>>()[..] {
            [group, artifact, version] => Coordinate::new(group, artifact, version),
            _ => None,
        }
    }

    pub(crate) fn key(&self) -> (String, String) {
        (self.group.clone(), self.artifact.clone())
    }

    /// True if `name` means this library: `artifact`, `group.artifact` or `group:artifact`.
    pub(crate) fn is_meant_by(&self, name: &str) -> bool {
        name == self.artifact || name == format!("{}.{}", self.group, self.artifact) || name == format!("{}:{}", self.group, self.artifact)
    }
}

/// One library of a build, with the archives that the build tool has.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Artifact {
    #[serde(flatten)]
    pub at: Coordinate,
    #[serde(default)]
    pub direct: bool,
    /// The build tool says that it came from a public repository.
    #[serde(default)]
    pub public: bool,
    /// The archives lie in a store of the build tool, or in the work tree. A path in the work tree is
    /// relative, because all work trees of a repository read the saved build.
    #[serde(default, deserialize_with = "not_empty")]
    pub sources: Option<PathBuf>,
    #[serde(default, deserialize_with = "not_empty")]
    pub binary: Option<PathBuf>,
    /// Why the build tool did not get it.
    #[serde(default)]
    pub unresolved: Option<String>,
    /// The build of another work tree named an archive that this one can have in another state.
    #[serde(skip)]
    pub elsewhere: bool,
}

impl Artifact {
    /// The library for a work tree whose build did not name it. An archive in a folder beside a work tree is not
    /// the one of the others: a build file can name this folder by its way from the work tree.
    fn of_another_tree(self) -> Result<Artifact> {
        for archive in self.sources.iter().chain(&self.binary) {
            if content::is_beside(archive)? {
                return Ok(Artifact { sources: None, binary: None, elsewhere: true, ..self });
            }
        }
        Ok(self)
    }

    /// Makes a path in `folder`, where the build ran, relative.
    fn relative_to(self, folder: &Path) -> Artifact {
        let relative = |path: PathBuf| path.strip_prefix(folder).map(Path::to_path_buf).unwrap_or(path);
        Artifact { sources: self.sources.map(relative), binary: self.binary.map(relative), ..self }
    }
}

fn not_empty<'a, D: Deserializer<'a>>(from: D) -> Result<Option<PathBuf>, D::Error> {
    Ok(Option::<PathBuf>::deserialize(from)?.filter(|p| !p.as_os_str().is_empty()))
}

/// The Gradle that ran a build.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Distribution {
    pub version: String,
    pub home: PathBuf,
}

/// What a build told.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Build {
    build_files: Mark,
    /// The work tree of the build. All work trees of a repository read the saved answer.
    tree: PathBuf,
    pub jdk: Option<PathBuf>,
    pub gradle: Option<Distribution>,
    pub libraries: Vec<Artifact>,
    /// The modules of the project itself. Maven tells them, and they are no libraries.
    pub modules: BTreeSet<Coordinate>,
    /// The libraries that the platforms of the build manage.
    #[serde(deserialize_with = "managed")]
    pub managed: BTreeSet<Coordinate>,
    /// Those of `managed` that a platform from a public repository names.
    pub public_managed: BTreeSet<Coordinate>,
    /// Each repository of the build is public, so a name that only a build file has is public too. The
    /// addresses are not kept, as one can hold a password.
    pub only_public: bool,
    /// The build tool ran offline, so the build can lack what a download brings.
    offline: bool,
    /// Seconds since 1970.
    at: u64,
}

/// A build that ended well and got no library at all, for example because no server answered. It is no build that
/// another work tree can use.
#[derive(Debug)]
struct GotNothing {
    why: String,
    wanted: Vec<Coordinate>,
}

impl std::fmt::Display for GotNothing {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "it got no library: {}", self.why)
    }
}

impl std::error::Error for GotNothing {}

/// The reason that most of the libraries have that the build did not get, with the number of these libraries.
pub(super) fn main_reason(libraries: &[Artifact]) -> Option<(&str, usize)> {
    let mut reasons = BTreeMap::<&str, usize>::new();
    libraries.iter().filter_map(|library| library.unresolved.as_deref()).for_each(|why| *reasons.entry(why).or_default() += 1);
    reasons.into_iter().max_by_key(|(_, count)| *count)
}

/// An older scratchcrew wrote a library as `group:artifact:version`.
fn managed<'a, D: Deserializer<'a>>(from: D) -> Result<BTreeSet<Coordinate>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Either {
        Line(String),
        Fields(Coordinate),
    }
    let of = |entry: Either| match entry {
        Either::Line(line) => Coordinate::from_line(&line),
        Either::Fields(at) => Some(at),
    };
    Ok(Vec::<Either>::deserialize(from)?.into_iter().filter_map(of).collect())
}

/// What decides the answer of a build besides the build files.
fn format() -> String {
    format!("{FORMAT}{SCRIPT}")
}

/// A mark of the build files of a folder.
fn stamp(root: &Path) -> Result<String> {
    files::digest(&[FORMAT, SCRIPT], &build_files(root)?)
}

fn stamp_with_toolchain(tool: Tool, folder: &Path) -> Result<String> {
    let parts = [vec![stamp(folder)?], toolchain::state(tool, folder)?].concat();
    files::digest(&[&parts.join("\n")], &[])
}

impl Build {
    fn file(at: &Place) -> PathBuf {
        at.state.join("resolved.json")
    }

    /// The last build of this repository, as it holds for the work tree of `at`.
    pub(crate) fn saved(at: &Place) -> Result<Option<Build>> {
        let file = Build::file(at);
        if !file.is_file() {
            return Ok(None);
        }
        let build: Build = serde_json::from_str(&files::text(&file)?).with_context(|| format!("cannot read {}. Delete it and build the index again", file.display()))?;
        if build.tree == at.tree {
            return Ok(Some(build));
        }
        let libraries = build.libraries.into_iter().map(Artifact::of_another_tree).collect::<Result<_>>()?;
        Ok(Some(Build { libraries, ..build }))
    }

    /// What this run told, and from the `next` one only what is missing here.
    fn filled_by(self, mut platforms: BTreeMap<PathBuf, Coordinate>, next: Build, more: BTreeMap<PathBuf, Coordinate>) -> (Build, BTreeMap<PathBuf, Coordinate>) {
        let known: BTreeSet<_> = platforms.values().map(Coordinate::key).collect();
        platforms.extend(more.into_iter().filter(|(_, at)| !known.contains(&at.key())));
        let libraries = filled(self.libraries, next.libraries);
        (Build { libraries, jdk: self.jdk.or(next.jdk), gradle: self.gradle.or(next.gradle), ..self }, platforms)
    }

    /// The same build with what the platforms of these pom files manage.
    fn with_platforms(self, poms: BTreeMap<PathBuf, Coordinate>) -> Build {
        let is_public = |at: &Coordinate| self.libraries.iter().any(|library| library.at == *at && library.public);
        let public = poms.iter().filter(|(_, at)| is_public(at)).map(|(file, _)| file.clone()).collect();
        Build { managed: catalog::managed(&poms.into_keys().collect()), public_managed: catalog::managed(&public), ..self }
    }

    /// True if the build files of `root` are those of this build.
    pub(crate) fn fits(&self, root: &Path) -> Result<bool> {
        self.build_files.fits(&format(), root, &build_files(root)?)
    }

    /// True if a new build would tell the same: same build files, the archives are still there,
    /// and no build with downloads can tell more. A library that the last build did not get can come after a while.
    /// `closed`: the way to the web is closed now.
    pub(crate) fn is_current(&self, root: &Path, closed: bool) -> Result<bool> {
        let is_whole = !self.libraries.iter().any(|library| library.elsewhere);
        let waits = closed || build_failure::is_recent(self.at) || self.libraries.iter().all(|library| library.unresolved.is_none());
        Ok(is_whole
            && waits
            && (closed || !self.offline)
            && self.fits(root)?
            && self.libraries.iter().flat_map(|l| l.sources.iter().chain(&l.binary)).all(|p| root.join(p).is_file()))
    }

    /// How the last build of the build files of `folder` failed, if that failure still counts for the
    /// toolchain of this computer while the way to the web is `closed` or not.
    pub(crate) fn failed(tool: Tool, folder: &Path, at: &Place, closed: bool) -> Option<String> {
        build_failure::held(at, &stamp_with_toolchain(tool, folder).ok()?, closed)
    }

    /// How the last build of the build files of `folder` failed, at whatever time, and the libraries that it wanted.
    pub(crate) fn last_failure(tool: Tool, folder: &Path, at: &Place) -> Option<(String, Vec<Coordinate>)> {
        let (text, wanted) = build_failure::last(&at.state, &stamp_with_toolchain(tool, folder).ok()?)?;
        Some((text, wanted.iter().filter_map(|line| Coordinate::from_line(line)).collect()))
    }

    /// Keeps the `problem` of a build of the build files of `folder`, which ran `offline` or not, and gives it as text.
    pub(crate) fn keep_failure(tool: Tool, folder: &Path, at: &Place, problem: &anyhow::Error, offline: bool) -> String {
        let text = build_failure::told(problem, folder);
        let wanted = match problem.downcast_ref::<GotNothing>() {
            Some(nothing) => Ok(nothing.wanted.clone()),
            None => catalog::wanted(folder).map(|wanted| wanted.into_iter().collect()),
        };
        let kept = wanted.and_then(|wanted: Vec<Coordinate>| Ok((stamp_with_toolchain(tool, folder)?, wanted.iter().map(Coordinate::to_string).collect())));
        match kept {
            Ok((stamp, wanted)) => build_failure::keep(&at.state, stamp, &text, wanted, offline),
            Err(error) => eprintln!("the failure of the build is not kept: {error:#}"),
        }
        text
    }

    /// Run the build tool in `folder` and keep the answer. `offline`: the build tool downloads
    /// nothing and takes only what its caches hold.
    pub(crate) fn run(tool: Tool, folder: &Path, at: &Place, offline: bool) -> Result<Build> {
        let (format, last) = (format(), Build::saved(at)?.map(|build| build.build_files).unwrap_or_default());
        let mut watch = Watch::start(&format, folder, &build_files(folder)?, &at.tree, last)?;
        let (made, build_files) = loop {
            let made = with_java(tool, folder, at, offline)?;
            if let Some(mark) = watch.ended(&build_files(folder)?)? {
                break (made, mark);
            }
        };
        // A build tool can name the folder without the links in its path.
        let real = folder.canonicalize().with_context(|| format!("cannot read {}", folder.display()))?;
        let libraries = made.libraries.into_iter().map(|library| library.relative_to(folder).relative_to(&real)).collect();
        let build = Build { build_files, tree: at.tree.clone(), offline, at: build_failure::now(), libraries, ..made };
        let file = Build::file(at);
        std::fs::write(&file, serde_json::to_string(&build).context("a path of a library is not UTF-8")?).with_context(|| format!("cannot write {}", file.display()))?;
        build_failure::clear(&at.state)?;
        Ok(build)
    }
}

/// The build tool that the settings name.
pub(super) fn named_program(tool: Tool) -> Option<PathBuf> {
    let name = match tool {
        Tool::Gradle => "SCRATCHCREW_GRADLE",
        Tool::Maven => "SCRATCHCREW_MVN",
    };
    set(name).map(PathBuf::from)
}

impl Build {
    /// Fails if the build tool got none of its libraries. A Java that is too old for them can cause that too.
    fn or_nothing(self) -> Result<Build> {
        if self.libraries.is_empty() || self.libraries.iter().any(|library| library.unresolved.is_none()) {
            return Ok(self);
        }
        let why = main_reason(&self.libraries).map(|(why, _)| why.to_string()).unwrap_or_default();
        Err(GotNothing { why, wanted: self.libraries.into_iter().map(|library| library.at).collect() }.into())
    }
}

/// Runs the build on each Java that can run it, until one of them gives an answer. The first failure counts,
/// as it is the one that the user sees too.
fn with_java(tool: Tool, folder: &Path, at: &Place, offline: bool) -> Result<Build> {
    let mut first = None;
    for java in java::for_build(tool, folder)? {
        let runner = Runner::new(tool, folder, java);
        let made = match tool {
            Tool::Gradle => gradle(&runner, &at.state, offline),
            Tool::Maven => maven(&runner, at, offline),
        };
        match made.and_then(Build::or_nothing) {
            Ok(build) => return Ok(build),
            Err(problem) => first = first.or(Some(problem)),
        }
    }
    Err(first.unwrap_or_else(|| anyhow::anyhow!("no Java can run the build")))
}

/// The wrapper of the project that a build in `folder` runs in place of the build tool, if any.
pub(super) fn wrapper(tool: Tool, folder: &Path) -> Option<PathBuf> {
    let name = match tool {
        Tool::Gradle => "gradlew",
        Tool::Maven if named_program(tool).is_none() => "mvnw",
        Tool::Maven => return None,
    };
    Some(folder.join(name)).filter(|w| w.is_file())
}

/// What a build in `folder` downloads before its build tool runs, such as `maven 3.9.6` for a wrapper
/// that has not unpacked its build tool yet. No offline mode of the build tool covers that.
pub(super) fn first_download(tool: Tool, folder: &Path) -> Result<Option<String>> {
    match wrapper(tool, folder) {
        Some(_) => toolchain::wrapper_download(tool, folder),
        None => Ok(None),
    }
}

/// How a build in `folder` starts its build tool.
struct Runner<'a> {
    tool: Tool,
    folder: &'a Path,
    /// The wrapper of the project, else the build tool of the settings or of this computer.
    program: PathBuf,
    java: Java,
}

impl Runner<'_> {
    fn new(tool: Tool, folder: &Path, java: Java) -> Runner<'_> {
        let program = wrapper(tool, folder).or_else(|| named_program(tool)).unwrap_or_else(|| toolchain::program_of(tool, folder));
        Runner { tool, folder, program, java }
    }

    fn run(&self, arguments: &[String]) -> Result<std::process::Output> {
        let mut command = Command::new(&self.program);
        command.args(arguments).current_dir(self.folder);
        if let Java::At(home) = &self.java {
            command.env("JAVA_HOME", home);
        }
        tool::run(&mut command)
    }

    fn tell(&self, arguments: &[String]) -> Result<String> {
        self.answer(&self.run(arguments)?)
    }

    /// What the build tool prints, or why it failed.
    fn answer(&self, done: &std::process::Output) -> Result<String> {
        if !done.status.success() {
            let mark = match self.tool {
                Tool::Gradle => "FAILURE:",
                Tool::Maven => "[ERROR]",
            };
            let lines = tool::lines(done);
            let of_server = lines.iter().find_map(|line| silent::said_of_server(line));
            bail!("{} failed:\n{}", self.program.display(), of_server.unwrap_or_else(|| tool::reason(&lines, &[mark], 12)));
        }
        Ok(String::from_utf8_lossy(&done.stdout).into_owned())
    }
}

fn gradle(runner: &Runner, state: &Path, offline: bool) -> Result<Build> {
    // Written anew for each build, as the sandbox shows the state folder and not this program.
    let script = state.join("sources.gradle");
    std::fs::write(&script, SCRIPT).with_context(|| format!("cannot write {}", script.display()))?;
    let mut arguments = ["--init-script", &script.display().to_string(), "scratchcrewSources", "--quiet", "--no-configuration-cache"].map(String::from).to_vec();
    if offline {
        arguments.push("--offline".into());
    }
    let (runs, _) = silent::run_without(offline, |silent| {
        let servers = silent.servers().collect::<Vec<_>>().join(",");
        let without = (!servers.is_empty()).then(|| format!("-Dscratchcrew.silent={servers}"));
        runner.run(&[arguments.clone(), without.into_iter().collect()].concat())
    })?;
    let mut all: Option<(Build, BTreeMap<PathBuf, Coordinate>)> = None;
    // If the first run failed, no other one had the silent servers. What they gave before lies in the cache of Gradle.
    if runs.first().is_some_and(|run| run.without.is_some()) {
        let cached = runner.run(&[&arguments[..], &["--offline".into()]].concat())?;
        if cached.status.success() {
            let (mut first, platforms) = told_by_gradle(&runner.answer(&cached)?, None);
            first.libraries.retain(|library| library.unresolved.is_none());
            all = Some((first, platforms));
        }
    }
    for run in runs {
        let (next, more) = told_by_gradle(&runner.answer(&run.done)?, run.without.as_deref());
        all = Some(match all {
            Some((build, platforms)) => build.filled_by(platforms, next, more),
            None => (next, more),
        });
    }
    let (build, platforms) = all.context("Gradle did not run")?;
    Ok(build.with_platforms(platforms))
}

/// The answer of the script, and the pom file of each platform. `without`: why the servers that this run left out are
/// missing. One of them can have a library that no other server has.
fn told_by_gradle(text: &str, without: Option<&str>) -> (Build, BTreeMap<PathBuf, Coordinate>) {
    let (mut build, mut platforms, mut libraries) = (Build::default(), BTreeMap::new(), BTreeMap::<Coordinate, Artifact>::new());
    // One library can come from another repository in each module of the project.
    let (mut repositories, mut origins) = (Vec::new(), BTreeMap::<Coordinate, Vec<bool>>::new());
    let mut unresolved = BTreeMap::<Coordinate, Artifact>::new();
    for line in text.lines() {
        match line.split('\t').collect::<Vec<_>>()[..] {
            ["SCRATCHCREW-GRADLE", version, home] if safe(version) => build.gradle = Some(Distribution { version: version.into(), home: home.into() }),
            ["SCRATCHCREW-REPOSITORY", url] => repositories.push(maven::is_public_repository(url)),
            ["SCRATCHCREW-FROM", group, artifact, version, url] => {
                if let Some(at) = Coordinate::new(group, artifact, version) {
                    origins.entry(at).or_default().push(maven::is_public_repository(url));
                }
            }
            ["SCRATCHCREW-POM", file, group, artifact, version] => {
                if let Some(at) = Coordinate::new(group, artifact, version) {
                    platforms.insert(PathBuf::from(file), at);
                }
            }
            ["SCRATCHCREW-JDK", home, ..] => build.jdk = Some(home.into()),
            ["SCRATCHCREW-UNRESOLVED", group, artifact, version, direct, reason, ref why @ ..] => {
                let version = if version.is_empty() { "unresolved" } else { version };
                let Some(at) = Coordinate::new(group, artifact, version) else { continue };
                let library = unresolved.entry(at.clone()).or_insert_with(|| Artifact { at, ..Default::default() });
                library.direct |= direct == "direct";
                let why = match (reason, without) {
                    ("absent", Some(without)) => without.to_string(),
                    ("absent" | "other", _) => servers_only(&why.join(" ")).into_owned(),
                    (server, _) => silent::no_file(server, &why.join(" ")),
                };
                library.unresolved = Some(why.chars().take(MOST_OF_REASON).collect());
            }
            // A plugin marker has no code. The library that it points to has its own line.
            ["SCRATCHCREW-LIB", group, artifact, version, direct, sources, binary] if !artifact.ends_with(".gradle.plugin") => {
                let Some(at) = Coordinate::new(group, artifact, version) else { continue };
                let library = libraries.entry(at.clone()).or_insert_with(|| Artifact { at, ..Default::default() });
                let file = |text: &str| (!text.is_empty()).then(|| PathBuf::from(text));
                library.direct |= direct == "direct";
                library.sources = library.sources.take().or_else(|| file(sources));
                library.binary = library.binary.take().or_else(|| file(binary));
            }
            _ => {}
        }
    }
    // Another configuration of the build can have it.
    for (at, library) in unresolved {
        libraries.entry(at).or_insert(library);
    }
    let is_public = |at: &Coordinate| origins.get(at).is_some_and(|all| all.iter().all(|public| *public));
    build.libraries = libraries.into_values().map(|library| Artifact { public: is_public(&library.at), ..library }).collect();
    build.only_public = !repositories.is_empty() && repositories.iter().all(|public| *public);
    (build, platforms)
}

/// The dependency plugin of Maven, with its version. A project or its Maven can name another
/// version, which has other goals and another form of its answer. This one needs Maven 3.6.3.
const DEPENDENCY_PLUGIN: &str = "org.apache.maven.plugins:maven-dependency-plugin:3.8.1";

/// Why Maven did not get a library. It says it in the lines about the library, in another form in each version.
fn said_by_maven(lines: &[String], at: &Coordinate) -> String {
    let names = [format!("{}:{}:", at.group, at.artifact), format!("/{}/{}/", at.artifact, at.version)];
    let said: Vec<&str> = lines.iter().filter(|line| names.iter().any(|name| line.contains(name))).map(|line| line.trim_start_matches("[ERROR]").trim()).collect();
    let of_server = said.iter().find_map(|line| silent::said_of_server(line));
    let found = of_server.or_else(|| said.iter().find_map(|line| line.find("Could not").and_then(|at| line.get(at..)).map(String::from)));
    let text = found.unwrap_or_else(|| if said.is_empty() { "Maven got no archive of it".into() } else { said.join(" ") });
    servers_only(&text).chars().take(MOST_OF_REASON).collect()
}

const NO_PROJECT: &str = "<project><modelVersion>4.0.0</modelVersion><groupId>scratchcrew</groupId><artifactId>none</artifactId><version>1</version></project>";

fn hosts(repositories: &maven::Sources) -> BTreeSet<String> {
    repositories.addresses().filter_map(silent::server_of).collect()
}

/// Lets Maven write the trees of its modules, without the servers that give no answer. Gives the options for the
/// web that worked, and these servers.
fn without_silent(
    runner: &Runner,
    offline: bool,
    write_tree: impl Fn(&[String]) -> Result<std::process::Output>,
    of_settings: impl Fn() -> Result<maven::Sources>,
    of_project: impl Fn(&[String]) -> Result<maven::Sources>,
) -> Result<(Vec<String>, Silent)> {
    let mut web = if offline { vec!["-o".to_string()] } else { Vec::new() };
    let (mut runs, silent) = silent::run_without(offline, |silent| {
        let is_first = silent.why().is_none();
        let (mut asked, mut done) = (if is_first { BTreeSet::new() } else { hosts(&of_settings()?) }, None);
        loop {
            // The file of a library can name one more server, which Maven then lists too.
            if !is_first {
                let before = asked.len();
                asked.extend(hosts(&of_project(&silent.options_of_maven(&asked))?));
                if let Some(done) = done.take().filter(|_| asked.len() == before) {
                    return Ok(done);
                }
                web = silent.options_of_maven(&asked);
            }
            let answer = write_tree(&web)?;
            if is_first || !answer.status.success() {
                return Ok(answer);
            }
            done = Some(answer);
        }
    })?;
    let last = runs.pop().context("Maven did not run")?;
    runner.answer(&last.done)?;
    Ok((web, silent))
}

/// The most characters of the reason for one library.
const MOST_OF_REASON: usize = 300;

/// The arguments of a call of one goal of the plugin.
fn call_of_maven(place: &Place, web: &[String], first: &[&str], repository: &str, goal: &str, options: &[&str]) -> Vec<String> {
    // Without `-U`, Maven asks only once a day for a library that a server did not have.
    let again = place.at_once.then_some("-U");
    let goal = format!("{DEPENDENCY_PLUGIN}:{goal}");
    // One thread: the modules write one after the other into the file of the trees.
    let common = web.iter().map(String::as_str).chain(["-B", "-q", "-T", "1"]).chain(again).chain(first.iter().copied());
    common.chain([repository, goal.as_str()]).chain(options.iter().copied()).map(String::from).collect()
}

/// The libraries of a Maven build and their archives. No call needs a module of the project that
/// a build made before: the tree and the sources come from the pom files alone.
fn maven(runner: &Runner, place: &Place, offline: bool) -> Result<Build> {
    let (tree, archives) = (place.state.join("tree.json"), Archives::start(&place.state)?);
    // Maven gets the repository that the provider reads. Its own choice can be another one: a
    // settings file can name one, and a Maven before 3.9 does not read MAVEN_ARGS.
    let store = maven::store()?;
    let repository = format!("-Dmaven.repo.local={}", store.display());
    let call = |web: &[String], first: &[&str], goal: &str, options: &[&str]| call_of_maven(place, web, first, &repository, goal, options);
    // The goal prints the repositories only without `-q`. Without an answer, no library counts as public.
    let repositories = |web: &[String], options: &[&str]| -> Result<maven::Sources> {
        let loud: Vec<String> = call(web, &["--fail-never"], "list-repositories", options).into_iter().filter(|argument| argument != "-q").collect();
        Ok(maven::Sources::told(&String::from_utf8_lossy(&runner.run(&loud)?.stdout)))
    };
    let write_tree = |web: &[String]| {
        if tree.exists() {
            std::fs::remove_file(&tree).with_context(|| format!("cannot remove {}", tree.display()))?;
        }
        runner.run(&call(web, &[], "tree", &["-DoutputType=json", "-DappendOutput=true", &format!("-DoutputFile={}", tree.display())]))
    };
    // Maven gets the parts of its plugin only after the libraries of the project. A project without any brings them.
    let no_project = place.state.join("empty.pom.xml");
    std::fs::write(&no_project, NO_PROJECT).with_context(|| format!("cannot write {}", no_project.display()))?;
    let outside = ["-f", &no_project.display().to_string()];
    let (web, silent) = without_silent(runner, offline, write_tree, || repositories(&[], &outside), |web| repositories(web, &[]))?;
    let trees = Trees::of(&tree)?;
    runner.tell(&call(&web, &[], "collect", &["-Dclassifier=sources"]))?;
    // Maven resolves the compiled archives of a module only together with the modules that it
    // needs, and it has those only after a build of the project. It downloads the other archives
    // before it fails for such a module. So its status says nothing, and the archives do.
    let done = runner.run(&call(&web, &["--fail-never"], "resolve", &[]))?;
    let file = |at: &Coordinate, end: &str| Some(maven::path(&store, at, end)).filter(|p| p.is_file());
    let lost = || -> BTreeSet<Coordinate> { trees.lost(|at, end| file(at, end).is_some()).into_iter().cloned().collect() };
    let lines = tool::lines(&done);
    let repositories = repositories(&web, &[])?;
    let again = |web: &[String], pom: &str| runner.run(&call(web, &["--fail-never"], "resolve", &["-f", pom])).map(drop);
    let with_pom = lost().into_iter().filter_map(|at| Some((at.clone(), file(&at, ".pom")?))).collect::<Vec<_>>();
    archives.get(runner.folder, &silent, &repositories, &with_pom, again)?;
    let lost = lost();
    let of = |(at, told): (&Coordinate, &Told)| Artifact {
        direct: told.direct,
        public: repositories.gave(&store, at),
        sources: file(at, "-sources.jar"),
        binary: file(at, ".jar"),
        at: at.clone(),
        elsewhere: false,
        unresolved: lost.contains(at).then(|| silent.why().unwrap_or_else(|| said_by_maven(&lines, at))),
    };
    let libraries = trees.libraries.iter().map(of).collect();
    let platforms = catalog::imported(runner.folder, &store)?;
    let public = platforms.iter().filter(|pom| repositories.gave_file(pom)).cloned().collect();
    Ok(Build {
        libraries,
        modules: trees.modules,
        managed: catalog::managed(&platforms),
        public_managed: catalog::managed(&public),
        only_public: repositories.are_public(),
        ..Default::default()
    })
}

/// One library in the tree of a module, as the dependency plugin writes it.
#[derive(Deserialize)]
struct Node {
    #[serde(rename = "groupId")]
    group: String,
    #[serde(rename = "artifactId")]
    artifact: String,
    version: String,
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    classifier: String,
    #[serde(default)]
    scope: String,
    #[serde(default)]
    children: Vec<Node>,
}

impl Node {
    fn at(&self) -> Option<Coordinate> {
        Coordinate::new(&self.group, &self.artifact, &self.version)
    }

    /// True if the local repository holds this library as `artifact-version.jar`. Another type or
    /// a classifier has another file or none, and the scope `system` names a file of the project.
    fn is_plain_archive(&self) -> bool {
        self.kind == "jar" && self.classifier.is_empty() && self.scope != "system"
    }
}

/// What the trees tell about one library.
#[derive(Debug, Default, PartialEq)]
struct Told {
    /// A module names it itself.
    direct: bool,
    /// A module uses its plain archive, which the download must bring.
    jar: bool,
}

/// The trees of all modules of a project.
#[derive(Debug, Default)]
struct Trees {
    modules: BTreeSet<Coordinate>,
    /// A module of the project is none: its code is in the repository.
    libraries: BTreeMap<Coordinate, Told>,
}

impl Trees {
    /// Each module writes its tree into the file, also one without libraries.
    fn of(file: &Path) -> Result<Trees> {
        let text = files::text(file).context("Maven wrote no file with the trees of its modules")?;
        Trees::read(&text).with_context(|| format!("cannot read {}", file.display()))
    }

    /// From the file of the dependency plugin: one tree for each module, one after the other.
    fn read(text: &str) -> Result<Trees> {
        let roots = serde_json::Deserializer::from_str(text).into_iter::<Node>().collect::<Result<Vec<_>, _>>()?;
        let modules: BTreeSet<Coordinate> = roots.iter().filter_map(Node::at).collect();
        let mut libraries: BTreeMap<Coordinate, Told> = BTreeMap::new();
        let mut open: Vec<(&Node, bool)> = roots.iter().flat_map(|module| &module.children).map(|node| (node, true)).collect();
        while let Some((node, direct)) = open.pop() {
            open.extend(node.children.iter().map(|child| (child, false)));
            if let Some(at) = node.at().filter(|at| !modules.contains(at)) {
                let told = libraries.entry(at).or_default();
                told.direct |= direct;
                told.jar |= node.is_plain_archive();
            }
        }
        Ok(Trees { modules, libraries })
    }

    /// The libraries that the download did not bring: a module uses the plain archive, and the
    /// repository `has` neither that archive nor the sources archive. The index works with either.
    fn lost(&self, has: impl Fn(&Coordinate, &str) -> bool) -> Vec<&Coordinate> {
        self.libraries.iter().filter(|(at, told)| told.jar && !has(at, ".jar") && !has(at, "-sources.jar")).map(|(at, _)| at).collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::Provider;

    use super::*;

    #[test]
    fn the_lines_of_gradle_become_a_build() {
        let text = "noise\nSCRATCHCREW-GRADLE\t8.10\t/g\nSCRATCHCREW-JDK\t/jdk\nSCRATCHCREW-POM\t/p.pom\tio.demo\tbom\t1\n\
            SCRATCHCREW-LIB\tio.demo\tcore\t1.0\ttransitive\t\t/core.jar\nSCRATCHCREW-LIB\tio.demo\tcore\t1.0\tdirect\t/core-sources.jar\t\n\
            SCRATCHCREW-LIB\tx\tx.gradle.plugin\t1\tdirect\t\t\nSCRATCHCREW-LIB\t..\tbad\t1\tdirect\t\t\n";
        let (build, platforms) = told_by_gradle(text, None);
        assert_eq!(build.gradle.unwrap().version, "8.10");
        assert_eq!((build.jdk, platforms.len(), build.libraries.len()), (Some("/jdk".into()), 1, 1));
        let core = &build.libraries[0];
        assert_eq!((core.direct, core.sources.clone(), core.binary.clone()), (true, Some("/core-sources.jar".into()), Some("/core.jar".into())));
    }

    #[test]
    fn a_library_that_gradle_did_not_get_is_in_the_build_with_the_reason() {
        let text = "SCRATCHCREW-UNRESOLVED\tio.demo\tcore\t1.0\tdirect\tother\tCould not resolve io.demo:core:1.0. No answer from 'https://user:word@host/core.pom'\n\
            SCRATCHCREW-UNRESOLVED\tio.demo\tcore\t1.0\ttransitive\tother\tCould not resolve io.demo:core:1.0.\n\
            SCRATCHCREW-UNRESOLVED\tio.demo\tbare\t\ttransitive\tother\tnothing gives a version\n\
            SCRATCHCREW-UNRESOLVED\tio.demo\tother\t1.0\tdirect\tother\tnot in this configuration\nSCRATCHCREW-LIB\tio.demo\tother\t1.0\tdirect\t\t/other.jar\n";
        let (build, _) = told_by_gradle(text, None);
        let told: Vec<_> = build.libraries.iter().map(|l| (l.at.to_string(), l.direct, l.unresolved.clone().unwrap_or_default())).collect();
        assert_eq!(told[0], ("io.demo:bare:unresolved".to_string(), false, "nothing gives a version".to_string()));
        assert!(told[1].1 && told[1].2.starts_with("Could not resolve io.demo:core:1.0.") && !told[1].2.contains("word"), "{told:?}");
        assert_eq!(told[2], ("io.demo:other:1.0".to_string(), true, String::new()));
        assert_eq!(told.len(), 3);
    }

    #[test]
    fn each_version_of_maven_tells_why_it_did_not_get_a_library() {
        let at = Coordinate::new("io.demo", "core", "1.0").unwrap();
        for (said, why) in [
            (
                "[ERROR] dependency: io.demo:core:jar:1.0 (compile)\n[ERROR] \tprefixes: Path io/demo/core/1.0/core-1.0.jar NOT allowed from central",
                "dependency: io.demo:core:jar:1.0 (compile) prefixes: Path io/demo/core/1.0/core-1.0.jar NOT allowed from central",
            ),
            (
                "[ERROR] Failure for own:app: Could not find artifact io.demo:core:jar:1.0 in central (https://host.example/m2) -> [Help 1]",
                "Could not find artifact io.demo:core:jar:1.0 in central (https://host.example) -> [Help 1]",
            ),
            (
                "[ERROR] Could not transfer artifact io.demo:core:pom:1.0 from/to corp (https://me:word@host.example/m2): Connection refused",
                "no file from corp (https://host.example): Connection refused",
            ),
            ("[ERROR] io.demo:core-api:jar:1.0 is not here", "Maven got no archive of it"),
        ] {
            assert_eq!(said_by_maven(&said.lines().map(String::from).collect::<Vec<_>>(), &at), why);
        }
    }

    #[test]
    fn a_build_that_ran_offline_is_made_anew_once_the_way_to_the_web_is_open() {
        let root = scratchcrew_testing::Folder::new("scratchcrew-jvm-build");
        root.file("pom.xml", "<project></project>");
        let archive = root.file("store/a.jar", "jar");
        let build = |offline: bool| Build {
            build_files: Mark::of(&format(), &root.0, &build_files(&root.0).unwrap()).unwrap(),
            offline,
            libraries: vec![Artifact { binary: Some(archive.clone()), ..Default::default() }],
            ..Default::default()
        };
        for (offline, closed, current) in [(false, false, true), (false, true, true), (true, true, true), (true, false, false)] {
            assert_eq!(build(offline).is_current(&root.0, closed).unwrap(), current, "offline {offline}, closed {closed}");
        }
        let gone = Build { libraries: vec![Artifact { sources: Some(root.0.join("store/gone.jar")), ..Default::default() }], ..build(false) };
        assert!(!gone.is_current(&root.0, false).unwrap());
        let before = build(false);
        root.file("pom.xml", "<project><name>changed</name></project>");
        assert!(!before.is_current(&root.0, false).unwrap(), "the build files changed");
    }

    #[test]
    fn the_answer_of_an_older_scratchcrew_is_still_read() {
        let old = r#"{"jdk":null,"gradle":null,"stamp":"s","managed":["a:b:1","broken"],"libraries":[{"group":"g","artifact":"a","version":"1","direct":true,"sources":"","binary":"/a.jar"}]}"#;
        let build: Build = serde_json::from_str(old).unwrap();
        assert_eq!((build.libraries[0].sources.clone(), build.libraries[0].binary.clone()), (None, Some("/a.jar".into())));
        assert_eq!(build.managed.iter().map(Coordinate::to_string).collect::<Vec<_>>(), ["a:b:1"]);
        let again: Build = serde_json::from_str(&serde_json::to_string(&build).unwrap()).unwrap();
        assert_eq!(again.managed, build.managed);
    }

    #[test]
    fn the_trees_of_maven_become_the_libraries_without_the_modules_of_the_project() {
        let leaf = |group: &str, artifact: &str, version: &str| {
            format!(r#"{{"groupId":"{group}","artifactId":"{artifact}","version":"{version}","type":"jar","scope":"compile","classifier":""}}"#)
        };
        let of_project = r#"{"groupId":"org.three","artifactId":"local","version":"2","type":"jar","classifier":"","scope":"system"}"#.to_string();
        let other = |artifact: &str, kind: &str, classifier: &str| {
            format!(r#"{{"groupId":"org.three","artifactId":"{artifact}","version":"2","type":"{kind}","classifier":"{classifier}"}}"#)
        };
        let node = |group: &str, artifact: &str, children: &[String]| {
            format!(r#"{{"groupId":"{group}","artifactId":"{artifact}","version":"1","type":"jar","children":[{}]}}"#, children.join(","))
        };
        let parent = r#"{"groupId":"io.demo","artifactId":"parent","version":"1","type":"pom"}"#.to_string();
        let lib = node(
            "io.demo",
            "lib",
            &[
                leaf("org.one", "core", "3.14.0"),
                other("bom", "pom", ""),
                other("native", "jar", "linux-x86_64"),
                other("epoll", "jar", "linux-x86_64"),
                other("tests", "test-jar", "tests"),
                of_project,
            ],
        );
        let guava = node("org.two", "guava", &[leaf("org.two", "failureaccess", "1.0.2"), leaf("..", "bad", "1"), other("native", "jar", ""), leaf("io.demo", "lib", "0.9")]);
        let app = node("io.demo", "app", &[node("io.demo", "lib", &[leaf("org.one", "core", "3.15.0")]), guava, leaf("org.two", "failureaccess", "1.0.2")]);
        let trees = Trees::read(&[parent, lib, app].join("\n")).unwrap();
        assert_eq!(trees.modules.iter().map(Coordinate::to_string).collect::<Vec<_>>(), ["io.demo:app:1", "io.demo:lib:1", "io.demo:parent:1"]);
        let told: Vec<(String, bool, bool)> = trees.libraries.iter().map(|(at, told)| (at.to_string(), told.direct, told.jar)).collect();
        let expected = [
            // A published version of a module is a library. The module itself, at its own version, is none.
            ("io.demo:lib:0.9", false, true),
            // Two modules resolve `core` at two versions: direct for lib, and through lib for app.
            ("org.one:core:3.14.0", true, true),
            ("org.one:core:3.15.0", false, true),
            ("org.three:bom:2", true, false),
            // Only with a classifier: its file has another name.
            ("org.three:epoll:2", true, false),
            ("org.three:local:2", true, false),
            // With a classifier in one place and plain in another: its plain archive counts.
            ("org.three:native:2", true, true),
            ("org.three:tests:2", true, false),
            // Through guava and by the module app itself.
            ("org.two:failureaccess:1.0.2", true, true),
            ("org.two:guava:1", true, true),
        ];
        assert_eq!(told, expected.map(|(at, direct, jar)| (at.to_string(), direct, jar)));
        // Lost is a library whose plain archive a module uses, and that has neither that archive nor its sources.
        let lost = |held: &[&str]| -> Vec<String> { trees.lost(|at, end| held.contains(&format!("{}{end}", at.artifact).as_str())).iter().map(|at| at.to_string()).collect() };
        let plain = ["io.demo:lib:0.9", "org.one:core:3.14.0", "org.one:core:3.15.0", "org.three:native:2", "org.two:failureaccess:1.0.2", "org.two:guava:1"];
        assert_eq!(lost(&[]), plain);
        assert_eq!(lost(&["lib.jar", "core-sources.jar", "native.jar", "failureaccess.jar", "failureaccess-sources.jar"]), ["org.two:guava:1"]);
        assert!(lost(&["lib.jar", "core.jar", "native-sources.jar", "failureaccess.jar", "guava.jar"]).is_empty());
        assert!(Trees::read("").unwrap().libraries.is_empty(), "an empty file has no library");
        let close = r#"{"groupId":"a","artifactId":"b","version":"1","children":[{"groupId":"c","artifactId":"d","version":"1"}]}{"groupId":"a","artifactId":"c","version":"1"}"#;
        assert_eq!(Trees::read(close).unwrap().libraries.len(), 1, "no space between two trees");
        assert!(Trees::read(r#"{"groupId":"a","artifactId":"b","version":"1","children":["#).is_err(), "a tree that Maven did not finish");
    }

    #[test]
    fn a_failed_build_counts_for_the_same_build_files_only() {
        let root = scratchcrew_testing::Folder::new("jvm-failed");
        let (tree, state) = (root.0.join("tree"), root.0.join("state"));
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(tree.join("build.gradle.kts"), "plugins {}\n").unwrap();
        let at = crate::Place { tree: tree.clone(), state, cache: crate::downloads::Cache::at(root.0.join("cache")), build_in: Some(tree.clone()), at_once: false, private: None };
        super::Build::keep_failure(super::Tool::Gradle, &tree, &at, &anyhow::anyhow!("the build script fails at line 3"), false);
        assert_eq!(super::Build::failed(super::Tool::Gradle, &tree, &at, false).as_deref(), Some("the build script fails at line 3"));
        std::fs::write(tree.join("build.gradle.kts"), "plugins { java }\n").unwrap();
        assert_eq!(super::Build::failed(super::Tool::Gradle, &tree, &at, false), None, "the build files changed");
    }

    /// No repository ever told anything about such a name, so only the repositories of the build can show that it
    /// is public.
    #[test]
    fn a_name_of_a_version_catalog_is_public_if_each_repository_of_the_build_is() {
        let root = scratchcrew_testing::Folder::new("jvm-catalog");
        let tree = root.0.join("tree");
        root.file("tree/settings.gradle.kts", "");
        root.file("tree/gradle/libs.versions.toml", "[libraries]\ncore = \"io.demo:core:1.0\"\n");
        std::fs::create_dir_all(root.0.join("state")).unwrap();
        let at = crate::Place {
            tree: tree.clone(),
            state: root.0.join("state"),
            cache: crate::downloads::Cache::at(root.0.join("cache")),
            build_in: None,
            at_once: false,
            private: None,
        };
        let is_private = |name: &str| at.about(&super::super::Jvm, &super::super::Jvm.list(&at).unwrap(), name).is_private();
        assert!(is_private("io.demo:core"), "no build ran");
        for only_public in [true, false] {
            let build_files = super::Mark::of(&super::format(), &tree, &super::build_files(&tree).unwrap()).unwrap();
            let build = super::Build { build_files, tree: tree.clone(), only_public, ..Default::default() };
            std::fs::write(root.0.join("state/resolved.json"), serde_json::to_string(&build).unwrap()).unwrap();
            assert_eq!([is_private("io.demo:core"), is_private("io.demo:other")], [!only_public, false], "{only_public}");
        }
        root.file("tree/settings.gradle.kts", "// another repository");
        assert!(is_private("io.demo:core"), "the build is older than the build files");
    }
}
