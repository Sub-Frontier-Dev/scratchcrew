//! Libraries from a package registry: a library that the build does not use, or has without its
//! sources, comes from the registry of its language when a caller asks for it by name.

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Result, bail};

use super::asked::Unknown;
use super::provider::{self, Library, Program};
use super::{Indexer, has_sources, short};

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
            let listed = libraries.iter().filter(|l| l.manages.is_empty() && l.matches(name)).count();
            if libraries.iter().any(|l| l.manages.is_empty() && l.matches(name) && has_sources(l)) {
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

    /// The providers of the languages of a repository, or all for one without libraries.
    pub fn providers_for(&self, libraries: &[Library]) -> Vec<Program> {
        let all = self.providers.find();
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
            None => self.providers_for(libraries),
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
