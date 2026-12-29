//! The files of a project, as the providers look for them.

use std::borrow::Cow;
use std::fs::{DirEntry, FileType};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use scratchcrew_base::closed_folders;
use scratchcrew_index::index::build_folder::{BuildMark, is_made};

/// The depth to which most providers look for build files.
pub(crate) const DEPTH: usize = 4;

/// The folder in a build folder of CMake with the downloaded code of other projects, which can have build
/// files of each language.
pub(crate) const DEPS_OF_CMAKE: &str = "_deps";

const fn mark(path: &'static str, unless: &'static [Cow<'static, str>]) -> BuildMark {
    BuildMark { path: Cow::Borrowed(path), with: Cow::Borrowed(&[]), unless: Cow::Borrowed(unless) }
}

/// Files that each tell a project of a language. An environment of Python can lie in the folder of any project.
const OF_PROJECTS: [Cow<'static, str>; 25] = [
    Cow::Borrowed("pyproject.toml"),
    Cow::Borrowed("setup.py"),
    Cow::Borrowed("setup.cfg"),
    Cow::Borrowed("requirements*.txt"),
    Cow::Borrowed("Pipfile"),
    Cow::Borrowed("package.json"),
    Cow::Borrowed("Cargo.toml"),
    Cow::Borrowed("go.mod"),
    Cow::Borrowed("go.work"),
    Cow::Borrowed("pom.xml"),
    Cow::Borrowed("build.gradle*"),
    Cow::Borrowed("settings.gradle*"),
    Cow::Borrowed("*proj"),
    Cow::Borrowed("composer.json"),
    Cow::Borrowed("Gemfile"),
    Cow::Borrowed("gems.rb"),
    Cow::Borrowed("*.gemspec"),
    Cow::Borrowed("*.rockspec"),
    Cow::Borrowed("CMakeLists.txt"),
    Cow::Borrowed("meson.build"),
    Cow::Borrowed("configure.ac"),
    Cow::Borrowed("conanfile.*"),
    Cow::Borrowed("vcpkg.json"),
    Cow::Borrowed("xmake.lua"),
    Cow::Borrowed("premake5.lua"),
];

/// What the build tools leave in the folders that they make. It holds for all providers, as a build can
/// copy or download files of each language.
pub(crate) static MADE: [BuildMark; 15] = [
    mark("CMakeCache.txt", &[Cow::Borrowed("CMakeLists.txt")]),
    mark("meson-private", &[]),
    // The script that `configure` of Autoconf writes.
    mark("config.status", &[Cow::Borrowed("configure")]),
    // Cargo writes it into its folder for builds. It is a convention for all folders that a program can make again.
    mark("CACHEDIR.TAG", &OF_PROJECTS),
    // A Python environment. People also make one in the folder of the project itself.
    mark("pyvenv.cfg", &OF_PROJECTS),
    // Gradle has no file of its own there, but these tasks are in nearly each build.
    mark("tmp/compileJava/previous-compilation-data.bin", &[]),
    mark("tmp/jar/MANIFEST.MF", &[]),
    mark("maven-status", &[]),
    mark("maven-archiver", &[]),
    // The output of a .NET build or publication.
    mark("*.deps.json", &[Cow::Borrowed("*proj")]),
    // NuGet writes the first one into each unpacked package. The second one is the signature in it.
    mark(".nupkg.metadata", &[]),
    mark(".signature.p7s", &[]),
    // The AWS CDK copies the code of each function into a folder here, with its build files.
    mark("cdk.out", &[]),
    // The code of a Git repository in the cache of Bundler, which can lie under any name.
    mark(".bundlecache", &[]),
    // A folder of installed gems. Bundler can put one into the project under any name.
    BuildMark { path: Cow::Borrowed("specifications"), with: Cow::Borrowed(&[Cow::Borrowed("gems"), Cow::Borrowed("build_info")]), unless: Cow::Borrowed(&[]) },
];

/// The files below `root` whose name is wanted, sorted by path. Links, folders that start with a dot
/// and the folders `skip` stay out.
pub(crate) fn find(root: &Path, skip: &[&str], depth: usize, wanted: &dyn Fn(&str) -> bool) -> Result<Vec<PathBuf>> {
    Search { skip, marks: &[], states: &[], wanted: &|entry, kind| kind.is_file() && wanted(&name(&entry.path())) }.below(root, depth)
}

/// Like [`find`], in the folder of a project: the folders that a build made stay out.
pub(crate) fn of_project(tree: &Path, skip: &[&str], depth: usize, wanted: &dyn Fn(&str) -> bool) -> Result<Vec<PathBuf>> {
    of_project_and_builds(tree, skip, depth, wanted, &[])
}

/// Like [`of_project`], with the files `states` that lie directly in a folder that a build made.
pub(crate) fn of_project_and_builds(tree: &Path, skip: &[&str], depth: usize, wanted: &dyn Fn(&str) -> bool, states: &[&str]) -> Result<Vec<PathBuf>> {
    Search { skip, marks: &MADE, states, wanted: &|entry, kind| kind.is_file() && wanted(&name(&entry.path())) }.below(tree, depth)
}

/// Like [`find`], with the links to files and folders whose real place lies below `home`. A link inside a linked
/// folder leads to no further folder, so links in a circle end.
pub(crate) fn find_linked(root: &Path, home: &Path, skip: &[&str], depth: usize, wanted: &dyn Fn(&str) -> bool) -> Result<Vec<PathBuf>> {
    let home = std::fs::canonicalize(home).with_context(|| format!("cannot find the folder {}", home.display()))?;
    let at_home = |link: &Path| std::fs::canonicalize(link).ok().filter(|target| target.starts_with(&home));
    let is_wanted =
        |entry: &DirEntry, kind: FileType| wanted(&name(&entry.path())) && (kind.is_file() || kind.is_symlink() && at_home(&entry.path()).is_some_and(|target| target.is_file()));
    let links = std::cell::RefCell::new(Vec::new());
    let with_links = |entry: &DirEntry, kind: FileType| {
        if kind.is_symlink() && !is_out(&name(&entry.path()), skip) && at_home(&entry.path()).is_some_and(|target| target.is_dir()) {
            links.borrow_mut().push(entry.path());
        }
        is_wanted(entry, kind)
    };
    let mut found = Search { skip, marks: &[], states: &[], wanted: &with_links }.below(root, depth)?;
    for link in links.into_inner() {
        found.extend(Search { skip, marks: &[], states: &[], wanted: &is_wanted }.below(&link, depth)?);
    }
    found.sort();
    Ok(found)
}

fn is_out(name: &str, skip: &[&str]) -> bool {
    skip.contains(&name) || name.starts_with('.')
}

struct Search<'a> {
    skip: &'a [&'a str],
    marks: &'a [BuildMark],
    states: &'a [&'a str],
    wanted: &'a dyn Fn(&DirEntry, FileType) -> bool,
}

impl Search<'_> {
    fn below(&self, root: &Path, depth: usize) -> Result<Vec<PathBuf>> {
        let mut found = Vec::new();
        self.enter(root, root, depth, &mut found)?;
        Ok(found)
    }

    fn enter(&self, root: &Path, folder: &Path, depth: usize, found: &mut Vec<PathBuf>) -> Result<()> {
        let read = || format!("cannot read the folder {}", folder.display());
        let entries = if folder == root { std::fs::read_dir(folder).and_then(Iterator::collect) } else { closed_folders::entries(folder) };
        let entries: Vec<DirEntry> = entries.with_context(read)?;
        let mut entries: Vec<(String, DirEntry)> = entries.into_iter().map(|entry: DirEntry| (entry.file_name().to_string_lossy().into_owned(), entry)).collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
        let is_made = folder != root && is_made(self.marks, folder, &names);
        for (name, entry) in &entries {
            let kind = entry.file_type().with_context(read)?;
            if is_made {
                found.extend((kind.is_file() && self.states.contains(&name.as_str())).then(|| entry.path()));
            } else if kind.is_dir() && depth > 0 && !is_out(name, self.skip) {
                self.enter(root, &entry.path(), depth - 1, found)?;
            } else if (self.wanted)(entry, kind) {
                found.push(entry.path());
            }
        }
        Ok(())
    }
}

/// The entries of a folder whose name is wanted, sorted. Nothing if there is no such folder.
pub(crate) fn entries(folder: &Path, wanted: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder).into_iter().flatten().flatten().filter(|e| wanted(&e.file_name().to_string_lossy())).map(|e| e.path()).collect();
    found.sort();
    found
}

/// The name of a file or folder.
pub(crate) fn name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The text of a file of a project. Bytes that are not UTF-8 get a replacement mark.
pub(crate) fn text(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// A mark of the texts `first` and of the content of the files `paths`.
pub(crate) fn digest(first: &[&str], paths: &[PathBuf]) -> Result<String> {
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    first.iter().for_each(|text| digest.update(text.as_bytes()));
    for path in paths {
        digest.update(&std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?);
    }
    Ok(crate::registry::hex(digest.finish().as_ref()))
}

/// A YAML file of a project. None for one that is missing or has another form.
pub(crate) fn yaml<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_saphyr::from_str(&text(path).ok()?).ok()
}

/// A TOML file of a project. One that is missing or broken counts as empty: the build tool of the
/// project reports it better, and the other files still count.
pub(crate) fn toml(path: &Path) -> toml::Table {
    text(path).ok().and_then(|t| t.parse().ok()).unwrap_or_default()
}
