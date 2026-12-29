//! The packages that the build reports, for a project without `.venv`: `pip inspect` of the Python of
//! the build command, or `importlib.metadata` of that Python when it has no pip, saved for the calls
//! without a build. A package whose folder lies in the image of
//! the build, and not on this computer, is read from that image (`build_image.rs`). Its RECORD comes
//! from the image at the build, and `fetch` copies its entries.

use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use super::installed::{self, Direct, Metadata, Package};
use super::locks::Project;
use super::{Python, library, modules, plain, safe};
use crate::{
    Place, build_image, files,
    last_build::{self, Mark},
    tool, version_managers,
};
use scratchcrew_index::index::provider::Library;
use scratchcrew_index::index::{read_json, write_json};

/// The version of the report of `pip inspect` that this code reads.
const FORMAT: &str = "1";

/// A program for a Python without pip: it lists the installed distributions with `importlib.metadata`
/// of the standard library, in the form of the entries of `pip inspect`. A virtual environment that uv
/// makes has no pip. `_path` is the folder with the metadata of a distribution in a folder of packages,
/// and the standard library gives it no public name.
const LISTED: &str = r#"import importlib.metadata as m,json;print(json.dumps([{"metadata_location":str(getattr(d,"_path","")),"metadata":{"name":d.metadata.get("Name")or"","version":d.version or"","requires_dist":d.requires or[],"project_url":d.metadata.get_all("Project-URL")or[],"home_page":d.metadata.get("Home-page")},"direct_url":json.loads(d.read_text("direct_url.json")or"null")}for d in m.distributions()]))"#;

/// The programs that can be the Python of the build command, in this order.
const PROGRAMS: [&str; 2] = ["python3", "python"];

/// The report of `pip inspect`.
#[derive(Deserialize)]
struct Report {
    version: String,
    installed: Vec<Reported>,
}

#[derive(Deserialize)]
struct Reported {
    metadata: Metadata,
    metadata_location: PathBuf,
    #[serde(default)]
    direct_url: Option<Direct>,
}

/// The installed packages that the project uses, and the image of the build for those that lie in it.
#[derive(Serialize, Deserialize, Default)]
pub(super) struct Seen {
    /// The work tree of the packages. All work trees of a repository read the saved answer.
    #[serde(default)]
    tree: PathBuf,
    #[serde(default)]
    mark: Mark,
    pub(super) packages: Vec<Package>,
    /// Why the build reported no packages. It stays only while no build reported any.
    pub(super) failed: Option<String>,
    #[serde(flatten)]
    image: build_image::Found,
}

/// What the key of a package in an image names besides its folder, for the check of the copy.
#[derive(Serialize, Deserialize)]
pub(super) struct InImage {
    name: String,
    version: String,
    /// The name of its folder with the metadata.
    info: PathBuf,
}

impl Seen {
    /// The packages of a folder on this computer, such as that of `.venv`.
    pub(super) fn here(tree: &Path, packages: Vec<Package>) -> Seen {
        Seen { tree: tree.into(), packages, ..Seen::default() }
    }

    fn file(at: &Place) -> PathBuf {
        at.state.join("python-packages.json")
    }

    /// A file that cannot be read counts as no answer, and the next build writes it again.
    pub(super) fn saved(at: &Place) -> Seen {
        read_json(&Seen::file(at)).unwrap_or_default()
    }

    /// True if the build had the build files of `tree`, or if no build gave an answer.
    pub(super) fn fits(&self, tree: &Path) -> Result<bool> {
        Ok(self.packages.is_empty() || self.mark.fits(FORMAT, tree, &last_build::files_of(&Python, tree)?)?)
    }

    /// The answer of the build, saved for the calls that run without a build. Without an answer, the
    /// saved one stays.
    pub(super) fn of(at: &Place, project: &Project) -> Result<Seen> {
        let saved = Seen::saved(at);
        let Some(build) = &at.build_in else { return Ok(saved) };
        let seen = match ask_build(build) {
            Ok(reported) => {
                let packages = packages(reported, project);
                let outside = packages.iter().find(|p| !p.info.is_dir()).map(|p| p.info.join("METADATA"));
                let image = build_image::Found::search(outside.as_deref(), &saved.image, "no image of the container service has the folder of this package");
                Seen {
                    tree: at.tree.clone(),
                    mark: Mark::of(FORMAT, &at.tree, &last_build::files_of(&Python, &at.tree)?)?,
                    packages: with_records(packages, &image),
                    failed: None,
                    image,
                }
            }
            Err(e) => {
                eprintln!("{e:#}");
                if !saved.packages.is_empty() {
                    return Ok(saved);
                }
                Seen { failed: Some(format!("{e:#}")), ..Seen::default() }
            }
        };
        write_json(&Seen::file(at), &seen)?;
        Ok(seen)
    }

    /// The library of a package: its entries on this computer, or the key that copies them out of the
    /// image of the build.
    pub(super) fn library(&self, tree: &Path, package: &Package, direct: bool) -> Result<Library> {
        if package.exact.of_tree && self.tree != tree {
            let missing = Some("only the build of another work tree installed it".into());
            return Ok(Library { direct, missing, download: Some("build the index with the build tool".into()), ..library(&package.name, &package.exact) });
        }
        let parts = package.parts.clone().unwrap_or_default();
        let names = modules(parts.iter().filter_map(|p| p.to_str()));
        let mut found = Library { direct, parts: parts.clone(), names, ..library(&package.name, &package.exact) };
        let site = package.info.parent().with_context(|| format!("{} lies in no folder", package.info.display()))?;
        if package.info.is_dir() {
            found.source = Some(site.to_path_buf());
        } else {
            let info = PathBuf::from(files::name(&package.info));
            let entries = parts.into_iter().chain([info.join("METADATA")]).collect();
            self.image.reach(site, Some(entries), InImage { name: package.name.clone(), version: package.version.clone(), info }, &mut found)?;
        }
        let lacking = match &package.parts {
            _ if package.own => Some("its code is in the repository"),
            None => Some("in the image of the build, the list of its files could not be read"),
            Some(parts) if parts.is_empty() => Some("the package lists no source files"),
            Some(_) => None,
        };
        match lacking.filter(|_| found.missing.is_none()) {
            Some(note) => {
                Ok(Library { without_code: package.parts.as_ref().is_some_and(Vec::is_empty) && !package.own, missing: Some(note.into()), source: None, fetch: None, ..found })
            }
            None => Ok(found),
        }
    }
}

/// The packages that the Python of the build command knows: the report of its pip, else the list of
/// [`LISTED`] when it has no pip. `-I` keeps the files and the variables of the project away from
/// Python, and `--isolated` those of the user away from pip. Neither needs the web.
fn ask_build(folder: &Path) -> Result<Vec<Reported>> {
    let choice = version_managers::chosen(folder, folder, &["python"]);
    let of_manager = choice.and_then(|choice| PROGRAMS.iter().find_map(|name| choice.program(name)));
    let program = of_manager.or_else(|| PROGRAMS.into_iter().find_map(tool::which)).with_context(|| format!("there is no {} on PATH", PROGRAMS.join(" or ")))?;
    let name = files::name(&program);
    let shown = format!("{name} -I -m pip inspect");
    let done = run(&program, &["-I", "-m", "pip", "--isolated", "--disable-pip-version-check", "inspect"], folder)
        .with_context(|| format!("{shown}: the build command does not run in {}", folder.display()))?;
    match pip_answer(done.status.success(), &crate::tool::said(&done.stderr)) {
        Pip::Ran => {}
        Pip::Missing => return ask_metadata(&program, folder).with_context(|| format!("{shown} in {} finds no module pip", folder.display())),
        Pip::Failed => bail!("{shown} failed in {}: {}", folder.display(), tool::reason(&tool::lines(&done), &["ERROR:"], 8)),
    }
    let report: Report = serde_json::from_slice(&done.stdout).with_context(|| format!("{shown} in {} gave no answer that scratchcrew can read", folder.display()))?;
    if report.version != FORMAT {
        bail!("{shown} in {} gave a report of the version {}, and scratchcrew reads only the version {FORMAT}", folder.display(), report.version);
    }
    Ok(report.installed)
}

/// The installed distributions as [`LISTED`] gives them, in the form of the entries of a report of pip.
fn ask_metadata(program: &Path, folder: &Path) -> Result<Vec<Reported>> {
    let shown = format!("{} -I -c with importlib.metadata", files::name(program));
    let done = run(program, &["-I", "-c", LISTED], folder).with_context(|| format!("{shown}: the build command does not run"))?;
    if !done.status.success() {
        bail!("{shown} failed: {}", tool::reason(&tool::lines(&done), &[], 8));
    }
    serde_json::from_slice(&done.stdout).with_context(|| format!("{shown} gave no answer that scratchcrew can read"))
}

fn run(program: &Path, arguments: &[&str], folder: &Path) -> Result<std::process::Output> {
    tool::run(Command::new(program).args(arguments).current_dir(folder).stdin(Stdio::null()))
}

/// How pip of the build answered.
#[derive(Debug, PartialEq)]
enum Pip {
    Ran,
    /// The Python has no module pip, as a virtual environment that uv made.
    Missing,
    Failed,
}

/// The kind of the answer of pip. Python names a missing module only in its error text, the line
/// `PROGRAM: No module named pip`, so this function alone reads that text.
fn pip_answer(ran: bool, errors: &str) -> Pip {
    match ran {
        true => Pip::Ran,
        false if errors.lines().any(|l| l.trim_end().ends_with(": No module named pip") || l.trim_end() == "No module named pip") => Pip::Missing,
        false => Pip::Failed,
    }
}

/// The reported packages whose name, version and folder can be used. A name and a version become parts
/// of paths, so only safe words count.
fn packages(reported: Vec<Reported>, project: &Project) -> Vec<Package> {
    let usable = |r: &Reported| safe(&r.metadata.name) && safe(&r.metadata.version) && r.metadata_location.is_absolute() && r.metadata_location.parent().is_some();
    reported
        .into_iter()
        .filter(usable)
        .map(|r| {
            let (name, version) = (r.metadata.name.clone(), r.metadata.version.clone());
            Package::new(project, &version, r.metadata_location, r.metadata, &name, r.direct_url.as_ref())
        })
        .collect()
}

/// The packages with their entries, from their RECORD on this computer or in the image.
fn with_records(packages: Vec<Package>, image: &build_image::Found) -> Vec<Package> {
    let record = |package: &Package| package.info.join("RECORD");
    let outside: Vec<PathBuf> = packages.iter().filter(|p| !p.info.is_dir()).map(record).collect();
    let read = image.read(&outside).unwrap_or_else(|e| {
        eprintln!("{e:#}");
        vec![None; outside.len()]
    });
    let mut from_image = read.into_iter();
    let found = packages
        .into_iter()
        .map(|package| {
            let text = match package.info.is_dir() {
                // As in a folder of packages: without a record, the package lists no files.
                true => Some(files::text(&record(&package)).unwrap_or_default()),
                false => from_image.next().flatten().map(|bytes| String::from_utf8_lossy(&bytes).into_owned()),
            };
            let owned = text.as_deref().map(installed::owned);
            (package.by_record(text.as_deref()), owned)
        })
        .collect();
    installed::with_parts(found)
}

/// Fails unless the copy out of an image holds the package that the key names, as the metadata in
/// the copy says.
pub(super) fn same_package(key: &build_image::Key<InImage>, target: &Path) -> Result<()> {
    let InImage { name, version, info } = &key.more;
    let mut names = info.components();
    if !matches!((names.next(), names.next()), (Some(Component::Normal(_)), None)) {
        bail!("{} is no folder of the metadata of a package", info.display());
    }
    // A copy without metadata is no package.
    let about = Metadata::from_text(&files::text(&target.join(info).join("METADATA")).unwrap_or_default());
    if plain(&about.name) != *name || about.version != *version {
        bail!("the folder {} of the image {} does not hold the package {name} {version}", key.folder.display(), key.image);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exact::Exact;

    const SAMPLE: &str = include_str!("../../../../tests/data/pip-inspect.json");

    fn nowhere() -> Project<'static> {
        Project::bare(Path::new("/w"))
    }

    #[test]
    fn the_report_of_pip_names_each_package_with_its_folder() {
        let report: Report = serde_json::from_str(SAMPLE).unwrap();
        assert_eq!(report.version, FORMAT);
        let found = packages(report.installed, &nowhere());
        let shown: Vec<(&str, &str, &Path)> = found.iter().map(|p| (p.name.as_str(), p.version.as_str(), p.info.as_path())).collect();
        let site = "/usr/local/lib/python3.13/site-packages";
        let at = |folder: &str| Path::new(site).join(folder);
        assert_eq!(
            shown,
            [
                ("pip", "26.2.2", at("pip-26.2.2.dist-info").as_path()),
                ("attrs", "25.3.0", &at("attrs-25.3.0.dist-info")),
                ("jaraco-context", "6.0.1", &at("jaraco.context-6.0.1.dist-info")),
                ("jaraco-functools", "4.1.0", &at("jaraco.functools-4.1.0.dist-info")),
                ("more-itertools", "11.2.1", &at("more_itertools-11.2.1.dist-info")),
                ("six", "1.17.0", &at("six-1.17.0.dist-info")),
            ]
        );
        let functools = found.iter().find(|p| p.name == "jaraco-functools").unwrap();
        assert_eq!(functools.about.requires().collect::<Vec<_>>(), ["more-itertools"]);
        let six = found.iter().find(|p| p.name == "six").unwrap();
        assert_eq!(six.about.urls(), [("home-page".to_string(), "https://github.com/benjaminp/six".to_string())]);
    }

    #[test]
    fn the_list_of_a_python_without_pip_fills_the_same_packages_as_pip() {
        let reported: Vec<Reported> = serde_json::from_str(include_str!("../../../../tests/data/importlib-metadata.json")).unwrap();
        let found = packages(reported, &nowhere());
        let site = Path::new("/opt/venv/lib/python3.13/site-packages");
        let shown: Vec<(&str, &str, PathBuf)> = found.iter().map(|p| (p.name.as_str(), p.version.as_str(), p.info.clone())).collect();
        assert_eq!(
            shown,
            [
                ("attrs", "25.3.0", site.join("attrs-25.3.0.dist-info")),
                ("jaraco-context", "6.0.1", site.join("jaraco.context-6.0.1.dist-info")),
                ("jaraco-functools", "4.1.0", site.join("jaraco.functools-4.1.0.dist-info")),
                ("more-itertools", "11.2.1", site.join("more_itertools-11.2.1.dist-info")),
                ("six", "1.17.0", site.join("six-1.17.0.dist-info")),
            ]
        );
        let functools = found.iter().find(|p| p.name == "jaraco-functools").unwrap();
        assert_eq!(functools.about.requires().collect::<Vec<_>>(), ["more-itertools"]);
        let six = found.iter().find(|p| p.name == "six").unwrap();
        assert_eq!(six.about.urls(), [("home-page".to_string(), "https://github.com/benjaminp/six".to_string())]);
        // A distribution that is not in a folder gives no place, and stays out.
        let odd: Vec<Reported> = serde_json::from_str(r#"[{"metadata_location": "", "metadata": {"name": "zipped", "version": "1"}}]"#).unwrap();
        assert!(packages(odd, &nowhere()).is_empty());
    }

    #[test]
    fn only_a_python_without_the_module_pip_is_asked_the_other_way() {
        for (ran, errors, expected) in [
            (true, "", Pip::Ran),
            (true, "WARNING: something\n", Pip::Ran),
            (false, "/opt/venv/bin/python3: No module named pip\n", Pip::Missing),
            (false, "/usr/bin/python3: No module named pip", Pip::Missing),
            (false, "No module named pip\r\n", Pip::Missing),
            (false, "/usr/bin/python3: No module named pip._internal\n", Pip::Failed),
            (false, "ERROR: unknown command \"inspect\"\n", Pip::Failed),
            (false, "", Pip::Failed),
        ] {
            assert_eq!(pip_answer(ran, errors), expected, "{ran} {errors:?}");
        }
    }

    #[test]
    fn a_report_with_unsafe_words_or_places_leaves_those_packages_out() {
        let report = r#"{"version": "1", "installed": [
            {"metadata": {"name": "../evil", "version": "1"}, "metadata_location": "/site/evil-1.dist-info"},
            {"metadata": {"name": "ok", "version": "1/../2"}, "metadata_location": "/site/ok-1.dist-info"},
            {"metadata": {"name": "relative", "version": "1"}, "metadata_location": "site/relative-1.dist-info"},
            {"metadata": {"name": "top", "version": "1"}, "metadata_location": "/"},
            {"metadata": {"name": "Good.Name", "version": "2.0"}, "metadata_location": "/site/good_name-2.0.dist-info"}
        ]}"#;
        let report: Report = serde_json::from_str(report).unwrap();
        let names: Vec<String> = packages(report.installed, &nowhere()).into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["good-name"]);
    }

    #[test]
    fn a_package_without_an_image_gets_the_reason_and_one_without_files_says_so() {
        let package = |parts: Option<Vec<PathBuf>>| Package {
            name: "six".into(),
            version: "1.17.0".into(),
            exact: Exact::release("1.17.0"),
            own: false,
            info: PathBuf::from("/scratchcrew-no-such-site/six-1.17.0.dist-info"),
            parts,
            about: Metadata::default(),
        };
        let seen = Seen::default();
        let found = seen.library(Path::new("/w"), &package(Some(vec![PathBuf::from("six.py")])), true).unwrap();
        assert_eq!(found.missing.as_deref(), Some("in the image of the build, could not be read: no image was found"));
        assert_eq!((found.names, found.direct), (vec!["six".to_string()], true));
        let found = seen.library(Path::new("/w"), &package(Some(Vec::new())), false).unwrap();
        assert_eq!(found.missing.as_deref(), Some("in the image of the build, could not be read: no image was found"), "the first reason counts");
        let with_image: Seen = serde_json::from_str(r#"{"packages": [], "image": "sha256:b01dface"}"#).unwrap();
        let found = with_image.library(Path::new("/w"), &package(Some(vec![PathBuf::from("six.py")])), false).unwrap();
        let key: serde_json::Value = serde_json::from_str(found.fetch.as_deref().unwrap()).unwrap();
        assert_eq!(key["folder"], "/scratchcrew-no-such-site");
        assert_eq!(key["entries"], serde_json::json!(["six.py", "six-1.17.0.dist-info/METADATA"]));
        assert_eq!(key["info"], "six-1.17.0.dist-info");
        for (parts, note) in [(None, "in the image of the build, the list of its files could not be read"), (Some(Vec::new()), "the package lists no source files")] {
            let found = with_image.library(Path::new("/w"), &package(parts), false).unwrap();
            assert_eq!((found.missing.as_deref(), found.fetch), (Some(note), None));
        }
    }

    #[test]
    fn a_copy_counts_only_for_the_package_of_its_key() {
        let target = scratchcrew_testing::Folder::new("scratchcrew-python-unit");
        target.file("six-1.17.0.dist-info/METADATA", "Metadata-Version: 2.1\nName: six\nVersion: 1.17.0\n");
        let key = |name: &str, version: &str, info: &str| build_image::Key {
            image: "sha256:b01dface".into(),
            folder: PathBuf::from("/site"),
            entries: None,
            more: InImage { name: name.into(), version: version.into(), info: PathBuf::from(info) },
        };
        assert!(same_package(&key("six", "1.17.0", "six-1.17.0.dist-info"), &target.0).is_ok());
        for (name, version, info) in [("six", "1.16.0", "six-1.17.0.dist-info"), ("other", "1.17.0", "six-1.17.0.dist-info"), ("six", "1.17.0", "missing.dist-info")] {
            assert!(same_package(&key(name, version, info), &target.0).is_err(), "{name} {version} {info}");
        }
        for info in ["../six-1.17.0.dist-info", "/six-1.17.0.dist-info", "a/b", ""] {
            let refused = same_package(&key("six", "1.17.0", info), &target.0).unwrap_err();
            assert!(refused.to_string().contains("is no folder of the metadata"), "{info}");
        }
    }
}
