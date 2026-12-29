//! The libraries that a CMake project gets without FetchContent: with `ExternalProject_Add`, which downloads only
//! when the project is compiled, and with `file(DOWNLOAD)`, which notes nothing about the library.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::Result;
use regex::Regex;
use scratchcrew_index::index::source::servers_only;

use super::cmake::{Notes, Texts, address, names};
use super::fetched::{Fetched, UNKNOWN};
use super::sources;
use super::versions::{version_in, version_of_archive, version_of_checkout};
use crate::{files, is_word, origin};

/// The endings of archives that can hold a library.
const ARCHIVES: [&str; 8] = [".zip", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.bz2", ".tar.zst", ".7z"];
/// The variables of CMake with the build folder and with a folder of the project. In a subfolder of the project, some
/// of them name another folder.
const OF_BUILD: [&str; 3] = ["CMAKE_BINARY_DIR", "CMAKE_CURRENT_BINARY_DIR", "PROJECT_BINARY_DIR"];
const OF_PROJECT: [&str; 4] = ["CMAKE_SOURCE_DIR", "CMAKE_CURRENT_SOURCE_DIR", "PROJECT_SOURCE_DIR", "CMAKE_CURRENT_LIST_DIR"];

/// The libraries of the configured build folder `build`. One that is not on the disk says how it gets there.
pub(super) fn of_build(build: &Path, project: &Texts) -> Result<Vec<Fetched>> {
    let mut found = Vec::new();
    for notes in Notes::external(build) {
        found.extend(library(&notes, project)?);
    }
    for download in downloads(&project.cmake) {
        found.push(download.library(build, project)?);
    }
    Ok(found)
}

fn library(notes: &Notes, project: &Texts) -> Result<Option<Fetched>> {
    let usual = || Some(notes.folder.with_file_name(files::name(&notes.folder).strip_suffix("-stamp")?));
    let source = notes.source().or_else(|| in_script(notes)).or_else(usual);
    let source = source.filter(|source| !files::entries(source, |_| true).is_empty());
    let missing = match (notes.patched(), &source) {
        (Some(_), Some(_)) => None,
        (Some(_), None) => Some(("this version of CMake does not note the folder of the download", None)),
        (None, _) => {
            let place = project.folders.iter().min_by_key(|folder| folder.components().count()).and_then(|folder| folder.strip_prefix(&project.tree).ok());
            let place = place.filter(|place| !place.as_os_str().is_empty()).map_or_else(|| ".".to_string(), |place| format!("'{}'", place.display()));
            Some(("CMake downloads it only when it compiles the project", Some(format!("run once in the repository: cmake -S {place} -B build && cmake --build build"))))
        }
    };
    let source = source.filter(|_| missing.is_none());
    let url = notes.address();
    let version = match (source.as_deref().and_then(version_of_checkout), &url) {
        (Some(version), _) => version,
        (None, Some(url)) => version_in(url).unwrap_or_else(|| UNKNOWN.into()),
        (None, None) => UNKNOWN.into(),
    };
    let inputs = notes.inputs_of_download(&project.tree);
    Ok(is_word(&notes.name, "_", "._+-").then(|| Fetched {
        name: notes.name.clone(),
        direct: project.cmake.iter().any(|text| names(text, &notes.name)),
        version,
        url,
        is_stale: source.is_some() && !inputs.is_current(&project.tree),
        source: source.unwrap_or_default(),
        inputs,
        command: missing.as_ref().and_then(|(_, command)| command.clone()),
        missing: missing.map(|(why, _)| why.into()),
        ..Fetched::default()
    }))
}

/// The folder of the sources in the script that unpacks or clones them. An older CMake notes it nowhere else.
fn in_script(notes: &Notes) -> Option<PathBuf> {
    static FOLDER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?:get_filename_component\(directory|-E rm -rf) "([^"]+)""#).expect("the pattern is valid"));
    let prefix = notes.folder.parent()?.parent()?;
    let scripts = [notes.folder.join(format!("extract-{}.cmake", notes.name)), prefix.join(format!("tmp/{}-gitclone.cmake", notes.name))];
    scripts.iter().filter_map(|script| files::text(script).ok()).find_map(|text| Some(FOLDER.captures(&text)?.get(1)?.as_str().into()))
}

/// A call `file(DOWNLOAD address file)`, with the values of its variables where the build files set them.
struct Download {
    url: String,
    file: String,
    /// The folder into which the build files unpack the file.
    unpacked: Option<String>,
}

/// True if a build file downloads something that can be a library.
pub(super) fn has_downloads(cmake: &[String]) -> bool {
    !downloads(cmake).is_empty()
}

fn downloads(cmake: &[String]) -> Vec<Download> {
    static CALL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bfile\s*\(\s*(DOWNLOAD|ARCHIVE_EXTRACT)\s([^)]*)\)").expect("the pattern is valid"));
    static SET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)\bset\s*\(\s*(\w+)\s+("[^"]*"|[^\s")]+)\s*\)"#).expect("the pattern is valid"));
    let sets: Vec<(&str, &str)> =
        cmake.iter().flat_map(|text| SET.captures_iter(text)).filter_map(|set| Some((set.get(1)?.as_str(), set.get(2)?.as_str().trim_matches('"')))).collect();
    let value = |word: &str| {
        // A value can hold another variable, and a wrong file can name itself.
        (0..4).fold(word.to_string(), |text, _| sets.iter().fold(text, |text, (name, value)| text.replace(&format!("${{{name}}}"), value)))
    };
    let calls: Vec<(String, Vec<String>)> =
        cmake.iter().flat_map(|text| CALL.captures_iter(text)).map(|call| (call[1].to_uppercase(), words(&call[2]).iter().map(|word| value(word)).collect())).collect();
    let after = |words: &[String], key: &str| words.iter().skip_while(|word| *word != key).nth(1).cloned();
    let folder_of = |file: &str| {
        let unpacks = calls.iter().filter(|(kind, _)| kind == "ARCHIVE_EXTRACT").find(|(_, words)| after(words, "INPUT").as_deref() == Some(file));
        unpacks.and_then(|(_, words)| after(words, "DESTINATION"))
    };
    let download = |words: &[String]| match words {
        [url, file, ..] => Some(Download { url: url.clone(), file: file.clone(), unpacked: folder_of(file) }),
        _ => None,
    };
    calls.iter().filter(|(kind, _)| kind == "DOWNLOAD").filter_map(|(_, words)| download(words)).filter(Download::can_be_library).collect()
}

/// The arguments of a call. One in quotes can hold spaces.
fn words(arguments: &str) -> Vec<String> {
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""([^"]*)"|[^\s"]+"#).expect("the pattern is valid"));
    WORD.captures_iter(arguments).map(|word| word.get(1).or(word.get(0)).map_or("", |word| word.as_str()).to_string()).collect()
}

impl Download {
    fn ends(&self, wanted: impl Fn(&str) -> bool) -> bool {
        [&self.url, &self.file].iter().any(|text| wanted(text.split('?').next().unwrap_or_default()))
    }

    fn is_code(&self) -> bool {
        self.ends(sources::is_source)
    }

    /// Many projects get a script or data this way. What is hidden behind a variable in the address can be a library.
    fn can_be_library(&self) -> bool {
        self.is_code() || self.ends(|text| ARCHIVES.iter().any(|end| text.ends_with(end))) || self.url.ends_with('}')
    }

    /// The name of the file, without the ending and the version. An archive can have only a version as its name, and
    /// then the repository has the name.
    fn name(&self) -> Option<String> {
        static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(.*?)(?:[-_.]v?\d.*|v?\d+[._]\d.*)?$").expect("the pattern is valid"));
        let stem = |text: &str| {
            let name = text.split('?').next()?.rsplit('/').next()?;
            let name = if self.is_code() { name.rsplit_once('.')?.0 } else { ARCHIVES.iter().find_map(|end| name.strip_suffix(end))? };
            Some(NAME.captures(name)?.get(1)?.as_str().to_string())
        };
        let repository = || origin::of(Some(&self.url), [None, None]).repository?.rsplit('/').next().map(str::to_string);
        [stem(&self.file), stem(&self.url), repository()].into_iter().flatten().find(|name| is_word(name, "_", "._+-"))
    }

    /// The place of `text` on the disk, if it is there. CMake takes a relative path from the build folder.
    fn place(text: &str, build: &Path, project: &Texts) -> Option<PathBuf> {
        let with = |names: &[&str], folder: &Path| names.iter().fold(text.to_string(), |text, name| text.replace(&format!("${{{name}}}"), &folder.to_string_lossy()));
        let places = std::iter::once(with(&OF_BUILD, build)).chain(project.folders.iter().map(|folder| with(&OF_PROJECT, folder)));
        places.filter(|path| !path.contains("${")).map(|path| build.join(path)).find(|path| path.exists())
    }

    fn library(&self, build: &Path, project: &Texts) -> Result<Fetched> {
        let file = Self::place(&self.file, build, project).filter(|file| file.is_file() && self.is_code());
        let unpacked = self.unpacked.as_deref().and_then(|text| Self::place(text, build, project));
        // In the folder of the build or of the project, nothing says which files belong to the library.
        let unpacked = unpacked.filter(|folder| folder.is_dir() && !build.starts_with(folder) && !project.folders.iter().any(|own| own.starts_with(folder)));
        let url = address(&self.url).filter(|url| !url.contains("${"));
        let version = url.as_deref().map(version_of_archive).transpose()?.unwrap_or_else(|| UNKNOWN.into());
        let name = self.name().unwrap_or_else(|| "download".into());
        let library = Fetched { name, version, url, direct: true, ..Fetched::default() };
        Ok(match (file, unpacked) {
            (Some(file), _) => {
                Fetched { source: file.parent().map(Path::to_path_buf).unwrap_or_default(), parts: file.file_name().map(PathBuf::from).into_iter().collect(), ..library }
            }
            (None, Some(folder)) => Fetched { source: folder, ..library },
            (None, None) => {
                let why = format!("the build file downloads {} with file(DOWNLOAD), and CMake does not note where its sources are", servers_only(&self.url));
                Fetched { missing: Some(why), command: Some("use FetchContent_Declare for it in the build file".into()), ..library }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(tree: &Path, cmake: &str) -> Texts {
        Texts { tree: tree.to_path_buf(), folders: [tree.to_path_buf()].into(), cmake: vec![cmake.into()] }
    }

    fn shown(found: &[Fetched]) -> Vec<(String, String, Option<PathBuf>)> {
        found.iter().map(|library| (library.name.clone(), library.version.clone(), library.missing.is_none().then(|| library.source.clone()))).collect()
    }

    /// CMake 4.5 writes `source_dir`. CMake 3.22 does not, and only its scripts name a folder that is not the usual one.
    #[test]
    fn an_external_project_is_missing_until_the_project_is_compiled() {
        let root = scratchcrew_testing::Folder::new("c-external");
        let build = root.0.join("build");
        let cases = [
            ("fmt", "fmt-prefix/src/fmt-stamp", "fmt-prefix/src/fmt", true),
            ("json", "third/src/json-stamp", "third/src/json", false),
            ("eig", "sub/eig-prefix/src/eig-stamp", "here", true),
        ];
        for (name, notes, source, is_noted) in cases {
            let place = if is_noted { format!("source_dir={}\n", build.join(source).display()) } else { String::new() };
            root.file(&format!("build/{notes}/{name}-urlinfo.txt"), &format!("{place}url(s)=https://a.example/{name}-1.2.3.zip\n"));
        }
        root.file("build/old/src/old-stamp/old-urlinfo.txt", "url(s)=https://a.example/old-1.2.3.zip\n");
        root.file("build/old/src/old-stamp/extract-old.cmake", &format!("get_filename_component(directory \"{}\" ABSOLUTE)\n", build.join("there").display()));
        root.file("build/git/src/git-stamp/git-gitinfo.txt", "repository='https://a.example/git-1.2.3'\n");
        root.file("build/git/tmp/git-gitclone.cmake", &format!("  COMMAND ${{CMAKE_COMMAND}} -E rm -rf \"{}\"\n", build.join("cloned").display()));
        let cases = [&cases[..], &[("old", "old/src/old-stamp", "there", false), ("git", "git/src/git-stamp", "cloned", false)]].concat();
        let project = texts(&root.0, "ExternalProject_Add(fmt URL x)");
        let missing = of_build(&build, &project).unwrap();
        assert!(missing.iter().all(|library| library.command.as_deref() == Some("run once in the repository: cmake -S . -B build && cmake --build build")));
        assert_eq!(shown(&missing).iter().filter(|(_, _, source)| source.is_none()).count(), 5);
        for (name, notes, source, _) in &cases {
            root.file(&format!("build/{source}/{name}.h"), "");
            assert_eq!(shown(&of_build(&build, &project).unwrap()).iter().find(|(own, ..)| own == *name).unwrap().2, None, "a download that did not end");
            root.file(&format!("build/{notes}/{name}-patch"), "");
        }
        let mut found = of_build(&build, &project).unwrap();
        found.sort_by_key(|library| library.name.clone());
        assert_eq!(
            shown(&found),
            ["eig", "fmt", "git", "json", "old"].map(|name| (name.into(), "1.2.3".into(), cases.iter().find(|(own, ..)| *own == name).map(|(_, _, source, _)| build.join(source))))
        );
        assert_eq!(found.iter().map(|library| library.direct).collect::<Vec<_>>(), [false, true, false, false, false]);
    }

    #[test]
    fn a_download_of_a_file_is_a_library_only_if_it_can_hold_code() {
        let root = scratchcrew_testing::Folder::new("c-download");
        let build = root.0.join("build");
        root.file("build/include/doctest.h", "");
        root.file("build/_unpacked/json/json.hpp", "");
        root.file("third/one.hpp", "");
        let at = |path: &str| Some(root.0.join(path));
        let cases = [
            ("file(DOWNLOAD https://a.example/v2.4.11/doctest.h ${CMAKE_BINARY_DIR}/include/doctest.h)", vec![("doctest", "2.4.11", at("build/include"))]),
            (
                "set(V 2.4.11)\nset(U \"https://a.example/v${V}/doctest.h\")\nFILE( DOWNLOAD \"${U}\" include/doctest.h SHOW_PROGRESS)",
                vec![("doctest", "2.4.11", at("build/include"))],
            ),
            ("file(DOWNLOAD https://a.example/one.hpp ${CMAKE_CURRENT_SOURCE_DIR}/third/one.hpp)", vec![("one", "*", at("third"))]),
            (
                "file(DOWNLOAD https://a.example/json-3.11.2.zip j.zip)\nfile(ARCHIVE_EXTRACT INPUT j.zip DESTINATION ${CMAKE_BINARY_DIR}/_unpacked/json)",
                vec![("j", "3.11.2", at("build/_unpacked/json"))],
            ),
            ("file(DOWNLOAD https://a.example/libuv-1.48.0.tar.gz x/libuv-1.48.0.tar.gz)\nfile(ARCHIVE_EXTRACT INPUT x/libuv-1.48.0.tar.gz)", vec![("libuv", "1.48.0", None)]),
            ("file(DOWNLOAD https://github.com/fmtlib/fmt/archive/v9.1.0.tar.gz ${CMAKE_BINARY_DIR}/v9.1.0.tar.gz)", vec![("fmt", "9.1.0", None)]),
            ("file(DOWNLOAD ${WHERE} ${CMAKE_BINARY_DIR}/data)", vec![("download", UNKNOWN, None)]),
            // A script, data, and the usual lines that get CPM.
            ("file(DOWNLOAD https://a.example/conan.cmake ${CMAKE_BINARY_DIR}/conan.cmake)\nfile(DOWNLOAD https://a.example/list.json list.json)", vec![]),
            ("file(DOWNLOAD https://github.com/cpm-cmake/CPM.cmake/releases/download/v${CPM_VERSION}/CPM.cmake ${CPM_LOCATION} EXPECTED_HASH SHA256=${H})", vec![]),
        ];
        for (cmake, expected) in cases {
            let found = shown(&of_build(&build, &texts(&root.0, cmake)).unwrap());
            assert_eq!(found.len(), expected.len(), "{cmake}");
            for ((name, version, source), (own, wanted, place)) in found.iter().zip(expected) {
                assert_eq!((name.as_str(), source), (own, &place), "{cmake}");
                assert!(wanted == "*" || version == wanted, "{version}: {cmake}");
            }
            assert_eq!(has_downloads(&[cmake.into()]), !found.is_empty());
        }
        for address in ["https://me:made-up@a.example/x.zip", "https://a.example/made-up/x.zip", "https://a.example/x.zip?token=made-up"] {
            let secret = of_build(&build, &texts(&root.0, &format!("file(DOWNLOAD {address} x.zip)"))).unwrap();
            let shown = format!("{:?}", secret[0].library());
            assert!(!shown.contains("made-up") && shown.contains("https://a.example"), "{shown}");
        }
    }
}
