//! The calls of the providers, which know one language each. Those of the crate `scratchcrew-providers` come with
//! `scratchcrew`, and a person can add programs. The index knows no language itself, and it starts
//! both kinds in the same way. The format is described in `docs/providers.md`.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use scratchcrew_base::paths::hash;
use scratchcrew_sandbox::sandbox::absolute;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::build_files::{DEPTH, SKIP};
use super::build_folder::BuildMark;
use super::source::without_logins;
use super::written_names::fold;

/// See `Library::other_build`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OtherBuild {
    /// The version that the build files of this work tree name, if they name one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub named: Option<String>,
    /// The work tree has this version itself, in an installation or a lock file that is older than its build files.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_own: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    /// The provider that reported it.
    #[serde(skip)]
    pub provider: Option<Program>,
    /// It came from `provider resolve`, not from the list of the build.
    #[serde(skip)]
    pub from_registry: bool,
    /// Short name of the language or package system, such as "rust" or "nuget".
    pub ecosystem: String,
    pub name: String,
    pub version: String,
    /// The project names it itself.
    pub direct: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub standard: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<PathBuf>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<PathBuf>,
    /// Only files whose names end like this. Empty means every text file.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    /// Files whose name does not say their language, by the name that the graph program has for it, such as
    /// `cpp`. Each is a path below `source`, or below the folder of `fetch`. They count besides `include`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub languages: BTreeMap<String, Vec<PathBuf>>,
    /// The provider can make the sources: `provider fetch KEY FOLDER`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fetch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing: Option<String>,
    /// The package is on this computer and has no code of its own, such as one that only names other
    /// packages. The project then uses the code of those: see `super::brought`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub without_code: bool,
    /// The names of the other libraries whose names it gives out as its own. None if the provider does not know: then
    /// the index looks whether the library has code. See `super::brought`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub passes_on: Option<Vec<String>>,
    /// What brings the sources, which needs the web, such as a command of the build tool. The index
    /// names it after `missing` only while the way to the web is not closed (`reach::for_child`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub signatures: bool,
    /// Nothing names this version before the build runs, and the build can take another one.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub guessed: bool,
    /// Another work tree with the same build files can have other content for this library, because
    /// nothing in the build files names the content.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub of_tree: bool,
    /// The files of the project or of its build tool name the public registry of the language as its
    /// source. Without it, nobody else may learn the name: see `Indexer::is_public`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub public: bool,
    /// Files and folders of the work tree that this library is made from and that are no build files, such as
    /// a patch. Each is a path below the work tree. A change of one makes the list anew.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<PathBuf>,
    /// The version is that of other build files or patches: of a build of another work tree, or of an older build or
    /// installation in this one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other_build: Option<OtherBuild>,
    /// Files and folders of the work tree that decide the list and that no pattern of a build file names, such as
    /// a file with versions that a build file names. Each is a path below the work tree, also of one that is not
    /// there yet. Any entry can hold them, also one without a name, which is not a library. Another work tree
    /// takes over the list only if they have the same content there.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reads: Vec<PathBuf>,
    /// Other names that mean this library, such as the import names of a package.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<String>,
    /// Libraries that a build can add by name, such as those of a platform. An entry
    /// with this list is not a library itself.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub manages: Vec<String>,
    /// Names of libraries of the project that the list lacks, such as those that only the build tool knows. The
    /// field `public` of the entry holds for them too. Any entry can hold them, also one without a name of its
    /// own, which is not a library. A name in a build file needs no entry: see `index::names`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unlisted: Vec<String>,
    /// The line that imports a name of this library, with the marks of docs/providers.md.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub import: Option<String>,
    /// Folders at the start of a file path that are not part of the import path.
    pub import_skip: usize,
    /// Import lines, each with the files whose names it brings, for files whose path does not say it. Each file is
    /// a path below `source`, or below the folder of `fetch`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub imports: BTreeMap<String, Vec<PathBuf>>,
    /// Import lines, each with the names that it brings, for names that several files define. They count before
    /// `imports`. A name has a dot behind each namespace.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub imports_of_names: BTreeMap<String, Vec<String>>,
    /// In the answer of `related`: the library that uses this one, or the direct one that it sits next to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub near: Option<String>,
}

/// The number of the rules by which the providers of `scratchcrew` list and name libraries. No work tree takes over a
/// list with another number, which can lend the code of one work tree to all others, and the first start builds
/// the list of the checkout again. The number is a checksum of the lists that the providers give for the projects
/// of the test `provider_rules`, so it changes with these lists and with nothing else.
pub(super) static RULES: LazyLock<u64> = LazyLock::new(|| hash(include_bytes!("../../../providers/lists.jsonl")));

/// A version without the mark of its content. A provider adds the mark after a `#` if the version alone does
/// not say which content it has.
pub fn without_mark(version: &str) -> &str {
    version.split_once('#').map_or(version, |(version, _)| version)
}

impl Library {
    /// False for an entry that only holds facts about the project: what its platforms manage, or the names that
    /// the list lacks.
    pub fn is_library(&self) -> bool {
        self.manages.is_empty() && !self.name.is_empty()
    }

    /// Name of the graph project. The same library version has the same name in every
    /// repository, so it is indexed once.
    pub fn project(&self) -> String {
        let name = if self.standard && self.name == "std" { "std" } else { &self.name };
        super::project_name(&format!("{}{}-{name}-{}", super::cache::Copy::Library.prefix(), self.ecosystem, self.version))
    }

    pub fn matches(&self, wanted: &str) -> bool {
        let wanted = wanted.trim();
        // Java names come as "group:artifact" or "group:artifact:version" too.
        let dotted = (self.ecosystem == "maven" && wanted.contains(':')).then(|| wanted.strip_suffix(&format!(":{}", self.version)).unwrap_or(wanted).replace(':', "."));
        let wanted = dotted.as_deref().unwrap_or(wanted);
        wanted == self.name
            || self.names.iter().any(|n| n == wanted)
            || wanted == self.project()
            || [self.version.as_str(), without_mark(&self.version)].iter().any(|version| ["-", "@", " "].iter().any(|between| wanted == format!("{}{between}{version}", self.name)))
            || (self.standard && (wanted == format!("{}-{}", self.ecosystem, self.name) || (self.name == "std" && wanted == self.ecosystem)))
            // Long names such as "group.artifact" or "host/owner/module": the end is enough.
            || ['.', '/'].iter().any(|s| self.name.ends_with(&format!("{s}{wanted}")))
    }
}

/// Each library once, as two parts of a repository can name the same one: the direct one with sources stays. The facts
/// of all entries stay. Only a library has a project name to compare.
pub(super) fn each_once(all: Vec<Library>) -> Vec<Library> {
    let (mut libraries, mut facts): (Vec<Library>, Vec<Library>) = all.into_iter().partition(Library::is_library);
    libraries.sort_by_key(|l| (l.project(), !l.direct, l.missing.is_some()));
    let mut found: Vec<Library> = Vec::new();
    for library in libraries {
        if found.last().is_some_and(|last| last.project() == library.project()) {
            facts.push(library.facts());
        } else {
            found.push(library);
        }
    }
    facts.retain(|entry| [&entry.manages, &entry.unlisted].iter().any(|names| !names.is_empty()) || [&entry.reads, &entry.inputs].iter().any(|files| !files.is_empty()));
    found.append(&mut facts);
    found
}

impl Library {
    /// What this entry says about the project, without the library itself.
    fn facts(self) -> Library {
        let Library { provider, ecosystem, public, unlisted, reads, inputs, .. } = self;
        Library { provider, ecosystem, public, unlisted, reads, inputs, ..Library::default() }
    }

    /// True if a caller who writes `wanted` gives the whole name of this library, or another whole name of it.
    pub(super) fn is_named(&self, wanted: &str) -> bool {
        self.names.iter().chain([&self.name]).chain(&self.unlisted).any(|name| is_name_of(wanted, name))
    }
}

/// The parts of a text from its start that can be the name of a library: a caller can write a version or a
/// part of the library after the name, as in `name==2.0` or in the path of a package in a module.
fn starts(wanted: &str) -> impl Iterator<Item = (&str, bool)> {
    let ends = wanted.match_indices(['/', ':', '@', '=', ' ', '[', '#', '<', '>', '~', '!', '^']).filter(|(at, _)| *at > 0);
    ends.filter_map(|(at, end)| Some((wanted.get(..at)?, end == "/"))).chain([(wanted, false)])
}

/// The entries of a list that a caller can mean by `wanted`, in any version, also by an unlisted name of
/// theirs. The rule which names stay on this computer uses it, so a doubt counts. If no library has the name
/// itself, those count whose name ends with it.
pub fn meant<'a>(libraries: &'a [Library], wanted: &str) -> Vec<&'a Library> {
    let wanted = wanted.trim();
    let listed = |library: &&Library| library.is_library() && !library.standard;
    let has_name = |library: &&Library| listed(library) && library.names.iter().chain([&library.name]).any(|name| is_name_of(wanted, name));
    let has_unlisted = |library: &&Library| library.unlisted.iter().any(|name| is_name_of(wanted, name));
    // The part before a slash is a name of its own, and no short form of another one.
    let short = || starts(wanted).filter(|(_, is_path)| !is_path).map(|(start, _)| start);
    let has_end = |library: &&Library| listed(library) && short().any(|start| library.matches(start));
    let has_unlisted_end = |library: &&Library| short().any(|start| library.unlisted.iter().any(|name| ['.', '/', ':'].iter().any(|s| name.ends_with(&format!("{s}{start}")))));
    let rules: [&dyn Fn(&&Library) -> bool; 4] = [&has_name, &has_unlisted, &has_end, &has_unlisted_end];
    rules.iter().map(|rule| libraries.iter().filter(rule).collect::<Vec<_>>()).find(|found| !found.is_empty()).unwrap_or_default()
}

/// True if a caller who writes `wanted` names the library `name`, also in another version or a part of it.
pub(super) fn is_name_of(wanted: &str, name: &str) -> bool {
    starts(wanted).any(|(start, _)| without_major(&folded(start)) == without_major(&folded(name)))
}

/// A name as two registries or two files of one project can write it.
pub(super) fn folded(name: &str) -> String {
    fold(&name.replace(':', "."))
}

/// A path without the major version at its end, such as `/v2`. A project can have two of them.
fn without_major(path: &str) -> &str {
    path.rsplit_once("/v").filter(|(_, major)| !major.is_empty() && major.chars().all(|c| c.is_ascii_digit())).map_or(path, |(path, _)| path)
}

/// Where a library comes from, to find its documentation.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Origin {
    pub ecosystem: String,
    pub name: String,
    pub version: String,
    /// The https address of the repository with its code.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    /// The https address of its documentation, or of its home page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pages: Option<String>,
    /// An archive with the pages of its API, for a library without sources.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archive: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct Call<'a> {
    /// Where the provider keeps results. The same for all work trees of a repository.
    pub state: PathBuf,
    /// Where the provider keeps things that every repository can use.
    pub cache: PathBuf,
    /// The provider may run the build tool in this folder. This runs project files.
    pub build_in: Option<&'a Path>,
    /// A person asked for the build, so the provider runs it whatever the last one said.
    pub at_once: bool,
    /// The work tree of the workers for which scratchcrew runs the provider outside their sandbox, in the
    /// sandbox of a worker that writes there. None for a run as it is, by hand or in such a sandbox.
    pub for_workers: Option<&'a Path>,
    /// The cache of scratchcrew, where the run makes its room and finds the folders of the workers.
    pub root: PathBuf,
    pub caches: Vec<PathBuf>,
    /// The provider reads or writes an own cache of a build tool (`room::OWN_CACHES`), so a run for
    /// workers gets it in its room.
    pub own_caches: bool,
    /// The variables that a run for workers does not get.
    pub secrets: Vec<String>,
    /// The private hosts that the user allows, for an address that a file of the repository names.
    pub allow_hosts: Vec<String>,
}

/// The output of a provider, with the view of the sandbox that it ran in, if it ran in one. The
/// room of that sandbox lasts as long as the answer, so that a source that the provider named in it
/// can be kept before the room goes.
struct Answer {
    text: String,
    view: Option<scratchcrew_sandbox::sandbox::View>,
    _room: Option<scratchcrew_sandbox::sandbox_run::ForWorkers>,
}

/// A provider that comes with scratchcrew, as the index knows it: its name, by which the index
/// starts it as `scratchcrew provider NAME`, and the name patterns of its build files. The index
/// knows no language, so the code that builds an `Indexer` gives these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltIn {
    pub name: &'static str,
    pub build_files: &'static [&'static str],
    /// The folders that the provider does not read for build files, and how many folders deep it looks.
    pub not_in: &'static [&'static str],
    pub depth: usize,
    /// What marks a folder that a build made. The provider reads no build files there.
    pub marks: &'static [BuildMark],
    /// The files directly in such a folder that the provider reads to know what the build took.
    pub states: &'static [&'static str],
    /// See `BuildFiles::not_ignored`.
    pub not_ignored: bool,
    pub installs: Option<&'static InstallNote>,
    /// It answers the call `uses`.
    pub names_uses: bool,
    /// The ecosystem of its libraries, if they have a package registry.
    pub registry: Option<&'static str>,
}

impl BuiltIn {
    /// The patterns of its build files.
    pub fn patterns(&self) -> Vec<BuildFiles> {
        let not_in: Vec<String> = self.not_in.iter().map(|folder| (*folder).to_string()).collect();
        let of = |name: &str, of_build: bool| BuildFiles {
            name: name.to_string(),
            not_in: not_in.clone(),
            depth: self.depth,
            marks: self.marks.to_vec(),
            of_build,
            not_ignored: self.not_ignored && !of_build,
            installs: self.installs.filter(|_| !of_build).cloned(),
        };
        self.build_files.iter().map(|name| of(name, false)).chain(self.states.iter().map(|name| of(name, true))).collect()
    }
}

/// A JSON file in which a build tool notes where it installed each package. A project can choose these
/// folders, so their names do not tell them. A build file in one of them is none of the repository.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(default)]
pub struct InstallNote {
    /// The build file, in JSON, of a project that installs packages.
    pub manifest: Cow<'static, str>,
    /// The fields of the manifest, one in the other, that name the folder of the packages.
    pub chosen: Cow<'static, [Cow<'static, str>]>,
    /// A variable that names this folder before the manifest does.
    pub variable: Cow<'static, str>,
    /// This folder if nothing names it. A name that is no full path starts at the folder of the manifest.
    pub usual: Cow<'static, str>,
    /// The place of the note in this folder.
    pub file: Cow<'static, str>,
    /// The field with the list of the packages. The note can also be the list itself.
    pub packages: Cow<'static, str>,
    /// The field of a package with its folder, from the folder of the file.
    pub folder: Cow<'static, str>,
    /// The field of a package with its name. This is its folder in that of the packages if the note names none.
    pub name: Cow<'static, str>,
}

impl InstallNote {
    /// The folder in which the project in `project` gets its packages.
    pub fn packages_of(&self, project: &Path) -> PathBuf {
        let named = std::env::var_os(&*self.variable).filter(|folder| !folder.is_empty()).map(PathBuf::from);
        let folder = named.or_else(|| {
            let manifest: Value = super::read_json(&project.join(&*self.manifest))?;
            let chosen = self.chosen.iter().try_fold(&manifest, |fields, name| fields.get(&**name));
            chosen.and_then(Value::as_str).map(PathBuf::from)
        });
        absolute(&project.join(folder.unwrap_or_else(|| PathBuf::from(&*self.usual))))
    }
}

/// The build files of one name pattern, such as `*.gradle.kts`, `Cargo.toml` or `.tool/settings.toml`. A `*`
/// stands for any text. With `**/` after the folder, as in `buildSrc/**/*.kt`, each folder below it counts too.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BuildFiles {
    pub name: String,
    /// Names of folders whose files do not count, at any depth, such as a folder in which the build
    /// tool of this language installs packages with build files of their own. The folder can hold
    /// code of the repository for another language.
    #[serde(default)]
    pub not_in: Vec<String>,
    /// How many folders deep a build file counts.
    #[serde(default)]
    pub depth: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<BuildMark>,
    /// The file tells the state of a build. It counts only directly in a folder with one of the marks, and
    /// each other pattern only outside of such folders.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub of_build: bool,
    /// The file counts only outside of the folders that Git ignores: see `build_files::in_ignored_folders`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_ignored: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installs: Option<InstallNote>,
}

impl BuildFiles {
    /// The pattern of a provider that does not say which folders it reads.
    pub fn named(name: impl Into<String>) -> BuildFiles {
        BuildFiles { name: name.into(), not_in: SKIP.map(String::from).to_vec(), depth: DEPTH, marks: Vec::new(), of_build: false, not_ignored: false, installs: None }
    }

    /// The folder of the file, if the pattern names it, and the pattern of the file name.
    fn parts(&self) -> (Option<&str>, &str) {
        self.name.split_once('/').map_or((None, self.name.as_str()), |(folder, name)| (Some(folder), name.strip_prefix("**/").unwrap_or(name)))
    }

    fn is_deep(&self) -> bool {
        self.name.split_once('/').is_some_and(|(_, name)| name.starts_with("**/"))
    }

    pub(super) fn folder(&self) -> Option<&str> {
        self.parts().0
    }

    /// The pattern of the file name alone.
    pub(super) fn file_name(&self) -> &str {
        self.parts().1
    }

    /// True for the pattern of a file name, or of one in a named folder.
    fn is_known(&self) -> bool {
        let (folder, name) = self.parts();
        !name.is_empty() && !name.contains('/') && folder.is_none_or(|folder| folder.chars().any(|c| c != '.'))
    }

    /// True if a file in the folder `name` can count, which is `depth` folders below that of the repository.
    pub(super) fn enters(&self, name: &str, depth: usize) -> bool {
        depth <= self.depth && !name.starts_with('.') && !self.not_in.iter().any(|not_in| not_in == name)
    }

    /// True if the pattern names the file `name` that lies in `folders`, from the folder of the repository on.
    pub(super) fn names(&self, folders: &[&str], name: &str) -> bool {
        let (wanted, pattern) = self.parts();
        let is_in = wanted.is_none_or(|wanted| if self.is_deep() { folders.contains(&wanted) } else { folders.last() == Some(&wanted) });
        is_in && glob(pattern.as_bytes(), name.as_bytes())
    }

    /// `path` starts at the folder of the repository.
    pub(super) fn holds(&self, path: &str) -> bool {
        let mut folders: Vec<&str> = path.split('/').collect();
        let name = folders.pop().unwrap_or(path);
        if !self.names(&folders, name) {
            return false;
        }
        // The pattern names its own folder, so the rules for the other folders do not concern it.
        folders.truncate(folders.len() - usize::from(self.folder().is_some() && !self.is_deep()));
        folders.iter().zip(1..).all(|(folder, depth)| self.enters(folder, depth))
    }
}

/// A provider that the index can start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Program {
    /// One that comes with scratchcrew.
    BuiltIn(BuiltIn),
    /// A program that a person added.
    File(PathBuf),
}

impl Program {
    pub fn name(&self) -> String {
        match self {
            Program::BuiltIn(built_in) => built_in.name.to_string(),
            Program::File(path) => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        }
    }

    /// False for a provider that is known to have no answer to the call `uses`, so that no process starts.
    pub(super) fn can_name_uses(&self) -> bool {
        match self {
            Program::BuiltIn(built_in) => built_in.names_uses,
            Program::File(_) => true,
        }
    }

    /// False for a provider that is known to have no library of the package registry of `ecosystem`.
    pub(super) fn can_have(&self, ecosystem: &str) -> bool {
        match self {
            Program::BuiltIn(built_in) => built_in.registry == Some(ecosystem),
            Program::File(_) => true,
        }
    }

    /// The file to start, and the arguments before those of the call.
    fn command(&self) -> Result<(PathBuf, Vec<&std::ffi::OsStr>)> {
        Ok(match self {
            Program::BuiltIn(built_in) => (scratchcrew_base::procs::own_program()?, vec!["provider".as_ref(), built_in.name.as_ref()]),
            Program::File(path) => (path.clone(), Vec::new()),
        })
    }
}

/// Where the index finds its providers.
#[derive(Debug, Clone, Default)]
pub struct Providers {
    /// Those that come with `scratchcrew`. A program of a folder replaces one of the same name.
    pub built_in: Vec<BuiltIn>,
    /// A program in a later folder replaces a provider of the same name.
    pub folders: Vec<PathBuf>,
}

impl Providers {
    /// The providers, sorted by name. It looks anew each time, so a program that a person adds works
    /// without a restart.
    pub fn find(&self) -> Vec<Program> {
        let mut found: BTreeMap<String, Program> = BTreeMap::new();
        found.extend(self.built_in.iter().map(|built_in| (built_in.name.to_string(), Program::BuiltIn(*built_in))));
        for entry in self.folders.iter().flat_map(|f| std::fs::read_dir(f).into_iter().flatten().flatten()) {
            if entry.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0) {
                let program = Program::File(entry.path());
                found.insert(program.name(), program);
            }
        }
        found.into_values().collect()
    }
}

async fn run(provider: &Program, arguments: &[&std::ffi::OsStr], call: &Call<'_>, writes: &[&Path]) -> Result<Answer> {
    let layout = scratchcrew_sandbox::cache_layout::Layout::new(&call.root);
    // The folders of the workers can hold a link that a command left on the way.
    scratchcrew_base::shared_files::make_folders(&layout.state(), &call.state)?;
    scratchcrew_base::shared_files::make_folders(&layout.shared(), &call.cache)?;
    let (program, mut line) = provider.command()?;
    line.extend(arguments);
    // The sandbox, and with it the room of the run, lasts until the provider ends.
    let mut sandbox = match call.for_workers {
        Some(tree) => {
            let writable: Vec<&Path> = call.build_in.into_iter().chain(writes.iter().copied()).collect();
            let reach = scratchcrew_sandbox::sandbox_run::Reach { writes: &writable, caches: &call.caches, own_caches: call.own_caches, copies: super::copies_of };
            Some(scratchcrew_sandbox::sandbox_run::for_workers(&call.root, tree, &reach, &program, &line).context("it cannot start in the sandbox of a worker")?)
        }
        None => None,
    };
    let mut command = match sandbox.as_mut() {
        Some(sandbox) => tokio::process::Command::from(std::mem::replace(&mut sandbox.command, std::process::Command::new("true"))),
        None => {
            let mut command = tokio::process::Command::new(&program);
            command.args(&line);
            command
        }
    };
    command
        // Not the repository: nothing in it can change how the provider starts.
        .current_dir("/")
        .env("SCRATCHCREW_STATE", &call.state)
        .env("SCRATCHCREW_CACHE", &call.cache)
        .env(scratchcrew_base::guard::ALLOWED_VAR, serde_json::to_string(&call.allow_hosts).context("cannot write the allowed hosts")?)
        .env_remove("SCRATCHCREW_BUILD_IN")
        .env_remove("SCRATCHCREW_BUILD_AT_ONCE")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if let Some(folder) = call.build_in {
        command.env("SCRATCHCREW_BUILD_IN", folder);
        if call.at_once {
            command.env("SCRATCHCREW_BUILD_AT_ONCE", "1");
        }
    }
    if let Some(closed) = scratchcrew_web::reach::for_child() {
        command.env(scratchcrew_web::reach::CLOSED_VAR, closed);
    }
    if call.for_workers.is_some() {
        for name in &call.secrets {
            command.env_remove(name);
        }
    }
    let output = tokio::time::timeout(Duration::from_secs(1800), command.output()).await.context("it took longer than 30 minutes")?.context("it does not start")?;
    if !output.status.success() {
        bail!("{}", without_logins(&super::failed::reason(&output)));
    }
    // The codes go first, because one of them can stand in an address.
    for line in without_logins(&scratchcrew_base::child_text::plain(&output.stderr)).lines() {
        eprintln!("{}: {line}", provider.name());
    }
    Ok(Answer { text: String::from_utf8_lossy(&output.stdout).into_owned(), view: sandbox.as_ref().map(|s| s.view.clone()), _room: sandbox })
}

pub async fn list(provider: &Program, tree: &Path, call: &Call<'_>) -> Result<Vec<Library>> {
    parse(provider, &run(provider, &["list".as_ref(), tree.as_os_str()], call, &[]).await?, &call.cache)
}

/// Ask one provider to get one library from its package registry, whether the
/// repository in `tree` uses it or not. An empty answer means that the provider does
/// not know this kind of name.
pub async fn resolve(provider: &Program, tree: &Path, name: &str, version: Option<&str>, call: &Call<'_>) -> Result<Vec<Library>> {
    let mut arguments: Vec<&std::ffi::OsStr> = vec!["resolve".as_ref(), tree.as_os_str(), name.as_ref()];
    arguments.extend(version.map(std::ffi::OsStr::new));
    parse(provider, &run(provider, &arguments, call, &[]).await?, &call.cache)
}

/// The libraries of the answer of a provider. A source that it names in its sandbox is named by
/// its place on the computer, where scratchcrew copies it.
fn parse(provider: &Program, answer: &Answer, cache: &Path) -> Result<Vec<Library>> {
    // The room of the run holds /tmp and /var/tmp, and the provider's own caches in them.
    let room = answer.view.as_ref().and_then(|v| v.own_tmp.first()).and_then(|tmp| tmp.parent());
    answer
        .text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| {
            let mut library: Library = serde_json::from_str(line).with_context(|| format!("bad line: {}", without_logins(line)))?;
            if library.ecosystem.is_empty() || (library.name.is_empty() && library.unlisted.is_empty() && library.reads.is_empty()) {
                bail!("a line has no ecosystem or no name: {}", without_logins(line));
            }
            if library.source.as_ref().is_some_and(|s| !s.is_absolute()) {
                bail!("a source is not a full path: {}", without_logins(line));
            }
            library.provider = Some(provider.clone());
            // The list and the texts for models show these two. An address in another field stays whole, because the
            // rule for that field refuses one with a login.
            for text in [&mut library.missing, &mut library.download].into_iter().flatten() {
                *text = without_logins(text).into_owned();
            }
            if let (Some(view), Some(source)) = (&answer.view, &library.source) {
                library.source = Some(view.on_host(source));
            }
            if let (Some(room), Some(source)) = (room, &library.source)
                && source.starts_with(room)
            {
                library.source = super::copy::keep(source, room, &cache.join("kept"))
                    .inspect_err(|e| eprintln!("{}: the sources of {} in the room of its run are not kept: {e:#}", provider.name(), library.name))
                    .ok();
            }
            Ok(library)
        })
        .collect()
}

/// Ask one provider for the libraries next to the direct ones: other modules of the same library, and
/// the libraries that the direct ones use. A provider that does not know this call prints nothing.
pub async fn related(provider: &Program, tree: &Path, call: &Call<'_>) -> Result<Vec<Library>> {
    parse(provider, &run(provider, &["related".as_ref(), tree.as_os_str()], call, &[]).await?, &call.cache)
}

/// Ask one provider for the libraries that these `owners` use, one level. A provider that does not know the
/// owners in this call answers for the direct libraries, so only what belongs to an owner counts.
pub async fn used_by(provider: &Program, tree: &Path, owners: &[&Library], call: &Call<'_>) -> Result<Vec<Library>> {
    let named = |owner: &&Library| {
        let (ecosystem, name, version, source) = (owner.ecosystem.clone(), owner.name.clone(), owner.version.clone(), owner.source.clone());
        serde_json::to_string(&Library { ecosystem, name, version, source, ..Default::default() }).context("a path of a library is not UTF-8")
    };
    let owners_named = owners.iter().map(named).collect::<Result<Vec<_>>>()?;
    let mut arguments: Vec<&std::ffi::OsStr> = vec!["related".as_ref(), tree.as_os_str()];
    arguments.extend(owners_named.iter().map(std::ffi::OsStr::new));
    let found = parse(provider, &run(provider, &arguments, call, &[]).await?, &call.cache)?;
    Ok(found.into_iter().filter(|library| owners.iter().any(|owner| library.near.as_ref() == Some(&owner.name))).collect())
}

/// Ask one provider where the direct libraries come from. A provider that does not know this call
/// prints nothing.
pub async fn origins(provider: &Program, tree: &Path, call: &Call<'_>) -> Result<Vec<Origin>> {
    read_origins(&run(provider, &["origins".as_ref(), tree.as_os_str()], call, &[]).await?.text)
}

fn read_origins(text: &str) -> Result<Vec<Origin>> {
    text.lines().filter(|l| !l.trim().is_empty()).map(|line| serde_json::from_str(line).with_context(|| format!("bad line: {}", without_logins(line)))).collect()
}

/// Ask one provider where one library comes from, whether the repository uses it or not. A provider
/// that does not know this call or this kind of name prints nothing.
pub async fn origin(provider: &Program, tree: &Path, name: &str, version: Option<&str>, call: &Call<'_>) -> Result<Vec<Origin>> {
    let mut arguments: Vec<&std::ffi::OsStr> = vec!["origin".as_ref(), tree.as_os_str(), name.as_ref()];
    arguments.extend(version.map(std::ffi::OsStr::new));
    read_origins(&run(provider, &arguments, call, &[]).await?.text)
}

/// Ask one provider whether a public registry has a library. A provider that does not know this call
/// prints nothing, and then nothing says so.
pub async fn is_public(provider: &Program, library: &Origin, call: &Call<'_>) -> Result<bool> {
    let arguments = ["public", &library.ecosystem, &library.name, &library.version].map(std::ffi::OsStr::new);
    Ok(run(provider, &arguments, call, &[]).await?.text.trim() == "true")
}

/// The build files of the language of one provider. A provider that does not know this call prints
/// nothing.
pub async fn build_files(provider: &Program, call: &Call<'_>) -> Result<Vec<BuildFiles>> {
    // The patterns of a provider that comes with scratchcrew are fixed data, so no process starts.
    if let Program::BuiltIn(built_in) = provider {
        return Ok(built_in.patterns());
    }
    let text = run(provider, &["build-files".as_ref()], call, &[]).await?.text;
    Ok(text.lines().map(str::trim).filter(|l| !l.is_empty()).map(BuildFiles::named).filter(BuildFiles::is_known).collect())
}

/// The names that the code of the repository takes from outside and that decide which libraries the provider
/// lists, such as the headers of C. A provider that does not know this call prints nothing.
pub async fn uses(provider: &Program, tree: &Path, call: &Call<'_>) -> Result<BTreeSet<String>> {
    let text = run(provider, &["uses".as_ref(), tree.as_os_str()], call, &[]).await?.text;
    Ok(text.lines().map(str::trim).filter(|line| !line.is_empty()).map(String::from).collect())
}

/// The folders of packages that one provider reads, such as a registry of Cargo or the store of
/// Maven: full paths. A provider that does not know this call prints nothing.
pub async fn caches(provider: &Program, call: &Call<'_>) -> Result<Vec<PathBuf>> {
    let text = run(provider, &["caches".as_ref()], call, &[]).await?.text;
    Ok(text.lines().map(str::trim).filter(|l| !l.is_empty()).map(PathBuf::from).filter(|p| p.is_absolute()).collect())
}

/// True if one of the `patterns` of [`build_files`] holds the file at `path`, which starts at the folder
/// of the repository.
pub fn is_build_file(patterns: &[BuildFiles], path: &str) -> bool {
    patterns.iter().any(|pattern| !pattern.of_build && pattern.holds(path))
}

/// True if `name` fits a pattern in which a `*` stands for any text.
pub fn glob(pattern: &[u8], name: &[u8]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some((b'*', rest)) => (0..=name.len()).any(|at| name.get(at..).is_some_and(|tail| glob(rest, tail))),
        Some((first, rest)) => name.split_first().is_some_and(|(byte, tail)| byte == first && glob(rest, tail)),
    }
}

pub async fn fetch(provider: &Program, key: &str, target: &Path, call: &Call<'_>) -> Result<()> {
    run(provider, &["fetch".as_ref(), key.as_ref(), target.as_os_str()], call, &[target]).await.map(drop)
}

#[cfg(test)]
mod tests {
    use scratchcrew_testing::Folder;
    use std::path::PathBuf;

    #[test]
    fn a_source_in_the_room_of_a_provider_is_kept_before_the_room_goes() {
        // The build tool of a worker downloads into the own cache of its room, which it sees at
        // /tmp, and the room goes when the provider ends, before scratchcrew copies the sources.
        let root = Folder::new("scratchcrew-provider");
        let room = root.join("rooms/coder-x.abc");
        let (tmp, var_tmp, cache) = (room.join("tmp"), room.join("var-tmp"), root.join("shared/jvm"));
        let jar = tmp.join("gradle-home/caches/files-2.1/g/a/1.0/f00d/a-1.0-sources.jar");
        std::fs::create_dir_all(jar.parent().unwrap()).unwrap();
        std::fs::write(&jar, b"PK sources").unwrap();
        std::fs::create_dir_all(var_tmp.join("src/b")).unwrap();
        std::fs::write(var_tmp.join("src/b/B.java"), "class B {}").unwrap();
        // A link that a build script left in its room leads out of it, here to a file of the user.
        std::fs::write(root.join("secret"), "key").unwrap();
        std::os::unix::fs::symlink(root.join("secret"), tmp.join("evil.jar")).unwrap();
        // A work tree below /tmp, which the sandbox shows at its own place.
        let view = scratchcrew_sandbox::sandbox::View {
            own_tmp: vec![tmp.clone(), var_tmp.clone()],
            readable: vec!["/tmp/w/tree".into()],
            ..scratchcrew_sandbox::sandbox::View::default()
        };
        let line = |name: &str, source: &str| format!(r#"{{"ecosystem":"maven","name":"{name}","version":"1.0","source":"{source}"}}"#);
        let text = [
            line("a", "/tmp/gradle-home/caches/files-2.1/g/a/1.0/f00d/a-1.0-sources.jar"),
            line("b", "/var/tmp/src"),
            line("evil", "/tmp/evil.jar"),
            line("shared", "/opt/maven/c-1.0-sources.jar"),
            line("tree", "/tmp/w/tree/libs/d-1.0-sources.jar"),
        ]
        .join("\n");
        let answer = super::Answer { text, view: Some(view), _room: None };
        let found = super::parse(
            &super::Program::BuiltIn(super::BuiltIn {
                name: "jvm",
                build_files: &[],
                not_in: &[],
                depth: 4,
                marks: &[],
                states: &[],
                not_ignored: false,
                installs: None,
                names_uses: false,
                registry: None,
            }),
            &answer,
            &cache,
        )
        .unwrap();
        std::fs::remove_dir_all(&room).unwrap();
        let source = |name: &str| found.iter().find(|l| l.name == name).and_then(|l| l.source.clone());
        let kept = source("a").unwrap();
        assert!(kept.starts_with(&cache), "{}", kept.display());
        assert_eq!(std::fs::read(&kept).unwrap(), b"PK sources");
        assert_eq!(std::fs::read_to_string(source("b").unwrap().join("b/B.java")).unwrap(), "class B {}");
        assert_eq!(source("evil"), None, "a link out of the room takes nothing along");
        assert_eq!(source("shared"), Some(PathBuf::from("/opt/maven/c-1.0-sources.jar")), "a source outside the room stays where it is");
        assert_eq!(source("tree"), Some(PathBuf::from("/tmp/w/tree/libs/d-1.0-sources.jar")), "a folder shown at its own place stays");
    }

    #[test]
    fn a_pattern_can_name_the_folder_of_a_build_file() {
        let patterns = [super::BuildFiles::named(".tool/settings*.toml")];
        for path in [".tool/settings.toml", "app/.tool/settings-2.toml"] {
            assert!(super::is_build_file(&patterns, path), "{path}");
        }
        for path in ["settings.toml", "app/settings.toml", "my.tool/settings.toml", ".tool/sub/settings.toml"] {
            assert!(!super::is_build_file(&patterns, path), "{path}");
        }
        for (line, is_one) in [
            ("*.lock", true),
            (".tool/*.toml", true),
            ("tool/x.toml", true),
            ("tool/**/*.toml", true),
            ("tool/**/a/x.toml", false),
            ("../x.toml", false),
            (".tool/a/x.toml", false),
            ("/x.toml", false),
            (".tool/", false),
            ("", false),
        ] {
            assert_eq!(super::BuildFiles::named(line).is_known(), is_one, "{line}");
        }
    }

    #[test]
    fn a_build_file_is_found_by_the_name_at_the_end_of_its_path() {
        let patterns: Vec<super::BuildFiles> = ["*.gradle.kts", "pom.xml", "requirements*.txt"].map(super::BuildFiles::named).into();
        for path in ["build.gradle.kts", "app/build.gradle.kts", "pom.xml", "requirements-dev.txt", "requirements.txt"] {
            assert!(super::is_build_file(&patterns, path), "{path}");
        }
        for path in ["src/Main.kt", "pom.xml.bak", "docs/requirements.md", "gradle.kts.txt"] {
            assert!(!super::is_build_file(&patterns, path), "{path}");
        }
    }

    /// The answer reaches the list and the texts for models, and the errors reach the log.
    #[tokio::test]
    async fn no_answer_and_no_error_of_a_provider_holds_the_login_of_an_address() {
        let folder = Folder::new("scratchcrew-provider");
        let address = "https://reader:pass-word@host.example/a";
        let answer = serde_json::json!({"ecosystem": "x", "name": "lib", "version": "1", "missing": format!("the build failed: no {address}"), "download": address});
        let provider = |name: &str, text: String| super::Program::File(folder.program(name, &text));
        let call = super::Call {
            state: folder.join("state"),
            cache: folder.join("shared"),
            build_in: None,
            at_once: false,
            for_workers: None,
            root: folder.0.clone(),
            caches: Vec::new(),
            own_caches: false,
            secrets: Vec::new(),
            allow_hosts: Vec::new(),
        };
        let list = super::list(&provider("good", format!("#!/bin/sh\necho '{answer}'\n")), &folder.0, &call).await.unwrap();
        assert_eq!((list[0].missing.as_deref(), list[0].download.as_deref()), (Some("the build failed: no https://host.example/a"), Some("https://host.example/a")));
        let error = super::list(&provider("bad", format!("#!/bin/sh\necho 'Error: no {address}' >&2\nexit 1\n")), &folder.0, &call).await.unwrap_err();
        assert_eq!(format!("{error:#}"), "no https://host.example/a");
        // A code of the terminal can stand in the address, in the error output and in the reason.
        let colored = address.replace("pass", "\u{1b}[31mpass");
        let reason = serde_json::to_string(&super::super::failed::Failed::of(&anyhow::anyhow!("no {colored}"))).unwrap();
        for (name, text) in [("colored", format!("#!/bin/sh\necho 'no {colored}' >&2\nexit 1\n")), ("told", format!("#!/bin/sh\necho '{reason}'\nexit 1\n"))] {
            let error = super::list(&provider(name, text), &folder.0, &call).await.unwrap_err();
            assert_eq!(format!("{error:#}"), "no https://host.example/a", "{name}");
        }
        let error = super::list(&provider("odd", format!("#!/bin/sh\necho 'no JSON {address}'\n")), &folder.0, &call).await.unwrap_err();
        assert!(!format!("{error:#}").contains("pass-word"), "{error:#}");
    }

    #[tokio::test]
    async fn the_build_files_of_a_provider_of_scratchcrew_need_no_process_and_no_room() {
        // A call for workers would make a room in `root`, which does not exist and stays so.
        let folder = Folder::new("scratchcrew-provider");
        let root = folder.join("absent");
        let tree = PathBuf::from("/w/tree");
        let call = super::Call {
            state: root.join("s"),
            cache: root.join("c"),
            build_in: None,
            at_once: false,
            for_workers: Some(&tree),
            root: root.clone(),
            caches: Vec::new(),
            own_caches: false,
            secrets: Vec::new(),
            allow_hosts: Vec::new(),
        };
        let made_up = super::BuiltIn {
            name: "made-up",
            build_files: &["*.build", "Buildfile"],
            not_in: &["packages"],
            depth: 7,
            marks: &[],
            states: &[],
            not_ignored: false,
            installs: None,
            names_uses: false,
            registry: None,
        };
        assert_eq!(
            super::build_files(&super::Program::BuiltIn(made_up), &call).await.unwrap(),
            ["*.build", "Buildfile"].map(|name| super::BuildFiles { name: name.into(), not_in: vec!["packages".into()], depth: 7, ..super::BuildFiles::named("") })
        );
        let none = super::BuiltIn {
            name: "none",
            build_files: &[],
            not_in: &[],
            depth: 4,
            marks: &[],
            states: &[],
            not_ignored: false,
            installs: None,
            names_uses: false,
            registry: None,
        };
        assert!(super::build_files(&super::Program::BuiltIn(none), &call).await.unwrap().is_empty());
        assert!(!root.exists(), "no folder was made");
    }
}
