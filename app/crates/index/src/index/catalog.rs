//! The catalog of the code index of one repository: its libraries (`Entry`), their projects, and
//! the texts that the agents read in front of a task and after a new index.

use scratchcrew_base::prompts::Parts;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::brought::is_beyond;
use super::made_from::MadeFrom;
use super::provider::OtherBuild;

const MOST_LISTED: usize = 30;
/// The most libraries of another build that one text names.
const MOST_OTHER: usize = 10;
/// How many libraries a sentence names that the index does not hold yet.
const MOST_NAMED: usize = 5;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    pub ecosystem: String,
    pub name: String,
    pub version: String,
    pub direct: bool,
    pub standard: bool,
    pub project: Option<String>,
    pub note: Option<String>,
    /// It came from a package registry on request, and the build does not use it.
    #[serde(default)]
    pub resolved: bool,
    /// Its content belongs to this work tree alone. See `Library::of_tree`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub of_tree: bool,
    /// It came from the public registry. See `Library::public`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub public: bool,
    /// How a name of this library is imported. See docs/providers.md.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub import_skip: usize,
    /// The import lines of its files. See `Library::imports`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub imports: BTreeMap<String, Vec<PathBuf>>,
    /// The import lines of some of its names. See `Library::imports_of_names`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub imports_of_names: BTreeMap<String, Vec<String>>,
    /// It has no code of its own. See `super::brought`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub without_code: bool,
    /// See `Library::signatures`. The graph can lack a function that a header only declares, so a lookup searches the
    /// text of such a library too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub signatures: bool,
    /// The name of the provider that listed it. An older scratchcrew wrote none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider: String,
    /// For a related library: the direct library that it sits next to. For a direct one that the project does
    /// not name: the library that brings it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub near: Option<String>,
    /// See `Library::other_build`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_build: Option<OtherBuild>,
}

impl Entry {
    /// The project does not name it, and another library brings it. See `super::brought`.
    pub fn is_brought(&self) -> bool {
        self.direct && self.near.is_some()
    }
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Catalog {
    pub root: PathBuf,
    pub project: String,
    pub libraries: Vec<Entry>,
    #[serde(default)]
    pub problems: Vec<String>,
    /// Libraries that a platform of the build manages, with their versions.
    #[serde(default)]
    pub managed: Vec<String>,
    /// Names that the list of libraries lacks (`Library::unlisted`), each with true if a proof shows that it is public.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub names: BTreeMap<String, bool>,
    /// The git tree of the files that the graph of `project` was built from (`git::files_tree`).
    /// None if it is unknown, or if the folder had other files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<String>,
    /// The folder that the graph of `project` belongs to, if it is not `root`: the checkout of the
    /// repository, whose graph this work tree reads. `index::takeover` owns the rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lender: Option<PathBuf>,
    /// The project that this work tree read before it got a graph of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_project: Option<String>,
    /// The build files and the providers that the list of libraries was made from (`Indexer::list_key`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_files: Option<String>,
    /// What else the list of libraries was made from.
    #[serde(default)]
    pub made_from: MadeFrom,
    /// The rules of the providers that made the list (`provider::RULES`). An older scratchcrew wrote none.
    #[serde(default)]
    pub rules: u64,
    /// The providers could run the build tool for the list of libraries.
    #[serde(default)]
    pub build_tool: bool,
    /// The way to the web was closed when the list of libraries was made.
    #[serde(default)]
    pub web_closed: bool,
    /// What became of the libraries that the caller asked for by name.
    #[serde(skip)]
    pub asked: Vec<super::asked::Asked>,
    /// Libraries next to the direct ones, which a job in the background indexes.
    #[serde(skip)]
    pub related: Vec<Entry>,
    /// The related libraries that the job left out, because the setting `SCRATCHCREW_INDEX_RELATED` limits their number.
    #[serde(skip)]
    pub over_limit: Vec<Entry>,
    /// The job for the related libraries has not finished.
    #[serde(skip)]
    pub related_pending: bool,
    /// That job has not found all libraries yet that count as direct ones.
    #[serde(skip)]
    pub brought_pending: bool,
    /// The providers that failed in that job.
    #[serde(skip)]
    pub job_problems: Vec<String>,
    /// The file of that job (`related::Related`). None for a list as it is on the disk.
    #[serde(skip)]
    pub related_file: Option<PathBuf>,
    #[serde(skip)]
    pub fresh: Vec<String>,
}

/// Whether an answer from the index covers a library. If two lists have the library, the first of these counts.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Cover {
    Searched,
    /// The job in the background has not reached it yet.
    Coming,
    /// Only the limit of the related libraries keeps it out.
    OverLimit,
    /// Its index failed, or it has no sources here.
    Gap,
}

/// The first names of a list, and how many more it has.
fn first_names(names: &BTreeSet<&str>) -> (String, String) {
    let more = names.len().saturating_sub(MOST_NAMED);
    let more = if more > 0 { format!(" and {more} more") } else { String::new() };
    (names.iter().take(MOST_NAMED).copied().collect::<Vec<_>>().join(", "), more)
}

/// What a catalog can tell about the libraries that the job in the background still gets.
enum Coming {
    Named {
        count: usize,
        shown: String,
        more: String,
    },
    /// The job does not know them yet.
    Unnamed,
    None,
}

impl Catalog {
    /// The file of the sentences of a catalog, in the folder of the prompts.
    pub const TEXTS: &str = "catalog.md";

    pub fn change_text(&self, texts: &Parts) -> String {
        self.fresh_text(texts) + &self.gaps_text(texts)
    }

    fn fresh_text(&self, texts: &Parts) -> String {
        if self.fresh.is_empty() {
            return String::new();
        }
        texts.say("catalog-new-library-projects-since-the", &[("FRESH", &self.fresh.join(", "))]) + "\n"
    }

    /// Each library of the catalog once, also a related one, with what an answer from the index says about it. This
    /// is the one rule for all kinds of libraries. The build can lack the sources of a library that came from its
    /// registry in the same version, and then the list has both.
    fn covers(&self) -> Vec<(&Entry, Cover)> {
        let mut found: BTreeMap<(&str, &str, &str), (&Entry, Cover)> = BTreeMap::new();
        let lists = [(&self.libraries, false, false), (&self.related, true, false), (&self.over_limit, true, true)];
        for (entry, is_related, is_over) in lists.into_iter().flat_map(|(entries, is_related, is_over)| entries.iter().map(move |entry| (entry, is_related, is_over))) {
            let is_pending = if is_related { self.related_pending } else { self.brought_pending && entry.is_brought() };
            let cover = if entry.project.is_some() {
                Cover::Searched
            } else if is_pending && !is_over && entry.note.is_none() {
                Cover::Coming
            } else if entry.resolved || entry.without_code && (is_related || entry.is_brought()) {
                // The project does not name such a library, so nobody looks for one without code.
                continue;
            } else if is_over && entry.note.is_none() {
                Cover::OverLimit
            } else {
                Cover::Gap
            };
            let known = found.entry((&entry.ecosystem, &entry.name, &entry.version)).or_insert((entry, cover));
            known.1 = known.1.min(cover);
        }
        found.into_values().collect()
    }

    fn gaps(&self) -> impl Iterator<Item = &Entry> {
        self.covers().into_iter().filter(|(_, cover)| matches!(cover, Cover::OverLimit | Cover::Gap)).map(|(entry, _)| entry)
    }

    /// The sentence for the libraries that only the setting keeps out of the index.
    fn over_limit_text(catalogs: &[Catalog], texts: &Parts) -> Option<String> {
        let over = catalogs.iter().flat_map(Catalog::covers).filter(|(_, cover)| *cover == Cover::OverLimit).map(|(e, _)| (&e.ecosystem, &e.name, &e.version));
        let count = over.collect::<BTreeSet<_>>().len();
        (count > 0).then(|| texts.say("catalog-over-the-limit", &[("COUNT", &count)]))
    }

    /// The libraries that are still on their way into the index.
    fn coming(catalogs: &[Catalog]) -> Coming {
        let names: BTreeSet<&str> = catalogs.iter().flat_map(Catalog::covers).filter(|(_, cover)| *cover == Cover::Coming).map(|(entry, _)| entry.name.as_str()).collect();
        if names.is_empty() {
            return if catalogs.iter().any(|catalog| catalog.brought_pending) { Coming::Unnamed } else { Coming::None };
        }
        let (shown, more) = first_names(&names);
        Coming::Named { count: names.len(), shown, more }
    }

    /// The sentence for an answer that does not cover all libraries of these catalogs. Another definition of the
    /// name does not tell an agent that the one it looks for is in a library that nobody searched.
    pub fn not_searched(catalogs: &[Catalog], texts: &Parts) -> Option<String> {
        let left: BTreeSet<_> = catalogs.iter().flat_map(Catalog::gaps).filter(|e| !e.without_code).map(|e| (&e.ecosystem, &e.name, &e.version)).collect();
        let coming = match Catalog::coming(catalogs) {
            Coming::Named { count, shown, more } => Some(texts.say("catalog-not-searched-yet", &[("COUNT", &count), ("SHOWN", &shown), ("MORE", &more)])),
            Coming::Unnamed => Some(texts.say("catalog-not-searched-unnamed", &[])),
            Coming::None => None,
        };
        let (shown, more) = first_names(&left.iter().map(|(_, name, _)| name.as_str()).collect());
        let count = [("COUNT", &left.len() as &dyn std::fmt::Display), ("SHOWN", &shown), ("MORE", &more)];
        let left = match scratchcrew_web::reach::for_child() {
            _ if left.is_empty() => None,
            Some(_) => Some(texts.say("catalog-not-searched-closed", &count)),
            None => Some(texts.say("catalog-not-searched", &count)),
        };
        let said: Vec<String> = [coming, left, Catalog::over_limit_text(catalogs, texts)].into_iter().flatten().map(|sentence| sentence + "\n").collect();
        (!said.is_empty()).then(|| said.concat())
    }

    /// The sentences for the libraries that have the version of other build files. `counts` tells which of them the
    /// reader deals with.
    fn other_builds(catalogs: &[Catalog], counts: impl Fn(&Entry) -> bool, texts: &Parts) -> Option<String> {
        let all: Vec<&Entry> = catalogs.iter().flat_map(|catalog| catalog.libraries.iter().chain(&catalog.related)).filter(|entry| counts(entry)).collect();
        let of = |entry: &Entry, is_own: bool| {
            let other = entry.other_build.as_ref().filter(|other| other.is_own == is_own)?;
            Some(match &other.named {
                Some(named) => texts.say("catalog-version-and-named", &[("ENTRY", &entry.name), ("VERSION", &entry.version), ("NAMED", named)]),
                None => texts.say("catalog-version-only", &[("ENTRY", &entry.name), ("VERSION", &entry.version)]),
            })
        };
        let named = |is_own: bool| {
            let libraries: BTreeSet<String> = all.iter().filter_map(|entry| of(entry, is_own)).collect();
            let more = if libraries.len() > MOST_OTHER { texts.say("catalog-and-more", &[("MORE", &(libraries.len() - MOST_OTHER))]) } else { String::new() };
            let shown = libraries.iter().take(MOST_OTHER).cloned().collect::<Vec<_>>().join(", ");
            (!libraries.is_empty()).then(|| shown + &more)
        };
        let of_build = named(false).map(|libraries| texts.say("catalog-other-build", &[("LIBRARIES", &libraries)]) + "\n");
        let installed = named(true).map(|libraries| texts.say("catalog-other-installed", &[("LIBRARIES", &libraries)]) + "\n");
        (of_build.is_some() || installed.is_some()).then(|| [of_build, installed].into_iter().flatten().collect())
    }

    /// The same for the libraries whose projects an answer names.
    pub fn other_builds_in(catalogs: &[Catalog], answer: &str, texts: &Parts) -> String {
        let all = || catalogs.iter().flat_map(|catalog| catalog.libraries.iter().chain(&catalog.related)).filter_map(|entry| entry.project.as_deref());
        let is_in_answer = |entry: &Entry| entry.project.as_ref().is_some_and(|project| names(answer, project, all()));
        Catalog::other_builds(catalogs, is_in_answer, texts).unwrap_or_default()
    }

    fn gaps_text(&self, texts: &Parts) -> String {
        let mut out = Catalog::other_builds(std::slice::from_ref(self), |entry| entry.direct, texts).unwrap_or_default();
        let missing: Vec<&Entry> = self.gaps().filter(|e| e.direct && !is_beyond(e)).collect();
        for entry in missing.iter().take(15) {
            out += &(texts.say("catalog-not-indexed", &[("ENTRY", &entry.name), ("VERSION", &entry.version), ("YET", &entry.note.as_deref().unwrap_or("not built yet"))]) + "\n");
        }
        if missing.len() > 15 {
            out += &(texts.say("catalog-not-indexed-more-libraries", &[("MISSING", &(missing.len() - 15))]) + "\n");
        }
        for problem in self.problems.iter().chain(&self.job_problems) {
            out += &format!("Problem: {problem}\n");
        }
        out
    }

    pub fn text(&self, texts: &Parts) -> String {
        let mut out = format!("## Code index\n\nProject of this repository: {}\nFolder of this repository: {}\n", self.project, self.root.display());
        let ready: Vec<&str> = self.libraries.iter().filter_map(|e| e.project.as_deref()).collect();
        if !ready.is_empty() {
            out += &format!("Library projects: {}\n", ready.join(", "));
            out += &(texts.say("catalog-look-up-every-name-from", &[]) + "\n");
        }
        out += &self.fresh_text(texts);
        let near: Vec<&str> = self.related.iter().filter_map(|e| e.project.as_deref()).collect();
        if !near.is_empty() {
            let shown = near.iter().take(MOST_LISTED).copied().collect::<Vec<_>>().join(", ");
            let more = near.len().saturating_sub(MOST_LISTED);
            let more = if more > 0 { format!(" and {more} more") } else { String::new() };
            out += &(texts.say("catalog-projects-of-related-libraries-other", &[("SHOWN", &shown), ("MORE", &more)]) + "\n");
        }
        if self.related_pending {
            out += &(texts.say("catalog-more-related-libraries-are-being", &[]) + "\n");
        }
        if !ready.is_empty() || !near.is_empty() {
            out += &(texts.say("catalog-if-you-do-not-know", &[]) + "\n");
        }
        match Catalog::coming(std::slice::from_ref(self)) {
            Coming::Named { shown, more, .. } => out += &(texts.say("catalog-on-their-way", &[("SHOWN", &shown), ("MORE", &more)]) + "\n"),
            Coming::Unnamed => out += &(texts.say("catalog-on-their-way-unnamed", &[]) + "\n"),
            Coming::None => {}
        }
        out += &self.gaps_text(texts);
        let other = self.gaps().filter(|e| !e.direct || is_beyond(e)).count();
        if other > 0 {
            out += &(texts.say("catalog-libraries-that-other-libraries-use", &[("OTHER", &other)]) + "\n");
        }
        if let Some(over) = Catalog::over_limit_text(std::slice::from_ref(self), texts) {
            out += &(over + "\n");
        }
        if !self.managed.is_empty() {
            out += &(texts.say("catalog-the-platforms-of-this-build", &[("MANAGED", &self.managed.len())]) + "\n");
        }
        for asked in &self.asked {
            out += &asked.text();
        }
        out += &(texts.say("catalog-if-you-have-the-code", &[]) + "\n");
        out
    }
}

/// True if `answer` names the project `project` and not only another one of `all` that starts with this name.
fn names<'a>(answer: &str, project: &str, all: impl Iterator<Item = &'a str>) -> bool {
    let longer: Vec<&str> = all.filter(|other| other.len() > project.len() && other.starts_with(project)).collect();
    let is_word = |letter: char| letter.is_alphanumeric() || "-_".contains(letter);
    answer.match_indices(project).any(|(at, _)| {
        let (before, rest) = answer.split_at(at);
        let is_whole = |name: &str| rest.strip_prefix(name).is_some_and(|after| !after.starts_with(is_word));
        !before.ends_with(is_word) && is_whole(project) && !longer.iter().any(|other| is_whole(other))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_names_the_libraries_of_another_build_with_the_version_of_the_project() {
        let texts = Parts::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker"), Catalog::TEXTS).unwrap();
        let entry = |name: &str, direct: bool, other_build: Option<OtherBuild>| Entry { name: name.into(), version: "1.0".into(), direct, other_build, ..Entry::default() };
        let other = |named: Option<&str>| Some(OtherBuild { named: named.map(String::from), is_own: false });
        let mut catalog = Catalog {
            libraries: vec![entry("own", true, None), entry("one", true, other(Some("2.0"))), entry("two", true, other(None)), entry("below", false, other(None))],
            ..Catalog::default()
        };
        assert!(catalog.text(&texts).contains("project needs: one 1.0 (the project names 2.0), two 1.0. Only a build"), "{}", catalog.text(&texts));
        catalog.libraries = (10..25).map(|at| entry(&format!("lib{at}"), true, other(None))).collect();
        assert!(catalog.text(&texts).contains("lib19 1.0, and 5 more. Only a build"), "{}", catalog.text(&texts));
        let installed = Some(OtherBuild { named: Some("3.0".into()), is_own: true });
        catalog.libraries = vec![entry("own", true, None), entry("one", true, other(None)), entry("two", true, installed)];
        let text = catalog.text(&texts);
        assert!(text.contains("project needs: one 1.0. Only a build") && text.contains("locked one: two 1.0 (the project names 3.0). If you"), "{text}");
        catalog.libraries = vec![entry("own", true, None)];
        let text = catalog.text(&texts);
        assert!(!text.contains("last build") && !text.contains("locked one"), "{text}");
    }

    #[test]
    fn an_answer_names_a_project_only_by_its_whole_name() {
        let all = ["lib-a.left-1.1", "lib-a.left-1.10", "lib-a.left-1", "lib-a.left-1.1-jre"];
        let named = |answer: &str| all.into_iter().filter(|project| names(answer, project, all.into_iter())).collect::<Vec<_>>();
        assert_eq!(named("\"project\":\"lib-a.left-1.10\""), ["lib-a.left-1.10"]);
        assert_eq!(named("lib-a.left-1.10.src.Left.open"), ["lib-a.left-1.10"]);
        assert_eq!(named("lib-a.left-1.1.src.Left, lib-a.left-1.1-jre.src.Left"), ["lib-a.left-1.1", "lib-a.left-1.1-jre"]);
        assert_eq!(named("lib-a.left-1.src.Left"), ["lib-a.left-1"]);
        assert!(named("lib-a.left-2.0 my-lib-a.left-1.1").is_empty());
    }
}
