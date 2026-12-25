//! The image that a build runs in, for each provider whose build tool can run in a container image.
//! The build tool names the folders of the libraries, and a folder that this computer does not have
//! lies in that image. This module finds the image, gives such a library the key of `fetch`, and
//! copies the folder or some of its entries out. It knows no build tool and no language: the
//! provider names the folders and a file that marks them, and checks what a copy holds.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::{image, registry};
use scratchcrew_index::index::provider::Library;

/// What a build learned about the image that holds the folders that this computer does not have.
#[derive(Serialize, Deserialize, Default)]
pub(super) struct Found {
    /// The image of the container service that has the folders that this computer does not have.
    image: Option<String>,
    /// Why there is no image, when a folder lies outside this computer.
    why: Option<String>,
    /// The images that had no such folder, so that the next build looks only at new ones.
    missed: Option<image::Miss>,
}

impl Found {
    /// The image that has `marker`, a file in a folder of the build that this computer does not have.
    /// Without such a folder there is nothing to find. `none_has` is the reason when no image has it.
    /// The images that the `saved` search went through in vain stay out.
    pub(super) fn search(marker: Option<&Path>, saved: &Found, none_has: &str) -> Found {
        let Some(marker) = marker else { return Found::default() };
        let search = image::Service::find().and_then(|service| service.holding(marker, saved.image.as_deref(), saved.missed.as_ref()));
        match search {
            Ok(image::Search::Found(image)) => Found { image: Some(image), ..Found::default() },
            Ok(image::Search::Missed(miss)) => Found { image: None, why: Some(none_has.into()), missed: Some(miss) },
            Err(e) => Found { why: Some(format!("{e:#}")), ..Found::default() },
        }
    }

    /// Give a library whose sources lie in `folder` of the image the key of `fetch`, with `more` for the
    /// check of the provider. `entries` names the entries of the folder that the library owns, and
    /// None takes the whole folder. Without an image, the library gets the note why.
    pub(super) fn reach<T: Serialize>(&self, folder: &Path, entries: Option<Vec<PathBuf>>, more: T, library: &mut Library) -> Result<()> {
        match &self.image {
            Some(image) => {
                let key = Key { image: image.clone(), folder: folder.to_path_buf(), entries, more };
                library.fetch = Some(serde_json::to_string(&key).context("cannot write the key of a library in an image")?);
            }
            None => library.missing = Some(unreadable(self.why.as_deref().unwrap_or("no image was found"))),
        }
        Ok(())
    }

    /// The plain files `files` of the image, each if it is small enough to be the source of a library.
    /// None for each file without an image, and for a file that the image does not have.
    pub(super) fn read(&self, files: &[PathBuf]) -> Result<Vec<Option<Vec<u8>>>> {
        match &self.image {
            Some(image) => image::Service::find()?.read(image, files, registry::LARGEST_SOURCE),
            None => Ok(vec![None; files.len()]),
        }
    }
}

/// The key of a library that `fetch` copies out of an image. `more` is what the provider checks.
#[derive(Serialize, Deserialize)]
pub(super) struct Key<T> {
    pub(super) image: String,
    pub(super) folder: PathBuf,
    /// The entries of the folder to copy, each to its own place. None copies the whole folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) entries: Option<Vec<PathBuf>>,
    #[serde(flatten)]
    pub(super) more: T,
}

/// Copy what `key` names out of its image into `target`: the entries of its folder, or the whole folder
/// without the folder itself. `check`
/// says whether the copy holds the library of the key, and a copy that fails it goes. The index shows
/// an error of this call as the note of the library, so each one has the form of that note.
pub(super) fn fetch<T: DeserializeOwned>(key: &str, target: &Path, check: impl FnOnce(&Key<T>) -> Result<()>) -> Result<()> {
    copied(key, target, check).map_err(|e| anyhow::anyhow!(unreadable(&e.to_string())))
}

fn copied<T: DeserializeOwned>(key: &str, target: &Path, check: impl FnOnce(&Key<T>) -> Result<()>) -> Result<()> {
    let key: Key<T> = serde_json::from_str(key).context("the key of a library in an image cannot be read")?;
    let service = image::Service::find()?;
    match &key.entries {
        Some(entries) => service.copy_entries(&key.image, &key.folder, entries, target)?,
        None => service.copy(&key.image, &key.folder, target)?,
    }
    if let Err(e) = check(&key) {
        std::fs::remove_dir_all(target).with_context(|| format!("cannot remove the copy in {}", target.display()))?;
        return Err(e);
    }
    Ok(())
}

/// The note of a library whose sources lie in the image of the build and cannot be read. The index shows
/// it for a library that has no image to read from and for a read that fails.
fn unreadable(reason: &str) -> String {
    format!("in the image of the build, could not be read: {reason}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct More {
        name: String,
    }

    #[test]
    fn a_key_holds_the_image_the_folder_and_what_the_provider_adds_on_one_level() {
        let found = Found { image: Some("sha256:b01dface".into()), ..Found::default() };
        let mut library = Library::default();
        found.reach(Path::new("/opt/lib/x-1"), None, More { name: "x".into() }, &mut library).unwrap();
        let key = library.fetch.unwrap();
        assert_eq!(key, r#"{"image":"sha256:b01dface","folder":"/opt/lib/x-1","name":"x"}"#);
        let read: Key<More> = serde_json::from_str(&key).unwrap();
        assert_eq!((read.image.as_str(), read.folder.as_path(), read.more), ("sha256:b01dface", Path::new("/opt/lib/x-1"), More { name: "x".into() }));
        assert!(read.entries.is_none());
        let mut library = Library::default();
        found.reach(Path::new("/opt/site"), Some(vec![PathBuf::from("ns/x"), PathBuf::from("x.py")]), More { name: "x".into() }, &mut library).unwrap();
        assert_eq!(library.fetch.unwrap(), r#"{"image":"sha256:b01dface","folder":"/opt/site","entries":["ns/x","x.py"],"name":"x"}"#);
    }

    #[test]
    fn without_an_image_a_library_gets_the_reason_as_its_note() {
        let mut library = Library::default();
        let found = Found { why: Some("no image has it".into()), ..Found::default() };
        found.reach(Path::new("/opt/lib/x-1"), None, More { name: "x".into() }, &mut library).unwrap();
        assert_eq!(library.missing.as_deref(), Some("in the image of the build, could not be read: no image has it"));
        assert!(library.fetch.is_none());
        let mut library = Library::default();
        Found::default().reach(Path::new("/opt/lib/x-1"), None, More { name: "x".into() }, &mut library).unwrap();
        assert_eq!(library.missing.as_deref(), Some("in the image of the build, could not be read: no image was found"));
    }

    #[test]
    fn nothing_outside_this_computer_needs_no_search() {
        let found = Found::search(None, &Found::default(), "none");
        assert!(found.image.is_none() && found.why.is_none() && found.missed.is_none());
    }
}
