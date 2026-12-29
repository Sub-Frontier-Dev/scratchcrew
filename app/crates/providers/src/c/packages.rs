//! The libraries of the package managers of a project, Conan and vcpkg. Each gives its sources without a
//! compile, and the packages that are built already to the build tool. This module owns how their answers
//! join the downloads of the build tool.

use std::path::{Path, PathBuf};

use super::fetched::Fetched;
use super::{Project, build::Kind, conan, vcpkg};
use crate::files;
use std::process::Command;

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

/// The reason `why` for a server that asks for a login. `command` brings its packages.
pub(super) fn behind_login(command: &str, why: &str) -> String {
    format!("a server asks for a login, and scratchcrew uses none. Run {command} in the project first. {why}")
}

/// Takes the logins of the user from a package manager: those in variables, in `.netrc` and of git. The project
/// names the packages, and a worker can change the project.
pub(super) fn without_logins(command: &mut Command) {
    let is_login = |name: &str| {
        ["CONAN_LOGIN_", "CONAN_PASSWORD"].iter().any(|start| name.starts_with(start)) || ["VCPKG_BINARY_SOURCES", "X_VCPKG_ASSET_SOURCES", "GIT_ASKPASS"].contains(&name)
    };
    for (name, _) in std::env::vars_os().filter(|(name, _)| is_login(&name.to_string_lossy())) {
        command.env_remove(name);
    }
    // An empty helper removes those of the settings. Without ssh, no key counts.
    command.env("NETRC", "/dev/null").env("GIT_TERMINAL_PROMPT", "0").env("GIT_ALLOW_PROTOCOL", "https:http:file:git");
    command.env("GIT_CONFIG_COUNT", "1").env("GIT_CONFIG_KEY_0", "credential.helper").env("GIT_CONFIG_VALUE_0", "");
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

/// Both lists. A library with sources replaces its installed headers.
pub(super) fn joined(first: Vec<Fetched>, second: Vec<Fetched>) -> Vec<Fetched> {
    let mut all = first;
    for library in second {
        let same = |other: &Fetched| other.name.eq_ignore_ascii_case(&library.name);
        if library.headers && all.iter().any(same) {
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
    let above = |levels: usize| includes.ancestors().nth(levels);
    above(1).is_some_and(|package| package.join("conaninfo.txt").is_file()) || above(2).is_some_and(|installed| installed.join(vcpkg::STATUS).is_file())
}
