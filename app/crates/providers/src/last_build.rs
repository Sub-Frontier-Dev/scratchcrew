//! The answer of a build tool, saved for the calls that run no build. All work trees of a repository read it, so a
//! work tree without a build of its own can get other versions than its build files name. This module owns what
//! a list then says. A provider that takes a saved answer says in
//! [`Provider::other_build`] whether the answer fits.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use scratchcrew_index::index::build_files::build_files;
use scratchcrew_index::index::provider::{Library, OtherBuild};

use crate::exact::released;
use crate::{Place, Provider, built_in_of, files};

/// The one version that the build files of a work tree name for a library, by the name in small letters.
pub(crate) type Named = BTreeMap<String, String>;

/// A mark of the build files of `tree`, which a build saves with its answer. Another work tree with the same
/// files has the same mark.
pub(crate) fn mark(provider: &'static dyn Provider, tree: &Path) -> Result<String> {
    let mut paths: Vec<PathBuf> = build_files(tree, &built_in_of(provider).patterns());
    paths.extend(provider.reads(tree)?.into_iter().filter(|path| path.is_file()));
    paths.sort();
    paths.dedup();
    files::digest(&[], &paths)
}

/// The libraries of a call, and of each one the word if another build gave its version.
pub(crate) fn told(libraries: Vec<Library>, provider: &dyn Provider, at: &Place) -> Result<Vec<Library>> {
    let Some(named) = provider.other_build(at)? else { return Ok(libraries) };
    // The JDK or an API of the build tool is that of this computer, and not of the build.
    let is_of_build = |library: &Library| library.is_library() && !library.standard && Some(library.ecosystem.as_str()) == provider.registry();
    Ok(libraries.into_iter().map(|library| if is_of_build(&library) { said(library, &named) } else { library }).collect())
}

fn said(library: Library, named: &Named) -> Library {
    let named = named.get(&library.name.to_lowercase()).cloned();
    // The build files name the version that the library has.
    if named.as_deref() == Some(released(&library.version)) {
        return library;
    }
    Library { other_build: Some(OtherBuild { named }), ..library }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_of_another_build_says_so_unless_the_project_names_its_version() {
        let named = Named::from([("one".into(), "1.0".into()), ("two".into(), "2.0".into())]);
        let of = |library: Library| said(library, &named).other_build.map(|other| other.named);
        let library = |name: &str, version: &str| Library { ecosystem: "x".into(), name: name.into(), version: version.into(), ..Library::default() };
        assert_eq!(of(library("One", "1.0")), None);
        assert_eq!(of(library("One", "1.0#abc")), None, "a mark of the content is no other version");
        assert_eq!(of(library("Two", "1.0")), Some(Some("2.0".into())));
        assert_eq!(of(library("three", "1.0")), Some(None));
    }
}
