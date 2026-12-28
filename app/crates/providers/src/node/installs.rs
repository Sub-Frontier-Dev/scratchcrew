//! Where an installed npm package came from, and the version that the index gives it. This module
//! owns what the package managers write about that: the state of an install in `node_modules`, and the
//! lock file of the project. A `package.json` does not say it. A package counts as a release of the
//! public registry only if the state of its install says so.

mod records;

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use super::SKIP;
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
}

impl Installs {
    /// The version of the package `name` in `folder`, whose links are followed. `version` is the one of
    /// its `package.json`.
    pub(super) fn exact(&mut self, folder: &Path, name: &str, version: &str, tree: &Path) -> Exact {
        match self.source(folder, name, version, tree) {
            Some(Source::Release) => Exact::release(version),
            Some(Source::Other { content, .. }) => Exact::marked(version, content.as_deref(), &folder.to_string_lossy(), tree),
            None => Exact::marked(version, None, &folder.to_string_lossy(), tree),
        }
    }

    /// None for a package that no install names, such as one behind a link of the developer.
    fn source(&mut self, folder: &Path, name: &str, version: &str, tree: &Path) -> Option<Source> {
        let root = above_modules(folder)?;
        // The packages of a workspace belong to the install above it, but not above the work tree.
        let above = |above: &&Path| above.starts_with(tree) || !folder.starts_with(tree);
        let root = root.ancestors().take_while(above).find(|above| records::is_install(above)).unwrap_or(root);
        let install = self.read.entry(root.to_path_buf()).or_insert_with(|| Install::read(root));
        if install.patches.iter().any(|patch| is_patch_of(patch, name)) {
            return None;
        }
        let place = folder.strip_prefix(root).ok()?.to_str()?;
        install.source(place, name, version).cloned()
    }
}

impl Install {
    fn read(root: &Path) -> Install {
        // A folder that cannot be read has no patches to name either.
        let patches = files::find(root, &SKIP, files::DEPTH, &|n| n.ends_with(".patch")).unwrap_or_default();
        Install { known: records::read(root), patches: patches.iter().map(|p| files::name(p)).collect() }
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
