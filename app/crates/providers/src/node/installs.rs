//! Where an installed npm package came from, and the version that the index gives it. This module
//! owns what the package managers write about that: the state of an install in `node_modules`, and the
//! lock file of the project. A `package.json` does not say it. A package counts as a release of the
//! public registry only if the state of its install says so.

pub(super) mod records;

pub(super) use records::asked;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use super::SKIP;
use crate::edited::{self, Edits};
use crate::exact::Exact;
use crate::files;
use anyhow::Result;
use records::{Known, Source};
use scratchcrew_index::index::provider::Library;

/// The installs that the packages of a project lie in, each read once.
#[derive(Default)]
pub(super) struct Installs {
    read: BTreeMap<PathBuf, Install>,
    edits: Edits,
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
    /// The file that the package manager wrote last.
    note: Option<PathBuf>,
}

impl Installs {
    /// The library of a package at `place`, which leads to `folder` if it is a link. `version` is the one of its
    /// `package.json`, and `of_version` makes the library with the version that the index gives it. The code uses the
    /// package `name` as `alias`, which is `name` for most packages. Another package can have the alias as its name, so
    /// an alias gives the version a mark and is not public.
    pub(super) fn library(&mut self, places: [&Path; 2], [alias, name]: [&str; 2], version: &str, tree: &Path, of_version: impl FnOnce(Exact) -> Library) -> Library {
        let library = self.of_package(places, name, version, tree, of_version);
        if alias == name {
            return library;
        }
        let Exact { version, .. } = Exact::marked(version, Some(&format!("{name} {}", library.version)), "", tree);
        Library { version, public: false, ..library }
    }

    fn of_package(&mut self, [place, folder]: [&Path; 2], name: &str, version: &str, tree: &Path, of_version: impl FnOnce(Exact) -> Library) -> Library {
        let of_tree = || Exact::marked(version, None, &folder.to_string_lossy(), tree);
        let Some((root, install, at)) = self.install_of([place, folder], tree) else { return of_version(of_tree()) };
        let exact = match install.source(at, name, version) {
            Some(Source::Release) => Exact::release(version),
            Some(source @ Source::Unnamed { .. }) if source.is_public(name) => Exact::release(version),
            // The settings of the user can name a mirror, which can have another content under this version.
            Some(Source::Unnamed { content } | Source::Other { content, .. }) => Exact::marked(version, content.as_deref(), &folder.to_string_lossy(), tree),
            None => return of_version(of_tree()),
        };
        let is_patched = install.patches.iter().any(|patch| is_patch_of(patch, name));
        let (packages, note) = (root.join("node_modules"), install.note.clone());
        let package = edited::Package { version, folder, manifest: "package.json", packages: &packages, note: note.as_deref() };
        if is_patched { edited::patched(of_version(exact), &package) } else { self.edits.checked(of_version(exact), &package) }
    }

    /// The install that put the package into `node_modules`, with its folder, and the place of the package in it.
    fn install_of<'a>(&mut self, [place, folder]: [&'a Path; 2], tree: &Path) -> Option<(&'a Path, &Install, &'a str)> {
        let found = [place, folder].into_iter().find_map(|at| {
            let root = root_of(at, tree)?;
            let install = self.read.entry(root.to_path_buf()).or_insert_with(|| Install::read(root));
            // A link of the developer leads out of the install that it lies in.
            let holds = at == folder || install.stores.iter().any(|store| folder.starts_with(store));
            let inside = at.strip_prefix(root).ok()?.to_str()?;
            holds.then_some((root, inside))
        });
        let (root, inside) = found?;
        Some((root, self.read.get(root)?, inside))
    }
}

/// The names of the packages in the lock files and in the installs of a project: first those that have a proof for each
/// package of that name, then the others. A name in the manifest of a public package is public already, but not if a
/// manifest of the project has it in `named`, because then the project decides where it comes from. `packages` are the folders with a manifest, where an install can lie.
pub(super) fn names(tree: &Path, packages: &[PathBuf], named: &BTreeSet<&String>) -> Result<(BTreeSet<String>, BTreeSet<String>)> {
    let locks = files::of_project(tree, &SKIP, files::DEPTH, &records::is_lock)?;
    let roots: BTreeSet<&Path> = locks.iter().filter_map(|lock| lock.parent()).chain(packages.iter().map(PathBuf::as_path).filter(|folder| records::is_install(folder))).collect();
    let known: BTreeSet<Known> = roots.into_iter().flat_map(|root| records::locked(root).into_iter().chain(records::read(root).into_iter().flatten())).collect();
    let (mut public, mut private) = (BTreeSet::new(), BTreeSet::new());
    for Known { name, source, others, .. } in known {
        let is_public = source.is_public(&name);
        if is_public {
            public.extend(others.into_iter().filter(|other| !named.contains(other)));
        }
        let names = if is_public { &mut public } else { &mut private };
        names.insert(name);
    }
    public.retain(|name| !private.contains(name));
    Ok((public, private))
}

/// The folders outside of a project that say which packages are public.
pub(super) fn proofs() -> Vec<PathBuf> {
    records::pnpm_metadata()
}

/// The folder whose install put a package into the `node_modules` folder that `at` lies in. The packages
/// of a workspace belong to the install above it, but not above the work tree.
pub(super) fn root_of<'a>(at: &'a Path, tree: &Path) -> Option<&'a Path> {
    let root = above_modules(at)?;
    let above = |above: &&Path| above.starts_with(tree) || !at.starts_with(tree);
    Some(root.ancestors().take_while(above).find(|above| records::is_install(above)).unwrap_or(root))
}

impl Install {
    fn read(root: &Path) -> Install {
        // A folder that cannot be read has no patches to name either.
        let patches = files::of_project(root, &SKIP, files::DEPTH, &|n| n.ends_with(".patch")).unwrap_or_default();
        let stores = [Some(root.join("node_modules")), records::shared_store(root)].into_iter().flatten().filter_map(|store| store.canonicalize().ok()).collect();
        Install { known: records::read(root), patches: patches.iter().map(|p| files::name(p)).collect(), stores, note: records::note(root) }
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
