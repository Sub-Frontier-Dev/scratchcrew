//! What the lock files of a Python project say about its packages: the package index that each one comes
//! from, and its checksums. This module owns the rule which version an installed package gets, because
//! another work tree sees the lock files and not the installed package.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::Result;
use scratchcrew_sandbox::nuget::is_registry_of;
use serde::Deserialize;
use toml::Value;

use super::installed::Direct;
use super::{SKIP, caches, is_requirements, plain};
use crate::exact::{Exact, is_digest};
use crate::files;

/// The lock files with a list of packages in TOML.
pub(super) const LOCKS: [&str; 3] = ["uv.lock", "poetry.lock", "pylock.toml"];
const PIPENV: &str = "Pipfile.lock";
/// The hosts of PyPI, whose release names one content.
const PYPI: [&str; 2] = ["pypi.org", "files.pythonhosted.org"];

/// A package of a lock file, with the fields of uv, of Poetry and of the standard `pylock.toml`.
#[derive(Deserialize)]
pub(super) struct Locked {
    pub(super) name: String,
    #[serde(default)]
    pub(super) version: String,
    /// uv names each source here, and Poetry each one that is not PyPI.
    source: Option<Source>,
    /// The package index in a `pylock.toml`. pip leaves it out.
    index: Option<String>,
    sdist: Option<Archive>,
    #[serde(default)]
    wheels: Vec<Archive>,
    /// The archives in a file of Poetry.
    #[serde(default)]
    files: Vec<Archive>,
}

#[derive(Deserialize)]
struct Source {
    /// The field of uv.
    registry: Option<String>,
    /// The field of Poetry.
    url: Option<String>,
}

#[derive(Deserialize)]
struct Archive {
    url: Option<String>,
    hash: Option<String>,
    #[serde(default)]
    hashes: BTreeMap<String, String>,
}

impl Archive {
    fn checksum(&self) -> Option<&str> {
        let checksum = self.hash.as_ref().or_else(|| self.hashes.get("sha256"))?;
        Some(checksum.trim_start_matches("sha256:"))
    }
}

impl Locked {
    fn archives(&self) -> impl Iterator<Item = &Archive> {
        self.sdist.iter().chain(&self.wheels).chain(&self.files)
    }

    fn is_release(&self) -> bool {
        let is_pypi = |address: &str| is_registry_of(&PYPI, address);
        match (&self.source, &self.index) {
            (Some(source), _) => source.registry.as_ref().or(source.url.as_ref()).is_some_and(|address| is_pypi(address)),
            (None, Some(index)) => is_pypi(index),
            // Poetry names no addresses, and it leaves out the source only for PyPI. No setting of a user changes that.
            (None, None) if !self.files.is_empty() => true,
            (None, None) => {
                let mut archives = self.sdist.iter().chain(&self.wheels).peekable();
                archives.peek().is_some() && archives.all(|archive| archive.url.as_deref().is_some_and(is_pypi))
            }
        }
    }

    /// The checksums of all its archives, since the file does not say which one an installer takes. None if one is
    /// missing.
    fn checksums(&self) -> Option<BTreeSet<&str>> {
        self.archives().map(Archive::checksum).collect::<Option<BTreeSet<_>>>().filter(|found| !found.is_empty())
    }
}

/// The packages of a lock file of [`LOCKS`]. An entry that cannot be read names none.
pub(super) fn packages(path: &Path) -> Vec<Locked> {
    let mut table = files::toml(path);
    let lists = ["package", "packages"].into_iter().filter_map(|key| table.remove(key)).filter_map(|list| if let Value::Array(list) = list { Some(list) } else { None });
    lists.flatten().filter_map(|package| package.try_into().ok()).collect()
}

/// What tells the content of the installed packages of a work tree.
pub(super) struct Project<'a> {
    pub(super) tree: &'a Path,
    packages: Vec<Locked>,
    /// The commits and the checksums in all lock files.
    digests: BTreeSet<String>,
}

impl Project<'_> {
    /// A project without lock files.
    pub(super) fn bare(tree: &Path) -> Project<'_> {
        Project { tree, packages: Vec::new(), digests: BTreeSet::new() }
    }

    pub(super) fn of(tree: &Path) -> Result<Project<'_>> {
        let mut project = Project::bare(tree);
        for path in files::of_project(tree, &SKIP, files::DEPTH, &|n| LOCKS.contains(&n) || n == PIPENV || is_requirements(n))? {
            project.digests.extend(files::text(&path)?.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| is_digest(word)).map(String::from));
            if LOCKS.contains(&files::name(&path).as_str()) {
                project.packages.extend(packages(&path));
            }
        }
        Ok(project)
    }

    /// The names of the packages in the lock files.
    pub(super) fn names(&self) -> impl Iterator<Item = String> + '_ {
        self.packages.iter().map(|package| plain(&package.name))
    }

    /// True if the lock files have the package from PyPI and from no other index.
    pub(super) fn is_release(&self, name: &str) -> bool {
        let mut same = self.packages.iter().filter(|package| plain(&package.name) == name).peekable();
        same.peek().is_some() && same.all(Locked::is_release)
    }

    /// The version of the installed package `name`, which is in the form of [`plain`]. `direct` is its
    /// `direct_url.json`, which a package of a package index does not have.
    pub(super) fn exact(&self, name: &str, version: &str, direct: Option<&Direct>) -> Exact {
        if let Some(direct) = direct {
            return Exact::marked(version, direct.content().filter(|content| self.digests.contains(*content)), direct.url(), self.tree);
        }
        let named = self.packages.iter().filter(|package| plain(&package.name) == name);
        let (same, others): (Vec<&Locked>, Vec<&Locked>) = named.partition(|package| package.version == version);
        // An environment can be older than the lock file, which then has only another version.
        let entries = if same.is_empty() { &others } else { &same };
        if entries.is_empty() {
            return if caches::show_release(name, version) { Exact::release(version) } else { Exact::plain(version) };
        }
        if entries.iter().all(|package| package.is_release()) {
            return Exact::release(version);
        }
        let checksums = same.iter().map(|package| package.checksums().filter(|_| !package.is_release())).collect::<Option<Vec<_>>>().unwrap_or_default();
        let content = checksums.into_iter().flatten().collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>().join(" ");
        Exact::marked(version, Some(content.as_str()).filter(|content| !content.is_empty()), name, self.tree)
    }
}
