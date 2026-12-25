//! Documentation from the repository of a project, at the tag of one version. Only the pages and the
//! examples that they include are downloaded, not the whole repository.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Context, Result, bail};

use super::LEAST_PAGES;
use super::includes::{self, Files, Include};
use super::sections::{self, Format};
use super::store::Page;
use scratchcrew_index::index::source::{self, Source};

/// More pages are a whole site in many languages, or no documentation.
const MOST_PAGES: usize = 12_000;
/// Older projects keep a whole book in one file.
const LARGEST_PAGE: u64 = 8_000_000;

/// The state of a repository that describes a version best.
pub(crate) struct State {
    /// None if the repository has no tag for the version, and this is its newest state.
    pub tag: Option<String>,
    /// The start of the commit of the newest state.
    pub newest: String,
}

/// What a download gave.
pub(crate) struct Found {
    pub pages: Vec<Page>,
    /// The address for people before the path of a page.
    pub base: String,
    /// The repository has no folder with documentation, or only a short text in it.
    pub only_readme: bool,
}

/// The tag of a version. Projects write `1.2.0`, `v1.2.0`, `name-1.2.0` or `v1.2` for `1.2.0`. In a
/// repository with several libraries, `names` picks the tag of the right one.
pub(crate) fn tag_for<'a>(tags: &'a [String], version: &str, names: &[&str]) -> Option<&'a str> {
    // Older versions of some Java projects end in a word that the tag can have or not.
    let version = version.trim_start_matches('v').trim_end_matches(".RELEASE").trim_end_matches(".Final").trim_end_matches(".GA");
    if !version.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let short = version.strip_suffix(".0");
    let underscored = version.replace('.', "_");
    // Some packages have a variant after the version, such as 33.4.8-jre. A release candidate is another version.
    let release = version
        .split_once('-')
        .filter(|(_, variant)| {
            !["rc", "alpha", "beta", "snapshot", "pre", "dev", "m", "cr"]
                .iter()
                .any(|u| variant.to_lowercase().trim_end_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '-') == *u)
        })
        .map(|(release, _)| release);
    for wanted in [Some(version), short, Some(underscored.as_str()), release].into_iter().flatten() {
        let fits = |tag: &&String| {
            let start = ["_RELEASE", ".RELEASE", ".Final", ".GA"].iter().fold(tag.as_str(), |tag, end| tag.trim_end_matches(end)).strip_suffix(wanted);
            start
                .filter(|s| s.is_empty() || !s.ends_with(|c: char| c.is_ascii_digit() || c == '.'))
                .map(|s| s.trim_end_matches('v').trim_end_matches(['-', '_', '@', '/']).to_string())
        };
        let found: Vec<(&String, String)> = tags.iter().filter_map(|t| fits(&t).map(|start| (t, start))).collect();
        let named = |start: &str| names.iter().any(|n| n.eq_ignore_ascii_case(start));
        // Some repositories leave their own name out, such as session-v0.10.0 for actix-session.
        let ends = |start: &str| !start.is_empty() && names.iter().any(|n| n.to_lowercase().ends_with(&format!("-{}", start.to_lowercase())));
        let best = found
            .iter()
            .find(|(_, s)| named(s))
            .or_else(|| found.iter().find(|(_, s)| ends(s)))
            .or_else(|| found.iter().find(|(_, s)| ["", "rel", "release", "version"].contains(&s.as_str())))
            .or_else(|| found.iter().min_by_key(|(t, _)| t.len()));
        if let Some((tag, _)) = best {
            return Some(tag);
        }
    }
    None
}

/// Folders that hold documentation by their name.
fn is_docs_folder(name: &str) -> bool {
    let name = name.to_lowercase();
    ["doc", "docs", "documentation", "site", "website", "guide", "guides", "manual", "book", "reference", "topics", "asciidoc"].contains(&name.as_str())
        || name.ends_with("-docs")
        || name.ends_with("-documentation")
}

/// The name of a repository for people. A name such as `docs` tells nothing without its owner.
pub(crate) fn title(place: &str) -> &str {
    let (above, name) = place.rsplit_once('/').unwrap_or(("", place));
    if is_docs_folder(name) { place.get(above.rfind('/').map_or(0, |at| at + 1)..).unwrap_or(place) } else { name }
}

/// Folders below the documentation whose pages are old, for contributors or no pages at all.
pub(super) fn is_left_out(name: &str) -> bool {
    let name = name.to_lowercase();
    let words = [
        "test",
        "tests",
        "node_modules",
        "vendor",
        "third_party",
        "blog",
        "archive",
        "archived",
        "versioned_docs",
        "i18n",
        "locales",
        "translations",
        "changelog",
        "changelogs",
        "release-notes",
        "releasenotes",
        "templates",
        "fixtures",
        "rfcs",
        "adr",
    ];
    name.starts_with('.') || words.contains(&name.as_str())
}

/// A folder for one language of people, such as `zh` or `pt-BR`.
pub(super) fn is_language(name: &str) -> bool {
    let (first, rest) = name.split_once(['-', '_']).unwrap_or((name, ""));
    first.len() == 2 && first.chars().all(|c| c.is_ascii_lowercase()) && (rest.is_empty() || (2..=4).contains(&rest.len()) && rest.chars().all(|c| c.is_ascii_alphabetic()))
}

/// The pages among the files of a repository. With `folders`, all pages below them. A version that keeps
/// its pages elsewhere has none there, as projects move them. Then, and without `folders`, it is the
/// pages below folders that have the name of a documentation. If these are only notes for
/// contributors, it is the pages at the top. A folder for a language of people counts only for English, if
/// English has one beside it.
pub(crate) fn pages<'a>(paths: &'a [String], folders: &[String]) -> Vec<&'a str> {
    let all: Vec<&str> = paths.iter().map(String::as_str).filter(|p| Format::of(p).is_some()).collect();
    let listed: Vec<&str> = all.iter().copied().filter(|p| folders.iter().any(|f| p.strip_prefix(f.trim_matches('/')).is_some_and(|rest| rest.starts_with('/')))).collect();
    if !listed.is_empty() {
        return listed;
    }
    let folders_of = |path: &'a str| -> Vec<&'a str> {
        let mut parts: Vec<&str> = path.split('/').collect();
        parts.pop();
        parts
    };
    let english: BTreeSet<Vec<&str>> = all.iter().map(|p| folders_of(p)).filter_map(|f| f.iter().position(|n| *n == "en").map(|at| f.iter().take(at).copied().collect())).collect();
    let is_foreign =
        |folders: &[&str]| folders.iter().enumerate().any(|(at, name)| *name != "en" && is_language(name) && folders.get(..at).is_some_and(|above| english.contains(above)));
    let mut by_root: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for path in &all {
        let folders = folders_of(path);
        if folders.iter().any(|f| is_left_out(f)) || is_foreign(&folders) {
            continue;
        }
        if let Some(at) = folders.iter().position(|f| is_docs_folder(f)) {
            by_root.entry(folders.get(..=at).unwrap_or_default().join("/")).or_default().push(path);
        }
    }
    // Small folders count only if there is no other: they are mostly the notes of one example.
    let is_large = |pages: &Vec<&str>| pages.len() >= LEAST_PAGES;
    let has_large = by_root.values().any(is_large);
    let found: Vec<&str> = by_root.into_values().filter(|pages| !has_large || is_large(pages)).flatten().collect();
    if found.iter().any(|p| !is_note(p)) {
        return found;
    }
    all.into_iter().filter(|p| !p.contains('/') && !is_note(p)).collect()
}

/// A page for the people who work on a project or who move to a new version, by its file name.
fn is_note(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    ["changelog", "contributing", "code_of_conduct", "code-of-conduct", "security", "license", "maintain", "migrat", "governance", "releas", "roadmap", "pull_request", "issue"]
        .iter()
        .any(|n| name.starts_with(n))
}

/// The address for people before the path of a page, as far as the host is known.
fn base(source: &Source, reference: &str) -> String {
    let url = source.url.trim_end_matches(".git");
    match source.place.split('/').next() {
        Some("github.com") => format!("{url}/blob/{reference}/"),
        Some("gitlab.com") => format!("{url}/-/blob/{reference}/"),
        _ => format!("{} {reference} ", source.place),
    }
}

/// A page with its includes filled.
fn page(path: &str, text: &str, format: Format, read: impl Fn(&Include) -> Option<String>) -> Page {
    let mut full = String::with_capacity(text.len());
    for line in text.lines() {
        match includes::parse(line, format) {
            Some(include) => {
                if let Some(code) = read(&include).map(|t| includes::cut(&t, &include.part)).filter(|c| !c.is_empty()) {
                    let fence = if format == Format::Markdown { "```" } else { "" };
                    full += &format!("{fence}\n{code}\n{fence}\n");
                }
            }
            // A name that only the build of the documentation uses.
            None if format == Format::AsciiDoc && line.strip_prefix(':').is_some_and(|rest| rest.contains(':')) => {}
            None => {
                full += line;
                full.push('\n');
            }
        }
    }
    let name = path.rsplit('/').next().and_then(|n| n.rsplit_once('.')).map_or(path, |(name, _)| name);
    Page { path: path.to_string(), sections: sections::split(&full, format, name) }
}

/// Ask a repository for the state of a version, without a download. `home` is a folder for git.
pub(crate) async fn state(source: &Source, version: &str, names: &[&str], home: &Path) -> Result<State> {
    let listed = source::git(source, home, None, &["ls-remote", "--", &source.url, "HEAD", "refs/tags/*"]).await?;
    let lines: Vec<(&str, &str)> = listed.lines().filter_map(|l| l.split_once('\t')).collect();
    // A name with ^{} repeats the tag before it.
    let tags: Vec<String> = lines.iter().filter_map(|(_, name)| name.strip_prefix("refs/tags/")).filter(|tag| !tag.ends_with("^{}")).map(String::from).collect();
    let newest = lines.iter().find(|(_, name)| *name == "HEAD").map(|(commit, _)| commit.chars().take(12).collect());
    Ok(State { tag: tag_for(&tags, version, names).map(String::from), newest: newest.with_context(|| format!("{} is empty", source.place))? })
}

/// Download the documentation of one state into the empty folder `work`, and read it.
pub(crate) async fn fetch(source: &Source, state: &State, folders: &[String], work: &Path) -> Result<Found> {
    let home = work.parent().unwrap_or(work);
    let at = work.to_string_lossy().into_owned();
    let git = async |arguments: &[&str]| source::git(source, home, Some(work), &[&["-C", &at], arguments].concat()).await;
    let tag = state.tag.as_deref();
    git(&["init", "--quiet"]).await?;
    git(&["remote", "add", "origin", &source.url]).await?;
    git(&["config", "extensions.partialClone", "origin"]).await?;
    let reference = tag.map_or("HEAD".to_string(), |tag| format!("refs/tags/{tag}"));
    git(&["fetch", "--quiet", "--filter=blob:none", "--depth", "1", "--no-tags", "--no-recurse-submodules", "origin", &reference]).await?;
    let commit = git(&["rev-parse", "FETCH_HEAD"]).await?.trim().to_string();
    let commit = commit.as_str();
    let paths: Vec<String> = git(&["-c", "core.quotePath=false", "ls-tree", "-r", "--name-only", commit]).await?.lines().map(String::from).collect();
    let pages = pages(&paths, folders);
    if pages.is_empty() {
        bail!("{} has no documentation", source.place);
    }
    if pages.len() > MOST_PAGES {
        bail!("{} has {} pages, and scratchcrew reads at most {MOST_PAGES}", source.place, pages.len());
    }
    check_out(&git, commit, &pages).await?;
    let read = |path: &str| read_page(work, path);
    let mut texts: Vec<(&str, Format, String)> = Vec::new();
    for path in &pages {
        if let (Some(format), Some(text)) = (Format::of(path), read(path)) {
            texts.push((path, format, text));
        }
    }
    let files = Files::of(&paths);
    let wanted: BTreeSet<&str> =
        texts.iter().flat_map(|(page, format, text)| text.lines().filter_map(|l| includes::parse(l, *format)).filter_map(|i| files.find(page, &i)).collect::<Vec<_>>()).collect();
    if !wanted.is_empty() {
        let all: Vec<&str> = pages.iter().copied().chain(wanted).collect();
        check_out(&git, commit, &all).await?;
    }
    let shown = tag.unwrap_or(commit);
    let read_pages: Vec<Page> = texts.iter().map(|(path, format, text)| page(path, text, *format, |include| read(files.find(path, include)?))).collect();
    let only_readme = pages.iter().all(|p| !p.contains('/')) || super::is_thin(&read_pages);
    Ok(Found { pages: read_pages, base: base(source, shown), only_readme })
}

/// The text of a file of the checkout. A repository can hold a link to a file of this computer, so only
/// a plain file counts.
fn read_page(work: &Path, path: &str) -> Option<String> {
    let file = work.join(path);
    let is_inside = file.canonicalize().ok()?.starts_with(work.canonicalize().ok()?);
    let plain = std::fs::symlink_metadata(&file).is_ok_and(|m| m.is_file() && m.len() <= LARGEST_PAGE);
    (is_inside && plain).then(|| std::fs::read(&file).ok()).flatten().map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// Put only these files into the work tree. Git downloads them now, in one request.
async fn check_out(git: &impl AsyncFn(&[&str]) -> Result<String>, commit: &str, paths: &[&str]) -> Result<()> {
    // Folders with the endings of their files, as a list of all files can be longer than a command line.
    let pattern = |path: &&str| match path.rsplit_once('/') {
        Some((folder, name)) => format!("/{}/*{}", escaped(folder), name.rfind('.').and_then(|at| name.get(at..)).unwrap_or_default()),
        None => format!("/{}", escaped(path)),
    };
    let patterns: BTreeSet<String> = paths.iter().map(pattern).collect();
    let mut arguments = vec!["sparse-checkout", "set", "--no-cone", "--"];
    arguments.extend(patterns.iter().map(String::as_str));
    git(&arguments).await.context("cannot choose the pages")?;
    git(&["-c", "advice.detachedHead=false", "checkout", "--quiet", "--detach", commit]).await.context("cannot download the pages").map(drop)
}

/// A path as a pattern of git that means only itself.
fn escaped(path: &str) -> String {
    path.chars().flat_map(|c| if "*?[]\\!#".contains(c) { vec!['\\', c] } else { vec![c] }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_version_finds_its_tag_in_the_forms_of_real_projects() {
        let tags = strings(&["v7.1.0-RC2", "v7.1.0", "v17.1.0", "v3.0.0.RELEASE"]);
        assert_eq!(tag_for(&tags, "3.0.0.RELEASE", &[]), Some("v3.0.0.RELEASE"));
        assert_eq!(tag_for(&strings(&["5.3.18", "5.3.18.Final"]), "5.3.18.Final", &[]), Some("5.3.18"));
        assert_eq!(tag_for(&tags, "7.1.0", &[]), Some("v7.1.0"));
        assert_eq!(tag_for(&tags, "3.0.0", &[]), Some("v3.0.0.RELEASE"));
        assert_eq!(tag_for(&tags, "1.0", &[]), None);
        let workspace = strings(&["tokio-util-0.7.1", "tokio-1.54.1", "tokio-macros-1.54.1"]);
        assert_eq!(tag_for(&workspace, "1.54.1", &["tokio"]), Some("tokio-1.54.1"));
        assert_eq!(tag_for(&strings(&["pkg@2.0.1", "other@2.0.1"]), "2.0.1", &["pkg"]), Some("pkg@2.0.1"));
        assert_eq!(tag_for(&strings(&["v19.3"]), "19.3.0", &[]), Some("v19.3"));
        assert_eq!(tag_for(&strings(&["REL_1_2_3"]), "1.2.3", &[]), Some("REL_1_2_3"));
        assert_eq!(tag_for(&tags, "latest", &[]), None);
        let parts = strings(&["files-v0.10.0", "session-v0.10.0"]);
        assert_eq!(tag_for(&parts, "0.10.0", &["shop-session"]), Some("session-v0.10.0"));
        assert_eq!(tag_for(&strings(&["v33.4.8"]), "33.4.8-jre", &[]), Some("v33.4.8"));
        assert_eq!(tag_for(&strings(&["v33.4.8"]), "33.4.8-rc.1", &[]), None);
    }

    #[test]
    fn a_repository_with_a_common_name_is_shown_with_its_owner() {
        assert_eq!((title("github.com/shop/pay"), title("github.com/shop/docs"), title("docs")), ("pay", "shop/docs", "docs"));
    }

    #[test]
    fn pages_lie_in_the_folders_of_the_documentation() {
        let paths = strings(&[
            "README.md",
            "src/lib.rs",
            "docs/en/a.md",
            "docs/en/b.md",
            "docs/en/img.png",
            "docs/zh/a.md",
            "docs/pt-BR/a.md",
            "docs/en/ui/c.md",
            "docs/blog/old.md",
            "examples/docs/x.md",
            "core-docs/pages/a.adoc",
            "core-docs/pages/b.adoc",
            "core-docs/pages/c.adoc",
        ]);
        assert_eq!(pages(&paths, &[]), ["core-docs/pages/a.adoc", "core-docs/pages/b.adoc", "core-docs/pages/c.adoc", "docs/en/a.md", "docs/en/b.md", "docs/en/ui/c.md"]);
        assert_eq!(pages(&paths, &strings(&["docs/zh/"])), ["docs/zh/a.md"]);
        assert_eq!(pages(&strings(&["README.md", "CHANGELOG.md", "src/x.md"]), &[]), ["README.md"]);
        // Notes for the people who work on the project hide nothing.
        assert_eq!(pages(&strings(&["README.md", "docs/CONTRIBUTING.md", "docs/MIGRATION.md", "docs/code_of_conduct.md"]), &[]), ["README.md"]);
    }

    #[test]
    fn an_older_version_with_its_pages_elsewhere_still_has_them() {
        let folders = strings(&["framework-docs/modules/ROOT/pages"]);
        let one_book = strings(&["README.md", "src/asciidoc/index.adoc"]);
        assert_eq!(pages(&one_book, &folders), ["src/asciidoc/index.adoc"]);
        let moved = strings(&[
            "framework-docs/src/docs/asciidoc/core.adoc",
            "framework-docs/src/docs/asciidoc/web/mvc.adoc",
            "framework-docs/src/docs/asciidoc/web/rest.adoc",
            "src/docs/note.md",
        ]);
        assert_eq!(pages(&moved, &folders), moved[..3]);
        let now = strings(&["framework-docs/modules/ROOT/pages/a.adoc", "docs/other/b.md", "docs/other/c.md", "docs/other/d.md"]);
        assert_eq!(pages(&now, &folders), ["framework-docs/modules/ROOT/pages/a.adoc"]);
    }

    #[test]
    fn an_example_lands_in_the_section_that_includes_it() {
        let text = ":toc: left\n= Pay\nThis page shows how the customer of a shop pays an order.\n\n== By card\ninclude::{includes}/note.adoc[]\n[source,java]\n----\ninclude-code::./Card[tag=pay]\n----\n";
        let code = |include: &Include| (include.path == "./Card").then(|| "// tag::pay[]\norder.payByCard(number, code);\n// end::pay[]\n".to_string());
        let sections = super::page("docs/pay.adoc", text, Format::AsciiDoc, code).sections;
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[1].trail, ["Pay", "By card"]);
        assert!(sections[1].text.contains("order.payByCard(number, code);") && !sections[1].text.contains("include"));
        assert!(!sections[0].text.contains(":toc:"));
    }
}
