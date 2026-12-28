//! The libraries that CMake downloads with FetchContent. This module owns the layout of a build folder of
//! CMake, and it only reads there, except to remove a download that is not current.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context, Result};
use regex::Regex;

use super::fetched::{Fetched, UNKNOWN};
use super::versions::{version_in, version_of_archive, version_of_checkout};
use crate::{files, is_word};
use scratchcrew_sandbox::nuget::is_public_site;

/// The folder of FetchContent in a build folder.
pub(super) const DEPS: &str = "_deps";
/// The settings of a configured build folder of CMake.
pub(super) const CACHE: &str = "CMakeCache.txt";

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

#[cfg(test)]
mod tests {
    use super::*;

    const COMMIT: &str = "0c9fce2ffefecfdce794e1859584e25877b7b592";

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
    }
}
