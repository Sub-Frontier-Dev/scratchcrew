//! A library that comes with its sources, wherever the build got it, and its entry in the index.

use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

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
/// Folders with tests and benchmarks of a library. They hold many names that no program uses.
const NOT_WANTED: [&str; 8] = ["test", "tests", "testing", "unittests", "bench", "benches", "benchmark", "benchmarks"];

/// True if a folder with such a name is a part of the library itself. Boost has the headers for tests in `boost/test`,
/// and Google Benchmark has its own in `include/benchmark`, but a folder with tests has code. A library with such a
/// name has its headers in a folder with this name again, as in `libs/test/include/boost/test`.
fn is_of_library(folder: &Path) -> Result<bool> {
    let name = files::name(folder);
    let mut includes = vec![folder.join("include")];
    includes.extend(folders(&folder.join("include")));
    let sources = || files::find(folder, &[], usize::MAX, &sources::is_source);
    Ok(includes.iter().any(|include| include.join(&name).is_dir())
        || sources().map(|found| !found.is_empty() && found.iter().all(|file| sources::is_header(&files::name(file))))?)
}

fn folders(folder: &Path) -> Vec<PathBuf> {
    files::entries(folder, |name| !name.starts_with('.')).into_iter().filter(|path| path.is_dir() && !path.is_symlink()).collect()
}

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
    /// It comes from an archive on this computer, so another build gives the same while `inputs` stay.
    #[serde(default)]
    pub(super) is_of_inputs: bool,
    /// A package manager has it, and no download of the build tool.
    #[serde(default)]
    pub(super) is_package: bool,
    /// What names the content besides the version, such as the revision of a recipe.
    #[serde(default)]
    pub(super) revision: Option<String>,
    /// Only the headers of an installed package.
    #[serde(default)]
    pub(super) headers: bool,
    /// Its files below `source`, if that folder has those of other libraries too.
    #[serde(default)]
    pub(super) parts: Vec<PathBuf>,
    /// Why there are no sources, if it is another reason than that no build ran.
    #[serde(default)]
    pub(super) missing: Option<String>,
    /// What the user can run to get them then.
    #[serde(default)]
    pub(super) command: Option<String>,
    /// One of `inputs` changed after the build, so the sources are old.
    #[serde(skip)]
    pub(super) is_stale: bool,
    #[serde(skip)]
    pub(super) steps: Steps,
}

/// The times at which the build tool ended the steps of a download, as far as it notes them.
#[derive(Debug, Default, Clone, PartialEq)]
pub(super) struct Steps {
    /// It put the sources there. A command of the project that changes them can come after it.
    pub(super) downloaded: Option<SystemTime>,
    /// The commands of the download itself ended too.
    pub(super) patched: Option<SystemTime>,
}

impl Fetched {
    /// `owner/name` of its repository, as two projects can give one name to two libraries.
    fn full_name(&self) -> String {
        let repository = self.url.as_deref().and_then(|url| origin::of(Some(url), [None, None]).repository);
        repository.and_then(|url| url.splitn(4, '/').nth(3).map(str::to_string)).unwrap_or_else(|| self.name.clone())
    }

    /// True if another build downloads the same: the build files name the content, or it comes from an archive on
    /// this computer that did not change.
    pub(super) fn is_named(&self) -> bool {
        self.version != UNKNOWN || self.is_of_inputs
    }

    /// The files that the index takes.
    pub(super) fn files(&self) -> Result<Vec<PathBuf>> {
        if !self.parts.is_empty() {
            return Ok(self.parts.iter().map(|part| self.source.join(part)).collect());
        }
        let mut found = self.find(&|name| wanted().any(|end| name.ends_with(end)))?;
        found.extend(self.headers_without_ending()?);
        found.sort();
        Ok(found)
    }

    /// True if something changed the sources at `time` or later, by the time at which the kernel wrote each file. An
    /// archive and a copy set the other times of a file, and nothing can set this one. The clock of files makes
    /// steps, so an equal time can be a later one.
    pub(super) fn is_changed_since(&self, time: SystemTime) -> Result<bool> {
        let time = time.duration_since(SystemTime::UNIX_EPOCH).context("a time before 1970")?;
        let time = (time.as_secs().cast_signed(), i64::from(time.subsec_nanos()));
        Ok(self.files()?.iter().any(|file| file.metadata().is_ok_and(|about| (about.ctime(), about.ctime_nsec()) >= time)))
    }

    fn find(&self, wanted: &dyn Fn(&str) -> bool) -> Result<Vec<PathBuf>> {
        let (mut found, more) = (files::find(&self.source, &NOT_WANTED, usize::MAX, wanted)?, self.of_library()?);
        for folder in more {
            found.extend(files::find(&folder, &NOT_WANTED, usize::MAX, wanted)?);
        }
        Ok(found)
    }

    /// The folders that belong to the library, although their names are those of tests and benchmarks.
    fn of_library(&self) -> Result<Vec<PathBuf>> {
        let (mut found, mut open) = (Vec::new(), vec![self.source.clone()]);
        while let Some(folder) = open.pop() {
            for path in folders(&folder) {
                if NOT_WANTED.contains(&files::name(&path).as_str()) {
                    if !is_of_library(&path)? {
                        continue;
                    }
                    found.push(path.clone());
                }
                open.push(path);
            }
        }
        Ok(found)
    }

    /// What the index takes. It leaves folders out by their names, so the files are named one by one if one name
    /// stands for tests and for a part of the library.
    fn taken(&self, library: Library) -> Result<Library> {
        // The files of the parts are named one by one.
        if !self.parts.is_empty() {
            return Ok(Library { parts: self.parts.clone(), ..library });
        }
        if self.of_library()?.is_empty() {
            return Ok(Library { include: wanted().map(String::from).collect(), exclude: crate::strings(&NOT_WANTED), ..library });
        }
        Ok(Library { parts: self.files()?.iter().filter_map(|file| file.strip_prefix(&self.source).ok()).map(Path::to_path_buf).collect(), ..library })
    }

    fn headers_without_ending(&self) -> Result<Vec<PathBuf>> {
        if !self.parts.is_empty() {
            return Ok(sources::without_ending(self.parts.iter().map(|part| self.source.join(part)).filter(|part| !files::name(part).contains('.'))));
        }
        Ok(sources::without_ending(self.find(&|name| !name.contains('.'))?))
    }

    /// The headers without an ending, for the entry of the library.
    fn languages(&self) -> Result<BTreeMap<String, Vec<PathBuf>>> {
        Ok(sources::cpp(self.headers_without_ending()?.iter().filter_map(|file| file.strip_prefix(&self.source).ok()).map(Path::to_path_buf).collect()))
    }

    fn digest(&self) -> Result<String> {
        let digest = self.digest.clone().map_or_else(|| content::digest(&self.source, &self.files()?), Ok)?;
        // A recipe can change what it does with the same sources, such as a patch in the compile.
        self.revision.as_ref().map_or_else(|| Ok(digest.clone()), |revision| files::digest(&[&digest, revision], &[]))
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
        if let Some(why) = &self.missing {
            return Library { missing: Some(why.clone()), download: self.command.clone(), ..library };
        }
        if self.is_stale || !self.source.is_dir() {
            let why = if self.is_stale { "a file of the project that it is made from changed after the build" } else { "the build did not download it yet" };
            let download = "run once in the repository: scratchcrew index --build".to_string();
            return Library { missing: Some(why.into()), download: Some(download), ..library };
        }
        let (Exact { version, of_tree, .. }, languages) = match self.digest().and_then(|digest| Ok((digest, self.languages()?))) {
            Ok((digest, languages)) => (Exact::of_files(&self.version, &digest, library.of_tree), languages),
            Err(e) => return Library { missing: Some(format!("{e:#}")), ..library },
        };
        let version = if self.headers { format!("{version}-signatures") } else { version };
        let known = Library { version, of_tree, languages, source: Some(self.source.clone()), signatures: self.headers, ..library.clone() };
        self.taken(known).unwrap_or_else(|e| Library { missing: Some(format!("{e:#}")), ..library })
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
        self.parts.clear();
        Ok(())
    }
}

/// The endings of the files that the index takes from a library with sources.
fn wanted() -> impl Iterator<Item = &'static str> {
    sources::endings().chain([".md"])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tests_and_benchmarks_stay_out_and_a_part_of_the_library_with_such_a_name_stays() {
        let root = scratchcrew_testing::Folder::new("c-fetched");
        let wanted = [
            "boost/any.hpp",
            "boost/test/impl/a.ipp",
            "boost/test/tools/old/a.hpp",
            "boost/test/unit_test.hpp",
            "include/benchmark/benchmark.h",
            "libs/test/include/boost/test/a.hpp",
            "libs/test/src/a.cpp",
            "src/a.cc",
        ];
        let others = ["bench/btl/a.hh", "bench/sum.cpp", "benchmarks/a.cc", "libs/test/test/a.cpp", "test/main.h", "test/sub/main.cpp", "tests/src/a.cpp", "tests/include/a.h"];
        wanted.iter().chain(&others).for_each(|name| drop(root.file(name, "")));
        let library = Fetched { name: "a".into(), source: root.0.clone(), ..Fetched::default() };
        let paths = |found: &[PathBuf]| found.iter().map(|file| file.display().to_string()).collect::<Vec<_>>();
        let shown = |library: &Fetched| paths(&library.files().unwrap().iter().map(|file| file.strip_prefix(&library.source).unwrap().to_path_buf()).collect::<Vec<_>>());
        assert_eq!(shown(&library), wanted);
        let entry = library.library();
        assert_eq!((paths(&entry.parts), entry.exclude), (wanted.map(String::from).to_vec(), Vec::new()), "`test` has both kinds");
        let mut copy = library.clone();
        copy.freeze(&root.0.join(".kept")).unwrap();
        assert_eq!((shown(&copy), paths(&copy.library().parts)), (wanted.map(String::from).to_vec(), wanted.map(String::from).to_vec()));

        for folder in ["boost", "include", "libs"] {
            std::fs::remove_dir_all(root.0.join(folder)).unwrap();
        }
        let entry = library.library();
        assert_eq!((shown(&library), entry.parts.len(), entry.exclude.len()), (vec!["src/a.cc".to_string()], 0, NOT_WANTED.len()));
    }
}
