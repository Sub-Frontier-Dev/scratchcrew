//! The libraries that Meson downloads, from their wrap files. This module owns the format of such a file.

use std::path::{Component, Path, PathBuf};

use anyhow::Result;

use super::fetched::{Fetched, Steps};
use super::inputs::Inputs;
use super::versions::{is_commit, version_in, version_of_archive, version_of_checkout, version_of_revision};
use crate::{files, is_word};
use scratchcrew_sandbox::nuget::is_public_site;

/// The folder beside the wrap files with the patches and archives of the project.
const FILES: &str = "packagefiles";

/// The file that Meson writes into the sources after it unpacked and patched them.
const DONE: &str = ".meson-subproject-wrap-hash.txt";

/// The first section of a wrap file.
#[derive(Default)]
struct Wrap {
    kind: String,
    values: Vec<(String, String)>,
}

impl Wrap {
    fn read(text: &str) -> Wrap {
        let mut wrap = Wrap::default();
        for line in text.lines().map(str::trim) {
            if let Some(section) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
                if !wrap.kind.is_empty() {
                    break;
                }
                wrap.kind = section.into();
            } else if let Some((name, value)) = line.split_once('=').filter(|_| !line.starts_with(['#', ';'])) {
                wrap.values.push((name.trim().into(), value.trim().into()));
            }
        }
        wrap
    }

    fn value(&self, name: &str) -> Option<&str> {
        self.values.iter().find(|(own, _)| own == name).map(|(_, value)| value.as_str()).filter(|value| !value.is_empty())
    }

    /// True if the file names a commit or a checksum, or a release by its number, and no patch of the project.
    fn is_pinned(&self) -> bool {
        let is_exact = self.value("source_hash").is_some() || self.value("revision").is_some_and(|revision| is_commit(revision) || version_in(revision).is_some());
        let has_local_patch = self.value("patch_filename").is_some() && !self.value("patch_url").is_some_and(is_public_site);
        is_exact && !has_local_patch && ["patch_directory", "diff_files"].iter().all(|name| self.value(name).is_none())
    }

    /// The files of the project that change the library. They lie in a folder beside the file `path`, which can
    /// be a link to the one in the project.
    fn inputs(&self, path: &Path, tree: &Path) -> Inputs {
        let real = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let of = |field: &str| self.value(field).into_iter().flat_map(|value| value.split(',')).map(str::trim);
        // A file with an address of its own comes from the web.
        let local = |field: &str, url: &str| self.value(url).is_none().then(|| of(field)).into_iter().flatten().collect::<Vec<_>>();
        let names = of("diff_files").chain(of("patch_directory")).chain(local("patch_filename", "patch_url")).chain(local("source_filename", "source_url"));
        Inputs::of(tree, names.filter_map(|name| below(&real.with_file_name(FILES), name)).collect())
    }

    fn version(&self, source: &Path, folder: &str, name: &str) -> Result<String> {
        if let Some(revision) = self.value("revision") {
            // A branch, or `head`, says nothing about the state that is here.
            return Ok(version_of_checkout(source).unwrap_or_else(|| version_of_revision(revision)));
        }
        let of_folder = folder.strip_prefix(name).and_then(version_in);
        let release = self.value("wrapdb_version").map(|version| version.rsplit_once('-').map_or(version, |(version, _)| version).to_string());
        of_folder.or(release).map_or_else(|| version_of_archive(self.value("source_url").unwrap_or(folder)), Ok)
    }
}

/// The file or folder with the path `value` in `folder`. A value that leaves the folder is none.
fn below(folder: &Path, value: &str) -> Option<PathBuf> {
    let inside = !value.is_empty() && Path::new(value).components().all(|part| matches!(part, Component::Normal(_)));
    inside.then(|| folder.join(value))
}

fn beside(wrap: &Path, value: &str) -> Option<PathBuf> {
    below(wrap.parent()?, value)
}

/// The library of a wrap file. Meson writes a file of the kind `wrap-redirect` for a wrap that a library
/// brings itself.
fn of_wrap(path: &Path, tree: &Path) -> Result<Option<Fetched>> {
    let name = files::name(path).trim_end_matches(".wrap").to_string();
    let (mut wrap, mut direct) = (Wrap::read(&files::text(path)?), true);
    if wrap.kind == "wrap-redirect" {
        let Some(target) = wrap.value("filename").and_then(|file| beside(path, file)).filter(|file| file.is_file()) else { return Ok(None) };
        (wrap, direct) = (Wrap::read(&files::text(&target)?), false);
    }
    let folder = wrap.value("directory").unwrap_or(&name).to_string();
    let Some(source) = beside(path, &folder).filter(|_| is_word(&name, "_", "._+-")) else { return Ok(None) };
    let version = wrap.version(&source, &folder, &name)?;
    let url = wrap.value("url").or_else(|| wrap.value("source_url")).map(String::from);
    let is_fixed = url.as_deref().is_some_and(is_public_site) && wrap.is_pinned();
    // A wrap without an address only names a folder of the project itself.
    let downloaded = source.join(DONE).metadata().and_then(|about| about.modified()).ok();
    let steps = Steps { downloaded, patched: downloaded };
    Ok(url.map(|url| Fetched { name, version, url: Some(url), source, steps, direct, is_fixed, inputs: wrap.inputs(path, tree), ..Fetched::default() }))
}

/// The libraries of the wrap files of the project `tree`. A library can have wrap files too, and they do not count.
pub(super) fn of_meson(wraps: &[PathBuf], tree: &Path) -> Result<Vec<Fetched>> {
    let mut wraps: Vec<&PathBuf> = wraps.iter().collect();
    wraps.sort_by_key(|path| (path.components().count(), path.as_path()));
    let mut found: Vec<Fetched> = Vec::new();
    for path in wraps {
        if !found.iter().any(|library| path.starts_with(&library.source)) {
            found.extend(of_wrap(path, tree)?);
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_wrap_with_a_named_content_is_the_same_in_each_work_tree() {
        let root = scratchcrew_testing::Folder::new("c-fixed-wraps");
        for (wrap, is_fixed) in [
            ("[wrap-file]\nsource_url = https://a.example/x.zip\nsource_hash = 12\npatch_filename = p.zip\npatch_url = https://wrapdb.mesonbuild.com/p.zip", true),
            ("[wrap-git]\nurl = https://git.example/x.git\nrevision = v1.2.0", true),
            ("[wrap-git]\nurl = https://git.example/x.git\nrevision = head", false),
            ("[wrap-file]\nsource_url = https://a.example/x.zip", false),
            ("[wrap-file]\nsource_url = https://a.example/x.zip\nsource_hash = 12\npatch_filename = p.zip", false),
            ("[wrap-git]\nurl = https://git.example/x.git\nrevision = v1.2.0\npatch_directory = x", false),
            ("[wrap-git]\nurl = https://git.example/x.git\nrevision = v1.2.0\ndiff_files = a.diff", false),
        ] {
            root.file("x.wrap", wrap);
            assert_eq!(of_wrap(&root.0.join("x.wrap"), &root.0).unwrap().unwrap().is_fixed, is_fixed, "{wrap}");
        }
    }

    #[test]
    fn a_wrap_names_its_library_before_and_after_the_download() {
        let root = scratchcrew_testing::Folder::new("c-wraps");
        let file = |name: &str, text: &str| root.file(&format!("subprojects/{name}"), text);
        let wraps = [
            file(
                "tinyxml2.wrap",
                "[wrap-file]\ndirectory = tinyxml2-10.0.0\nsource_url = https://github.com/leethomason/tinyxml2/archive/10.0.0.tar.gz\nwrapdb_version = 10.0.0-1\n\n[provide]\nurl = no\n",
            ),
            file("inih.wrap", "[wrap-git]\n# url = no\nurl = https://git.example/inih.git\nrevision = r58\n"),
            file("zlib.wrap", "[wrap-file]\ndirectory = zlib-src\nsource_url = https://shop.example/z.tar.gz\nwrapdb_version = 1.3.1-2\n"),
            file("inih/subprojects/deep.wrap", "[wrap-git]\nurl = https://git.example/deep.git\nrevision = head\n"),
            file("deep.wrap", "[wrap-redirect]\nfilename = inih/subprojects/deep.wrap\n"),
            file("evil.wrap", "[wrap-file]\ndirectory = ../../..\nsource_url = https://shop.example/1.0.zip\n"),
            file("own.wrap", "[wrap-file]\ndirectory = own\n"),
        ];
        let shown = || of_meson(&wraps, &root.0).unwrap().iter().map(|f| (f.library().name, f.version.clone(), f.direct, f.library().missing.is_none())).collect::<Vec<_>>();
        let expected = |have: bool| {
            [("deep", "head", false, false), ("inih", "r58", true, true), ("leethomason/tinyxml2", "10.0.0", true, have), ("zlib", "1.3.1", true, false)]
                .map(|(name, version, direct, here)| (name.to_string(), version.to_string(), direct, here))
        };
        assert_eq!(shown(), expected(false));
        root.file("subprojects/tinyxml2-10.0.0/tinyxml2.h", "");
        assert_eq!(shown(), expected(true));
    }
}
