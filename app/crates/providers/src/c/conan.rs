//! The packages of Conan 2. It downloads the recipes and the sources of all packages without a compile, and
//! it says so as JSON. The revision of a recipe names the content of a package.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::LazyLock;

use anyhow::{Context, Result, bail};
use regex::Regex;
use serde::Deserialize;

use super::build::{Kind, program};
use super::fetched::Fetched;
use super::inputs::Inputs;
use super::packages::{Packages, Run};
use super::{Project, conan_home, logins};
use crate::python::code::{Part, parts};
use crate::{files, is_word, set, tool};

/// The files that name the packages of a project, the one that Conan takes first at the front.
const FILES: [&str; 2] = ["conanfile.py", "conanfile.txt"];
pub(super) const LOCK: &str = "conan.lock";
/// The answer of `conan graph info -f json`.
#[derive(Deserialize)]
struct Answer {
    graph: Graph,
}
/// The version of a package that Conan does not have itself.
pub(super) const OF_SYSTEM: &str = "system";

#[derive(Deserialize)]
struct Graph {
    /// The packages by their number. The project itself is one of them.
    nodes: BTreeMap<String, Node>,
}

/// One package. A field that Conan does not know is null.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Node {
    /// `name/version#revision`.
    #[serde(rename = "ref")]
    reference: Option<String>,
    name: Option<String>,
    version: Option<String>,
    /// The revision of the recipe.
    rrev: Option<String>,
    package_id: Option<String>,
    recipe: Option<String>,
    recipe_folder: Option<PathBuf>,
    source_folder: Option<PathBuf>,
    homepage: Option<String>,
    /// `host` for a library of the project, and `build` for a tool that runs in the build.
    context: Option<String>,
    dependencies: BTreeMap<String, Dependency>,
}

impl Node {
    fn is_editable(&self) -> bool {
        self.recipe.as_deref() == Some("Editable")
    }

    /// The recipe of a package with the version `system` only asks the system for the library.
    fn is_library(&self) -> bool {
        self.version.as_deref() != Some(OF_SYSTEM) && self.context.as_deref() != Some("build") && !["Consumer", "Platform"].contains(&self.recipe.as_deref().unwrap_or_default())
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Dependency {
    direct: bool,
}

/// `conan.lock`. Each entry is `name/version#revision%time`.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Lock {
    requires: Vec<String>,
    build_requires: Vec<String>,
    python_requires: Vec<String>,
}

impl Lock {
    fn read(path: &Path) -> Result<Lock> {
        serde_json::from_str(&files::text(path)?).with_context(|| format!("cannot read {}", path.display()))
    }

    fn of(project: &Project) -> Lock {
        let beside = file(project).map(|path| path.with_file_name(LOCK)).filter(|path| path.is_file());
        beside
            .map(|path| Lock::read(&path))
            .transpose()
            .unwrap_or_else(|e| {
                eprintln!("{e:#}");
                None
            })
            .unwrap_or_default()
    }

    fn entries(&self) -> impl Iterator<Item = &str> {
        self.requires.iter().map(|entry| entry.split_once('%').map_or(entry.as_str(), |(reference, _)| reference))
    }
}

/// The file that names the packages of the project: the one that is closest to the root.
pub(super) fn file(project: &Project) -> Option<&PathBuf> {
    let place = |path: &&PathBuf| FILES.iter().position(|name| files::name(path) == *name).map(|at| (path.components().count(), at));
    project.build_files.iter().filter(|path| place(path).is_some()).min_by_key(place)
}

/// Each package that the lock file `path` names, also a tool of the build.
pub(super) fn named(path: &Path) -> Result<Vec<String>> {
    let Lock { requires, build_requires, python_requires } = Lock::read(path)?;
    Ok([requires, build_requires, python_requires].concat())
}

/// The packages in a recipe or a list of Conan, such as `fmt/11.0`, and the name of the project itself. Not each text
/// with a slash is a package.
pub(super) fn references(path: &Path) -> Result<Vec<String>> {
    let text = files::text(path)?;
    if path.extension().is_none_or(|end| end != "py") {
        return Ok(text.lines().filter_map(package_in).collect());
    }
    static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\s*name\s*=\s*$").expect("the pattern is valid"));
    let mut found = Vec::new();
    let mut is_name = false;
    for part in parts(&text) {
        match part {
            Part::Code(code) => is_name = NAME.find_iter(code).any(|found| found.end() == code.len()),
            Part::Text(text) => found.extend(if is_name { Some(text.to_string()) } else { package_in(text) }),
        }
    }
    Ok(found)
}

/// The name of the package at the start of `text`. A recipe can add the version in code, so the text can end with
/// the slash.
fn package_in(text: &str) -> Option<String> {
    static REFERENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^[ \t]*(\w[\w.+-]*)/(?:[^\s"'/]|$)"#).expect("the pattern is valid"));
    Some(REFERENCE.captures(text)?.get(1)?.as_str().to_string())
}

/// The folder in which the user has the packages that are built.
pub(super) fn built() -> Option<PathBuf> {
    let home = set("CONAN_HOME").map(PathBuf::from).or_else(|| Some(scratchcrew_base::paths::home().ok()?.join(".conan2")))?;
    Some(home.join("p/b"))
}

/// Conan with the folder of its packages.
struct Conan {
    file: PathBuf,
    /// The folder of the work tree. None only for the question where that of the user is.
    home: Option<PathBuf>,
    closed: bool,
}

impl Conan {
    fn of(file: PathBuf, run: &Run) -> Result<Conan> {
        let mut conan = Conan { file, home: None, closed: run.closed };
        let user = PathBuf::from(String::from_utf8_lossy(&conan.run(&["config", "home"])?.stdout).trim());
        let own = run.own.join("conan");
        std::fs::create_dir_all(&own).with_context(|| format!("cannot make {}", own.display()))?;
        // Conan installs nothing without a profile, so a folder without one belongs to nobody.
        let has_user = !files::entries(&user.join(conan_home::PROFILES), |_| true).is_empty();
        if has_user {
            let store = conan_home::has_other_store(&user).then(|| conan.setting(conan_home::STORE_SETTING)).transpose()?.flatten();
            conan_home::without_logins(&user, &own, store.map(PathBuf::from))?;
        } else {
            conan_home::alone(&own)?;
        }
        conan.home = Some(own);
        if !has_user {
            conan.checked(&["profile", "detect", "--exist-ok"])?;
        }
        Ok(conan)
    }

    fn run(&self, arguments: &[&str]) -> Result<Output> {
        let mut command: Command = program("conan")?;
        // The folder can hold a file `.conanrc` with settings of Conan.
        command.args(arguments).current_dir(self.file.parent().context("a file without a folder")?);
        // The question for the folder of the user needs the real home folder, and it starts no download.
        if let Some(home) = &self.home {
            command.env("CONAN_HOME", home);
            logins::remove(&mut command, home.parent().context("a folder without a parent")?)?;
        }
        tool::run(&mut command)
    }

    /// The value of a setting of the user, which can be a template.
    fn setting(&self, name: &str) -> Result<Option<String>> {
        let done = self.checked(&["config", "show", name])?;
        Ok(String::from_utf8_lossy(&done.stdout).lines().find_map(|line| line.trim().strip_prefix(name)?.strip_prefix(':').map(|value| value.trim().to_string())))
    }

    fn checked(&self, arguments: &[&str]) -> Result<Output> {
        let done = self.run(arguments)?;
        if done.status.success() { Ok(done) } else { bail!("{}", problem(&done)) }
    }

    /// The packages of `of`, a file or `--requires` with a package, with their sources if `sources`.
    fn info(&self, of: &[&str], sources: bool) -> Result<Output> {
        let mut arguments = [&["graph", "info"], of, &["-f", "json"]].concat();
        arguments.extend(if sources { &["-c:a", "tools.build:download_source=True"][..] } else { &[] });
        arguments.extend(self.closed.then_some("--no-remote"));
        self.run(&arguments)
    }

    /// The packages of the project with their sources, and what Conan could not find.
    fn graph(&self) -> Result<(Graph, Option<String>)> {
        let file = self.file.to_string_lossy();
        let mut done = self.info(&[&file], true)?;
        let read = |done: &Output| serde_json::from_slice::<Answer>(&done.stdout).map(|answer| answer.graph).context("cannot read the answer of conan graph info");
        if !done.status.success() && read(&done).is_err() {
            // One package whose sources no server gives stops Conan.
            done = self.info(&[&file], false)?;
        }
        // With a package that is on no server, Conan fails and still names the others.
        let mut graph = match read(&done) {
            Ok(graph) => graph,
            Err(_) if !done.status.success() => bail!("{}", problem(&done)),
            Err(e) => return Err(e),
        };
        // In both cases, the packages have no sources in the answer. Each of the others still gets its own.
        for node in graph.nodes.values_mut().filter(|node| node.is_library() && !node.is_editable() && node.source_folder.is_none()) {
            let Some(reference) = &node.reference else { continue };
            // A failure says that this one package has no sources, and its headers can still be here.
            let alone = read(&self.info(&["--requires", reference], true)?).ok();
            node.source_folder = alone.and_then(|graph| graph.nodes.into_values().find(|other| other.reference == node.reference)?.source_folder);
        }
        Ok((graph, (!done.status.success()).then(|| problem(&done))))
    }

    /// Writes the files with which the build tool finds the packages, if all are built. `folder` gets them.
    fn install(&self, folder: &Path, kind: Option<Kind>) -> Result<Option<Vec<String>>> {
        let (wanted, generators) = match kind {
            Some(Kind::Meson) => ("conan_meson_native.ini", ["MesonToolchain", "PkgConfigDeps"]),
            Some(Kind::CMake | Kind::Xmake) | None => ("conan_toolchain.cmake", ["CMakeToolchain", "CMakeDeps"]),
        };
        let (file, out) = (self.file.to_string_lossy(), folder.to_string_lossy());
        // Conan writes a file with presets for the user into the project, unless the setting is empty.
        let mut arguments = vec!["install", &*file, "-of", &*out, "-c", "tools.cmake.cmaketoolchain:user_presets="];
        arguments.extend(self.closed.then_some("--no-remote"));
        let given = generators.map(|name| ["-g", name]).concat();
        // The project can name them itself, and Conan then refuses to get them twice.
        for more in [&[][..], &given] {
            scratchcrew_base::shared_files::remove_tree(folder).or_else(|e| if folder.exists() { Err(e) } else { Ok(()) })?;
            if !self.run(&[&arguments, more].concat())?.status.success() {
                return Ok(None);
            }
            if let Some(found) = files::find(folder, &[], usize::MAX, &|name| name == wanted)?.first() {
                let found = found.display();
                return Ok(Some(match kind {
                    // The file of Conan turns the wrap files of the project off.
                    Some(Kind::Meson) => {
                        let wraps = (!self.closed).then(|| "--wrap-mode=default".to_string());
                        ["--native-file".to_string(), found.to_string()].into_iter().chain(wraps).collect()
                    }
                    Some(Kind::CMake | Kind::Xmake) | None => vec![format!("-DCMAKE_TOOLCHAIN_FILE={found}"), "-DCMAKE_BUILD_TYPE=Release".into()],
                }));
            }
        }
        Ok(Some(Vec::new()))
    }

    /// The headers of a package that is built.
    fn package(&self, node: &Node) -> Option<PathBuf> {
        let package = format!("{}:{}", node.reference.as_ref()?, node.package_id.as_ref()?);
        let done = self.run(&["cache", "path", &package]).ok().filter(|done| done.status.success())?;
        Some(PathBuf::from(String::from_utf8_lossy(&done.stdout).trim()).join("include")).filter(|folder| folder.is_dir())
    }

    fn library(&self, node: &Node, direct: bool, lock: &Lock, inputs: &dyn Fn(&Path) -> Inputs) -> Option<Fetched> {
        let (name, version) = (node.name.clone()?, node.version.clone()?);
        let has_files = |folder: &PathBuf| !files::entries(folder, |_| true).is_empty();
        // A package in development has no copy in the folder of Conan.
        let source = if node.is_editable() { node.recipe_folder.clone() } else { node.source_folder.clone().filter(has_files) };
        let headers = source.is_none();
        let source = source.or_else(|| self.package(node));
        Some(Fetched {
            missing: source.is_none().then(|| "Conan has neither its sources nor its package on this computer".into()),
            inputs: source.as_deref().filter(|_| node.is_editable()).map(inputs).unwrap_or_default(),
            source: source.unwrap_or_default(),
            headers,
            direct,
            url: node.homepage.clone().filter(|url| url.starts_with("http")),
            is_fixed: lock.entries().any(|entry| Some(entry) == node.reference.as_deref()),
            revision: node.rrev.clone(),
            name,
            version,
            is_package: true,
            ..Fetched::default()
        })
    }
}

/// The reason in the output of Conan. The answer itself is no reason.
fn problem(done: &Output) -> String {
    let errors = Output { stdout: Vec::new(), ..done.clone() };
    let why = tool::reason(&tool::lines(&errors), &["ERROR"], 4).trim_start_matches("ERROR: ").to_string();
    logins::told(&why, "conan install")
}

pub(super) fn packages(project: &Project, run: &Run) -> Result<Option<Packages>> {
    let Some(path) = file(project) else { return Ok(None) };
    let conan = Conan::of(run.folder.join(path.strip_prefix(&project.tree)?), run)?;
    let (Graph { nodes }, gap) = conan.graph()?;
    let arguments = if gap.is_none() { conan.install(&run.own.join("conan-files"), run.tool)? } else { None };
    let direct: Vec<&String> = nodes
        .values()
        .filter(|node| node.recipe.as_deref() == Some("Consumer"))
        .flat_map(|node| node.dependencies.iter().filter(|(_, dependency)| dependency.direct).map(|(number, _)| number))
        .collect();
    let lock = Lock::of(project);
    let inputs = |folder: &Path| Inputs::of(&project.tree, folder.strip_prefix(run.folder).ok().map(|below| project.tree.join(below)).into_iter().collect());
    let fetched = nodes.iter().filter(|(_, node)| node.is_library()).filter_map(|(number, node)| conan.library(node, direct.contains(&number), &lock, &inputs)).collect();
    let unlisted = nodes.values().filter(|node| !node.is_library()).filter_map(|node| node.name.clone()).collect();
    let unbuilt = arguments.is_none().then(|| format!("conan install {} --build=missing", path.strip_prefix(&project.tree).unwrap_or(path).display()));
    Ok(Some(Packages { fetched, unlisted, gaps: gap.into_iter().collect(), arguments: arguments.unwrap_or_default(), unbuilt }))
}

/// The packages that the lock file names, before a build has their sources.
pub(super) fn locked(project: &Project) -> Result<Vec<Fetched>> {
    let Some(path) = file(project) else { return Ok(Vec::new()) };
    let text = files::text(path)?;
    let library = |reference: &str| {
        let (name, rest) = reference.split_once('/')?;
        let (version, revision) = rest.split_once('#').map_or((rest, None), |(version, revision)| (version, Some(revision.to_string())));
        let version = version.split('@').next().unwrap_or(version);
        let direct = text.contains(&format!("{name}/"));
        (version != OF_SYSTEM && is_word(name, "_", "._+-") && is_word(version, "_", "._+-")).then(|| Fetched {
            name: name.into(),
            version: version.into(),
            revision,
            direct,
            is_fixed: true,
            is_package: true,
            ..Fetched::default()
        })
    };
    Ok(Lock::of(project).entries().filter_map(library).collect())
}

/// The packages for a build that the user configured: `folder` holds the files that Conan made for CMake.
pub(super) fn installed(folder: &Path, project: &Project) -> Vec<Fetched> {
    static PACKAGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"set\((\w+)_PACKAGE_FOLDER_\w+\s+"([^"]+)"\)"#).expect("the pattern is valid"));
    static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"set\(PACKAGE_VERSION\s+"([^"]+)"\)"#).expect("the pattern is valid"));
    let named = file(project).and_then(|path| references(path).ok()).unwrap_or_default();
    let library = |path: PathBuf| {
        let text = files::text(&path).ok()?;
        let found = PACKAGE.captures(&text)?;
        // The file is `NAME-CONFIGURATION-ARCHITECTURE-data.cmake`, and the name can have a `-` too.
        let file = files::name(&path);
        let versions = files::entries(folder, |other| {
            let start = other.strip_suffix("-config-version.cmake").or_else(|| other.strip_suffix("ConfigVersion.cmake"));
            start.is_some_and(|start| file.strip_prefix(start).is_some_and(|rest| rest.starts_with('-')))
        });
        let version = versions.first()?;
        let versions = files::text(version).ok()?;
        let source = PathBuf::from(&found[2]).join("include");
        let direct = named.iter().any(|name| *name == found[1]);
        source.is_dir().then(|| Fetched {
            name: found[1].into(),
            version: VERSION.captures(&versions).map_or_else(String::new, |found| found[1].into()),
            source,
            headers: true,
            direct,
            is_package: true,
            // The next installation writes them again, also without a build.
            inputs: Inputs::of(&project.tree, [path.clone(), version.clone()].into()),
            ..Fetched::default()
        })
    };
    files::entries(folder, |name| name.ends_with("-data.cmake")).into_iter().filter_map(library).filter(|library| !library.version.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_comment_or_a_text_of_a_recipe_names_no_package() {
        let root = scratchcrew_testing::Folder::new("c-recipe");
        for (file, text, wanted) in [
            ("conanfile.py", "class A:\n    name = \"shop\"\n    requires = 'fmt/11.0', \"zlib/[>=1.2]\"\n", &["shop", "fmt", "zlib"][..]),
            ("conanfile.py", "# name = 'old'\n    # self.requires(\"zlib/1.3\")\n    self.requires(\"fmt/11\") # \"new/1\"\n", &["fmt"]),
            ("conanfile.py", "self.requires(\"fmt/\" + version)\nself.requires(f'zlib/{version}')\nself.requires('/bzip2/')\n", &["fmt", "zlib"]),
            ("conanfile.py", "\"\"\"\nself.requires(\"zlib/1.3\")\n\"\"\"\ndescription = 'as in requires(\"old/1\")'\n", &[]),
            ("conanfile.txt", "[requires]\nfmt/11.0#abc\n# zlib/1.3 \"old/1\"\n  bzip2/1.0 # new\n", &["fmt", "bzip2"]),
        ] {
            assert_eq!(references(&root.file(file, text)).unwrap(), wanted, "{text}");
        }
    }
}
