//! The packages that the build reports, for a project without `.venv`: `pip inspect` of the Python of
//! the build command, saved for the calls without a build. A package whose folder lies in the image of
//! the build, and not on this computer, is read from that image (`build_image.rs`). Its RECORD comes
//! from the image at the build, and `fetch` copies its entries.

use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use super::installed::{self, Metadata, Package};
use super::{library, modules, plain, safe};
use crate::index::provider::Library;
use crate::index::{read_json, write_json};
use crate::providers::{Place, build_image, files, tool};

/// The version of the report of `pip inspect` that this code reads.
const FORMAT: &str = "1";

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
}

/// The installed packages that the project uses, and the image of the build for those that lie in it.
#[derive(Serialize, Deserialize, Default)]
pub(super) struct Seen {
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
    pub(super) fn here(packages: Vec<Package>) -> Seen {
        Seen { packages, ..Seen::default() }
    }

    fn file(at: &Place) -> PathBuf {
        at.state.join("python-packages.json")
    }

    /// A file that cannot be read counts as no answer, and the next build writes it again.
    pub(super) fn saved(at: &Place) -> Seen {
        read_json(&Seen::file(at)).unwrap_or_default()
    }

    /// The answer of the build, saved for the calls that run without a build. Without an answer, the
    /// saved one stays.
    pub(super) fn of(at: &Place) -> Result<Seen> {
        let saved = Seen::saved(at);
        let Some(build) = &at.build_in else { return Ok(saved) };
        let seen = match ask_pip(build) {
            Ok(reported) => {
                let packages = packages(reported);
                let outside = packages.iter().find(|p| !p.info.is_dir()).map(|p| p.info.join("METADATA"));
                let image = build_image::Found::search(outside.as_deref(), &saved.image, "no image of the container service has the folder of this package");
                Seen { packages: with_records(packages, &image), failed: None, image }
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
    pub(super) fn library(&self, package: &Package, direct: bool) -> Result<Library> {
        let parts = package.parts.clone().unwrap_or_default();
        let names = modules(parts.iter().filter_map(|p| p.to_str()));
        let mut found = Library { direct, parts: parts.clone(), names, ..library(&package.name, &package.version) };
        let site = package.info.parent().with_context(|| format!("{} lies in no folder", package.info.display()))?;
        if package.info.is_dir() {
            found.source = Some(site.to_path_buf());
        } else {
            let info = PathBuf::from(files::name(&package.info));
            let entries = parts.into_iter().chain([info.join("METADATA")]).collect();
            self.image.reach(site, Some(entries), InImage { name: package.name.clone(), version: package.version.clone(), info }, &mut found)?;
        }
        let lacking = match &package.parts {
            None => Some("in the image of the build, the list of its files could not be read"),
            Some(parts) if parts.is_empty() => Some("the package lists no source files"),
            Some(_) => None,
        };
        match lacking.filter(|_| found.missing.is_none()) {
            Some(note) => Ok(Library { missing: Some(note.into()), source: None, fetch: None, ..found }),
            None => Ok(found),
        }
    }
}

/// The packages that pip of the Python of the build command knows. `-I` keeps the files and the
/// variables of the project away from Python, and `--isolated` those of the user away from pip. The
/// report needs no web.
fn ask_pip(folder: &Path) -> Result<Vec<Reported>> {
    let program = PROGRAMS.into_iter().find_map(tool::which).with_context(|| format!("there is no {} on PATH", PROGRAMS.join(" or ")))?;
    let shown = format!("{} -I -m pip inspect", files::name(&program));
    let mut command = Command::new(&program);
    command.args(["-I", "-m", "pip", "--isolated", "--disable-pip-version-check", "inspect"]).current_dir(folder).stdin(Stdio::null());
    let done = tool::run(&mut command).with_context(|| format!("{shown}: the build command does not run in {}", folder.display()))?;
    if !done.status.success() {
        bail!("{shown} failed in {}: {}", folder.display(), tool::lines(&done).join(" "));
    }
    let report: Report = serde_json::from_slice(&done.stdout).with_context(|| format!("{shown} in {} gave no answer that scratchcrew can read", folder.display()))?;
    if report.version != FORMAT {
        bail!("{shown} in {} gave a report of the version {}, and scratchcrew reads only the version {FORMAT}", folder.display(), report.version);
    }
    Ok(report.installed)
}

/// The reported packages whose name, version and folder can be used. A name and a version become parts
/// of paths, so only safe words count.
fn packages(reported: Vec<Reported>) -> Vec<Package> {
    let usable = |r: &Reported| safe(&r.metadata.name) && safe(&r.metadata.version) && r.metadata_location.is_absolute() && r.metadata_location.parent().is_some();
    reported
        .into_iter()
        .filter(usable)
        .map(|r| Package { name: plain(&r.metadata.name), version: r.metadata.version.clone(), info: r.metadata_location, parts: None, about: r.metadata })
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
            let owned = text.map(|t| installed::owned(&t));
            (package, owned)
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

    const SAMPLE: &str = include_str!("../../../tests/data/pip-inspect.json");

    #[test]
    fn the_report_of_pip_names_each_package_with_its_folder() {
        let report: Report = serde_json::from_str(SAMPLE).unwrap();
        assert_eq!(report.version, FORMAT);
        let found = packages(report.installed);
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
    fn a_report_with_unsafe_words_or_places_leaves_those_packages_out() {
        let report = r#"{"version": "1", "installed": [
            {"metadata": {"name": "../evil", "version": "1"}, "metadata_location": "/site/evil-1.dist-info"},
            {"metadata": {"name": "ok", "version": "1/../2"}, "metadata_location": "/site/ok-1.dist-info"},
            {"metadata": {"name": "relative", "version": "1"}, "metadata_location": "site/relative-1.dist-info"},
            {"metadata": {"name": "top", "version": "1"}, "metadata_location": "/"},
            {"metadata": {"name": "Good.Name", "version": "2.0"}, "metadata_location": "/site/good_name-2.0.dist-info"}
        ]}"#;
        let report: Report = serde_json::from_str(report).unwrap();
        let names: Vec<String> = packages(report.installed).into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["good-name"]);
    }

    #[test]
    fn a_package_without_an_image_gets_the_reason_and_one_without_files_says_so() {
        let package = |parts: Option<Vec<PathBuf>>| Package {
            name: "six".into(),
            version: "1.17.0".into(),
            info: PathBuf::from("/scratchcrew-no-such-site/six-1.17.0.dist-info"),
            parts,
            about: Metadata::default(),
        };
        let seen = Seen::default();
        let found = seen.library(&package(Some(vec![PathBuf::from("six.py")])), true).unwrap();
        assert_eq!(found.missing.as_deref(), Some("in the image of the build, could not be read: no image was found"));
        assert_eq!((found.names, found.direct), (vec!["six".to_string()], true));
        let found = seen.library(&package(Some(Vec::new())), false).unwrap();
        assert_eq!(found.missing.as_deref(), Some("in the image of the build, could not be read: no image was found"), "the first reason counts");
        let with_image: Seen = serde_json::from_str(r#"{"packages": [], "image": "sha256:b01dface"}"#).unwrap();
        let found = with_image.library(&package(Some(vec![PathBuf::from("six.py")])), false).unwrap();
        let key: serde_json::Value = serde_json::from_str(found.fetch.as_deref().unwrap()).unwrap();
        assert_eq!(key["folder"], "/scratchcrew-no-such-site");
        assert_eq!(key["entries"], serde_json::json!(["six.py", "six-1.17.0.dist-info/METADATA"]));
        assert_eq!(key["info"], "six-1.17.0.dist-info");
        for (parts, note) in [(None, "in the image of the build, the list of its files could not be read"), (Some(Vec::new()), "the package lists no source files")] {
            let found = with_image.library(&package(parts), false).unwrap();
            assert_eq!((found.missing.as_deref(), found.fetch), (Some(note), None));
        }
    }

    #[test]
    fn a_copy_counts_only_for_the_package_of_its_key() {
        let target = crate::testing::Folder::new("scratchcrew-python-unit");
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
