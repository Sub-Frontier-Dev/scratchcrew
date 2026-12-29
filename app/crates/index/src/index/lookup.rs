//! Lookups across all projects of a repository: an agent need not know in which library
//! project a name is. The graph program searches one project at a time, and it matches
//! names by a regular expression. So `scratchcrew` cleans the name, makes the pattern forgiving
//! and asks each project.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{Value, json};

use super::provider::Library;
use super::short;

use super::{AT_ONCE, Catalog, Entry, Indexer, names};

const TYPES: [&str; 12] = ["Class", "Interface", "Enum", "Type", "Struct", "Trait", "Annotation", "Record", "Object", "Protocol", "Union", "Typedef"];
const MOST_HITS: usize = 12;
/// The part of the quality of a definition whose name only contains the one that was asked for.
const SIMILAR: u8 = 4;

pub fn is_type(kind: &str) -> bool {
    TYPES.contains(&kind)
}

/// A name without the parts that languages add around it: `@Name`, `pkg.Name`,
/// `Type::name`, `name()`, `Name<T>`, `Name[]`. Gives None if no name is left.
pub fn plain_name(raw: &str) -> Option<String> {
    names::parts(raw).pop()
}

pub fn any_case(name: &str) -> String {
    name.chars()
        .map(|c| {
            let (lower, upper) = (c.to_lowercase().collect::<String>(), c.to_uppercase().collect::<String>());
            if lower != upper && lower.chars().count() == 1 && upper.chars().count() == 1 {
                format!("[{lower}{upper}]")
            } else if ".^$|()[]{}*+?\\".contains(c) {
                format!("\\{c}")
            } else {
                // The graph program reads `\<` as the start of a word, and the same holds for other signs.
                c.to_string()
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// The qualified name without the project.
    pub qualified: String,
    pub name: String,
    pub kind: String,
    pub file: String,
}

/// An answer of `search_graph` in JSON: the symbols grouped by the file and the qualified
/// prefix that they share, each as a row of the columns `cols`.
#[derive(Debug, Default, Deserialize)]
struct Page {
    #[serde(default)]
    cols: Vec<String>,
    #[serde(default)]
    groups: Vec<Group>,
}

#[derive(Debug, Default, Deserialize)]
struct Group {
    #[serde(default)]
    qn_prefix: String,
    #[serde(default)]
    file: String,
    #[serde(default)]
    rows: Vec<Vec<Value>>,
}

/// True if the row has the qualified name `wanted`, whose parts have a dot between them, in small letters.
fn is_qualified(row: &Row, wanted: &str) -> bool {
    let own = row.qualified.rsplit_once('.').map_or(row.qualified.clone(), |(owner, name)| format!("{owner}.{}", names::one_form(name)));
    let own = own.to_lowercase();
    let own = own.rsplit_once('#').map_or(own.as_str(), |(plain, _)| plain);
    // The parameters of a template are a part of its name.
    let own = format!(".{own}");
    let of_template =
        || wanted.rsplit_once('.').is_some_and(|(owner, name)| own.strip_suffix(name).is_some_and(|rest| rest.ends_with(">.") && rest.contains(&format!(".{owner}<"))));
    own.ends_with(&format!(".{wanted}")) || of_template()
}

/// The rows of a `search_graph` answer. Files, modules and folders are left out.
pub fn rows(answer: &Value, project: &str) -> Vec<Row> {
    let found = Page::deserialize(answer).unwrap_or_default();
    let column = |name: &str| found.cols.iter().position(|c| c == name);
    let (Some(at_name), Some(at_kind)) = (column("name"), column("label")) else { return Vec::new() };
    let mut out = Vec::new();
    for group in &found.groups {
        let prefix = group.qn_prefix.strip_prefix(project).map(|p| p.trim_start_matches('.')).unwrap_or(&group.qn_prefix);
        for row in &group.rows {
            let (Some(name), Some(kind)) = (row.get(at_name).and_then(Value::as_str), row.get(at_kind).and_then(Value::as_str)) else { continue };
            if matches!(kind, "File" | "Module" | "Folder") {
                continue;
            }
            let qualified = if prefix.is_empty() { name.to_string() } else { format!("{prefix}.{name}") };
            // The program marks a definition with the name of another one, as in `Matrix#macro`.
            // Rust writes a name that is a word of the language with `r#` in front.
            let name = name.strip_prefix("r#").unwrap_or(name);
            let name = name.split_once('#').map(|(plain, _)| plain).filter(|plain| !plain.is_empty()).unwrap_or(name);
            let row = Row { qualified, name: names::one_form(name).into_owned(), kind: kind.to_string(), file: group.file.clone() };
            if !out.contains(&row) {
                out.push(row);
            }
        }
    }
    out
}

/// The import line of a name, from the form that the provider of its library gave. The
/// marks are listed in docs/providers.md.
pub fn import_line(entry: &Entry, file: &str, name: &str) -> Option<String> {
    let form = entry.import.as_deref()?;
    let mut parts: Vec<&str> = file.split('/').filter(|p| !p.is_empty()).collect();
    let leaf = parts.pop()?;
    let folders: Vec<&str> = parts.into_iter().skip(entry.import_skip).collect();
    let stem = leaf.split('.').next().unwrap_or(leaf);
    let mut module = folders.clone();
    // The form can name the only file that stands for its folder, as in `{module=init}`.
    let own = form.split_once("{module=").and_then(|(before, rest)| Some((before, rest.split_once('}')?)));
    let (mut line, is_of_folder) = match own {
        Some((before, (file, after))) => (format!("{before}{{module}}{after}"), stem == file),
        None => (form.to_string(), ["mod", "lib", "__init__", "index"].contains(&stem)),
    };
    if !is_of_folder {
        module.push(stem);
    }
    for (mark, list) in [("folder", &folders), ("module", &module)] {
        for (end, separator) in [("::", "::"), ("/", "/"), ("\\", "\\"), ("", ".")] {
            line = line.replace(&format!("{{{mark}{end}}}"), &list.join(separator));
        }
    }
    line = line.replace("{name}", name);
    // An empty path leaves a separator alone, as in "use serde::::Value".
    for separator in ["::", "/", "\\", "."] {
        while line.contains(&separator.repeat(2)) {
            line = line.replace(&separator.repeat(2), separator);
        }
        for before in [" ", "\"", "'", "("] {
            line = line.replace(&format!("{before}{separator}"), before);
        }
        for after in [";", "\"", "'", " "] {
            line = line.replace(&format!("{separator}{after}"), after);
        }
    }
    Some(line)
}

#[derive(Debug, Clone)]
pub struct Scope {
    pub project: String,
    pub rank: u8,
    pub entry: Option<Entry>,
}

/// The projects of some catalogs of one repository: direct libraries, the repository, the
/// related libraries, then the standard libraries.
pub(super) fn scopes(catalogs: &[Catalog]) -> Vec<Scope> {
    let mut found: BTreeMap<String, Scope> = BTreeMap::new();
    let mut add = |project: &str, rank: u8, entry: Option<&Entry>| {
        let scope = found.entry(project.to_string()).or_insert(Scope { project: project.to_string(), rank, entry: entry.cloned() });
        scope.rank = scope.rank.min(rank);
    };
    for catalog in catalogs {
        if !catalog.project.is_empty() {
            add(&catalog.project, 1, None);
        }
        // A library from a registry in another version than the one of the build comes after the
        // build's own: an agent asked for it to compare, and the code uses the other.
        let built: Vec<(&str, &str)> = catalog.libraries.iter().filter(|e| e.direct && !e.resolved).map(|e| (e.ecosystem.as_str(), e.name.as_str())).collect();
        for entry in &catalog.libraries {
            if let Some(project) = &entry.project {
                let other_version = entry.resolved && built.contains(&(entry.ecosystem.as_str(), entry.name.as_str()));
                let rank = if entry.standard {
                    3
                } else if other_version {
                    2
                } else if entry.direct || entry.resolved {
                    0
                } else {
                    2
                };
                add(project, rank, Some(entry));
            }
        }
        for entry in catalog.related.iter().filter(|e| e.project.is_some()) {
            add(entry.project.as_deref().unwrap_or_default(), 2, Some(entry));
        }
    }
    let mut list: Vec<Scope> = found.into_values().collect();
    list.sort_by_key(|s| s.rank);
    list
}

/// What the look into a source that was indexed for the name gave.
enum Filled {
    /// The whole answer of the lookup.
    Answer(Found),
    /// A line for the answer, and the project that the text search reads too.
    Note(String, Option<Box<Scope>>),
}

/// The answer of a lookup that found definitions: the closest ones, and how many there are.
fn definitions_found(name: &str, hits: &[(u8, usize, &Scope, Row)], is_cut: bool, projects: usize, indexed_note: Option<&str>) -> Found {
    let with_hits: std::collections::BTreeSet<&str> = hits.iter().map(|h| h.2.project.as_str()).collect();
    let note = indexed_note.map(|n| format!(" Code index: {n}")).unwrap_or_default();
    let least = if is_cut { "at least " } else { "" };
    let mut out = format!("Code lookup \"{name}\": {least}{} definitions in {} of {projects} projects, the closest first.{note}\n", hits.len(), with_hits.len());
    for (_, _, scope, row) in hits.iter().take(MOST_HITS) {
        out += &describe(scope, row);
    }
    if hits.len() > MOST_HITS {
        out += &format!("  {least}{} more. To see fewer, give a longer name, or the class or module in front of it.\n", hits.len() - MOST_HITS);
    }
    out += "Read one with mcp__web__get_code_snippet (project and the qualified name) or code_show.\n";
    Found::of(out, name, hits.iter().take(MOST_HITS).map(|(_, _, scope, row)| (*scope, row)))
}

/// What a lookup found.
#[derive(Debug, Default)]
pub struct Found {
    /// The text for the agent.
    pub text: String,
    /// The definitions in the text that have the name itself, and no longer one.
    pub named: Vec<Place>,
}

/// Where a definition is.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub project: String,
    pub file: String,
    pub name: String,
}

impl Found {
    fn text(text: String) -> Found {
        Found { text, named: Vec::new() }
    }

    /// The answer `text`, which shows these definitions. Those with the same letters in another case count only if no
    /// other one is there.
    fn of<'a>(text: String, name: &str, shown: impl Iterator<Item = (&'a Scope, &'a Row)> + Clone) -> Found {
        let place = |(scope, row): (&Scope, &Row)| Place { project: scope.project.clone(), file: row.file.clone(), name: row.name.clone() };
        let with = |is_named: &dyn Fn(&Row) -> bool| shown.clone().filter(|(_, row)| is_named(row)).map(place).collect::<Vec<_>>();
        let forms: [&dyn Fn(&Row) -> bool; 3] = [&|row| row.name == name, &|row| row.name == names::stem(name), &|row| names::is_same(&row.name, name)];
        Found { text, named: forms.into_iter().map(with).find(|places| !places.is_empty()).unwrap_or_default() }
    }
}

/// The answer of a lookup that found no definition: the files with the text of the name, if there are some.
fn only_text_found(name: &str, filled: &str, files: &str, projects: usize) -> String {
    if files.is_empty() {
        return format!(
            "Code lookup \"{name}\": no definition and no text in the {projects} projects of this repository. The name is wrong, or its library is not indexed. Index it with code_index and the library name.\n"
        );
    }
    format!("Code lookup \"{name}\": {filled}no definition has this name. These files hold the text:\n{files}")
}

/// The import line that the provider gave for the name, or for all names of its file.
fn known_line<'a>(entry: &'a Entry, row: &Row) -> Option<&'a String> {
    let file = Path::new(&row.file).with_extension("").to_string_lossy().replace('/', ".");
    let own = row.qualified.strip_prefix(&file).and_then(|name| name.strip_prefix('.')).map(|name| name.split_once('#').map_or(name, |(plain, _)| plain));
    let of_name = entry.imports_of_names.iter().find(|(_, names)| names.iter().any(|name| Some(name.as_str()) == own));
    let of_file = || entry.imports.iter().find(|(_, files)| files.iter().any(|file| file.as_os_str() == row.file.as_str()));
    of_name.map(|(line, _)| line).or_else(|| of_file().map(|(line, _)| line))
}

pub fn describe(scope: &Scope, row: &Row) -> String {
    let mut text = format!("  {} ({}) in {}: {}\n", row.qualified, row.kind, scope.project, row.file);
    if let Some(line) = scope.entry.as_ref().and_then(|entry| known_line(entry, row)) {
        text += &format!("    {line}\n");
    } else if is_type(&row.kind) {
        match scope.entry.as_ref().and_then(|e| import_line(e, &row.file, &row.name)) {
            Some(line) => text += &format!("    {line}\n"),
            None if row.qualified != row.name && scope.entry.is_some() => text += &format!("    qualified name: {}\n", row.qualified),
            None => {}
        }
    }
    text
}

impl Indexer {
    /// The definitions of a name in these scopes, as (quality, index of the scope, row): the same name counts
    /// more than a type, and a type more than the qualified name that was asked for. The smallest is the best.
    /// Also whether there are more of them.
    async fn definitions(self: &Arc<Self>, scopes: &[Scope], name: &str, wanted: &str) -> (Vec<(u8, usize, Row)>, bool) {
        let lower = names::stem(name).to_lowercase();
        let qualified = names::parts(wanted).join(".").to_lowercase();
        let (mut hits, mut is_cut) = (Vec::new(), false);
        for (at, found) in self.named(scopes, name, wanted, true).await {
            is_cut |= found.is_cut;
            for row in found.rows.into_iter().filter(|r| r.name.to_lowercase().contains(&lower)) {
                let exact = !names::is_same(&row.name, name);
                let quality = u8::from(exact) * SIMILAR + u8::from(!is_type(&row.kind)) * 2 + u8::from(!is_qualified(&row, &qualified));
                hits.push((quality, at, row));
            }
        }
        (hits, is_cut)
    }

    /// Search all projects of these catalogs for a name: definitions first, then text.
    /// `home` is the shared git folder of the repository, whose record of sources picks the
    /// ref of each source. See [`super::links`].
    pub async fn lookup(self: &Arc<Self>, catalogs: &[Catalog], home: Option<&Path>, raw: &str) -> Result<Found> {
        let Some(name) = plain_name(raw) else { anyhow::bail!("give a name, such as a class, a function or an annotation") };
        let mut scopes = scopes(catalogs);
        if scopes.is_empty() {
            anyhow::bail!("this repository has no index yet. Run: scratchcrew index");
        }
        // The source repositories that agents indexed, whole or one folder each, come last, at
        // one ref each.
        let libraries: Vec<super::Entry> = catalogs.iter().flat_map(|c| c.libraries.iter().cloned()).collect();
        let (sources, notes) = self.sources_for(home, &libraries);
        for source in &sources {
            if !scopes.iter().any(|s| s.project == source.project) {
                scopes.push(Scope { project: source.project.clone(), rank: 4, entry: None });
            }
        }
        let notes: String = notes.iter().map(|n| format!("Note: {n}\n")).collect();
        let wanted = raw.trim().trim_start_matches('@');
        let plain = names::stem(&name);
        let (mut found, mut is_cut) = self.definitions(&scopes, &name, wanted).await;
        // The name can be in a library of the build that is not in the index yet, also if other names contain it
        // or differ in capital letters, as a type and a method that gives one. A lookup from one work tree
        // indexes that library first, as code_find does.
        let mut indexed_note = None;
        if found.iter().all(|(_, _, row)| row.name != name && row.name != plain)
            && let [catalog] = catalogs
        {
            let (new, note) = self.index_holders(&catalog.root, &scopes, plain, &mut None).await;
            indexed_note = note;
            if !new.is_empty() {
                let first = scopes.len();
                scopes.extend(new);
                let (more, more_cut) = self.definitions(scopes.get(first..).unwrap_or_default(), &name, wanted).await;
                found.extend(more.into_iter().map(|(q, at, row)| (q, at + first, row)));
                is_cut |= more_cut;
            }
        }
        // A capital letter or a sign says that the name is meant as it is written. Else it can be a guess, and a type is
        // the better answer.
        let is_meant = name.contains(|c: char| c.is_uppercase() || !c.is_alphanumeric() && c != '_');
        found.sort_by_key(|(quality, at, row)| {
            let is_other = row.name != name;
            (*quality & SIMILAR, is_meant && is_other, *quality, is_other, scopes.get(*at).map(|scope| scope.rank), *at, row.qualified.len())
        });
        let hits: Vec<(u8, usize, &Scope, Row)> = found.into_iter().filter_map(|(q, at, row)| Some((q, at, scopes.get(at)?, row))).collect();
        if !hits.is_empty() {
            return Ok(definitions_found(&name, &hits, is_cut, scopes.len(), indexed_note.as_deref()));
        }
        let filled = match self.from_a_filled_source(plain, &sources, indexed_note).await {
            Filled::Answer(answer) => return Ok(answer),
            Filled::Note(note, scope) => {
                scopes.extend(scope.map(|scope| *scope));
                note
            }
        };
        let text = self.text_search(&scopes, plain).await;
        Ok(Found::text(only_text_found(&name, &filled, &text, scopes.len()) + &notes))
    }

    /// A partly indexed source can hold the name in a folder that is not indexed yet. Index that
    /// folder first, then answer from the index.
    async fn from_a_filled_source(self: &Arc<Self>, name: &str, sources: &[super::source::Indexed], indexed_note: Option<String>) -> Filled {
        let lower = name.to_lowercase();
        match self.fill(name, sources).await {
            Some(Ok((note, project))) => {
                let scope = Scope { project, rank: 4, entry: None };
                let found: Vec<Row> = self.named(std::slice::from_ref(&scope), name, name, true).await.into_iter().flat_map(|(_, found)| found.rows).collect();
                let exact: Vec<&Row> = found.iter().filter(|r| r.name.to_lowercase().contains(&lower)).collect();
                if exact.is_empty() {
                    return Filled::Note(format!("{note}\n"), Some(Box::new(scope)));
                }
                let mut out = format!("Code lookup \"{name}\": {note}\n{} definitions in {}.\n", exact.len(), scope.project);
                for row in exact.iter().take(MOST_HITS) {
                    out += &describe(&scope, row);
                }
                out += "Read one with mcp__web__get_code_snippet (project and the qualified name) or code_show.\n";
                Filled::Answer(Found::of(out, name, exact.iter().take(MOST_HITS).map(|row| (&scope, *row))))
            }
            // The folder is not indexed now. The files that hold the text still help.
            Some(Err(note)) => Filled::Note(format!("no definition in the indexed projects. {note}\n"), None),
            None => Filled::Note(indexed_note.map(|note| format!("no definition in the indexed projects. {note}\n")).unwrap_or_default(), None),
        }
    }

    async fn text_search(self: &Arc<Self>, scopes: &[Scope], name: &str) -> String {
        let limit = Arc::new(tokio::sync::Semaphore::new(AT_ONCE * 2));
        let mut running = tokio::task::JoinSet::new();
        for (at, scope) in scopes.iter().enumerate() {
            let (me, limit, project, name) = (self.clone(), limit.clone(), scope.project.clone(), name.to_string());
            running.spawn(async move {
                let _turn = limit.acquire().await;
                let input = json!({"project": project, "pattern": name, "limit": 3, "mode": "files"});
                (at, project, me.graph("search_code", input).await.unwrap_or_default())
            });
        }
        let mut answers = running.join_all().await;
        answers.sort_by_key(|a| a.0);
        let mut out = String::new();
        for (_, project, answer) in answers {
            let files = text_files(&answer);
            if !files.is_empty() {
                out += &format!("  {project}: {}\n", files.into_iter().take(3).collect::<Vec<_>>().join(", "));
            }
        }
        out
    }

    /// What a lookup searches: the catalog of the work tree `tree` if it has one. Else the
    /// libraries of all work trees of the repository whose shared git folder is `home`, but
    /// not the projects of these work trees, which can be old copies of other workers.
    pub fn lookup_catalogs(&self, tree: Option<&Path>, home: &Path) -> Vec<Catalog> {
        if let Some(catalog) = tree.and_then(|t| self.catalog(t)) {
            return vec![catalog];
        }
        self.catalogs_of(home).into_iter().map(|c| Catalog { project: String::new(), ..c }).collect()
    }

    pub fn catalogs_of(&self, home: &Path) -> Vec<Catalog> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(self.layout().repos()).into_iter().flatten().flatten() {
            let Some(catalog) = super::read_json::<Catalog>(&entry.path()) else { continue };
            if super::git_home(&catalog.root).is_ok_and(|h| h == home) {
                found.push(self.with_related(catalog));
            }
        }
        found
    }
}

pub(super) fn text_files(answer: &Value) -> Vec<String> {
    #[derive(Default, Deserialize)]
    struct Files {
        #[serde(default)]
        files: Vec<String>,
    }
    let mut out: Vec<String> = Vec::new();
    for file in Files::deserialize(answer).unwrap_or_default().files {
        if !file.is_empty() && !out.contains(&file) {
            out.push(file);
        }
    }
    out
}

impl Indexer {
    /// The libraries of the build of `tree` that no project of `scopes` covers and that hold a
    /// file named `name`, indexed now, as scopes to search. The one rule of `code_find` and
    /// `code_lookup` for a name in a library that is not in the index yet. `known` keeps the
    /// libraries of the build for the next name. With `answer_within`, a job that takes longer
    /// goes on after the answer, and the note says so.
    pub(crate) async fn index_holders(self: &Arc<Self>, tree: &Path, scopes: &[Scope], name: &str, known: &mut Option<Vec<Library>>) -> (Vec<Scope>, Option<String>) {
        if known.is_none() {
            *known = Some(self.libraries(tree, None).await.0);
        }
        let holders: Vec<Library> = known.iter().flatten().filter(|l| !scopes.iter().any(|s| s.project == l.project())).filter(|l| holds(l, name)).take(2).cloned().collect();
        if holders.is_empty() {
            return (Vec::new(), None);
        }
        let asked: Vec<String> = holders.iter().map(Library::project).collect();
        let (me, at, wanted) = (self.clone(), tree.to_path_buf(), asked.clone());
        let job = tokio::spawn(async move { me.build_missing(&at, &wanted).await });
        let built = match self.time_left() {
            Some(limit) => match tokio::time::timeout(limit, job).await {
                Ok(done) => done,
                Err(_) => {
                    let note = format!("The library {} holds a file named {name} and is being indexed now. Look the name up again in a few minutes.", asked.join(", "));
                    return (Vec::new(), Some(note));
                }
            },
            None => job.await,
        };
        match built {
            Ok(Ok(catalog)) => {
                let new = self::scopes(&[catalog]).into_iter().filter(|s| asked.contains(&s.project)).map(|s| Scope { rank: 0, ..s }).collect();
                (new, Some(format!("indexed the library {} for this name.", asked.join(", "))))
            }
            Ok(Err(e)) => (Vec::new(), Some(format!("the library {} holds a file named {name}, but its index failed: {}", asked.join(", "), short(&format!("{e:#}"))))),
            Err(e) => (Vec::new(), Some(format!("the index of {} stopped: {e}", asked.join(", ")))),
        }
    }
}

impl Indexer {
    /// Where the names are defined, in the repository and in its libraries. Only types and annotations
    /// count, because only they need an import. A name in small letters is a function or a common word
    /// such as "get", and the answer would list many places that do not help.
    pub async fn find(self: &Arc<Self>, tree: &Path, names: &[String]) -> Result<String> {
        let catalog = self.catalog(tree).context("this repository has no index yet. Run: scratchcrew index")?;
        if let Some(lender) = &catalog.lender
            && self.reads_lender(&catalog).await
        {
            let found = self.find_in(tree, &catalog, names).await;
            if let (true, Ok(found)) = (self.borrows(&catalog), super::takeover::mapped(&found, lender, tree)) {
                return Ok(found);
            }
        }
        // The worker changed files since the last build of the graph of its work tree.
        let catalog = match self.own_graph(tree, true).await {
            Ok(own) => own,
            Err(e) if catalog.lender.is_none() => {
                tracing::debug!("cannot index {} again: {e:#}", tree.display());
                catalog
            }
            Err(e) => return Err(e),
        };
        Ok(self.find_in(tree, &catalog, names).await)
    }

    async fn find_in(self: &Arc<Self>, tree: &Path, catalog: &Catalog, names: &[String]) -> String {
        let mut scopes = scopes(std::slice::from_ref(catalog));
        let mut others: Option<Vec<Library>> = None;
        let mut out = String::new();
        for name in &type_names(names) {
            let mut lines = self.search(&scopes, name).await;
            if lines.is_empty() {
                let (new, _) = self.index_holders(tree, &scopes, name, &mut others).await;
                lines = self.search(&new, name).await;
                scopes.extend(new);
            }
            if !lines.is_empty() {
                out += &format!("Code index: \"{name}\" is defined here, the direct libraries first. Import it as shown.\n");
                out += &lines.iter().take(4).map(String::as_str).collect::<String>();
            } else {
                out += &format!("Code index: no project of the index defines a type \"{name}\". The name is wrong, or the library that has it is not indexed.\n");
            }
        }
        if out.contains("no project of the index defines") && !catalog.managed.is_empty() {
            out += "Code index: to find a library that the build does not have yet, run: scratchcrew artifacts WORD\n";
        }
        out
    }

    async fn search(self: &Arc<Self>, scopes: &[Scope], name: &str) -> Vec<String> {
        let mut lines = Vec::new();
        for (at, found) in self.named(scopes, name, name, false).await {
            let Some(scope) = scopes.get(at) else { continue };
            let rows = found.rows.into_iter().filter(|r| r.name == name && is_type(&r.kind));
            lines.extend(rows.take(2).map(|row| describe(scope, &row)));
        }
        lines
    }
}

/// The names that `find` looks up: the last part of a qualified name such as Serilog.Log or
/// serde::Deserialize, as a compiler or an agent writes it, and only names of types.
pub(super) fn type_names(names: &[String]) -> Vec<String> {
    let valid = |n: &String| !n.is_empty() && n.chars().all(|c| c.is_alphanumeric() || c == '_') && !n.starts_with(char::is_lowercase);
    names.iter().filter_map(|n| plain_name(n)).map(|n| names::stem(&n).to_string()).filter(valid).collect()
}

const MOST_HELD: u64 = 64 * 1024 * 1024;

/// True if the sources or the compiled files of a library have a type of this name. A provider
/// names one file, or a list of files in JSON. In an archive, a type is in a file of its own name
/// in some languages. Another compiled file, such as a library of .NET, keeps the names of its
/// types as plain text, so the name must appear there as a whole word.
fn holds(library: &Library, name: &str) -> bool {
    let files: Vec<PathBuf> = match (&library.source, &library.fetch) {
        (Some(source), _) => vec![source.clone()],
        (None, Some(fetch)) => serde_json::from_str(fetch).unwrap_or_else(|_| vec![PathBuf::from(fetch)]),
        (None, None) => Vec::new(),
    };
    files.iter().filter(|f| f.is_file()).any(|file| in_archive(file, name).unwrap_or_else(|| in_text(file, name)))
}

/// Whether an archive has a file of this name, or None for a file that is no archive.
fn in_archive(file: &Path, name: &str) -> Option<bool> {
    let zip = zip::ZipArchive::new(std::fs::File::open(file).ok()?).ok()?;
    let mut entries = zip.file_names().filter_map(Result::ok);
    Some(entries.any(|entry| entry.rsplit('/').next().and_then(|leaf| leaf.split_once('.')).is_some_and(|(stem, _)| stem == name)))
}

/// Whether a file has the name as a whole word: no letter, digit or `_` right before or after it.
fn in_text(file: &Path, name: &str) -> bool {
    let mut bytes = Vec::new();
    let Ok(read) = std::fs::File::open(file) else { return false };
    if std::io::Read::read_to_end(&mut std::io::Read::take(read, MOST_HELD), &mut bytes).is_err() || name.is_empty() {
        return false;
    }
    let word = |b: Option<&u8>| b.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
    let needle = name.as_bytes();
    bytes.windows(needle.len()).enumerate().any(|(at, window)| window == needle && !word(at.checked_sub(1).and_then(|b| bytes.get(b))) && !word(bytes.get(at + needle.len())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn the_version_of_the_build_comes_before_another_version_from_a_registry() {
        let entry = |version: &str, direct: bool, resolved: bool| Entry {
            ecosystem: "nuget".into(),
            name: "Newtonsoft.Json".into(),
            version: version.into(),
            direct,
            resolved,
            project: Some(format!("lib-nuget-Newtonsoft.Json-{version}")),
            ..Entry::default()
        };
        let other = Entry { name: "Polly".into(), project: Some("lib-nuget-Polly-8.0.0".into()), ..entry("8.0.0", false, true) };
        let catalog = Catalog { project: "repo".into(), libraries: vec![entry("12.0.3", false, true), entry("13.0.4", true, false), other], ..Catalog::default() };
        let order: Vec<String> = scopes(std::slice::from_ref(&catalog)).into_iter().map(|s| s.project).collect();
        let at = |p: &str| order.iter().position(|o| o == p).unwrap();
        assert!(at("lib-nuget-Newtonsoft.Json-13.0.4") < at("lib-nuget-Newtonsoft.Json-12.0.3"), "{order:?}");
        // A library from a registry that the build has in no version keeps its place with the direct ones.
        assert!(at("lib-nuget-Polly-8.0.0") < at("repo"), "{order:?}");
    }

    #[test]
    fn a_library_of_several_compiled_files_holds_the_types_that_they_name() {
        let dir = Folder::new("scratchcrew-holds");
        // A compiled library that keeps its names as plain text, as .NET does, and a jar.
        let dll = dir.join("Polly.Core.dll");
        std::fs::write(&dll, b"MZ\0\0<Module>\0Polly\0ResiliencePipelineBuilder\0RetryStrategyOptions`1\0").unwrap();
        let jar = dir.join("lib.jar");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&jar).unwrap());
        zip.start_file("io/demo/Widget.class", zip::write::SimpleFileOptions::default()).unwrap();
        zip.finish().unwrap();
        let fetch = serde_json::to_string(&[&dll, &jar]).unwrap();
        let library = Library { fetch: Some(fetch), ..Library::default() };
        for name in ["ResiliencePipelineBuilder", "RetryStrategyOptions", "Widget"] {
            assert!(holds(&library, name), "{name}");
        }
        for name in ["Resilience", "PipelineBuilder", "Gadget"] {
            assert!(!holds(&library, name), "{name} is only a part of a name, or no name");
        }
        // One archive as the fetch key, as a provider of Java gives it.
        assert!(holds(&Library { fetch: Some(jar.display().to_string()), ..Library::default() }, "Widget"));
    }

    #[test]
    fn a_name_loses_the_parts_that_languages_add() {
        for (raw, plain) in [
            ("@QuarkusTest", "QuarkusTest"),
            ("io.quarkus.test.junit.QuarkusTest", "QuarkusTest"),
            ("serde::de::Deserialize", "Deserialize"),
            ("List<String>", "List"),
            ("getValue()", "getValue"),
            ("  Foo[] ", "Foo"),
            ("Outer#inner", "inner"),
        ] {
            assert_eq!(plain_name(raw).as_deref(), Some(plain), "{raw}");
        }
        assert_eq!(plain_name("()"), None);
    }

    #[test]
    fn the_pattern_finds_a_name_in_any_case() {
        assert_eq!(any_case("aB_1"), "[aA][bB]_1");
        assert_eq!(any_case("a$"), "[aA]\\$");
        assert_eq!(any_case("a<<`[]= -\"'"), "[aA]<<`\\[\\]= -\"'");
    }

    #[test]
    fn rows_have_the_qualified_name_without_the_project() {
        // The form of codebase-memory-mcp 0.13.0. The columns can come in another order.
        let answer = json!({"cols": ["label", "name", "lines", "in", "out"], "total": 4, "groups": [
            {"qn_prefix": "lib-q-1.io.q.test", "file": "io/q/test/QuarkusTest.java", "rows": [["Class", "QuarkusTest", "11-16", 1, 4]]},
            {"qn_prefix": "lib-q-1.io.q.test.QuarkusTest.java", "file": "io/q/test/QuarkusTest.java", "rows": [["File", "__file__", "", 0, 2]]},
            {"qn_prefix": "lib-q-1.io.q.Facade", "file": "io/q/Facade.java", "rows": [["Method", "quarkusTest", "1-2", 0, 0], ["Method", "quarkusTest", "1-2", 0, 0], ["Field"]]},
            {"qn_prefix": "", "file": "top.py", "rows": [["Function", "main", "1-3", 0, 0]]}]});
        let found = rows(&answer, "lib-q-1");
        assert_eq!(found.len(), 3, "{found:?}");
        assert_eq!(found[0], Row { qualified: "io.q.test.QuarkusTest".into(), name: "QuarkusTest".into(), kind: "Class".into(), file: "io/q/test/QuarkusTest.java".into() });
        assert_eq!(found[1].qualified, "io.q.Facade.quarkusTest");
        assert_eq!(found[2].qualified, "main", "a symbol without a prefix keeps its name");
        assert!(rows(&json!("results: 1  (cols: qn label file lines in out)"), "lib-q-1").is_empty(), "text for people gives no rows");
        assert!(rows(&json!({"groups": [{"rows": [["Class", "A"]]}]}), "p").is_empty(), "rows without named columns are not guessed");
    }

    #[test]
    fn the_import_line_follows_the_form_of_the_provider() {
        let entry = |form: &str, skip: usize| Entry { import: Some(form.into()), import_skip: skip, ..Default::default() };
        let java = entry("import {folder}.{name};", 0);
        assert_eq!(import_line(&java, "io/q/test/QuarkusTest.java", "QuarkusTest").unwrap(), "import io.q.test.QuarkusTest;");
        assert_eq!(import_line(&entry("import {folder}.{name};", 1), "java.base/java/util/List.java", "List").unwrap(), "import java.util.List;");
        let rust = entry("use serde::{module::}::{name};", 1);
        assert_eq!(import_line(&rust, "src/de/mod.rs", "Deserialize").unwrap(), "use serde::de::Deserialize;");
        assert_eq!(import_line(&rust, "src/lib.rs", "Serialize").unwrap(), "use serde::Serialize;");
        let python = entry("from {module} import {name}", 0);
        assert_eq!(import_line(&python, "requests/models.py", "Response").unwrap(), "from requests.models import Response");
        assert_eq!(import_line(&python, "yaml/__init__.py", "safe_load").unwrap(), "from yaml import safe_load");
        let node = entry("import { {name} } from 'axios';", 0);
        assert_eq!(import_line(&node, "index.d.ts", "AxiosError").unwrap(), "import { AxiosError } from 'axios';");
        let go = entry("import \"example.org/lib/{folder/}\"", 0);
        assert_eq!(import_line(&go, "pkg/x.go", "X").unwrap(), "import \"example.org/lib/pkg\"");
        assert_eq!(import_line(&go, "x.go", "X").unwrap(), "import \"example.org/lib\"");
        let php = entry(r"use Acme\{folder\}\{name};", 1);
        assert_eq!(import_line(&php, "src/Log/Handler/Stream.php", "Stream").unwrap(), r"use Acme\Log\Handler\Stream;");
        assert_eq!(import_line(&php, "src/Logger.php", "Logger").unwrap(), r"use Acme\Logger;");
        let lua = entry("require(\"{module=init}\")", 0);
        for (file, line) in
            [("pl/init.lua", "require(\"pl\")"), ("socket/http.lua", "require(\"socket.http\")"), ("app/lib.lua", "require(\"app.lib\")"), ("index.lua", "require(\"index\")")]
        {
            assert_eq!(import_line(&lua, file, "X").unwrap(), line);
        }
        assert_eq!(import_line(&entry("use {module=init", 0), "a/init.lua", "X").unwrap(), "use {module=init", "a mark without its end stays");
        assert!(import_line(&Entry::default(), "a/B.java", "B").is_none());
    }

    #[test]
    fn a_line_of_a_file_is_shown_for_each_kind_of_name() {
        let imports = [("#include <math.h>".to_string(), vec!["usr/include/math.h".into(), "bits/calls.h".into()])].into();
        let scope = Scope { project: "lib-c".into(), rank: 0, entry: Some(Entry { imports, import: Some("use {name}".into()), ..Default::default() }) };
        let shown = |kind: &str, file: &str| describe(&scope, &Row { qualified: "a.PI".into(), name: "PI".into(), kind: kind.into(), file: file.into() });
        assert_eq!(shown("Macro", "usr/include/math.h"), "  a.PI (Macro) in lib-c: usr/include/math.h\n    #include <math.h>\n");
        assert_eq!(shown("Class", "bits/calls.h"), "  a.PI (Class) in lib-c: bits/calls.h\n    #include <math.h>\n");
        assert_eq!(shown("Class", "bits/other.h"), "  a.PI (Class) in lib-c: bits/other.h\n    use PI\n");
        assert_eq!(shown("Macro", "bits/other.h"), "  a.PI (Macro) in lib-c: bits/other.h\n");
    }

    #[test]
    fn a_line_of_a_name_counts_before_the_one_of_its_file() {
        let imports = [("#include <glob.h>".to_string(), vec!["glob.h".into(), "cstddef".into()])].into();
        let imports_of_names = [("#include <stddef.h>".to_string(), vec!["size_t".into()]), ("#include <cstddef>".to_string(), vec!["std.size_t".into()])].into();
        let entry = Entry { imports, imports_of_names, ..Default::default() };
        for (qualified, file, line) in [
            ("glob.size_t", "glob.h", Some("#include <stddef.h>")),
            ("a.bits.c++config.size_t#macro", "a/bits/c++config.h", Some("#include <stddef.h>")),
            ("cstddef.std.size_t", "cstddef", Some("#include <cstddef>")),
            ("glob.glob_t", "glob.h", Some("#include <glob.h>")),
            ("glob.glob_t.size_t", "glob.h", Some("#include <glob.h>")),
            ("bits.pool.Pool.size_t", "bits/pool.h", None),
        ] {
            let row = Row { qualified: qualified.into(), name: "size_t".into(), kind: "Type".into(), file: file.into() };
            assert_eq!(known_line(&entry, &row).map(String::as_str), line, "{qualified}");
        }
    }

    #[test]
    fn direct_libraries_come_first() {
        let entry = |project: &str, direct: bool, standard: bool| Entry { project: Some(project.into()), direct, standard, ..Default::default() };
        let catalog = Catalog {
            project: "repo".into(),
            libraries: vec![entry("std", true, true), entry("lib-a", true, false), entry("lib-t", false, false)],
            related: vec![entry("lib-near", false, false)],
            ..Default::default()
        };
        let order: Vec<String> = scopes(&[catalog]).into_iter().map(|s| s.project).collect();
        assert_eq!(order, ["lib-a", "repo", "lib-near", "lib-t", "std"]);
    }

    #[test]
    fn files_come_from_the_answer_in_json() {
        assert_eq!(text_files(&json!({"files": ["c/D.kt", "a/B.java", "c/D.kt", ""], "total_results": 3})), ["c/D.kt", "a/B.java"]);
        assert!(text_files(&json!({"cols": ["qn"], "rows": [], "total_results": 0})).is_empty());
        assert!(text_files(&json!("files: 1\n  - c/D.kt")).is_empty(), "text for people gives no files");
    }
}
