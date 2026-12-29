//! The modules of a project as libraries of the index. The index keeps one copy of each name and version, so
//! the code that replaces a module gets a version with a mark.

use std::cmp::Reverse;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use scratchcrew_index::index::provider::Library;

use super::code::{self, Code, Module};
use super::{cached, downloaded, library, module_cache, safe, safe_path, same_module, sums};
use crate::content;
use crate::exact::{Exact, is_meant};
use crate::{Place, files, strings};

/// The depth to which a module can have packages.
const DEEPEST: usize = 32;

pub(super) struct Modules {
    tree: PathBuf,
    pub(super) cache: PathBuf,
    pub(super) sums: Vec<[String; 3]>,
    pub(super) all: Vec<Module>,
}

impl Modules {
    pub(super) fn of(at: &Place) -> Result<Modules> {
        Ok(Modules { tree: at.tree.clone(), cache: module_cache()?, sums: sums(&at.tree)?, all: code::modules(&at.tree)? })
    }

    /// A module with its code, or with the reason why the code is not here. None for a folder of the repository,
    /// whose code the index has from there, and for a name that cannot be a part of a path.
    pub(super) fn library(&self, module: &Module) -> Option<Library> {
        if !safe(&module.version) || !safe(module.code_version()) || !safe_path(&module.name) {
            return None;
        }
        // A caller can know the code by the name of the module that replaces this one.
        let other = if let Code::Cached { path, .. } = &module.code { Some(path).filter(|path| **path != module.name) } else { None };
        // The name of the module and the one of its code both go out, so both need a proof.
        let public = self.is_release(&module.name, &module.version) && other.is_none_or(|path| self.is_release(path, module.code_version()));
        let about =
            |exact: Exact| Library { direct: module.direct, of_tree: exact.of_tree, public, names: other.cloned().into_iter().collect(), ..library(&module.name, &exact.version) };
        let missing = |exact: Exact, why: String| Library { missing: Some(why), ..about(exact) };
        let of_folder = |folder: &Path, others: &[PathBuf]| match of_folder(folder, others, module.code_version()) {
            Ok((exact, parts)) => Library { source: Some(folder.to_path_buf()), parts, exclude: strings(&["testdata", "vendor"]), ..about(exact) },
            Err(e) => missing(Exact::marked(module.code_version(), None, &folder.display().to_string(), &self.tree), format!("{e:#}")),
        };
        match (&module.code, &module.vendored) {
            (Code::Own(_), _) => None,
            (_, Some(copy)) => Some(of_folder(&copy.folder, &copy.others)),
            (Code::Outside(folder), None) if folder.is_dir() => Some(of_folder(folder, &nested(folder))),
            (Code::Outside(folder), None) => {
                let exact = Exact::marked(&module.version, None, &folder.display().to_string(), &self.tree);
                Some(missing(exact, format!("the folder {} that replaces it is not here", folder.display())))
            }
            (Code::Cached { path, version }, None) if safe_path(path) => {
                let folder = self.cache.join(cached(path, version));
                let about = about(self.exact(&module.name, path, version));
                Some(if folder.is_dir() {
                    Library { source: Some(folder), ..about }
                } else {
                    Library { missing: Some("not downloaded".into()), download: Some("run: go mod download".into()), ..about }
                })
            }
            (Code::Cached { .. }, None) => None,
        }
    }

    /// True if the public database of checksums has a version of a module. The go command keeps the answer of
    /// the database when it first writes the module into a `go.sum`. That file alone does not prove it:
    /// with the usual settings, Go also takes a module from a private server if its line is there.
    fn is_release(&self, name: &str, version: &str) -> bool {
        safe_path(name) && safe(version) && self.cache.join("cache/download/sumdb/sum.golang.org/lookup").join(cached(name, version)).is_file()
    }

    /// The modules of the public registry that only a `go.sum` names.
    pub(super) fn proven(&self) -> impl Iterator<Item = String> + '_ {
        self.sums.iter().filter(|[name, version, _]| self.is_release(name, version)).map(|[name, ..]| name.clone())
    }

    /// A version of a module names one content, which Go compares with `go.sum`. Under the name of another
    /// module, the version needs a mark of it.
    fn exact(&self, name: &str, path: &str, version: &str) -> Exact {
        if name == path {
            return Exact::release(version);
        }
        let sum = self.sums.iter().find(|[m, v, _]| m == path && v == version).map_or("", |[_, _, sum]| sum);
        Exact::marked(version, Some(&format!("{path} {version} {sum}")), "", Path::new(""))
    }

    /// The code that a build of the project takes for a module or package path, if the caller asks for no other
    /// version. The module itself comes first, then the one with the longest path that has this package, then
    /// one with a major version after the path.
    pub(super) fn meant(&self, at: &Place, path: &str, asked: Option<&str>) -> Result<Option<Library>> {
        let package = |module: &Module| path.strip_prefix(&module.name)?.strip_prefix('/').map(String::from);
        let mut fitting: Vec<&Module> = self.all.iter().filter(|module| same_module(&module.name, path) || package(module).is_some()).collect();
        fitting.sort_by_key(|module| (module.name != path, package(module).is_none(), Reverse(module.name.len())));
        for module in fitting {
            let library = self.library(module);
            let version = library.as_ref().map_or(module.version.as_str(), |library| &library.version);
            if asked.is_some_and(|asked| !is_meant(asked, version, |one, other| one == other)) {
                continue;
            }
            let has_package = |folder: &Path| package(module).is_none_or(|package| folder.join(package).is_dir());
            let Some(library) = library else {
                match &module.code {
                    Code::Own(folder) if has_package(folder) => bail!("{path} is a folder of the repository, and the index has its code from there"),
                    Code::Own(_) | Code::Outside(_) | Code::Cached { .. } => continue,
                }
            };
            let (version, source) = match (&library.source, &module.code) {
                (Some(source), _) => (library.version.clone(), source.clone()),
                (None, Code::Cached { path, version }) => {
                    at.may_ask(path)?;
                    let found = downloaded(at, &self.sums, path, version)?;
                    let (exact, source) = found.with_context(|| format!("the module proxy {} has no zip of {path} {version}", super::proxy()))?;
                    (if exact.version == *version { library.version.clone() } else { exact.version }, source)
                }
                (None, Code::Outside(_) | Code::Own(_)) => bail!("{} {}: {}", module.name, library.version, library.missing.unwrap_or_default()),
            };
            if has_package(&source) {
                return Ok(Some(Library { version, source: Some(source), missing: None, download: None, ..library }));
            }
        }
        Ok(None)
    }
}

/// The folders of other modules below a module.
fn nested(folder: &Path) -> Vec<PathBuf> {
    let manifests = files::find(folder, &["vendor"], DEEPEST, &|name| name == "go.mod").unwrap_or_default();
    manifests.iter().filter_map(|file| file.parent()).filter(|below| *below != folder).map(Path::to_path_buf).collect()
}

/// The version of the code in a folder, which another work tree with the same build files can have in another
/// state. Also the files of the module, if the folder has other modules too.
fn of_folder(folder: &Path, others: &[PathBuf], version: &str) -> Result<(Exact, Vec<PathBuf>)> {
    let mut code = files::find(folder, &["testdata", "vendor"], DEEPEST, &|name| super::KINDS.iter().any(|end| name.ends_with(end)))?;
    code.retain(|file| !others.iter().any(|other| file.starts_with(other)));
    let exact = Exact::of_files(version, &content::digest(folder, &code)?, true);
    let parts = if others.is_empty() { Vec::new() } else { code.iter().filter_map(|file| file.strip_prefix(folder).ok()).map(Path::to_path_buf).collect() };
    Ok((exact, parts))
}
