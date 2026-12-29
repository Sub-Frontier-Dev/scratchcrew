//! Libraries from a package registry: a library that the build does not use, or has without its
//! sources, comes from the registry of its language when a caller asks for it by name. This module also
//! owns the rule which names of libraries may leave the computer.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use super::asked::Unknown;
use super::build_files::is_named;
use super::project_names::{HELP, Texts};
use super::provider::{self, BuildFiles, Library, Origin, Program, folded, is_name_of};
use super::{Entry, Indexer, entry_of, has_sources, short, unlisted};

impl Indexer {
    /// A library that the build does not use, or has without its sources, can come from its
    /// package registry: the projects that came for each wanted name, and for each one why its
    /// registry gave nothing better. A name that nothing knows is the error [`Unknown`].
    pub(super) async fn fetch_wanted(
        &self,
        tree: &Path,
        libraries: &mut Vec<Library>,
        wanted: &[String],
        only: Option<&str>,
        managed: &BTreeSet<String>,
    ) -> Result<(Vec<BTreeSet<String>>, Vec<Option<String>>)> {
        let mut fetched: Vec<BTreeSet<String>> = vec![BTreeSet::new(); wanted.len()];
        let mut registry: Vec<Option<String>> = vec![None; wanted.len()];
        let texts = ProjectTexts::default();
        for ((name, fetched), registry) in wanted.iter().zip(&mut fetched).zip(&mut registry) {
            let listed = libraries.iter().filter(|l| l.is_library() && l.matches(name)).count();
            if libraries.iter().any(|l| l.is_library() && l.matches(name) && has_sources(l)) {
                continue;
            }
            match self.ask_registries((tree, &texts), libraries, name, only).await {
                Ok(found) => {
                    for library in found {
                        fetched.insert(library.project());
                        if !libraries.iter().any(|l| has_sources(l) && l.project() == library.project()) {
                            libraries.push(library);
                        }
                    }
                }
                Err(e) if listed > 0 => *registry = Some(short(&format!("{e:#}"))),
                Err(e) => {
                    let text = format!("no package registry gives the library \"{name}\": {e:#}.\n{}", absent(managed, name));
                    return Err(Unknown { name: name.clone(), text }.into());
                }
            }
        }
        Ok((fetched, registry))
    }

    /// The providers to ask about a library. A name of the repository that is not known to be public goes only to
    /// the providers that know it from there, as each other one could ask its registry for it. Else these are
    /// the providers of the languages of the repository, or all for one without libraries. With an `ecosystem`,
    /// only a provider that can have its libraries counts. An error says why no provider may get the name.
    pub async fn providers_for(&self, (tree, texts): (&Path, &ProjectTexts), libraries: &[Library], name: &str, ecosystem: Option<&str>) -> Result<Vec<Program>> {
        let mut all = self.providers.find();
        all.retain(|program| ecosystem.is_none_or(|ecosystem| program.can_have(ecosystem)));
        let Allowed { programs, is_kept } = self.allowed((tree, texts), libraries, name, all).await?;
        if is_kept || ecosystem.is_some() {
            return Ok(programs);
        }
        let used: Vec<Program> = programs.iter().filter(|p| libraries.iter().any(|l| l.provider.as_ref() == Some(*p))).cloned().collect();
        Ok(if used.is_empty() { programs } else { used })
    }

    /// Those of `programs` that may get a name.
    async fn allowed(&self, (tree, texts): (&Path, &ProjectTexts), libraries: &[Library], name: &str, mut programs: Vec<Program>) -> Result<Allowed> {
        let meant = provider::meant(libraries, name);
        let why = if meant.is_empty() {
            let (of_providers, texts) = texts.0.get_or_init(|| self.texts(tree, reads_of(libraries, |_| true))).await;
            let stands = texts.holding(name);
            let Some(why) = stands.reason(name) else { return Ok(Allowed { programs, is_kept: false }) };
            let holds = |program: &Program, patterns: &[BuildFiles]| {
                let reads = reads_of(libraries, |provider| provider == program);
                stands.holders.iter().any(|holder| is_named(patterns, &holder.of) || reads.iter().any(|read| Path::new(&holder.of).starts_with(read)))
            };
            programs.retain(|program| of_providers.iter().any(|(known, patterns)| known == program && patterns.as_ref().is_ok_and(|patterns| holds(program, patterns))));
            why
        } else {
            let is_public = meant.iter().all(|library| library.public);
            // The end of a public name can be the whole name of a private library of another language.
            if is_public && meant.iter().any(|library| library.is_named(name)) {
                return Ok(Allowed { programs, is_kept: false });
            }
            programs.retain(|program| meant.iter().any(|library| library.provider.as_ref() == Some(program)));
            format!("the repository has {name}, and nothing on this computer says that it is public")
        };
        if programs.is_empty() {
            bail!("no public registry was asked for {name}: {why}. {HELP}");
        }
        Ok(Allowed { programs, is_kept: true })
    }

    async fn texts(&self, tree: &Path, reads: BTreeSet<PathBuf>) -> (OfProviders, Texts) {
        let patterns = self.patterns_of_providers(tree).await;
        let mut texts = Texts::of(tree, &patterns.iter().flat_map(|(_, patterns)| patterns.iter().flatten().cloned()).collect::<Vec<_>>(), &reads);
        for (program, patterns) in &patterns {
            if let Err(why) = patterns {
                texts.lack(format!("a build file of the provider {}", program.name()), why.clone());
            }
        }
        (patterns, texts)
    }

    async fn patterns_of_providers(&self, tree: &Path) -> OfProviders {
        let mut all = Vec::new();
        for program in self.providers.find() {
            // The call prints fixed patterns and opens no folder of packages, so it asks for none.
            let patterns = provider::build_files(&program, &self.plain_call(&program, tree, None)).await;
            all.push((program, patterns.map_err(|e| short(&format!("{e:#}")))));
        }
        all
    }

    /// The name patterns of the build files of all providers.
    pub async fn build_file_patterns(&self, tree: &Path) -> Vec<BuildFiles> {
        let mut patterns = Vec::new();
        for (program, of_program) in self.patterns_of_providers(tree).await {
            match of_program {
                Ok(of_program) => patterns.extend(of_program),
                Err(why) => tracing::debug!("provider {} names no build files: {why}", program.name()),
            }
        }
        patterns.sort();
        patterns.dedup();
        patterns
    }

    /// The folders of the work tree that the index leaves out, as the user has no right to read them.
    pub async fn closed_folders(&self, tree: &Path) -> Vec<PathBuf> {
        super::build_files::closed(tree, &self.build_file_patterns(tree).await)
    }

    /// Ask the providers to get one library from its package registry. `wanted` is a
    /// name, or a name and a version with a space between them. The provider `only` answers if
    /// the caller names one, else the providers of the languages of this repository, and if it
    /// has none, all providers.
    async fn ask_registries(&self, (tree, texts): (&Path, &ProjectTexts), libraries: &[Library], wanted: &str, only: Option<&str>) -> Result<Vec<Library>> {
        let mut words = wanted.split_whitespace();
        let (name, version) = (words.next().unwrap_or_default(), words.next());
        if name.is_empty() || words.next().is_some() {
            bail!("give one library name, and its version after a space if you want one");
        }
        let asked = match only {
            Some(only) => {
                let named: Vec<Program> = self.providers.find().into_iter().filter(|p| p.name() == only).collect();
                if named.is_empty() {
                    bail!("no provider is named {only}");
                }
                self.allowed((tree, texts), libraries, name, named).await?.programs
            }
            None => self.providers_for((tree, texts), libraries, name, None).await?,
        };
        let (mut found, mut failed) = (Vec::new(), Vec::new());
        for program in &asked {
            let who = program.name();
            match provider::resolve(program, tree, name, version, &self.call(program, tree, None).await).await {
                Ok(got) => found.extend(got.into_iter().map(|mut l| {
                    l.from_registry = true;
                    l
                })),
                Err(e) => failed.push(format!("provider {who}: {e:#}")),
            }
        }
        if !found.is_empty() {
            return Ok(found);
        }
        if failed.is_empty() {
            let names: Vec<String> = asked.iter().map(Program::name).collect();
            bail!("the providers {} know no library of this name. Give the name in the form of its package registry, such as group:artifact for Java.", names.join(", "));
        }
        bail!("{}", failed.join(". "))
    }
}

pub(super) fn absent(managed: &BTreeSet<String>, name: &str) -> String {
    let named = managed.iter().find(|line| {
        let mut parts = line.split(':');
        let (group, artifact) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
        artifact == name || format!("{group}:{artifact}") == name
    });
    match named {
        Some(full) => format!("A platform of the build manages it as {full}. The index covers it after the build file names it."),
        None if managed.is_empty() => "Use a name from its lock file or build file.".into(),
        None => "Use a name from its lock file or build file. To find the name of a library that the build could use, run: scratchcrew artifacts WORD".into(),
    }
}

/// Whether a library that the project has came from the public registry of its language, as far as its
/// lists say so. None if the project does not have it. One entry of unknown source is enough for a no, and
/// an unlisted name is one.
fn used_from_public(entries: &[Entry], names: &BTreeMap<String, bool>, library: &Origin) -> Option<bool> {
    let same = |entry: &&Entry| !entry.resolved && entry.ecosystem == library.ecosystem && folded(&entry.name) == folded(&library.name);
    let listed = entries.iter().filter(same).map(|entry| entry.public);
    let unlisted = names.iter().filter(|(name, _)| is_name_of(&library.name, name)).map(|(_, public)| *public);
    let mut proofs = listed.chain(unlisted).peekable();
    proofs.peek()?;
    Some(proofs.all(|is_public| is_public))
}

/// The files of a repository that can hold a name, with the patterns of each provider. They are read once for all
/// names, and only if the list of libraries does not have one.
#[derive(Default)]
pub struct ProjectTexts(tokio::sync::OnceCell<(OfProviders, Texts)>);

/// The patterns of the build files of each provider, or why it did not give them.
type OfProviders = Vec<(Program, Result<Vec<BuildFiles>, String>)>;

/// The files and folders of the work tree that the wanted providers read besides its build files: see `Library::reads`.
fn reads_of(libraries: &[Library], is_wanted: impl Fn(&Program) -> bool) -> BTreeSet<PathBuf> {
    libraries.iter().filter(|library| library.provider.as_ref().is_some_and(&is_wanted)).flat_map(|library| &library.reads).cloned().collect()
}

/// The providers that may get a name.
struct Allowed {
    programs: Vec<Program>,
    /// The repository has the name, and nothing says that it is public.
    is_kept: bool,
}

impl Indexer {
    /// True if a service of others may learn the name of this library, as the public registry has it. For
    /// a library that the project has, only its list answers, and no request goes out: a registry would
    /// learn the name of an internal package. The caller names any other library itself, so a registry
    /// may learn it.
    pub async fn is_public(&self, tree: &Path, library: &Origin) -> bool {
        let Some((entries, names, reads)) = self.entries_now(tree).await else { return false };
        if let Some(is_public) = used_from_public(&entries, &names, library) {
            return is_public;
        }
        if !self.texts(tree, reads).await.1.holding(&library.name).holders.is_empty() {
            return false;
        }
        for program in self.providers.find() {
            // A registry that does not answer says nothing, so the name stays here.
            if provider::is_public(&program, library, &self.call(&program, tree, None).await).await.unwrap_or(false) {
                return true;
            }
        }
        false
    }

    /// The libraries of the project as its build files are now, the unlisted names, and the files besides the build
    /// files. None if a provider fails, as its libraries are not known then.
    async fn entries_now(&self, tree: &Path) -> Option<(Vec<Entry>, BTreeMap<String, bool>, BTreeSet<PathBuf>)> {
        let key = self.list_key(tree).await;
        if let Some(catalog) = self.catalog(tree).filter(|catalog| key.is_some() && catalog.build_files == key && catalog.problems.is_empty()) {
            return Some((catalog.libraries, catalog.names, catalog.made_from.reads));
        }
        let (libraries, problems) = self.libraries(tree, None).await;
        problems.is_empty().then(|| (libraries.iter().map(entry_of).collect(), unlisted(&libraries), reads_of(&libraries, |_| true)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::provider::{BuiltIn, Providers};
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn only_a_library_that_its_list_calls_public_is_public() {
        let entry = |name: &str, public: bool| Entry { ecosystem: "x".into(), name: name.into(), public, ..Default::default() };
        let resolved = Entry { resolved: true, ..entry("asked", false) };
        let entries = [entry("open", true), entry("Corp_Secret", false), entry("twice", true), entry("twice", false), resolved];
        for (ecosystem, name, public) in [
            ("x", "open", Some(true)),
            ("x", "corp-secret", Some(false)),
            ("x", "twice", Some(false)),
            ("y", "open", None),
            ("x", "asked", None),
            ("x", "other", None),
            ("x", "other.secret", Some(false)),
        ] {
            let library = Origin { ecosystem: ecosystem.into(), name: name.into(), ..Default::default() };
            assert_eq!(used_from_public(&entries, &[("Other-Secret".to_string(), false)].into(), &library), public, "{ecosystem} {name}");
        }
    }

    /// Each provider asks the registry of its own language, so the name of a private library must not reach the
    /// provider of another one.
    #[tokio::test]
    async fn a_library_that_is_not_known_to_be_public_goes_only_to_its_own_provider() {
        let built_in = |name, registry, build_files| BuiltIn {
            name,
            build_files,
            not_in: &[],
            depth: 4,
            marks: &[],
            states: &[],
            not_ignored: false,
            installs: None,
            names_uses: false,
            registry: Some(registry),
        };
        let (node, python) = (built_in("node", "npm", &["package.json"]), built_in("python", "python", &["pyproject.toml", "*.lock"]));
        let providers = Providers { built_in: vec![node, python], folders: Vec::new() };
        let indexer = Indexer { providers, ..Indexer::plain("tool".into(), "cache".into()) };
        let tree = Folder::new("scratchcrew-allowed");
        tree.file("package.json", "{\"dependencies\": {\"corp-file\": \"1\", \"both\": \"1\", \"open\": \"1\",}");
        tree.file("pyproject.toml", "corp--python both corp-secret");
        let library = |provider, name: &str, public| Library { ecosystem: "x".into(), name: name.into(), public, provider: Some(Program::BuiltIn(provider)), ..Default::default() };
        let libraries = [
            Library { unlisted: vec!["@corp/hidden".into()], ..library(node, "corp-secret", false) },
            Library { unlisted: vec!["proven".into()], ..library(node, "", true) },
            library(node, "open", true),
            library(python, "group.other", true),
        ];
        let asked = async |name: &str, ecosystem| {
            let found = indexer.providers_for((&tree.0, &ProjectTexts::default()), &libraries, name, ecosystem).await;
            found.map(|programs| programs.iter().map(Program::name).collect::<Vec<_>>().join(" ")).unwrap_or_else(|e| e.to_string())
        };
        for (name, ecosystem, expected) in [
            ("corp-secret", None, "node"),
            ("Corp_Secret==2.0", None, "node"),
            ("corp-secret/part", None, "node"),
            ("@corp/hidden", None, "node"),
            ("hidden@1.0", None, "node"),
            ("corp-secret", Some("npm"), "node"),
            ("open", None, "node python"),
            ("open", Some("python"), "python"),
            ("proven", None, "node python"),
            ("other", None, "python"),
            ("corp-file", None, "node"),
            ("corp.python@1.0", None, "python"),
            ("both", None, "node python"),
            ("unused", None, "node python"),
            ("unused", Some("python"), "python"),
        ] {
            assert_eq!(asked(name, ecosystem).await, expected, "{name} {ecosystem:?}");
        }
        for (name, ecosystem, why) in [
            ("corp-secret", "python", "the repository has corp-secret"),
            ("corp-file", "python", "package.json names corp-file"),
            ("corp-python", "npm", "pyproject.toml names corp-python"),
        ] {
            assert!(asked(name, Some(ecosystem)).await.starts_with(&format!("no public registry was asked for {name}: {why}")), "{name} {ecosystem}");
        }
        std::os::unix::fs::symlink("/dev/null", tree.join("broken.lock")).unwrap();
        assert_eq!(asked("unused", None).await, "python", "only the provider of a file that nobody can read");
        assert!(asked("unused", Some("npm")).await.contains("broken.lock can name unused, but nobody can read the file"));
        assert_eq!(asked("open", None).await, "node python", "a proof needs no other file");
    }

    /// The files of a provider that fails can hold any name, and nobody knows which files these are.
    #[tokio::test]
    async fn a_provider_that_does_not_name_its_build_files_keeps_each_name_without_a_proof() {
        for (text, is_known) in [("exit 0", true), ("echo a.lock", true), ("exit 1", false), ("echo a.lock; exit 3", false), ("kill -9 $$", false)] {
            let programs = Folder::new("scratchcrew-allowed");
            programs.program("own", &format!("#!/bin/sh\n{text}\n"));
            let indexer = Indexer { providers: Providers { built_in: Vec::new(), folders: vec![programs.0.clone()] }, ..Indexer::plain("tool".into(), programs.join("cache")) };
            let tree = Folder::new("scratchcrew-allowed");
            let found = indexer.providers_for((&tree.0, &ProjectTexts::default()), &[], "secret", None).await;
            match found {
                Ok(_) => assert!(is_known, "{text}"),
                Err(e) => assert!(!is_known && e.to_string().contains("a build file of the provider own can name secret"), "{text}: {e}"),
            }
        }
    }
}
