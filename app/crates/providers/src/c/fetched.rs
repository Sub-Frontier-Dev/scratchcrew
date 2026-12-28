//! The libraries whose sources a build downloads: those of FetchContent in a build folder of CMake, and
//! the wraps of Meson. This module only reads, and it owns the layout of both.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};

use super::sources;
use crate::content;
use crate::exact::Exact;
use crate::{files, is_word, origin};
use scratchcrew_index::index::copy::{self, Reach};
use scratchcrew_index::index::provider::Library;
use scratchcrew_sandbox::nuget::is_public_site;

/// The folder of FetchContent in a build folder.
pub(super) const DEPS: &str = "_deps";
/// The settings of a configured build folder of CMake.
pub(super) const CACHE: &str = "CMakeCache.txt";
/// The version of a library whose origin says nothing about its content.
const UNKNOWN: &str = "unknown";
/// Folders with tests of a library. They hold many names that no program uses.
const NOT_WANTED: [&str; 4] = ["test", "tests", "testing", "unittests"];

/// A library that comes as sources.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
            names: Some(self.name.clone()).filter(|own| *own != name).into_iter().collect(),
            name,
            ..Default::default()
        };
        if !self.source.is_dir() {
            let download = "run once in the repository: scratchcrew index --build".to_string();
            return Library { missing: Some("the build did not download it yet".into()), download: Some(download), ..library };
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

/// The part of an address or a tag that looks like a version, without the ending of an archive.
fn version_in(text: &str) -> Option<String> {
    static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+(?:[._]\d+)+(?:-?(?:rc|alpha|beta|pre)[.\d]*)?").expect("the pattern is valid"));
    text.rsplit('/').find_map(|part| VERSION.find(part)).map(|found| found.as_str().trim_end_matches('.').to_string())
}

/// The version of a git revision: a tag without its `v`, or the start of a commit.
fn version_of_revision(revision: &str) -> String {
    match is_commit(revision) {
        true => revision.chars().take(12).collect(),
        false => version_in(revision).unwrap_or_else(|| revision.to_string()),
    }
}

fn is_commit(text: &str) -> bool {
    [40, 64].contains(&text.len()) && text.chars().all(|c| c.is_ascii_hexdigit())
}

/// The version of an archive, from its address, else from a mark of the address.
fn version_of_archive(url: &str) -> Result<String> {
    let commit = || url.split(['/', '.', '-']).find(|part| is_commit(part)).map(version_of_revision);
    let digest = || files::digest(&[url], &[]).map(|digest| digest.chars().take(12).collect());
    version_in(url).or_else(commit).map_or_else(digest, Ok)
}

/// The version of a checkout: the tag of its commit, else the start of the commit. It reads the files of
/// git, as git itself would run programs that the settings of a repository name.
fn version_of_checkout(folder: &Path) -> Option<String> {
    let git = folder.join(".git");
    let line = |path: &Path| std::fs::read_to_string(path).ok().map(|text| text.trim().to_string());
    let packed = line(&git.join("packed-refs")).unwrap_or_default();
    let head = line(&git.join("HEAD"))?;
    let commit = match head.strip_prefix("ref: ") {
        Some(name) => line(&git.join(name)).or_else(|| packed.lines().find_map(|l| l.strip_suffix(name)).map(|l| l.trim().to_string()))?,
        None => head,
    };
    // An annotated tag has the line of its commit after its own one: `^commit`.
    let (mut last, mut tags) = (None, Vec::new());
    for entry in packed.lines() {
        let tag = entry.split_once(" refs/tags/");
        last = tag.map(|(_, tag)| tag).or(last.filter(|_| entry.starts_with('^')));
        if tag.is_some_and(|(at, _)| at == commit) || entry.strip_prefix('^') == Some(&commit) {
            tags.extend(last.map(String::from));
        }
    }
    let loose = files::entries(&git.join("refs/tags"), |_| true);
    tags.extend(loose.iter().filter(|tag| line(tag).as_ref() == Some(&commit)).map(|tag| files::name(tag)));
    let tag = tags.iter().find(|tag| version_in(tag).is_some()).or(tags.first());
    is_commit(&commit).then(|| version_of_revision(tag.unwrap_or(&commit)))
}

/// The folders of `build` with the notes of CMake about the download of `name`: that of CMake 3.30 and
/// newer, and the older one with the download in a build of its own.
fn notes(build: &Path, name: &str) -> [PathBuf; 2] {
    [build.join("CMakeFiles/fc-stamp").join(name), build.join(DEPS).join(format!("{name}-subbuild"))]
}

/// Remove the downloads that no build file names. CMake keeps the old sources of an archive in the project
/// that changed.
pub(super) fn forget_unnamed(build: &Path) -> Result<()> {
    for source in files::entries(&build.join(DEPS), |name| name.ends_with("-src")) {
        let folder = files::name(&source);
        let name = folder.trim_end_matches("-src");
        if version_of_checkout(&source).is_none() && address(build, name).is_none() {
            for path in notes(build, name).into_iter().chain([source.clone()]).filter(|path| path.is_dir()) {
                scratchcrew_base::shared_files::remove_tree(&path).with_context(|| format!("cannot remove {}", path.display()))?;
            }
        }
    }
    Ok(())
}

/// True unless CMake wrote down that it runs no patch for the download of `name`.
fn is_patched(build: &Path, name: &str) -> bool {
    let of = |folder: PathBuf| files::entries(&folder, |file| file.ends_with("-patch-info.txt")).into_iter().next();
    let [new, own_build] = notes(build, name);
    let file = of(new).or_else(|| of(own_build.join(format!("{name}-populate-prefix/src/{name}-populate-stamp"))));
    !file.and_then(|file| files::text(&file).ok()).is_some_and(|text| text.lines().any(|line| line.trim_end() == "command="))
}

/// The address that CMake wrote down for the download of `name`.
fn address(build: &Path, name: &str) -> Option<String> {
    let [new, own_build] = notes(build, name);
    let old = own_build.join(format!("{name}-populate-prefix/src/{name}-populate-stamp"));
    // After a change from a checkout to an archive, the file of the checkout stays.
    let ending = if build.join(DEPS).join(format!("{name}-src/.git")).exists() { "-gitinfo.txt" } else { "-urlinfo.txt" };
    let of = |folder: PathBuf| files::entries(&folder, |file| file.ends_with(ending)).into_iter().next();
    let text = files::text(&of(new).or_else(|| of(old))?).ok()?;
    let value = text.lines().find_map(|line| line.strip_prefix("repository=").or_else(|| line.strip_prefix("url(s)=")))?;
    // Several addresses of one archive stand in a list of CMake.
    value.split(';').map(|url| url.trim_matches('\'')).find(|url| url.starts_with("https://") || url.starts_with("http://")).map(String::from)
}

/// The names, in capital letters, of the libraries that the last run of CMake used. The folder of an
/// earlier run stays in `_deps`.
fn used(build: &Path) -> Vec<String> {
    let cache = files::text(&build.join(CACHE)).unwrap_or_default();
    let entry = |line: &str| line.strip_prefix("FETCHCONTENT_SOURCE_DIR_").and_then(|line| line.split_once(':')).map(|(name, _)| name.to_string());
    cache.lines().filter_map(entry).collect()
}

/// The libraries of FetchContent in the folder `build`. `cmake` holds the build files of the project,
/// which name the direct libraries.
pub(super) fn of_cmake(build: &Path, cmake: &[String]) -> Result<Vec<Fetched>> {
    let used = used(build);
    let mut found = Vec::new();
    for source in files::entries(&build.join(DEPS), |name| name.ends_with("-src")).into_iter().filter(|folder| folder.is_dir()) {
        let folder = files::name(&source);
        let name = folder.trim_end_matches("-src");
        // CMake makes the folder before the download.
        if !is_word(name, "_", "._+-") || !used.contains(&name.to_uppercase()) || files::entries(&source, |_| true).is_empty() {
            continue;
        }
        let url = address(build, name);
        let version = match (version_of_checkout(&source), &url) {
            (Some(version), _) => version,
            (None, Some(url)) => version_of_archive(url)?,
            (None, None) => UNKNOWN.into(),
        };
        // The name of a branch is in no version: a checkout of it has the start of its commit.
        let is_pinned = version_in(&version).is_some() || cmake.iter().any(|text| text.contains(&version));
        let is_fixed = is_pinned && url.as_deref().is_some_and(is_public_site) && !is_patched(build, name);
        found.push(Fetched { name: name.into(), version, url, direct: cmake.iter().any(|text| names(text, name)), source, is_fixed, digest: None });
    }
    Ok(found)
}

/// The calls in build files of CMake that download a library, each with its arguments.
pub(super) fn declared(cmake: &[String]) -> Vec<String> {
    static CALL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:FetchContent_Declare|CPMAddPackage|CPMFindPackage)\s*\(([^)]*)\)").expect("the pattern is valid"));
    cmake.iter().flat_map(|text| CALL.captures_iter(text).map(|call| call[1].to_string())).collect()
}

/// True if a build file has `name` as a word, in small or capital letters.
pub(super) fn names(text: &str, name: &str) -> bool {
    text.split(|c: char| !(c.is_alphanumeric() || "._+-".contains(c))).map(|word| word.trim_end_matches(".git")).any(|word| word.eq_ignore_ascii_case(name))
}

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

/// The name of a folder or a file beside the wrap file. A value that leaves the folder is none.
fn beside(wrap: &Path, value: &str) -> Option<PathBuf> {
    let inside = !value.is_empty() && Path::new(value).components().all(|part| matches!(part, Component::Normal(_)));
    inside.then_some(wrap.with_file_name(value))
}

/// The library of a wrap file. Meson writes a file of the kind `wrap-redirect` for a wrap that a library
/// brings itself.
fn of_wrap(path: &Path) -> Result<Option<Fetched>> {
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
    Ok(url.map(|url| Fetched { name, version, url: Some(url), source, direct, is_fixed, digest: None }))
}

/// The libraries of the wrap files of a project. A library can have wrap files too, and they do not count.
pub(super) fn of_meson(wraps: &[PathBuf]) -> Result<Vec<Fetched>> {
    let mut wraps: Vec<&PathBuf> = wraps.iter().collect();
    wraps.sort_by_key(|path| (path.components().count(), path.as_path()));
    let mut found: Vec<Fetched> = Vec::new();
    for path in wraps {
        if !found.iter().any(|library| path.starts_with(&library.source)) {
            found.extend(of_wrap(path)?);
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMIT: &str = "0c9fce2ffefecfdce794e1859584e25877b7b592";
    const TAG: &str = "a33701196adfad74917046096bf5a2aa0ab0bb50";

    #[test]
    fn an_address_gives_a_version_in_each_form() {
        for (url, version) in [
            ("https://github.com/shop/pay/releases/download/v3.11.3/json.tar.xz", "3.11.3"),
            ("https://github.com/shop/pay/archive/refs/tags/release-1.12.1.zip", "1.12.1"),
            ("https://shop.example/pay-2.0-rc1.tar.gz", "2.0-rc1"),
            ("https://shop.example/pay_1_85_0.tar.gz", "1_85_0"),
            (&format!("https://github.com/shop/pay/archive/{COMMIT}.zip"), "0c9fce2ffefe"),
        ] {
            assert_eq!(version_of_archive(url).unwrap(), version, "{url}");
        }
        let other = |url| version_of_archive(url).unwrap();
        assert_eq!(other("https://shop.example/latest.zip").len(), 12);
        assert_ne!(other("https://shop.example/latest.zip"), other("https://shop.example/newest.zip"));
        assert_eq!((version_of_revision("v11.0.2"), version_of_revision("r58"), version_of_revision("main")), ("11.0.2".into(), "r58".into(), "main".into()));
    }

    #[test]
    fn a_checkout_gives_its_tag_else_its_commit() {
        let root = scratchcrew_testing::Folder::new("c-checkout");
        let version = || version_of_checkout(&root.0);
        assert_eq!(version(), None);
        root.file(".git/HEAD", &format!("{COMMIT}\n"));
        assert_eq!(version().as_deref(), Some("0c9fce2ffefe"));
        root.file(".git/packed-refs", &format!("# pack-refs\n{TAG} refs/tags/9.1.0\n{COMMIT} refs/remotes/origin/main\n{TAG} refs/tags/v2.0\n^{COMMIT}\n"));
        assert_eq!(version().as_deref(), Some("2.0"));
        root.file(".git/packed-refs", "");
        root.file(".git/refs/tags/stable", COMMIT);
        assert_eq!(version().as_deref(), Some("stable"));
        root.file(".git/refs/tags/v2.1", COMMIT);
        assert_eq!(version().as_deref(), Some("2.1"));
        root.file(".git/HEAD", "ref: refs/heads/main\n");
        assert_eq!(version(), None);
        root.file(".git/refs/heads/main", TAG);
        assert_eq!(version().as_deref(), Some("a33701196adf"));
    }

    #[test]
    fn both_layouts_of_fetch_content_name_the_address() {
        let root = scratchcrew_testing::Folder::new("c-deps");
        root.file("_deps/fmt-src/include/fmt/core.h", "");
        root.file("_deps/fmt-src/.git/HEAD", COMMIT);
        root.file("CMakeFiles/fc-stamp/fmt/fmt-gitinfo.txt", "method=git\nrepository=https://github.com/fmtlib/fmt.git\n");
        root.file("_deps/json-src/json.hpp", "");
        root.file(
            "_deps/json-subbuild/json-populate-prefix/src/json-populate-stamp/json-populate-urlinfo.txt",
            "url(s)='https://github.com/nlohmann/json/releases/download/v3.11.3/json.tar.xz;https://mirror.example/x'\n",
        );
        root.file("_deps/json-subbuild/json-populate-prefix/src/json-populate-stamp/json-populate-gitinfo.txt", "repository=https://github.com/old/json.git\n");
        root.file("_deps/fmt-build/x.h", "");
        root.file("_deps/old-src/old.hpp", "");
        root.file(CACHE, "CMAKE_CXX_COMPILER:FILEPATH=/usr/bin/c++\nFETCHCONTENT_SOURCE_DIR_FMT:PATH=\nFETCHCONTENT_SOURCE_DIR_JSON:PATH=\nFETCHCONTENT_SOURCE_DIR_LATER:PATH=\n");
        std::fs::create_dir_all(root.0.join("_deps/later-src")).unwrap();
        let found = of_cmake(&root.0, &["FetchContent_Declare(FMT GIT_TAG x)\nset(my-json 1)".into()]).unwrap();
        let shown: Vec<_> = found.iter().map(|f| (f.library().name, f.version.as_str(), f.direct)).collect();
        assert_eq!(shown, [("fmtlib/fmt".into(), "0c9fce2ffefe", true), ("nlohmann/json".into(), "3.11.3", false)]);
        assert!(found[1].library().matches("json") && found[0].library().names == ["fmt"]);
        assert!(of_cmake(&root.0.join("gone"), &[]).unwrap().is_empty());
        let calls = declared(&["fetchcontent_declare (\n  json\n  URL https://a.example/nlohmann/json.zip)\nfind_package(ZLIB)\nCPMAddPackage(\"gh:fmtlib/fmt.git#10.1\")".into()]);
        assert!(names(&calls[0], "nlohmann") && names(&calls[1], "fmt") && calls.len() == 2);
    }

    #[test]
    fn only_a_download_that_the_build_files_name_is_the_same_in_each_work_tree() {
        let root = scratchcrew_testing::Folder::new("c-fixed");
        let (git, zip) = ("repository=https://github.com/a/fmt.git", "url(s)=https://a.example/fmt-9.1.0.zip");
        let cases = [
            (git, COMMIT, Some("command=\n"), "GIT_TAG 0c9fce2ffefecfdce794e1859584e25877b7b592", true),
            (zip, "", Some("command=\nwork_dir=\n"), "", true),
            // A branch, a patch, a CMake that says nothing of a patch, a server of this computer and a folder.
            (git, COMMIT, Some("command=\n"), "GIT_TAG main", false),
            (zip, "", Some("command=patch;-i;a.diff\n"), "", false),
            (zip, "", None, "", false),
            ("url(s)=http://localhost:8000/fmt-9.1.0.zip", "", Some("command=\n"), "", false),
            ("repository=../fmt.git", COMMIT, Some("command=\n"), "GIT_TAG 0c9fce2ffefecfdce794e1859584e25877b7b592", false),
        ];
        for (at, (address, head, patch, cmake, is_fixed)) in cases.into_iter().enumerate() {
            root.file(&format!("{at}/_deps/fmt-src/fmt.h"), "");
            root.file(&format!("{at}/CMakeCache.txt"), "FETCHCONTENT_SOURCE_DIR_FMT:PATH=\n");
            let kind = if head.is_empty() { "url" } else { "git" };
            root.file(&format!("{at}/CMakeFiles/fc-stamp/fmt/fmt-{kind}info.txt"), address);
            if !head.is_empty() {
                root.file(&format!("{at}/_deps/fmt-src/.git/HEAD"), head);
            }
            if let Some(patch) = patch {
                root.file(&format!("{at}/CMakeFiles/fc-stamp/fmt/fmt-patch-info.txt"), patch);
            }
            let found = of_cmake(&root.0.join(at.to_string()), &[format!("FetchContent_Declare(fmt {cmake})")]).unwrap();
            assert_eq!(found[0].library().of_tree, !is_fixed, "{address} {patch:?} {cmake}");
        }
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
            assert_eq!(of_wrap(&root.0.join("x.wrap")).unwrap().unwrap().is_fixed, is_fixed, "{wrap}");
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
        let shown = || of_meson(&wraps).unwrap().iter().map(|f| (f.library().name, f.version.clone(), f.direct, f.library().missing.is_none())).collect::<Vec<_>>();
        let expected = |have: bool| {
            [("deep", "head", false, false), ("inih", "r58", true, true), ("leethomason/tinyxml2", "10.0.0", true, have), ("zlib", "1.3.1", true, false)]
                .map(|(name, version, direct, here)| (name.to_string(), version.to_string(), direct, here))
        };
        assert_eq!(shown(), expected(false));
        root.file("subprojects/tinyxml2-10.0.0/tinyxml2.h", "");
        assert_eq!(shown(), expected(true));
    }
}
