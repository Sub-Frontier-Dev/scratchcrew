//! The ports of vcpkg in manifest mode. It downloads and patches the sources of all ports without a compile,
//! and it prints its plan. An overlay port is a folder of the project, so it can differ in each work tree.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::time::SystemTime;

use anyhow::{Context, Result, bail};
use regex::Regex;
use serde::Deserialize;

use super::build::{Kind, add_links};
use super::fetched::Fetched;
use super::inputs::Inputs;
use super::packages::{Packages, Run};
use super::sources;
use super::{Project, logins};
use crate::{files, set, tool};

pub(super) const MANIFEST: &str = "vcpkg.json";
const SETTINGS: &str = "vcpkg-configuration.json";
/// The script of a port.
const PORTFILE: &str = "portfile.cmake";
/// The folder that vcpkg makes for the installed ports.
pub(super) const INSTALLED: &str = "vcpkg_installed";
/// The list of the installed ports in that folder.
pub(super) const STATUS: &str = "vcpkg/status";
/// The variables with the folder of vcpkg and with the folder of downloads that all projects share.
pub(super) const ROOT: &str = "VCPKG_ROOT";
pub(super) const DOWNLOADS: &str = "VCPKG_DOWNLOADS";

/// The fields of `vcpkg.json` that count here.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct Manifest {
    name: Option<String>,
    dependencies: Vec<Dependency>,
    features: BTreeMap<String, Feature>,
    homepage: Option<String>,
    builtin_baseline: Option<String>,
    vcpkg_configuration: Option<Settings>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Feature {
    dependencies: Vec<Dependency>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Dependency {
    Name(String),
    Full { name: String },
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct Settings {
    default_registry: Option<Registry>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Registry {
    baseline: Option<String>,
}

fn json<T: Default + serde::de::DeserializeOwned>(path: &Path) -> T {
    let read = || -> Result<T> { serde_json::from_str(&files::text(path)?).with_context(|| format!("cannot read {}", path.display())) };
    if path.is_file() {
        read().unwrap_or_else(|e| {
            eprintln!("{e:#}");
            T::default()
        })
    } else {
        T::default()
    }
}

/// The manifest of the project. A port in the project has one too, beside its `portfile.cmake`.
pub(super) fn manifest(project: &Project) -> Option<&PathBuf> {
    let manifests = project.build_files.iter().filter(|path| files::name(path) == MANIFEST && !path.with_file_name(PORTFILE).exists());
    manifests.min_by_key(|path| path.components().count())
}

/// The name of the project or port of a manifest, and of all that it can need.
pub(super) fn named(manifest: &Path) -> Vec<String> {
    let Manifest { name, dependencies, features, .. } = json(manifest);
    let needed = dependencies.into_iter().chain(features.into_values().flat_map(|feature| feature.dependencies));
    name.into_iter()
        .chain(needed.map(|needed| match needed {
            Dependency::Name(name) | Dependency::Full { name } => name,
        }))
        .collect()
}

/// True if the files of the project say which state of the ports counts, and with it each version.
fn is_pinned(manifest: &Path) -> bool {
    let Manifest { builtin_baseline, vcpkg_configuration, .. } = json(manifest);
    let settings = vcpkg_configuration.unwrap_or_else(|| json(&manifest.with_file_name(SETTINGS)));
    builtin_baseline.is_some() || settings.default_registry.is_some_and(|registry| registry.baseline.is_some())
}

/// The folder of vcpkg: that of the user, or one in the project.
fn root(project: &Project) -> Option<PathBuf> {
    let is_root = |folder: &PathBuf| folder.join(".vcpkg-root").is_file() && folder.join("vcpkg").is_file();
    let of_path = || tool::which("vcpkg")?.canonicalize().ok()?.parent().map(Path::to_path_buf);
    let given = [ROOT, "VCPKG_INSTALLATION_ROOT"].iter().filter_map(|name| set(name)).map(PathBuf::from);
    given.chain(["vcpkg", "external/vcpkg", "third_party/vcpkg"].map(|folder| project.tree.join(folder))).chain(of_path()).find(is_root)
}

/// The folder in which the user has the ports that are built. vcpkg has more ways to set one.
pub(super) fn built() -> Option<PathBuf> {
    let given = set("VCPKG_DEFAULT_BINARY_CACHE").map(PathBuf::from);
    let usual = || Some(set("XDG_CACHE_HOME").map(PathBuf::from).or_else(|| Some(scratchcrew_base::paths::home().ok()?.join(".cache")))?.join("vcpkg/archives"));
    given.or_else(usual)
}

/// One line of the plan.
#[derive(Debug, PartialEq)]
struct Port {
    name: String,
    triplet: String,
    version: String,
    /// The number of the changes of the port for one version of the library.
    revision: Option<String>,
    /// The project names it itself.
    direct: bool,
    /// The folder of the port, if it is none of vcpkg itself.
    folder: Option<PathBuf>,
}

/// The ports of the plan that `vcpkg install` prints, such as `  * bzip2[core]:x64-linux@1.0.8#6`. The star
/// marks a port that only another one needs.
fn plan(text: &str) -> Vec<Port> {
    static LINE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^  ([ *]) ([a-z0-9][a-z0-9-]*)(?:\[[^\]]*\])?:([a-z0-9-]+)@([^\s#]+)(?:#(\d+))?(?: -- (.+))?$").expect("the pattern is valid"));
    let port = |line: &str| {
        let found = LINE.captures(line)?;
        let part = |at: usize| found.get(at).map(|part| part.as_str().to_string());
        Some(Port { direct: part(1)? == " ", name: part(2)?, triplet: part(3)?, version: part(4)?, revision: part(5), folder: part(6).map(PathBuf::from) })
    };
    text.lines().filter_map(port).collect()
}

/// vcpkg with folders of its own for all that it writes.
struct Vcpkg<'a> {
    root: PathBuf,
    /// The folder with the manifest.
    folder: PathBuf,
    own: PathBuf,
    run: &'a Run<'a>,
}

impl Vcpkg<'_> {
    fn part(&self, name: &str) -> PathBuf {
        self.own.join(name)
    }

    fn command(&self) -> Result<Command> {
        let mut command = Command::new(self.root.join("vcpkg"));
        command.arg("install").current_dir(&self.folder).stdin(std::process::Stdio::null()).env(ROOT, &self.root).env("VCPKG_DISABLE_METRICS", "1").env_remove(DOWNLOADS);
        for (option, folder) in [
            ("--x-manifest-root", self.folder.clone()),
            ("--x-install-root", self.part(INSTALLED)),
            ("--x-buildtrees-root", self.part("buildtrees")),
            ("--x-packages-root", self.part("packages")),
            ("--downloads-root", self.part("downloads")),
        ] {
            command.arg(format!("{option}={}", folder.display()));
        }
        logins::remove(&mut command, self.run.own)?;
        if self.run.closed {
            command.arg("--no-downloads");
        }
        Ok(command)
    }

    /// The ports with their sources, and what vcpkg could not download.
    fn sources(&self) -> Result<(Vec<Port>, Option<String>)> {
        // The folders of earlier runs have the sources of other versions and patches.
        for name in ["buildtrees", "packages", INSTALLED] {
            let folder = self.part(name);
            if folder.exists() {
                scratchcrew_base::shared_files::remove_tree(&folder)?;
            }
        }
        std::fs::create_dir_all(self.part("downloads")).with_context(|| format!("cannot make {}", self.own.display()))?;
        if let Some(shared) = set(DOWNLOADS).map(PathBuf::from) {
            add_links(&shared, &self.part("downloads"), |path| path.is_file())?;
        }
        let done = tool::run(self.command()?.args(["--only-downloads", "--binarysource=clear"]))?;
        let ports = plan(&String::from_utf8_lossy(&done.stdout));
        let problem = (!done.status.success()).then(|| tool::reason(&tool::lines(&done), &["error:", "Error:"], 4));
        let problem = problem.map(|why| logins::told(&why, "vcpkg install"));
        match problem {
            Some(problem) if ports.is_empty() => bail!("{problem}"),
            problem => Ok((ports, problem)),
        }
    }

    /// Installs the ports that are built already, from the cache of the user, and gives the arguments with which
    /// CMake finds them.
    fn install(&self) -> Result<Option<Vec<String>>> {
        let done = tool::run(self.command()?.args(["--only-binarycaching", "--binarysource=clear;default,read"]))?;
        let toolchain = self.root.join("scripts/buildsystems/vcpkg.cmake");
        Ok(done.status.success().then(|| {
            vec![
                format!("-DCMAKE_TOOLCHAIN_FILE={}", toolchain.display()),
                "-DVCPKG_MANIFEST_INSTALL=OFF".into(),
                format!("-DVCPKG_INSTALLED_DIR={}", self.part(INSTALLED).display()),
            ]
        }))
    }

    /// The folder with the sources of a port. A port that only copies headers has them in its package.
    fn source(&self, port: &Port) -> Option<PathBuf> {
        let sources = self.part("buildtrees").join(&port.name).join("src");
        let found = files::entries(&sources, |_| true).into_iter().filter(|path| path.is_dir()).collect::<Vec<_>>();
        let package = || Some(self.part("packages").join(format!("{}_{}", port.name, port.triplet)).join("include")).filter(|folder| folder.is_dir());
        match found.as_slice() {
            [] => package(),
            [one] => Some(one.clone()),
            // A port can take several archives.
            _ => Some(sources),
        }
    }

    /// Why the sources of a port are not there or not complete. vcpkg ends without an error if only the downloads
    /// were asked for, and the log of the port has the call that failed.
    fn problem(&self, port: &Port) -> Option<String> {
        static FAILED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)CMake Error.*\(z?_?vcpkg_(?:from|download|extract)_\w+\)").expect("the pattern is valid"));
        const MARKS: [&str; 3] = ["fatal:", "error:", "CMake Error"];
        let folder = self.part("buildtrees").join(&port.name);
        let log = files::text(&folder.join(format!("stdout-{}.log", port.triplet))).ok()?;
        if !FAILED.is_match(&log) {
            return None;
        }
        // The programs that vcpkg starts write their errors into files of their own.
        let of_programs = files::entries(&folder, |name| name.ends_with("-err.log")).into_iter().filter_map(|path| files::text(&path).ok());
        let mut texts = of_programs.chain([log]).map(|text| text.lines().filter(|line| !line.trim().is_empty()).map(String::from).collect::<Vec<_>>());
        let lines = texts.find(|lines| lines.iter().any(|line| MARKS.iter().any(|mark| line.contains(mark))))?;
        Some(logins::told(&tool::reason(&lines, &MARKS, 2), "vcpkg install"))
    }

    fn library(&self, port: Port, is_pinned: bool, tree: &Path) -> Option<Fetched> {
        let problem = self.problem(&port);
        let source = self.source(&port).filter(|_| problem.is_none());
        // vcpkg has ports that only help to build others.
        if source.is_none() && problem.is_none() && !port.direct {
            return None;
        }
        // The folder of a port in a registry is one of vcpkg, and the version names its content.
        let overlay = port.folder.clone().filter(|folder| !folder.to_string_lossy().contains("/registries/git-trees/"));
        let about: Manifest = json(&port.folder.clone().unwrap_or_else(|| self.root.join("ports").join(&port.name)).join(MANIFEST));
        // The build can run in another folder than the one that the list is for.
        let inputs = overlay.iter().filter_map(|folder| Some(tree.join(folder.strip_prefix(self.run.folder).ok()?))).collect();
        Some(Fetched {
            missing: problem.or_else(|| source.is_none().then(|| "its port has no sources".into())),
            source: source.unwrap_or_default(),
            name: port.name,
            version: port.version,
            revision: port.revision,
            direct: port.direct,
            url: about.homepage.filter(|url| url.starts_with("http")),
            is_fixed: is_pinned && overlay.is_none(),
            inputs: Inputs::of(tree, inputs),
            is_package: true,
            ..Fetched::default()
        })
    }
}

/// The headers of an installation in the project that is not older than its `manifest`.
fn in_project(project: &Project, manifest: &Path) -> Option<Packages> {
    let folder = manifest.with_file_name(INSTALLED);
    let changed = |path: &Path| path.metadata().and_then(|about| about.modified()).ok();
    let is_current = changed(&folder.join(STATUS)).is_some_and(|installed| Some(installed) >= changed(manifest));
    is_current
        .then(|| Packages { fetched: installed(&folder, project), unbuilt: Some("vcpkg install".into()), ..Packages::default() })
        .filter(|packages| !packages.fetched.is_empty())
}

pub(super) fn packages(project: &Project, run: &Run) -> Result<Option<Packages>> {
    let Some(path) = manifest(project) else { return Ok(None) };
    let root = root(project).context("there is no vcpkg on this computer, set VCPKG_ROOT to its folder")?;
    let below = path.parent().context("a file without a folder")?.strip_prefix(&project.tree)?;
    let vcpkg = Vcpkg { root, folder: run.folder.join(below).components().collect(), own: run.own.join("vcpkg"), run };
    let (ports, gap) = match vcpkg.sources() {
        Ok(found) => found,
        Err(e) => return in_project(project, path).ok_or(e).map(Some),
    };
    let is_pinned = is_pinned(path);
    // This also holds the ports that only help to build others.
    let unlisted = ports.iter().map(|port| port.name.clone()).collect();
    let fetched = ports.into_iter().filter_map(|port| vcpkg.library(port, is_pinned, &project.tree)).collect();
    let arguments = if gap.is_none() && run.tool == Some(Kind::CMake) { vcpkg.install()? } else { None };
    let unbuilt = arguments.is_none().then(|| "vcpkg install".to_string());
    Ok(Some(Packages { fetched, unlisted, gaps: gap.into_iter().collect(), arguments: arguments.unwrap_or_default(), unbuilt }))
}

/// The port `name` in the project, in its state of the installation. It is an old one if the port changed after
/// `installed`.
fn overlay(project: &Project, name: &str, installed: Option<SystemTime>) -> Inputs {
    let is_port = |path: &&PathBuf| files::name(path) == PORTFILE && path.parent().is_some_and(|folder| files::name(folder) == name);
    let folder = project.build_files.iter().find(is_port).and_then(|path| path.parent()).map(Path::to_path_buf);
    let inputs = Inputs::of(&project.tree, folder.into_iter().collect());
    if inputs.last_change(&project.tree) > installed { inputs.of_before() } else { inputs }
}

/// The ports in the folder `installed`, as headers. The list of vcpkg has paragraphs of `Field: value` lines.
pub(super) fn installed(installed: &Path, project: &Project) -> Vec<Fetched> {
    let status = installed.join(STATUS);
    let text = files::text(&status).unwrap_or_default();
    let at = status.metadata().and_then(|about| about.modified()).ok();
    let path = manifest(project);
    let is_pinned = path.is_some_and(|path| is_pinned(path));
    let named = path.and_then(|path| files::text(path).ok()).unwrap_or_default();
    // The last paragraph of a port counts, and one for a feature has no version.
    let mut found: BTreeMap<String, Fetched> = BTreeMap::new();
    for paragraph in text.split("\n\n") {
        let field = |name: &str| paragraph.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(": ")).map(str::trim);
        let (Some(name), Some(version), Some(triplet)) = (field("Package"), field("Version"), field("Architecture")) else { continue };
        if field("Status") != Some("install ok installed") {
            found.remove(name);
            continue;
        }
        let source = installed.join(triplet).join("include");
        let lists = files::entries(&installed.join("vcpkg/info"), |file| file.starts_with(&format!("{name}_")) && file.ends_with(&format!("_{triplet}.list")));
        let start = format!("{triplet}/include/");
        let list = lists.last().and_then(|list| files::text(list).ok()).unwrap_or_default();
        let parts: Vec<PathBuf> = list
            .lines()
            .filter_map(|line| line.strip_prefix(&start))
            .filter(|path| sources::is_header(path) || sources::has_no_ending(Path::new(path)))
            .map(PathBuf::from)
            .filter(|path| source.join(path).is_file())
            .collect();
        if !parts.is_empty() {
            let revision = field("Port-Version").map(String::from);
            let inputs = overlay(project, name, at);
            let library = Fetched {
                name: name.into(),
                version: version.into(),
                revision,
                source,
                parts,
                headers: true,
                direct: named.contains(&format!("\"{name}\"")),
                is_fixed: is_pinned && inputs.paths.is_empty(),
                is_stale: !inputs.is_current(&project.tree),
                inputs,
                is_package: true,
                ..Fetched::default()
            };
            found.insert(name.into(), library);
        }
    }
    found.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plan_names_each_port_with_its_revision_and_its_folder() {
        let text = "The following packages will be built and installed:\n    bzip2[core,tool]:x64-linux@1.0.8#6\n    shop:x64-linux@1.0 -- /p/ports/shop\n  * vcpkg-cmake:x64-linux@2026-12-15\n\
                    Installing 1/3 vcpkg-cmake:x64-linux@2026-12-15...\nbzip2[core,tool]:x64-linux@1.0.8#6 package ABI: 42\n";
        let port = |name: &str, version: &str, revision: Option<&str>, direct: bool, folder: Option<&str>| Port {
            name: name.into(),
            triplet: "x64-linux".into(),
            version: version.into(),
            revision: revision.map(String::from),
            direct,
            folder: folder.map(PathBuf::from),
        };
        let expected =
            [port("bzip2", "1.0.8", Some("6"), true, None), port("shop", "1.0", None, true, Some("/p/ports/shop")), port("vcpkg-cmake", "2026-12-15", None, false, None)];
        assert_eq!(plan(text), expected);
    }
}
