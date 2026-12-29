//! Libraries from a package registry: a library that the build does not use, or has without its
//! sources, comes from the registry of its language when a caller asks for it by name. This module also
//! owns the rule which names of libraries may leave the computer.

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Result, bail};

use super::asked::Unknown;
use super::provider::{self, Library, Origin, Program, folded, is_name_of};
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
        for ((name, fetched), registry) in wanted.iter().zip(&mut fetched).zip(&mut registry) {
            let listed = libraries.iter().filter(|l| l.is_library() && l.matches(name)).count();
            if libraries.iter().any(|l| l.is_library() && l.matches(name) && has_sources(l)) {
                continue;
            }
            match self.ask_registries(tree, libraries, name, only).await {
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
                    let text = format!("no package registry gives the library \"{name}\": {e:#}. The repository does not use it either.\n{}", absent(managed, name));
                    return Err(Unknown { name: name.clone(), text }.into());
                }
            }
        }
        Ok((fetched, registry))
    }

    /// The providers to ask about a library. A library of the repository that is not known to be public
    /// goes only to its own provider, as each other one could ask its registry for the name. Else these are
    /// the providers of the languages of the repository, or all for one without libraries. With an `ecosystem`,
    /// only a provider that can have its libraries counts.
    pub fn providers_for(&self, libraries: &[Library], name: &str, ecosystem: Option<&str>) -> Vec<Program> {
        let mut all = self.providers.find();
        all.retain(|program| ecosystem.is_none_or(|ecosystem| program.can_have(ecosystem)));
        let mut meant = provider::meant(libraries, name);
        meant.retain(|library| ecosystem.is_none_or(|ecosystem| ecosystem == library.ecosystem));
        if meant.iter().any(|library| !library.public) {
            all.retain(|program| meant.iter().any(|library| library.provider.as_ref() == Some(program)));
            return all;
        }
        if ecosystem.is_some() {
            return all;
        }
        let used: Vec<Program> = all.iter().filter(|p| libraries.iter().any(|l| l.provider.as_ref() == Some(*p))).cloned().collect();
        if used.is_empty() { all } else { used }
    }

    /// Ask the providers to get one library from its package registry. `wanted` is a
    /// name, or a name and a version with a space between them. The provider `only` answers if
    /// the caller names one, else the providers of the languages of this repository, and if it
    /// has none, all providers.
    async fn ask_registries(&self, tree: &Path, libraries: &[Library], wanted: &str, only: Option<&str>) -> Result<Vec<Library>> {
        let mut words = wanted.split_whitespace();
        let (name, version) = (words.next().unwrap_or_default(), words.next());
        if name.is_empty() || words.next().is_some() {
            bail!("give one library name, and its version after a space if you want one");
        }
        let asked = match only {
            Some(only) => self.providers.find().into_iter().filter(|p| p.name() == only).collect(),
            None => self.providers_for(libraries, name, None),
        };
        if asked.is_empty() {
            bail!("no provider is named {}", only.unwrap_or_default());
        }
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
fn used_from_public(entries: &[Entry], unlisted: &BTreeSet<String>, library: &Origin) -> Option<bool> {
    let same = |entry: &&Entry| !entry.resolved && entry.ecosystem == library.ecosystem && folded(&entry.name) == folded(&library.name);
    let mut used = entries.iter().filter(same).peekable();
    if used.peek().is_none() {
        return unlisted.iter().any(|name| is_name_of(&library.name, name)).then_some(false);
    }
    Some(used.all(|entry| entry.public))
}

impl Indexer {
    /// True if a service of others may learn the name of this library, as the public registry has it. For
    /// a library that the project has, only its list answers, and no request goes out: a registry would
    /// learn the name of an internal package. The caller names any other library itself, so a registry
    /// may learn it.
    pub async fn is_public(&self, tree: &Path, library: &Origin) -> bool {
        let Some((entries, unlisted)) = self.entries_now(tree).await else { return false };
        if let Some(is_public) = used_from_public(&entries, &unlisted, library) {
            return is_public;
        }
        for program in self.providers.find() {
            // A registry that does not answer says nothing, so the name stays here.
            if provider::is_public(&program, library, &self.call(&program, tree, None).await).await.unwrap_or(false) {
                return true;
            }
        }
        false
    }

    /// The libraries of the project as its build files are now, and the unlisted names. None if a provider
    /// fails, as its libraries are not known then.
    async fn entries_now(&self, tree: &Path) -> Option<(Vec<Entry>, BTreeSet<String>)> {
        let key = self.list_key(tree).await;
        if let Some(catalog) = self.catalog(tree).filter(|catalog| key.is_some() && catalog.build_files == key && catalog.problems.is_empty()) {
            return Some((catalog.libraries, catalog.unlisted));
        }
        let (libraries, problems) = self.libraries(tree, None).await;
        problems.is_empty().then(|| (libraries.iter().map(entry_of).collect(), unlisted(&libraries)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::provider::{BuiltIn, Providers};
    use super::*;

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
            assert_eq!(used_from_public(&entries, &["Other-Secret".to_string()].into(), &library), public, "{ecosystem} {name}");
        }
    }

    /// Each provider asks the registry of its own language, so the name of a private library must not reach the
    /// provider of another one.
    #[test]
    fn a_library_that_is_not_known_to_be_public_goes_only_to_its_own_provider() {
        let built_in = |name, registry| BuiltIn {
            name,
            build_files: &[],
            not_in: &[],
            depth: 4,
            marks: &[],
            states: &[],
            not_ignored: false,
            installs: None,
            names_uses: false,
            registry: Some(registry),
        };
        let (node, python) = (built_in("node", "npm"), built_in("python", "python"));
        let providers = Providers { built_in: vec![node, python], folders: Vec::new() };
        let indexer = Indexer { providers, ..Indexer::plain("tool".into(), "cache".into()) };
        let library = |provider, name: &str, public| Library { ecosystem: "x".into(), name: name.into(), public, provider: Some(Program::BuiltIn(provider)), ..Default::default() };
        let libraries = [
            Library { ecosystem: "npm".into(), unlisted: vec!["@corp/hidden".into()], ..library(node, "corp-secret", false) },
            library(node, "open", true),
            library(python, "other", true),
        ];
        for (asked, ecosystem, names) in [
            ("corp-secret", None, &["node"][..]),
            ("Corp_Secret==2.0", None, &["node"]),
            ("corp-secret/part", None, &["node"]),
            ("@corp/hidden", None, &["node"]),
            ("hidden@1.0", None, &["node"]),
            ("corp-secret", Some("npm"), &["node"]),
            ("corp-secret", Some("python"), &["python"]),
            ("open", None, &["node", "python"]),
            ("unused", None, &["node", "python"]),
            ("unused", Some("python"), &["python"]),
        ] {
            let found = indexer.providers_for(&libraries, asked, ecosystem);
            let expected: Vec<Program> = [node, python].into_iter().filter(|p| names.contains(&p.name)).map(Program::BuiltIn).collect();
            assert_eq!(found, expected, "{asked} {ecosystem:?}");
        }
    }
}
