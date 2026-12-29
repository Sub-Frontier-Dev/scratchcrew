//! The libraries that CMake downloads with FetchContent. This module owns the layout of a build folder of
//! CMake, and it only reads there, except to remove a download that is not current.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

use anyhow::{Context, Result};
use regex::Regex;

use super::external;
use super::fetched::{Fetched, Steps, UNKNOWN};
use super::inputs::Inputs;
use super::versions::{origin_of_checkout, version_in, version_of_archive, version_of_checkout};
use crate::{files, is_word};
use scratchcrew_sandbox::nuget::is_public_site;

/// The folder of FetchContent in a build folder.
pub(super) const DEPS: &str = crate::files::DEPS_OF_CMAKE;
/// The settings of a configured build folder of CMake.
pub(super) const CACHE: &str = "CMakeCache.txt";
/// The endings of the folders of one download: its sources, and the build that older versions of CMake make.
const SOURCE: &str = "-src";
const OLD_BUILD: &str = "-subbuild";

/// The entries of the settings of a build folder, each with its value.
pub(super) fn settings(build: &Path) -> Vec<(String, String)> {
    let text = files::text(&build.join(CACHE)).unwrap_or_default();
    let entry = |line: &str| line.split_once('=').and_then(|(key, value)| Some((key.split_once(':')?.0.to_string(), value.trim().to_string())));
    text.lines().filter(|line| !line.starts_with(['#', '/'])).filter_map(entry).collect()
}

/// The folders in which FetchContent can put its downloads. A project can set the folder for itself, and the
/// settings then still name the usual one. The folder of a library that CMake configured shows it.
fn bases(build: &Path, settings: &[(String, String)]) -> BTreeSet<PathBuf> {
    let base = settings.iter().filter(|(key, _)| key == "FETCHCONTENT_BASE_DIR").map(|(_, value)| PathBuf::from(value));
    let sources = settings.iter().filter(|(key, value)| key.ends_with("_SOURCE_DIR") && value.ends_with(SOURCE));
    let found = base.chain(sources.filter_map(|(_, value)| Path::new(value).parent()).map(Path::to_path_buf));
    found.filter(|folder| folder.is_absolute()).chain([build.join(DEPS)]).collect()
}

/// The notes of CMake about one download.
pub(super) struct Notes {
    pub(super) name: String,
    /// The folder of the notes, which CMake reads to know that the download is done.
    pub(super) folder: PathBuf,
}

impl Notes {
    /// All notes of a build folder. CMake 3.30 and newer writes them there. An older one, or a project
    /// that asks for the old way, makes each download in a build of its own beside the sources.
    fn all(build: &Path, bases: &BTreeSet<PathBuf>) -> Vec<Notes> {
        let new = files::entries(&build.join("CMakeFiles/fc-stamp"), |_| true).into_iter().map(|folder| Notes { name: files::name(&folder), folder });
        let old = bases.iter().flat_map(|base| files::entries(base, |name| name.ends_with(OLD_BUILD)));
        new.chain(old.map(|folder| Notes { name: files::name(&folder).trim_end_matches(OLD_BUILD).to_string(), folder })).collect()
    }

    /// The notes of each `ExternalProject_Add` of the project. Their folder can be anywhere in the build folder.
    pub(super) fn external(build: &Path) -> Vec<Notes> {
        const INFO: [&str; 2] = ["-gitinfo.txt", "-urlinfo.txt"];
        let found = files::find(build, &[DEPS, "CMakeFiles"], usize::MAX, &|name| INFO.iter().any(|end| name.ends_with(end))).unwrap_or_default();
        let notes = |file: PathBuf| {
            let name = files::name(&file);
            Some(Notes { name: INFO.iter().find_map(|end| name.strip_suffix(end))?.to_string(), folder: file.parent()?.to_path_buf() })
        };
        let mut all: Vec<Notes> = found.into_iter().filter_map(notes).collect();
        // A change from a checkout to an archive leaves both files.
        all.dedup_by(|one, other| one.folder == other.folder);
        all
    }

    /// The public address of the download.
    pub(super) fn address(&self) -> Option<String> {
        self.source()
            .and_then(|source| self.from(&source))
            .as_deref()
            .and_then(address)
            .or_else(|| ["-gitinfo.txt", "-urlinfo.txt"].iter().zip(["repository", "url(s)"]).find_map(|(ending, key)| address(&self.value(ending, key)?)))
    }

    fn file(&self, ending: &str) -> Option<PathBuf> {
        let own_build = self.folder.join(format!("{name}-populate-prefix/src/{name}-populate-stamp", name = self.name));
        [&self.folder, &own_build].into_iter().find_map(|folder| files::entries(folder, |file| file.ends_with(ending)).into_iter().next())
    }

    fn text(&self, ending: &str) -> Option<String> {
        files::text(&self.file(ending)?).ok()
    }

    fn value(&self, ending: &str, key: &str) -> Option<String> {
        self.text(ending)?.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix('=').map(|value| value.trim().to_string()))
    }

    /// The folder that the sources go to. After a change from a checkout to an archive, the file of the
    /// checkout stays, and both name the same folder.
    pub(super) fn source(&self) -> Option<PathBuf> {
        ["-gitinfo.txt", "-urlinfo.txt"].iter().find_map(|ending| self.value(ending, "source_dir")).map(PathBuf::from)
    }

    /// Where the download comes from, as the project wrote it.
    fn from(&self, source: &Path) -> Option<String> {
        if source.join(".git").exists() { self.value("-gitinfo.txt", "repository") } else { self.value("-urlinfo.txt", "url(s)") }
    }

    /// The empty file that CMake leaves when it ended the step of the patch, which also a download without a patch
    /// has. Without it, the sources are not complete.
    pub(super) fn patched(&self) -> Option<PathBuf> {
        ["-patch", "patch.stamp"].iter().find_map(|ending| self.file(ending))
    }

    /// When the steps of the download ended. Each command that the project gave for the download can change the
    /// sources, also if it did nothing this time.
    fn steps(&self) -> Steps {
        let ended = |file: Option<PathBuf>| file.and_then(|file| file.metadata().ok()?.modified().ok());
        let downloaded = ended(["-download", "download.stamp"].iter().find_map(|ending| self.file(ending)));
        let has_command = self.patch().is_some_and(|command| !command.is_empty());
        Steps { downloaded: if has_command { Some(SystemTime::UNIX_EPOCH) } else { downloaded }, patched: ended(self.patched()) }
    }

    /// The archive on this computer that the download comes from, if it has no address on the web.
    fn archive(&self) -> Option<PathBuf> {
        let from = self.value("-urlinfo.txt", "url(s)").filter(|from| address(from).is_none())?;
        from.split(';').map(|url| url.trim_matches('\'')).map(|url| PathBuf::from(url.strip_prefix("file://").unwrap_or(url))).find(|path| path.is_file())
    }

    /// The command that changes the sources after the download. None if CMake wrote nothing about it.
    fn patch(&self) -> Option<String> {
        self.value("-patch-info.txt", "command")
    }

    /// The files of the project that the download is made from.
    fn inputs(&self, tree: &Path) -> Inputs {
        let commands = ["-urlinfo.txt", "-patch-info.txt"].map(|ending| self.text(ending).unwrap_or_default());
        // A project can keep its downloads in a folder of its own. They are made, and they make nothing.
        let named = |archive| Inputs::named_in(tree, &commands).with_archive(tree, archive);
        let Some(source) = self.source() else { return named(self.archive()) };
        let made = |path: &Path| {
            source.starts_with(path) || path.starts_with(&self.folder) || path.starts_with(&source) || path.starts_with(source.with_file_name(format!("{}{OLD_BUILD}", self.name)))
        };
        named(self.archive()).without(tree, made)
    }

    /// The inputs with the state that they had for the download. An input that changed after the step of the patch
    /// gives sources that are not those of now.
    fn inputs_of_download(&self, tree: &Path) -> Inputs {
        self.since_download(self.inputs(tree), tree)
    }

    /// The inputs of a download whose commands run in the compile of the project, which scratchcrew never starts.
    pub(super) fn inputs_of_compile(&self, tree: &Path) -> Inputs {
        self.since_download(self.inputs(tree).with_folders_of_scripts(tree), tree)
    }

    fn since_download(&self, inputs: Inputs, tree: &Path) -> Inputs {
        if self.steps().patched.is_some_and(|ended| inputs.last_change(tree) > Some(ended)) { inputs.of_before() } else { inputs }
    }
}

/// The public address in a value of CMake. Several addresses of one archive stand in a list.
pub(super) fn address(value: &str) -> Option<String> {
    value.split(';').map(|url| url.trim_matches('\'')).find(|url| url.starts_with("https://") || url.starts_with("http://")).map(String::from)
}

/// Remove the downloads in `build` that CMake would keep though they are not current: one that no build file
/// names, as CMake keeps the old sources of an archive in the project, and one that the project changed. CMake does
/// not see that a patch changed, and it cannot patch the same sources twice. While the web is closed, only
/// `changed` goes.
pub(super) fn forget(build: &Path, closed: bool, changed: &[String]) -> Result<()> {
    for notes in Notes::all(build, &BTreeSet::from([build.join(DEPS)])) {
        let source = notes.source().unwrap_or_else(|| build.join(DEPS).join(format!("{}{SOURCE}", notes.name)));
        let is_unnamed = version_of_checkout(&source).is_none() && notes.from(&source).as_deref().and_then(address).is_none();
        let own = || Fetched { source: source.clone(), ..Fetched::default() };
        let is_changed = || notes.steps().downloaded.is_some_and(|time| own().is_changed_since(time).unwrap_or(true));
        let is_patched = notes.patch().is_none_or(|command| !command.is_empty()) || is_changed();
        // The folder of a work tree has the packages of CPM beside the build.
        if build.parent().is_some_and(|own| source.starts_with(own)) && (changed.contains(&notes.name) || !closed && (is_unnamed || is_patched)) {
            for path in [&notes.folder, &source].into_iter().filter(|path| path.is_dir() && !path.is_symlink()) {
                scratchcrew_base::shared_files::remove_tree(path).with_context(|| format!("cannot remove {}", path.display()))?;
            }
        }
    }
    Ok(())
}

/// Remove what `file(DOWNLOAD)` left in `build` under the same rule as [`forget`]. CMake notes nothing about it, so
/// all goes that is no download with notes and no note of CMake itself.
pub(super) fn forget_files(build: &Path, closed: bool, changed: &[String]) -> Result<()> {
    let notes = Notes::all(build, &BTreeSet::from([build.join(DEPS)]));
    if closed && changed.iter().all(|name| notes.iter().any(|notes| notes.name == *name)) {
        return Ok(());
    }
    let sources: Vec<PathBuf> = notes.iter().filter_map(Notes::source).collect();
    let is_kept = |path: &PathBuf| sources.iter().any(|source| source.starts_with(path));
    files::entries(build, |name| name != DEPS && name != "CMakeFiles").iter().filter(|path| !is_kept(path)).try_for_each(|path| super::build::remove(path))
}

/// The files of the project that the downloads in `build` are made from, also after a build that failed.
pub(super) fn inputs(build: &Path, tree: &Path) -> Vec<Inputs> {
    Notes::all(build, &BTreeSet::from([build.join(DEPS)])).iter().map(|notes| notes.inputs(tree)).collect()
}

/// A library that the last run of CMake used.
struct Used {
    name: String,
    source: PathBuf,
    /// The version that CPM gives it.
    version: Option<String>,
    /// The person who builds gave the folder, so the build files do not name its content.
    is_given: bool,
}

/// The libraries that the last run of CMake used, from its settings. The folder of an earlier run stays beside
/// the others. A download can lie outside the build folder, such as in a cache of CPM or in a folder that
/// `FETCHCONTENT_BASE_DIR` names.
fn used(settings: &[(String, String)], bases: &BTreeSet<PathBuf>, notes: &[Notes]) -> Vec<Used> {
    let mut found: Vec<Used> = Vec::new();
    let named = |key: &str| settings.iter().find(|(own, _)| own == key).map(|(_, value)| value.as_str()).filter(|value| !value.is_empty());
    for name in named("CPM_PACKAGES").unwrap_or_default().split(';') {
        if let Some(source) = named(&format!("CPM_PACKAGE_{name}_SOURCE_DIR")) {
            let version = named(&format!("CPM_PACKAGE_{name}_VERSION")).filter(|version| *version != "0").map(String::from);
            found.push(Used { name: name.into(), source: source.into(), version, is_given: false });
        }
    }
    for (key, value) in settings {
        let Some(name) = key.strip_prefix("FETCHCONTENT_SOURCE_DIR_").map(str::to_lowercase) else { continue };
        let given = Some(PathBuf::from(value)).filter(|folder| folder.is_absolute());
        let noted = || notes.iter().filter(|notes| notes.name == name).find_map(Notes::source);
        let usual = || bases.iter().map(|base| base.join(format!("{name}{SOURCE}"))).find(|folder| folder.is_dir());
        let is_given = given.is_some();
        let Some(source) = given.or_else(noted).or_else(usual) else { continue };
        match found.iter_mut().find(|other| other.name.eq_ignore_ascii_case(&name)) {
            Some(known) if is_given => (known.source, known.is_given) = (source, true),
            Some(_) => {}
            None => found.push(Used { name, source, version: None, is_given }),
        }
    }
    // CMake makes the folder before the download.
    found.retain(|library| is_word(&library.name, "_", "._+-") && !files::entries(&library.source, |_| true).is_empty());
    found.sort_by_key(|library| library.name.to_lowercase());
    found
}

/// The build files of CMake in a project.
pub(super) struct Texts {
    pub(super) tree: PathBuf,
    /// The folders that hold one.
    pub(super) folders: BTreeSet<PathBuf>,
    pub(super) cmake: Vec<String>,
}

/// The libraries that CMake downloaded for the build folder `build` of a project, whose build files name the
/// direct ones.
pub(super) fn of_cmake(build: &Path, project: &Texts) -> Result<Vec<Fetched>> {
    let Texts { tree, folders, cmake } = project;
    let settings = settings(build);
    let bases = bases(build, &settings);
    let notes = Notes::all(build, &bases);
    let declared = declared(cmake);
    let mut found = Vec::new();
    for Used { name, source, version, is_given } in used(&settings, &bases, &notes) {
        let notes = notes.iter().find(|notes| notes.name.eq_ignore_ascii_case(&name));
        if notes.is_some_and(|notes| !is_given && notes.patched().is_none()) {
            continue;
        }
        // A download that CPM has in its cache leaves no notes in this build folder.
        let call = declared.iter().find(|call| names(call, &name));
        let of_call = || call.and_then(|call| call.split(|c: char| c.is_whitespace() || c == '"').find_map(address)).filter(|url| !url.contains("${"));
        let url = notes.and_then(|notes| notes.from(&source)).as_deref().and_then(address).or_else(|| origin_of_checkout(&source)).or_else(of_call);
        let version = match (version_of_checkout(&source), &url) {
            (Some(version), _) => version,
            (None, Some(url)) => version_of_archive(url)?,
            (None, None) => version.unwrap_or_else(|| UNKNOWN.into()),
        };
        // The name of a branch is in no version: a checkout of it has the start of its commit.
        let is_pinned = version_in(&version).is_some() || cmake.iter().any(|text| text.contains(&version));
        let is_patched = match notes {
            Some(notes) => notes.patch().is_none_or(|command| !command.is_empty()),
            None => call.is_none_or(|call| call.contains("PATCH")),
        };
        let is_fixed = is_pinned && url.as_deref().is_some_and(is_public_site) && !is_patched && !is_given;
        let inputs = match (notes, call) {
            (Some(notes), _) => notes.inputs_of_download(tree),
            (None, Some(call)) => Inputs::named_by(tree, folders, call),
            (None, None) => Inputs::default(),
        };
        found.push(Fetched {
            direct: cmake.iter().any(|text| names(text, &name)),
            name,
            version,
            url,
            source,
            is_fixed,
            is_of_inputs: !is_given && notes.is_some_and(|notes| notes.archive().is_some()),
            is_stale: !inputs.is_current(tree),
            steps: notes.map(Notes::steps).unwrap_or_default(),
            inputs,
            ..Fetched::default()
        });
    }
    // The notes beside FetchContent, as a package in a cache of CPM can use the same call for itself.
    found.extend(external::of_build(build, project)?);
    Ok(found)
}

/// The line of CMake after the last build file. All downloads are there then.
pub(super) const CONFIGURED: &str = "Configuring done";

/// Lets each `find_package` of the project succeed, so that a package that is not built does not stop CMake
/// before the downloads. A project that then uses the package fails after them. The system can have a package
/// of the same name, and that is not the one that the project uses.
///
/// CMake 3.24 and newer have a call for this. An older one keeps a command that a macro replaces under its name
/// with a `_` in front, and only once, so the file must count only once.
const WITHOUT_PACKAGES: &str = r#"get_property(scratchcrew_is_here GLOBAL PROPERTY scratchcrew_is_here)
if(scratchcrew_is_here)
  return()
endif()
set_property(GLOBAL PROPERTY scratchcrew_is_here TRUE)
macro(scratchcrew_look name)
  string(TOLOWER "${name}" scratchcrew_name)
  list(FIND scratchcrew_unbuilt "${scratchcrew_name}" scratchcrew_at)
  if(scratchcrew_at EQUAL -1)
    string(REPLACE "REQUIRED" "" scratchcrew_arguments "${ARGN}")
    if(CMAKE_VERSION VERSION_LESS 3.24)
      _find_package(${name} ${scratchcrew_arguments} QUIET)
    else()
      find_package(${name} ${scratchcrew_arguments} QUIET BYPASS_PROVIDER)
    endif()
  endif()
  set(${name}_FOUND TRUE)
endmacro()
if(CMAKE_VERSION VERSION_LESS 3.24)
  macro(find_package name)
    scratchcrew_look(${name} ${ARGN})
  endmacro()
else()
  macro(scratchcrew_find_package method name)
    scratchcrew_look(${name} ${ARGN})
  endmacro()
  cmake_language(SET_DEPENDENCY_PROVIDER scratchcrew_find_package SUPPORTED_METHODS FIND_PACKAGE)
endif()
"#;

/// The arguments for a project whose `packages` are not built, for a new and an older CMake. `own` gets the file
/// that they name.
pub(super) fn without_packages(own: &Path, packages: &[Fetched]) -> Result<[String; 2]> {
    let file = own.join("without-packages.cmake");
    let names: Vec<String> = packages.iter().map(|package| package.name.to_lowercase()).filter(|name| is_word(name, "_", "._+-")).collect();
    std::fs::write(&file, format!("set(scratchcrew_unbuilt {})\n{WITHOUT_PACKAGES}", names.join(" "))).with_context(|| format!("cannot write {}", file.display()))?;
    Ok(["CMAKE_PROJECT_TOP_LEVEL_INCLUDES", "CMAKE_PROJECT_INCLUDE"].map(|name| format!("-D{name}={}", file.display())))
}

/// The text of a build file without its comments. A `#` in a text in quotes or in brackets starts none.
pub(super) fn without_comments(text: &str) -> String {
    // `[[`, `[=[` and so on, with the end that fits.
    let bracket = |text: &str| {
        let inside = text.strip_prefix('[')?;
        let marks = inside.len() - inside.trim_start_matches('=').len();
        inside.trim_start_matches('=').starts_with('[').then(|| format!("]{}]", "=".repeat(marks)))
    };
    let length = |text: &str, end: &str| text.find(end).map_or(text.len(), |at| at + end.len());
    let (mut kept, mut rest) = (String::with_capacity(text.len()), text);
    while let Some(first) = rest.chars().next() {
        let taken = match first {
            '#' => {
                let comment = rest.get(1..).unwrap_or_default();
                // The end of the line stays, as it separates two words.
                let long = bracket(comment).map_or_else(|| comment.find('\n').unwrap_or(comment.len()), |end| length(comment, &end));
                rest = comment.get(long..).unwrap_or_default();
                continue;
            }
            '"' => {
                let mut is_escaped = false;
                let end = rest.char_indices().skip(1).find(|(_, c)| {
                    let is_end = *c == '"' && !is_escaped;
                    is_escaped = *c == '\\' && !is_escaped;
                    is_end
                });
                end.map_or(rest.len(), |(at, _)| at + 1)
            }
            '[' => bracket(rest).map_or(1, |end| length(rest, &end)),
            '\\' => 1 + rest.chars().nth(1).map_or(0, char::len_utf8),
            other => other.len_utf8(),
        };
        let (own, after) = rest.split_at(taken);
        kept.push_str(own);
        rest = after;
    }
    kept
}

/// The calls in build files of CMake that download a library, each with its arguments.
pub(super) fn declared(cmake: &[String]) -> Vec<String> {
    static CALL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\b(?:FetchContent_Declare|CPMAddPackage|CPMFindPackage|ExternalProject_Add)\s*\(([^)]*)\)").expect("the pattern is valid"));
    cmake.iter().flat_map(|text| CALL.captures_iter(text).map(|call| call[1].to_string())).collect()
}

/// The calls that change the sources of a library after the download.
pub(super) fn patched(cmake: &[String]) -> Vec<String> {
    declared(cmake).into_iter().filter(|call| call.contains("PATCH")).collect()
}

/// True if a build file has `name` as a word, in small or capital letters.
pub(super) fn names(text: &str, name: &str) -> bool {
    text.split(|c: char| !(c.is_alphanumeric() || "._+-".contains(c))).map(|word| word.trim_end_matches(".git")).any(|word| word.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(tree: &Path, cmake: &[String]) -> Texts {
        Texts { tree: tree.to_path_buf(), folders: BTreeSet::from([tree.to_path_buf()]), cmake: cmake.to_vec() }
    }

    const COMMIT: &str = "0c9fce2ffefecfdce794e1859584e25877b7b592";

    #[test]
    fn a_comment_ends_at_its_line_or_at_its_bracket() {
        for (text, wanted) in [
            ("a # b\nc", "a \nc"),
            ("a(\"#b\") #c", "a(\"#b\") "),
            ("a(\"\\\"#b\")#c", "a(\"\\\"#b\")"),
            ("#[[ b\n]] c", " c"),
            ("#[=[ b ]] \n]=] c", " c"),
            ("a([[#b]]) # ä", "a([[#b]]) "),
            ("a([=[ ]] #b]=])#[c\nd", "a([=[ ]] #b]=])\nd"),
            ("a\\#b \"open # b", "a\\#b \"open # b"),
            ("#[[ open", ""),
            ("list(GET x[1] y)", "list(GET x[1] y)"),
        ] {
            assert_eq!(without_comments(text), wanted, "{text}");
        }
    }

    #[test]
    fn both_layouts_of_fetch_content_name_the_address() {
        let root = scratchcrew_testing::Folder::new("c-deps");
        root.file("_deps/fmt-src/include/fmt/core.h", "");
        root.file("_deps/fmt-src/.git/HEAD", COMMIT);
        root.file("CMakeFiles/fc-stamp/fmt/fmt-gitinfo.txt", "method=git\nrepository=https://github.com/fmtlib/fmt.git\n");
        root.file("CMakeFiles/fc-stamp/fmt/patch.stamp", "");
        root.file("_deps/json-src/json.hpp", "");
        root.file("_deps/json-subbuild/json-populate-prefix/src/json-populate-stamp/json-populate-patch", "");
        root.file(
            "_deps/json-subbuild/json-populate-prefix/src/json-populate-stamp/json-populate-urlinfo.txt",
            "url(s)='https://github.com/nlohmann/json/releases/download/v3.11.3/json.tar.xz;https://mirror.example/x'\n",
        );
        root.file("_deps/json-subbuild/json-populate-prefix/src/json-populate-stamp/json-populate-gitinfo.txt", "repository=https://github.com/old/json.git\n");
        root.file("_deps/fmt-build/x.h", "");
        root.file("_deps/old-src/old.hpp", "");
        root.file(CACHE, "CMAKE_CXX_COMPILER:FILEPATH=/usr/bin/c++\nFETCHCONTENT_SOURCE_DIR_FMT:PATH=\nFETCHCONTENT_SOURCE_DIR_JSON:PATH=\nFETCHCONTENT_SOURCE_DIR_LATER:PATH=\n");
        std::fs::create_dir_all(root.0.join("_deps/later-src")).unwrap();
        let found = of_cmake(&root.0, &texts(&root.0, &["FetchContent_Declare(FMT GIT_TAG x)\nset(my-json 1)".into()])).unwrap();
        let shown: Vec<_> = found.iter().map(|f| (f.library().name, f.version.as_str(), f.direct)).collect();
        assert_eq!(shown, [("fmtlib/fmt".into(), "0c9fce2ffefe", true), ("nlohmann/json".into(), "3.11.3", false)]);
        assert!(found[1].library().matches("json") && found[0].library().names == ["fmt"]);
        assert!(of_cmake(&root.0.join("gone"), &texts(&root.0, &[])).unwrap().is_empty());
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
            root.file(&format!("{at}/CMakeFiles/fc-stamp/fmt/fmt-patch"), "");
            let kind = if head.is_empty() { "url" } else { "git" };
            root.file(&format!("{at}/CMakeFiles/fc-stamp/fmt/fmt-{kind}info.txt"), address);
            if !head.is_empty() {
                root.file(&format!("{at}/_deps/fmt-src/.git/HEAD"), head);
            }
            if let Some(patch) = patch {
                root.file(&format!("{at}/CMakeFiles/fc-stamp/fmt/fmt-patch-info.txt"), patch);
            }
            let found = of_cmake(&root.0.join(at.to_string()), &texts(&root.0, &[format!("FetchContent_Declare(fmt {cmake})")])).unwrap();
            assert_eq!(found[0].library().of_tree, !is_fixed, "{address} {patch:?} {cmake}");
        }
    }

    /// Each way to set the folder of a download, as CMake 4 and CPM 0.43 write it.
    #[test]
    fn a_download_outside_the_build_folder_is_found() {
        let root = scratchcrew_testing::Folder::new("c-outside");
        let at = root.0.display().to_string();
        let (git, zip) = ("https://github.com/a/fmt.git", "https://github.com/a/fmt/archive/9.1.0.zip");
        let of_git = |source: &str| format!("method=git\nsource_dir={at}/{source}\nrepository={git}\n");
        let of_zip = |source: &str| format!("method=url\nsource_dir={at}/{source}\nurl(s)={zip}\n");
        let new = "build/CMakeFiles/fc-stamp/fmt";
        let old = "fmt-subbuild/fmt-populate-prefix/src/fmt-populate-stamp";
        let cache = |base: &str, more: &str| format!("FETCHCONTENT_BASE_DIR:PATH={at}/{base}\n{more}\n");
        let used = "FETCHCONTENT_SOURCE_DIR_FMT:PATH=";
        let cpm = format!("CPM_PACKAGES:INTERNAL=other;fmt\nCPM_PACKAGE_fmt_SOURCE_DIR:INTERNAL={at}/cpm/fmt/2622\nCPM_PACKAGE_fmt_VERSION:INTERNAL=9.1.0");
        let cases = [
            ("the setting", "deps/fmt-src", cache("deps", used), vec![(format!("{new}/fmt-gitinfo.txt"), of_git("deps/fmt-src"))], ""),
            ("the setting and the old way", "deps/fmt-src", cache("deps", used), vec![(format!("deps/{old}/fmt-populate-urlinfo.txt"), of_zip("deps/fmt-src"))], ""),
            (
                "a variable of the project, which the settings do not have",
                "third/fmt-src",
                cache("build/_deps", used),
                vec![(format!("{new}/fmt-urlinfo.txt"), of_zip("third/fmt-src"))],
                "",
            ),
            (
                "such a variable and the old way",
                "third/fmt-src",
                cache("build/_deps", &format!("{used}\nFMT_SOURCE_DIR:STATIC={at}/third/fmt-src")),
                vec![(format!("third/{old}/fmt-populate-urlinfo.txt"), of_zip("third/fmt-src"))],
                "",
            ),
            ("a folder for one library", "own", cache("build/_deps", used), vec![(format!("{new}/fmt-urlinfo.txt"), of_zip("own"))], ""),
            (
                "the first run with a cache of CPM",
                "cpm/fmt/2622",
                cache("build/_deps", &format!("{used}\n{cpm}")),
                vec![(format!("{new}/fmt-urlinfo.txt"), of_zip("cpm/fmt/2622"))],
                "",
            ),
            ("a later run with a cache of CPM", "cpm/fmt/2622", cache("build/_deps", &cpm), vec![], "CPMAddPackage(NAME fmt URL https://github.com/a/fmt/archive/9.1.0.zip)"),
        ];
        for (why, source, cache, notes, cmake) in cases {
            for folder in ["build", "deps", "third", "own", "cpm"] {
                scratchcrew_base::shared_files::remove_tree(&root.0.join(folder)).unwrap_or_default();
            }
            root.file("build/CMakeCache.txt", &cache);
            root.file(&format!("{source}/fmt.h"), "");
            for (path, text) in &notes {
                root.file(path, text);
                root.file(&path.replace("gitinfo.txt", "patch").replace("urlinfo.txt", "patch"), "");
            }
            if notes.iter().any(|(path, _)| path.contains("gitinfo")) {
                root.file(&format!("{source}/.git/HEAD"), COMMIT);
            }
            let found = of_cmake(&root.0.join("build"), &texts(&root.0, &[cmake.into()])).unwrap();
            let shown: Vec<_> = found.iter().map(|f| (f.name.as_str(), f.source.strip_prefix(&root.0).unwrap().to_str().unwrap(), f.library().name)).collect();
            assert_eq!(shown, [("fmt", source, "a/fmt".to_string())], "{why}");
        }
    }

    #[test]
    fn a_patched_or_a_given_folder_has_content_that_no_build_file_fixes() {
        let root = scratchcrew_testing::Folder::new("c-given");
        let at = root.0.display().to_string();
        root.file("fixes/a.patch", "");
        root.file("cpm/fmt/2622/fmt.h", "");
        root.file("build/CMakeCache.txt", &format!("CPM_PACKAGES:INTERNAL=fmt\nCPM_PACKAGE_fmt_SOURCE_DIR:INTERNAL={at}/cpm/fmt/2622\nCPM_PACKAGE_fmt_VERSION:INTERNAL=9.1.0\n"));
        let call = "CPMAddPackage(NAME fmt URL https://github.com/a/fmt/archive/9.1.0.zip PATCH_COMMAND patch -i ${CMAKE_SOURCE_DIR}/fixes/a.patch)".to_string();
        let found = of_cmake(&root.0.join("build"), &texts(&root.0, &[call])).unwrap();
        assert_eq!(
            (found[0].is_fixed, found[0].inputs.paths.iter().collect::<Vec<_>>()),
            (false, vec![&PathBuf::from("fixes/a.patch")]),
            "a patch of a library in the cache of CPM"
        );
        root.file("mine/fmt.h", "");
        root.file("build/CMakeCache.txt", &format!("FETCHCONTENT_SOURCE_DIR_FMT:PATH={at}/mine\n"));
        let found = of_cmake(&root.0.join("build"), &texts(&root.0, &[])).unwrap();
        assert!(found[0].source.ends_with("mine") && !found[0].is_fixed, "a folder that the person who builds gave");
    }

    #[test]
    fn a_download_that_cmake_would_wrongly_keep_goes() {
        let root = scratchcrew_testing::Folder::new("c-forget");
        let build = root.0.join("build");
        let at = build.display().to_string();
        for (name, url, patch) in [("plain", "https://a.example/x.zip", ""), ("local", "/p/x.zip", ""), ("patched", "https://a.example/y.zip", "patch;-i;a.diff")] {
            root.file(&format!("build/_deps/{name}-src/a.h"), "");
            root.file(&format!("build/CMakeFiles/fc-stamp/{name}/{name}-urlinfo.txt"), &format!("source_dir={at}/_deps/{name}-src\nurl(s)={url}\n"));
            root.file(&format!("build/CMakeFiles/fc-stamp/{name}/{name}-patch-info.txt"), &format!("command={patch}\n"));
        }
        // CPM has its packages beside the build.
        root.file("cpm/cached/1/a.h", "");
        root.file("build/_deps/cached-subbuild/cached-populate-prefix/src/cached-populate-stamp/cached-gitinfo.txt", &format!("source_dir={}/cpm/cached/1\n", root.0.display()));
        root.file("build/_deps/cached-subbuild/cached-populate-prefix/src/cached-populate-stamp/cached-patch-info.txt", "command=patch\n");
        let left = || files::entries(&build.join("_deps"), |_| true).iter().map(|path| files::name(path)).collect::<Vec<_>>();
        forget(&build, true, &[]).unwrap();
        assert_eq!(left(), ["cached-subbuild", "local-src", "patched-src", "plain-src"], "a closed web brings nothing back");
        assert!(root.0.join("cpm/cached/1").exists());
        forget(&build, true, &["patched".into(), "cached".into()]).unwrap();
        assert!(!root.0.join("cpm/cached/1").exists());
        assert_eq!(left(), ["local-src", "plain-src"], "old sources are worse than none");
        root.file("build/_deps/patched-src/a.h", "");
        root.file("build/CMakeFiles/fc-stamp/patched/patched-patch-info.txt", "command=patch\n");
        forget(&build, false, &[]).unwrap();
        assert_eq!(left(), ["plain-src"]);
        assert_eq!(files::entries(&build.join("CMakeFiles/fc-stamp"), |_| true).len(), 1, "with its notes, so that CMake makes it again");
    }
}
