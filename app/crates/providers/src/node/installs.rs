//! Where an installed npm package came from, and the version that the index gives it. This module
//! owns what the package managers write about that: the state of an install in `node_modules`, and the
//! lock file of the project. A `package.json` does not say it. A package counts as a release of the
//! public registry only if the state of its install says so.

mod records;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use super::SKIP;
use crate::edited;
use crate::exact::Exact;
use crate::files;
use records::{Known, Source};

/// The installs that the packages of a project lie in, each read once.
#[derive(Default)]
pub(super) struct Installs {
    read: BTreeMap<PathBuf, Install>,
}

/// One folder with a `node_modules` folder that a package manager filled.
struct Install {
    /// The packages of each install that can be the last one.
    known: Vec<Vec<Known>>,
    /// The names of the patch files of the project.
    patches: Vec<String>,
    /// The folders that hold the packages: its `node_modules`, and that of a store that several
    /// projects share.
    stores: Vec<PathBuf>,
}

impl Installs {
    /// The version of the package `name` at `place`, which leads to `folder` if it is a link. `version`
    /// is the one of its `package.json`.
    pub(super) fn exact(&mut self, place: &Path, folder: &Path, name: &str, version: &str, tree: &Path) -> Exact {
        // The installation of a package does not write the packages inside it.
        let files = files::find(folder, &["node_modules"], usize::MAX, &|_| true).unwrap_or_default();
        let found = self.source([place, folder], name, version, tree);
        if matches!(found, Found::Patched) {
            return edited::of_content(Exact::release(version), version, folder, &files);
        }
        let exact = match found.known() {
            Some(Source::Release) => Exact::release(version),
            Some(Source::Unnamed { content }) => Exact { public: content.is_some_and(|content| records::is_in_metadata(name, &content)), ..Exact::release(version) },
            Some(Source::Other { content, .. }) => Exact::marked(version, content.as_deref(), &folder.to_string_lossy(), tree),
            None => return Exact::marked(version, None, &folder.to_string_lossy(), tree),
        };
        edited::exact(exact, version, &folder.join("package.json"), folder, &files)
    }

    fn source(&mut self, [place, folder]: [&Path; 2], name: &str, version: &str, tree: &Path) -> Found {
        let found = [place, folder].into_iter().find_map(|at| {
            let root = root_of(at, tree)?;
            let install = self.read.entry(root.to_path_buf()).or_insert_with(|| Install::read(root));
            // A link of the developer leads out of the install that it lies in.
            let holds = at == folder || install.stores.iter().any(|store| folder.starts_with(store));
            if !holds {
                return None;
            }
            if install.patches.iter().any(|patch| is_patch_of(patch, name)) {
                return Some(Found::Patched);
            }
            install.source(at.strip_prefix(root).ok()?.to_str()?, name, version).cloned().map(Found::Known)
        });
        found.unwrap_or(Found::Unnamed)
    }
}

/// What is known of an installed package.
enum Found {
    Known(Source),
    /// The project has a patch for it that changes the installed files.
    Patched,
    /// No install names it, such as one behind a link of the developer.
    Unnamed,
}

impl Found {
    fn known(self) -> Option<Source> {
        match self {
            Found::Known(source) => Some(source),
            Found::Patched | Found::Unnamed => None,
        }
    }
}

/// True if the lock file at the top of a project names the public registry for a package that is not
/// installed, in each version of it.
pub(super) fn is_locked_release(root: &Path, name: &str) -> bool {
    let locked = records::locked(root);
    let mut same = locked.iter().filter(|known| known.name == name).peekable();
    same.peek().is_some() && same.all(|known| known.source == Source::Release)
}

/// The names of the packages in the lock files of a project that no lock file has from the public registry.
pub(super) fn not_public(root: &Path) -> BTreeSet<String> {
    records::names(root).into_iter().filter(|name| !is_locked_release(root, name)).collect()
}

/// The folders outside of a project that say which packages are public.
pub(super) fn proofs() -> Vec<PathBuf> {
    records::pnpm_metadata()
}

/// The folder whose install put a package into the `node_modules` folder that `at` lies in. The packages
/// of a workspace belong to the install above it, but not above the work tree.
fn root_of<'a>(at: &'a Path, tree: &Path) -> Option<&'a Path> {
    let root = above_modules(at)?;
    let above = |above: &&Path| above.starts_with(tree) || !at.starts_with(tree);
    Some(root.ancestors().take_while(above).find(|above| records::is_install(above)).unwrap_or(root))
}

impl Install {
    fn read(root: &Path) -> Install {
        // A folder that cannot be read has no patches to name either.
        let patches = files::of_project(root, &SKIP, files::DEPTH, &|n| n.ends_with(".patch")).unwrap_or_default();
        let stores = [Some(root.join("node_modules")), records::shared_store(root)].into_iter().flatten().filter_map(|store| store.canonicalize().ok()).collect();
        Install { known: records::read(root), patches: patches.iter().map(|p| files::name(p)).collect(), stores }
    }

    /// The source of the package at `place`. If two installs can be the last one, both must name one content.
    fn source(&self, place: &str, name: &str, version: &str) -> Option<&Source> {
        let mut sources = self.known.iter().map(|known| find(known, place, name, version));
        let first = sources.next()??;
        sources.all(|source| source.is_some_and(|source| source.is(first))).then_some(first)
    }
}

/// The source of the package at `place` in one install. Some package managers write no places. Then all
/// their packages of this name and version must have one source.
fn find<'a>(known: &'a [Known], place: &str, name: &str, version: &str) -> Option<&'a Source> {
    if let Some(known) = known.iter().find(|known| known.place.as_deref() == Some(place)) {
        return Some(&known.source);
    }
    let fits = |known: &&Known| known.place.is_none() && known.name == name && known.version.as_deref().is_none_or(|v| v == version);
    let mut sources = known.iter().filter(fits).map(|known| &known.source);
    let first = sources.next()?;
    sources.all(|source| source == first).then_some(first)
}

/// The folder that holds the outermost `node_modules` folder of a path.
fn above_modules(folder: &Path) -> Option<&Path> {
    folder.ancestors().filter(|above| above.components().next_back() == Some(Component::Normal("node_modules".as_ref()))).last()?.parent()
}

/// The name of each patch of the program patch-package. The patches of the package managers stand in the lock file.
pub(super) const PATCHES: &str = "*+*.patch";

/// True for a patch of the program patch-package, which changes an installed package in place and
/// leaves no note in the state of the install: `name+1.0.0.patch`, with `outer++` before the name of a
/// package that lies inside another one, and `+` for the slash of a scope.
fn is_patch_of(patch: &str, name: &str) -> bool {
    let own = patch.rsplit_once("++").map_or(patch, |(_, own)| own);
    own.strip_prefix(&name.replace('/', "+")).is_some_and(|rest| rest.starts_with('+'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_names_its_package() {
        for (patch, name, fits) in [
            ("is-odd+3.0.1.patch", "is-odd", true),
            ("is-odd+3.0.1+001+first.patch", "is-odd", true),
            ("@scope+lib+1.0.0.patch", "@scope/lib", true),
            ("outer++@scope+lib+1.0.0.patch", "@scope/lib", true),
            ("outer++inner+1.0.0.patch", "outer", false),
            ("is-odd-more+3.0.1.patch", "is-odd", false),
            ("odd.patch", "is-odd", false),
        ] {
            assert_eq!(is_patch_of(patch, name), fits, "{patch} {name}");
        }
    }

    #[test]
    fn a_package_belongs_to_the_outermost_node_modules_folder() {
        assert_eq!(above_modules(Path::new("/w/shop/node_modules/.pnpm/a@1/node_modules/a")), Some(Path::new("/w/shop")));
        assert_eq!(above_modules(Path::new("/w/lib")), None);
    }
}
