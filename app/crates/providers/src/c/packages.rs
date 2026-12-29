//! The libraries of the package managers of a project, Conan and vcpkg. Each gives its sources without a
//! compile, and the packages that are built already to the build tool. This module owns how their answers
//! join the downloads of the build tool.

use std::path::{Path, PathBuf};

use anyhow::Result;

use super::fetched::Fetched;
use super::{Project, build::Kind, conan, vcpkg, xmake};
use crate::files;

/// Where the package managers of a project run.
pub(super) struct Run<'a> {
    /// The folder of the project in which a build may run.
    pub(super) folder: &'a Path,
    /// The folder of the provider for this work tree. No other work tree reads it, because a package
    /// manager keeps the packages of the project itself among all others.
    pub(super) own: &'a Path,
    pub(super) tool: Option<Kind>,
    /// The way to the web is closed.
    pub(super) closed: bool,
}

/// What the package managers of a project gave.
#[derive(Default)]
pub(super) struct Packages {
    pub(super) fetched: Vec<Fetched>,
    /// The names of what is no library with sources, such as a tool of the build: see `Library::unlisted`.
    pub(super) unlisted: Vec<String>,
    /// Why libraries are missing in it.
    pub(super) gaps: Vec<String>,
    /// The arguments with which the build tool finds the packages.
    pub(super) arguments: Vec<String>,
    /// What the user can run if not all packages are built on this computer. The build tool then fails.
    pub(super) unbuilt: Option<String>,
}

pub(super) fn of(project: &Project, run: &Run) -> Packages {
    let mut all = Packages::default();
    for (name, packages) in [("Conan", conan::packages(project, run)), ("vcpkg", vcpkg::packages(project, run))] {
        match packages {
            Ok(None) => {}
            Ok(Some(found)) => {
                all.fetched = joined(all.fetched, found.fetched);
                all.unlisted.extend(found.unlisted);
                all.gaps.extend(found.gaps);
                all.arguments.extend(found.arguments);
                all.unbuilt = all.unbuilt.or(found.unbuilt);
            }
            Err(e) => all.gaps.push(format!("the packages of {name} are not known: {}", crate::build_failure::told(&e, run.folder))),
        }
    }
    all
}

/// True if a package manager has a file in the project.
pub(super) fn has_manager(project: &Project) -> bool {
    conan::file(project).is_some() || vcpkg::manifest(project).is_some()
}

/// The names of the packages in the files of all package managers, also while none of them can say what it takes.
pub(super) fn named(project: &Project) -> Result<Vec<String>> {
    let mut found = Vec::new();
    for path in &project.build_files {
        found.extend(match files::name(path).as_str() {
            vcpkg::MANIFEST => vcpkg::named(path),
            conan::LOCK => conan::named(path).inspect_err(|e| eprintln!("{e:#}")).unwrap_or_default(),
            xmake::FILE => xmake::named(&files::text(path)?),
            name if name.starts_with("conanfile.") => conan::references(&files::text(path)?),
            _ => Vec::new(),
        });
    }
    // An entry of a lock file has the version too.
    let name = |entry: String| match entry.split_once('/') {
        Some((name, version)) => (version.split(['#', '@']).next() != Some(conan::OF_SYSTEM)).then(|| name.to_string()),
        None => Some(entry),
    };
    Ok(found.into_iter().filter_map(name).collect())
}

/// The names of the packages that are built on this computer.
pub(super) fn built(project: &Project) -> String {
    let folders = [conan::file(project).and_then(|_| conan::built()), vcpkg::manifest(project).and_then(|_| vcpkg::built())];
    folders
        .iter()
        .flatten()
        .flat_map(|folder| files::entries(folder, |_| true))
        .map(|path| format!("{} {:?}\n", path.display(), path.metadata().and_then(|about| about.modified()).ok()))
        .collect()
}

/// Both lists. A library with sources replaces its installed headers, and one without either replaces nothing.
pub(super) fn joined(first: Vec<Fetched>, second: Vec<Fetched>) -> Vec<Fetched> {
    let mut all = first;
    for library in second {
        let same = |other: &Fetched| other.name.eq_ignore_ascii_case(&library.name);
        if (library.headers || library.missing.is_some()) && all.iter().any(same) {
            continue;
        }
        all.retain(|other| !(other.headers && same(other)));
        all.push(library);
    }
    all
}

/// The packages that a build of the user installed, as headers. `settings` are those of its CMake.
pub(super) fn installed(project: &Project, settings: &[(String, String)]) -> Vec<Fetched> {
    let of = |key: &str| settings.iter().find(|(own, _)| own == key).map(|(_, value)| PathBuf::from(value));
    let of_conan = of("CMAKE_TOOLCHAIN_FILE").and_then(|file| file.parent().map(|folder| conan::installed(folder, project))).unwrap_or_default();
    joined(of_conan, of("VCPKG_INSTALLED_DIR").map(|folder| vcpkg::installed(&folder, project)).unwrap_or_default())
}

/// True for the folder of headers of a package manager. The files of pkg-config beside it name no library of
/// the system.
pub(super) fn is_of_manager(includes: &Path) -> bool {
    is_of_conan(includes) || is_of_vcpkg(includes) || xmake::is_package(includes)
}

pub(super) fn is_of_conan(includes: &Path) -> bool {
    includes.parent().is_some_and(|package| package.join("conaninfo.txt").is_file())
}

pub(super) fn is_of_vcpkg(includes: &Path) -> bool {
    includes.ancestors().nth(2).is_some_and(|installed| installed.join(vcpkg::STATUS).is_file())
}
