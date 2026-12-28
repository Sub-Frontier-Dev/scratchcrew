//! A library that comes with its sources, wherever the build got it, and its entry in the index.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::inputs::Inputs;
use super::sources;
use crate::content;
use crate::exact::Exact;
use crate::{files, origin};
use scratchcrew_index::index::copy::{self, Reach};
use scratchcrew_index::index::provider::Library;

/// The version of a library whose origin says nothing about its content.
pub(super) const UNKNOWN: &str = "unknown";
/// Folders with tests of a library. They hold many names that no program uses.
const NOT_WANTED: [&str; 4] = ["test", "tests", "testing", "unittests"];

/// A library that comes as sources.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Fetched {
    /// The name in the build files of the project.
    pub(super) name: String,
    pub(super) version: String,
    /// Where the build downloads it from.
    pub(super) url: Option<String>,
    /// The folder of the sources, which can be missing before a build.
    pub(super) source: PathBuf,
    pub(super) direct: bool,
    /// The build files alone say what the content is: a public address with a version or a commit, and no
    /// patch. Any other download can differ in another work tree with the same build files.
    pub(super) is_fixed: bool,
    /// The digest of the sources, once they are a copy that no build changes.
    #[serde(default)]
    pub(super) digest: Option<String>,
    /// The files of the project that it is made from, such as a patch.
    #[serde(default)]
    pub(super) inputs: Inputs,
    /// One of `inputs` changed after the build, so the sources are old.
    #[serde(skip)]
    pub(super) is_stale: bool,
}

impl Fetched {
    /// `owner/name` of its repository, as two projects can give one name to two libraries.
    fn full_name(&self) -> String {
        let repository = self.url.as_deref().and_then(|url| origin::of(Some(url), [None, None]).repository);
        repository.and_then(|url| url.splitn(4, '/').nth(3).map(str::to_string)).unwrap_or_else(|| self.name.clone())
    }

    /// True if the build files name the content, so that another build downloads the same.
    pub(super) fn is_named(&self) -> bool {
        self.version != UNKNOWN
    }

    /// The files that the index takes.
    fn files(&self) -> Result<Vec<PathBuf>> {
        let mut found = files::find(&self.source, &NOT_WANTED, usize::MAX, &|name| wanted().any(|end| name.ends_with(end)))?;
        found.extend(self.headers_without_ending()?);
        found.sort();
        Ok(found)
    }

    fn headers_without_ending(&self) -> Result<Vec<PathBuf>> {
        Ok(sources::without_ending(files::find(&self.source, &NOT_WANTED, usize::MAX, &|name| !name.contains('.'))?))
    }

    /// The headers without an ending, for the entry of the library.
    fn languages(&self) -> Result<BTreeMap<String, Vec<PathBuf>>> {
        Ok(sources::cpp(self.headers_without_ending()?.iter().filter_map(|file| file.strip_prefix(&self.source).ok()).map(Path::to_path_buf).collect()))
    }

    fn digest(&self) -> Result<String> {
        self.digest.clone().map_or_else(|| content::digest(&self.source, &self.files()?), Ok)
    }

    pub(super) fn library(&self) -> Library {
        let name = self.full_name();
        let library = Library {
            ecosystem: super::ECOSYSTEM.into(),
            version: self.version.clone(),
            direct: self.direct,
            of_tree: !self.is_fixed,
            inputs: self.inputs.paths.iter().cloned().collect(),
            names: Some(self.name.clone()).filter(|own| *own != name).into_iter().collect(),
            name,
            ..Default::default()
        };
        if self.is_stale || !self.source.is_dir() {
            let why = if self.is_stale { "a file of the project that it is made from changed after the build" } else { "the build did not download it yet" };
            let download = "run once in the repository: scratchcrew index --build".to_string();
            return Library { missing: Some(why.into()), download: Some(download), ..library };
        }
        let (Exact { version, of_tree, .. }, languages) = match self.digest().and_then(|digest| Ok((digest, self.languages()?))) {
            Ok((digest, languages)) => (Exact::of_files(&self.version, &digest, library.of_tree), languages),
            Err(e) => return Library { missing: Some(format!("{e:#}")), ..library },
        };
        Library { version, of_tree, languages, source: Some(self.source.clone()), include: wanted().map(String::from).collect(), exclude: crate::strings(&NOT_WANTED), ..library }
    }

    /// Copy the sources into a folder below `kept` that has its name from their content. The next build
    /// changes the folder of the download while the index can still read it.
    pub(super) fn freeze(&mut self, kept: &Path) -> Result<()> {
        let files = self.files()?;
        let digest = content::digest(&self.source, &files)?;
        let (new, place) = (kept.join("new"), kept.join(&digest));
        if !place.is_dir() {
            copy::plain(&self.source, &files, &new, &Reach::Within(self.source.clone()))?;
            std::fs::rename(&new, &place).with_context(|| format!("cannot keep {}", place.display()))?;
        }
        (self.source, self.digest) = (place, Some(digest));
        Ok(())
    }
}

/// The endings of the files that the index takes from a library with sources.
fn wanted() -> impl Iterator<Item = &'static str> {
    sources::endings().chain([".md"])
}
