//! The providers that come with `scratchcrew`. Each one knows one language or package system: which
//! libraries a repository uses, and where their sources are. `docs/providers.md` describes the
//! calls and the fields. The index starts each call as a process of its own, `scratchcrew provider
//! NAME CALL`, so that a build tool, which runs files of the project, stays in the sandbox.
//!
//! This crate is the one home of what scratchcrew knows of a language, a build tool or a package
//! registry. The code index below it knows the contract of a provider and no language: it gets
//! these providers as data (`built_in`). `setup::index` gives them to the index of the settings,
//! and the command `scratchcrew provider` runs one call.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]

mod asked;
mod build_failure;
mod build_image;
mod c;
mod content;
mod dotnet;
mod downloads;
mod edited;
mod exact;
mod files;
mod go;
mod image;
mod jvm;
mod last_build;
mod lua;
mod named;
mod node;
mod origin;
mod owners;
mod php;
mod python;
mod reads;
pub mod registry;
mod ruby;
mod rust;
mod tool;
mod version_managers;
mod xml;

use asked::Refused;
use last_build::Named;

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use downloads::Cache;

use owners::Owners;
use scratchcrew_index::index::project_names::{HELP, Texts};
use scratchcrew_index::index::provider::{BuiltIn, InstallNote, Library, Origin, Providers, meant};

/// One language or package system.
trait Provider: Sync {
    fn name(&self) -> &'static str;

    /// The ecosystem of its libraries, if they have a package registry.
    fn registry(&self) -> Option<&'static str>;

    /// The name patterns of the build files. A `*` stands for any text.
    fn build_files(&self) -> &'static [&'static str];

    /// The other files of the project that decide the list, because a build file names them or because the build
    /// tool runs them. A pattern of [`Provider::build_files`] is better where the name of a file tells its use, as
    /// it also finds a new one. Each path is a file or a folder below `tree`, and it can be one that is not there
    /// yet.
    fn reads(&self, _tree: &Path) -> Result<Vec<PathBuf>> {
        Ok(Vec::new())
    }

    /// The folders in which the provider reads no build files. A change of a build file counts only outside
    /// of them, so this is the list with which the provider itself searches.
    fn build_files_not_in(&self) -> &'static [&'static str];

    /// The files with the state of a build that the provider reads directly in a folder that the build made.
    fn build_states(&self) -> &'static [&'static str] {
        &[]
    }

    /// True if the provider reads no project in a folder that Git ignores.
    fn skips_ignored(&self) -> bool {
        false
    }

    /// How many folders deep the provider looks for build files.
    fn build_files_depth(&self) -> usize {
        files::DEPTH
    }

    /// The file in which the build tool notes the folders of the packages that it installed.
    fn install_note(&self) -> Option<&'static InstallNote> {
        None
    }

    /// True if [`Provider::uses`] has an answer.
    fn names_uses(&self) -> bool {
        false
    }

    /// The names that the code takes from outside and that decide what [`Provider::list`] gives, if no build
    /// file holds them.
    fn uses(&self, _at: &Place) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    /// The folders of packages that this provider reads sources from, and those that prove that a package is public.
    fn caches(&self) -> Result<Vec<PathBuf>> {
        Ok(Vec::new())
    }

    /// The libraries of the repository. Nothing for a repository without this language.
    fn list(&self, at: &Place) -> Result<Vec<Library>>;

    /// The libraries that the `owners` use, one level, and for the direct ones also those next to them. Each
    /// has its owner in the field `near`.
    fn related(&self, at: &Place, owners: &Owners) -> Result<Vec<Library>>;

    /// Some if the versions of [`Provider::list`] and [`Provider::related`] come from a saved build of other build
    /// files, with the versions that the build files of this work tree name. A provider that takes its versions only
    /// from the files and the packages of the work tree has no such build.
    fn other_build(&self, _at: &Place) -> Result<Option<Named>> {
        Ok(None)
    }

    /// The versions of [`Provider::list`] and [`Provider::related`] that this work tree has itself, in an installation or a
    /// lock file, and that its build files refuse. A provider whose list says so in another way has none.
    fn refused(&self, _at: &Place) -> Result<Refused> {
        Ok(Refused::default())
    }

    /// Where a library of [`Provider::list`] comes from, as far as its package says so.
    fn origin(&self, at: &Place, library: &Library) -> Result<Origin>;

    /// The name and the version in what a caller wrote, such as `name@version`. A registry with more forms
    /// has its own reading of them.
    fn parts<'a>(&self, text: &'a str) -> (Cow<'a, str>, Option<&'a str>) {
        let (name, version) = at_version(text);
        (name.into(), version)
    }

    /// One library from its registry. None if the name does not have the form of this registry. The name and
    /// the version are those of [`Provider::parts`]. The version can have a mark, which [`exact`] compares.
    fn resolve(&self, at: &Place, name: &str, version: Option<&str>) -> Result<Option<Library>>;

    /// True if the public registry of an ecosystem of this provider has a library. A name from a private
    /// registry must not reach a service that only public names may reach, so a doubt is false.
    fn is_public(&self, ecosystem: &str, name: &str, version: &str) -> Result<bool>;

    /// Write the sources of a library with the field `fetch` into `target`.
    fn fetch(&self, _key: &str, _target: &Path) -> Result<()> {
        bail!("the provider {} names each source by its place and has nothing to write", self.name())
    }
}

/// Where the direct libraries and the standard libraries come from.
fn origins(provider: &dyn Provider, at: &Place) -> Result<Vec<Origin>> {
    // The call only reads, also when the caller may build.
    let libraries = provider.list(&Place { build_in: None, ..at.clone() })?;
    let named = |library: &Library| {
        let found = named_origin(provider, &at.with(library), library)?;
        // Without its sources, a library counts only if its package is here and names a repository.
        if library.missing.is_some() && !library.standard && found.repository.is_none() {
            return Ok(None);
        }
        Ok(Some(found))
    };
    libraries.iter().filter(|l| l.direct && l.manages.is_empty()).filter_map(|l| named(l).transpose()).collect()
}

/// One library by the name that a caller wrote, with or without `@version`. Each call that takes such a
/// name goes this way, so no provider can give another content than the one that a mark asks for, and none
/// asks a public registry for a private library. The place is that for more calls about the library.
fn resolved(provider: &dyn Provider, at: &Place, name: &str, version: Option<&str>) -> Result<(Option<Library>, Place)> {
    let (name, given) = provider.parts(name);
    let asked = version.or(given);
    let at = at.about(provider, &provider.list(&Place { build_in: None, ..at.clone() })?, &name);
    let found = provider.resolve(&at, &name, asked)?;
    if let (Some(asked), Some(found)) = (asked, &found)
        && !exact::has_content(asked, &found.version)
    {
        bail!("{name} has another content here than {asked}: it is {}", found.version);
    }
    Ok((found, at))
}

/// Where one library comes from, whether the repository uses it or not.
fn one_origin(provider: &dyn Provider, at: &Place, name: &str, version: Option<&str>) -> Result<Vec<Origin>> {
    let (found, at) = resolved(provider, &Place { build_in: None, ..at.clone() }, name, version)?;
    Ok(found.map(|library| named_origin(provider, &at, &library)).transpose()?.into_iter().collect())
}

fn named_origin(provider: &dyn Provider, at: &Place, library: &Library) -> Result<Origin> {
    // The search for the documentation looks for the tag of the release.
    let version = exact::documented(&library.version).into();
    Ok(Origin { ecosystem: library.ecosystem.clone(), name: library.name.clone(), version, ..provider.origin(at, library)? })
}

const ALL: [&dyn Provider; 10] = [&rust::Rust, &jvm::Jvm, &node::Node, &python::Python, &go::Go, &dotnet::Dotnet, &php::Php, &lua::Lua::HERE, &ruby::Ruby, &c::C];

/// The names of the providers that come with `scratchcrew`.
pub fn names() -> impl Iterator<Item = &'static str> {
    ALL.iter().map(|p| p.name())
}

/// The providers that come with `scratchcrew`, as the index takes them: each with its name and the
/// name patterns of its build files.
pub fn built_in() -> Vec<BuiltIn> {
    ALL.iter().map(|provider| built_in_of(*provider)).collect()
}

fn built_in_of(p: &dyn Provider) -> BuiltIn {
    BuiltIn {
        name: p.name(),
        build_files: p.build_files(),
        not_in: p.build_files_not_in(),
        depth: p.build_files_depth(),
        marks: &files::MADE,
        states: p.build_states(),
        not_ignored: p.skips_ignored(),
        installs: p.install_note(),
        names_uses: p.names_uses(),
        registry: p.registry(),
    }
}

/// Where the index finds its providers: those of scratchcrew, and the programs in the settings
/// folder of the user. Never a folder of an indexed repository.
pub fn of_user() -> Result<Providers> {
    Ok(Providers { built_in: built_in(), folders: vec![scratchcrew_base::paths::config_dir()?.join("providers")] })
}

/// Where a call works.
#[derive(Clone)]
struct Place {
    tree: PathBuf,
    /// Results of this repository, which all its work trees share.
    state: PathBuf,
    /// Results that all repositories share.
    cache: Cache,
    /// The build tool may run in this folder.
    build_in: Option<PathBuf>,
    /// A person asked for that build, so it runs whatever the last one said.
    at_once: bool,
    /// Why no public registry may learn the name of the library that the call is about, if it is one of the
    /// project that is not known to be public: see [`Place::may_ask`].
    private: Option<String>,
}

impl Place {
    fn from_env(tree: &str) -> Result<Place> {
        let folder = |name: &str| std::env::var_os(name).map(PathBuf::from).with_context(|| format!("the variable {name} is not set"));
        Ok(Place {
            tree: Path::new(tree).canonicalize().with_context(|| format!("cannot open the folder {tree}"))?,
            state: folder("SCRATCHCREW_STATE")?,
            cache: Cache::at(folder("SCRATCHCREW_CACHE")?),
            build_in: set("SCRATCHCREW_BUILD_IN").map(PathBuf::from),
            at_once: set("SCRATCHCREW_BUILD_AT_ONCE").is_some(),
            private: None,
        })
    }

    /// The place for a call about the library that a caller names. `libraries` is the list of the project. A name
    /// that the list lacks belongs to the project too if a build file of the provider has it.
    fn about(&self, provider: &dyn Provider, libraries: &[Library], name: &str) -> Place {
        let meant = meant(libraries, name);
        let private = match meant.iter().find(|library| !library.public) {
            Some(_) => Some(unproven(name)),
            None if meant.is_empty() => texts_of(provider, &self.tree).holding(name).reason(name),
            None => None,
        };
        Place { private, ..self.clone() }
    }

    /// The place for a call about a library of the list.
    fn with(&self, library: &Library) -> Place {
        Place { private: (!library.public).then(|| unproven(&library.name)), ..self.clone() }
    }

    fn is_private(&self) -> bool {
        self.private.is_some()
    }

    /// The same place for a library that a proof shows to be public if `is_public`.
    fn unless(&self, is_public: bool) -> Place {
        Place { private: self.private.clone().filter(|_| !is_public), ..self.clone() }
    }

    /// An error if no public registry may learn the name of the library of this call. Each provider asks
    /// this before its first request with a name.
    fn may_ask(&self, name: &str) -> Result<()> {
        match &self.private {
            Some(why) => bail!("no public registry was asked for {name}: {why}. {HELP}"),
            None => Ok(()),
        }
    }
}

fn unproven(name: &str) -> String {
    format!("the project has {name}, and nothing on this computer says that it came from the public registry")
}

/// Adds names of the project that the list lacks. A name of the list is none of them. They go into an entry of their
/// own, as the field `public` of an entry decides whether a registry may learn its names.
fn add_unlisted(provider: &dyn Provider, libraries: &mut Vec<Library>, public: bool, names: impl IntoIterator<Item = String>) {
    let listed: BTreeSet<&String> = libraries.iter().flat_map(|library| [&library.name].into_iter().chain(&library.names)).collect();
    let names: BTreeSet<String> = names.into_iter().filter(|name| !listed.contains(name)).collect();
    if names.is_empty() {
        return;
    }
    libraries.push(Library { ecosystem: provider.registry().unwrap_or(provider.name()).into(), public, unlisted: names.into_iter().collect(), ..Library::default() });
}

/// The value of a variable that is set and not empty.
fn set(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// The folder that a variable names, or else a folder of the home folder.
fn home_or(variable: &str, below_home: &str) -> Result<PathBuf> {
    Ok(set(variable).map(PathBuf::from).unwrap_or(scratchcrew_base::paths::home()?.join(below_home)))
}

/// Run `scratchcrew provider NAME ARGUMENTS` and print the answer.
pub fn call(name: &str, arguments: &[String]) -> Result<()> {
    let provider = ALL.iter().find(|p| p.name() == name).with_context(|| format!("there is no provider {name}, only {}", names().collect::<Vec<_>>().join(", ")))?;
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let libraries = match words[..] {
        ["list", tree] => with_reads(*provider, &Place::from_env(tree)?)?,
        ["related", tree, ref owners @ ..] => {
            let at = Place::from_env(tree)?;
            last_build::told(provider.related(&at, &Owners::read(owners)?)?, *provider, &at)?
        }
        ["resolve", tree, name] => resolved(*provider, &Place::from_env(tree)?, name, None)?.0.into_iter().collect(),
        ["resolve", tree, name, version] => resolved(*provider, &Place::from_env(tree)?, name, Some(version))?.0.into_iter().collect(),
        ["origins", tree] => return print(json(&origins(*provider, &Place::from_env(tree)?)?)?.into_iter()),
        ["origin", tree, name] => return print(json(&one_origin(*provider, &Place::from_env(tree)?, name, None)?)?.into_iter()),
        ["origin", tree, name, version] => return print(json(&one_origin(*provider, &Place::from_env(tree)?, name, Some(version))?)?.into_iter()),
        ["public", ecosystem, name, version] => return print([provider.is_public(ecosystem, name, version)?.to_string()].into_iter()),
        ["fetch", key, target] => return provider.fetch(key, Path::new(target)),
        ["build-files"] => return print(provider.build_files().iter().map(|p| p.to_string())),
        ["uses", tree] => return print(provider.uses(&Place::from_env(tree)?)?.into_iter()),
        ["caches"] => return print(provider.caches()?.iter().map(|p| p.display().to_string())),
        // A newer scratchcrew can have more calls. A provider is silent about a call that it does not know.
        _ => return Ok(()),
    };
    print(json(&libraries)?.into_iter())
}

/// The files besides the build files that decide the list, as paths below the work tree.
fn reads_below(provider: &dyn Provider, tree: &Path) -> Result<BTreeSet<PathBuf>> {
    Ok(provider.reads(tree)?.iter().filter_map(|path| path.strip_prefix(tree).ok()).map(Path::to_path_buf).collect())
}

/// The files of a project that can hold a name of this provider.
fn texts_of(provider: &dyn Provider, tree: &Path) -> Texts {
    let reads = reads_below(provider, tree);
    let mut texts = Texts::of(tree, &built_in_of(provider).patterns(), reads.as_ref().unwrap_or(&BTreeSet::new()));
    if let Err(e) = reads {
        texts.lack(format!("a build file of the provider {}", provider.name()), format!("{e:#}"));
    }
    texts
}

/// The list of a provider, and the files that decide it, in an entry that is no library.
fn with_reads(provider: &dyn Provider, at: &Place) -> Result<Vec<Library>> {
    let mut libraries = last_build::told(provider.list(at)?, provider, at)?;
    let reads: Vec<PathBuf> = reads_below(provider, &at.tree)?.into_iter().collect();
    if !reads.is_empty() {
        libraries.push(Library { ecosystem: provider.registry().unwrap_or(provider.name()).into(), reads, ..Library::default() });
    }
    Ok(libraries)
}

fn json(answers: &[impl serde::Serialize]) -> Result<Vec<String>> {
    answers.iter().map(serde_json::to_string).collect::<Result<_, _>>().context("cannot write the answer as JSON")
}

fn print(lines: impl Iterator<Item = String>) -> Result<()> {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    for line in lines {
        writeln!(out, "{line}").context("cannot print the answer")?;
    }
    Ok(())
}

/// True if `text` has only letters and digits of ASCII and the characters of `more`, and starts with a
/// letter, a digit or a character of `first`. Names and versions come from files of a project and
/// become parts of paths and addresses, so `..` is never one.
fn is_word(text: &str, first: &str, more: &str) -> bool {
    text != ".." && text.starts_with(|c: char| c.is_ascii_alphanumeric() || first.contains(c)) && text.chars().all(|c| c.is_ascii_alphanumeric() || more.contains(c))
}

/// The numbers of a version, to compare two versions.
fn numbers(version: &str) -> Vec<u64> {
    version.split(|c: char| !c.is_ascii_digit()).filter(|n| !n.is_empty()).map(|n| n.parse().unwrap_or(u64::MAX)).collect()
}

/// `name@version` as its two parts. An `@` at the start belongs to the name.
fn at_version(name: &str) -> (&str, Option<&str>) {
    match name.rsplit_once('@') {
        Some((before, version)) if !before.is_empty() => (before, Some(version).filter(|v| !v.is_empty())),
        _ => (name, None),
    }
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_index_gets_each_provider_of_scratchcrew_with_its_build_files() {
        let given = built_in();
        assert_eq!(given.iter().map(|b| b.name).collect::<Vec<_>>(), names().collect::<Vec<_>>());
        for (name, pattern) in [
            ("jvm", "*.gradle.kts"),
            ("rust", "Cargo.toml"),
            ("node", "package.json"),
            ("dotnet", "nuget.config"),
            ("jvm", ".sdkmanrc"),
            ("jvm", ".java-version"),
            ("ruby", ".ruby-version"),
            ("dotnet", "NuGet.config"),
            ("dotnet", "NuGet.Config"),
        ] {
            let found = given.iter().find(|b| b.name == name).unwrap_or_else(|| panic!("no provider {name}"));
            assert!(found.build_files.contains(&pattern), "{name}: {:?}", found.build_files);
        }
        // A Java project can have a module there.
        for (name, counts) in [("php", false), ("ruby", false), ("rust", false), ("node", false), ("jvm", true), ("go", false)] {
            let found = given.iter().find(|b| b.name == name).unwrap_or_else(|| panic!("no provider {name}"));
            assert_eq!(!found.not_in.contains(&"vendor"), counts, "{name}");
        }
        let programs = Providers { built_in: given, folders: Vec::new() }.find();
        assert_eq!(programs.len(), ALL.len(), "the index finds each one as a program");
    }

    #[test]
    fn a_word_never_leaves_its_folder() {
        for (text, good) in [("serde", true), ("1.2.3-rc.1+b", true), ("", false), ("..", false), ("../x", false), ("-flag", false), ("a b", false), ("é", false)] {
            assert_eq!(is_word(text, "", "._+-"), good, "{text}");
        }
        assert!(is_word("_x", "_", "_"));
    }

    #[test]
    fn a_scope_is_no_version() {
        assert_eq!(at_version("@scope/name"), ("@scope/name", None));
        assert_eq!(at_version("@scope/name@1.2"), ("@scope/name", Some("1.2")));
        assert_eq!(at_version("name@"), ("name", None));
    }

    #[test]
    fn a_version_compares_by_its_numbers() {
        assert!(numbers("1.10.0") > numbers("1.9.3"));
        assert_eq!(numbers("go1.22.1"), [1, 22, 1]);
    }
}
