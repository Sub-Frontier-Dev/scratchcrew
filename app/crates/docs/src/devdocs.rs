//! Documentation from DevDocs (https://devdocs.io), an open collection of official documentations with
//! their versions. Each one is two files: its pages as HTML, and the titles of the pages.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use serde::Deserialize;

use super::sections::{self, Format};
use super::store::Page;
use scratchcrew_providers::registry::{self, Address};

/// One documentation of the collection.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Doc {
    /// Its name with the version, such as `python~3.14`.
    pub slug: String,
    /// The version that the slug names, or an empty text if the collection keeps only the newest one.
    #[serde(default)]
    pub version: Option<String>,
    /// The exact version of its pages.
    #[serde(default)]
    pub release: Option<String>,
    #[serde(default)]
    links: Option<Links>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Links {
    #[serde(default)]
    code: Option<String>,
}

impl Doc {
    /// The name without the version.
    pub(crate) fn name(&self) -> &str {
        self.slug.split('~').next().unwrap_or(&self.slug)
    }

    /// The repository with the code of what it describes, if scratchcrew can read it.
    pub(crate) fn repository(&self) -> Option<&str> {
        self.links.as_ref()?.code.as_deref().map(|url| url.trim_end_matches('/')).filter(|url| url.starts_with("https://github.com/"))
    }

    /// The version that its pages describe.
    pub(crate) fn describes(&self) -> &str {
        [&self.release, &self.version].into_iter().flatten().map(String::as_str).find(|v| !v.is_empty()).unwrap_or_default()
    }

    fn is_of(&self, repository: &str) -> bool {
        let plain = |url: &str| url.trim_end_matches('/').trim_end_matches(".git").to_lowercase();
        self.links.as_ref().and_then(|l| l.code.as_deref()).is_some_and(|code| plain(code) == plain(repository))
    }
}

/// How well pages for one version fit another version of a library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Fit {
    /// Another major version, or unknown.
    Other,
    /// The same major version.
    Major,
    /// The same major and minor version: the pages can differ only in corrections.
    Minor,
}

pub(crate) fn fit(pages: &str, library: &str) -> Fit {
    let numbers = |version: &str| -> Vec<u64> { version.split(|c: char| !c.is_ascii_digit()).filter(|n| !n.is_empty()).take(2).filter_map(|n| n.parse().ok()).collect() };
    match (&numbers(pages)[..], &numbers(library)[..]) {
        ([a, b], [c, d]) if a == c && b == d => Fit::Minor,
        // Pages for a whole major version hold for each of its versions.
        ([a], [c, ..]) if a == c => Fit::Minor,
        ([a, ..], [c, ..]) if a == c => Fit::Major,
        _ => Fit::Other,
    }
}

/// Where DevDocs lies. A test names a folder with the same files.
struct Place {
    list: Address,
    pages: Address,
}

fn place() -> Place {
    match std::env::var("SCRATCHCREW_DEVDOCS_URL").ok().filter(|v| !v.is_empty()) {
        Some(url) => Place { list: Address::new(&url).at("docs.json"), pages: Address::new(&url) },
        None => Place { list: Address::new("https://devdocs.io/docs.json"), pages: Address::new("https://documents.devdocs.io") },
    }
}

/// All documentations of the collection.
pub(crate) fn list() -> Result<Vec<Doc>> {
    let url = place().list;
    registry::json(&url)?.with_context(|| format!("DevDocs has no list at {url}"))
}

/// The documentation of a project, by the address of its repository or by its name in the collection, in
/// the version that fits a library best.
pub(crate) fn choose<'a>(docs: &'a [Doc], wanted: Wanted, version: &str) -> Option<(&'a Doc, Fit)> {
    // An older version can name an earlier address of the repository, so its name decides.
    let name = match wanted {
        Wanted::Repository(url) => docs.iter().find(|doc| doc.is_of(url))?.name(),
        Wanted::Name(name) => name,
    };
    let fits = |doc: &Doc| fit(doc.describes(), version).max(fit(doc.version.as_deref().unwrap_or_default(), version));
    // The list has the newest version of each documentation first, and the first of the best counts.
    docs.iter().filter(|doc| doc.name() == name).map(|doc| (doc, fits(doc))).rev().max_by_key(|(_, fit)| *fit)
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Wanted<'a> {
    Repository(&'a str),
    Name(&'a str),
}

#[derive(Deserialize)]
struct Titles {
    entries: Vec<Title>,
}

#[derive(Deserialize)]
struct Title {
    name: String,
    path: String,
}

/// The pages of a documentation. Those whose path starts with a text of `skip` stay out.
pub(crate) fn read(doc: &Doc, skip: &[String]) -> Result<Vec<Page>> {
    let base = place().pages.at(&doc.slug);
    let absent = || format!("DevDocs has no pages of {}", doc.slug);
    let titles: Titles = registry::json(&base.at("index.json"))?.with_context(absent)?;
    let pages: BTreeMap<String, String> = registry::json(&base.at("db.json"))?.with_context(absent)?;
    let names: BTreeMap<&str, &str> = titles.entries.iter().rev().map(|t| (t.path.as_str(), t.name.as_str())).collect();
    let pages = pages.iter().filter(|(path, _)| !skip.iter().any(|s| path.starts_with(s)));
    Ok(pages.map(|(path, html)| page(path, names.get(path.as_str()).copied().unwrap_or(path), html)).collect())
}

fn page(path: &str, name: &str, html: &str) -> Page {
    Page { path: path.to_string(), sections: sections::split(&scratchcrew_web::fetch::markdown(html), Format::Markdown, name) }
}

/// The pages of an archive with HTML, such as a Javadoc archive. Only the pages of classes and
/// packages count, not the lists of names beside them.
pub(crate) fn read_archive(archive: &std::path::Path) -> Result<Vec<Page>> {
    const LISTS: [&str; 9] = ["index", "allclasses", "allpackages", "overview", "help-doc", "constant-values", "deprecated-list", "serialized-form", "package-tree"];
    let open = || format!("cannot read {}", archive.display());
    let mut zip = zip::ZipArchive::new(std::fs::File::open(archive).with_context(open)?).with_context(open)?;
    let mut pages = Vec::new();
    for at in 0..zip.len() {
        let mut file = zip.by_index(at).with_context(open)?;
        let Ok(path) = file.name().map(|n| n.into_owned()) else { continue };
        let name = path.rsplit('/').next().unwrap_or(&path);
        let is_page = name.ends_with(".html") && !LISTS.iter().any(|l| name.starts_with(l)) && !path.contains("/class-use/") && !path.contains("index-files/");
        if !is_page || file.size() > LARGEST_PAGE {
            continue;
        }
        let mut html = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(&mut file, LARGEST_PAGE), &mut html).with_context(open)?;
        pages.push(page(&path, name.trim_end_matches(".html"), &String::from_utf8_lossy(&html)));
    }
    Ok(pages)
}

const LARGEST_PAGE: u64 = 4_000_000;

#[cfg(test)]
mod tests {
    use super::*;

    fn docs() -> Vec<Doc> {
        serde_json::from_str(
            r#"[{"slug":"shop~2","version":"2","release":"2.4.1","links":{"code":"https://github.com/shop/shop"}},
                {"slug":"shop~1.9","version":"1.9","release":"1.9.3","links":{"code":"https://github.com/shop/shop"}},
                {"slug":"shop~1.8","version":"1.8","release":"","links":{"code":"https://github.com/old/shop"}},
                {"slug":"pay","version":"","release":"3.1","links":{"home":"https://pay.example"}},
                {"slug":"bare"}]"#,
        )
        .unwrap()
    }

    #[test]
    fn the_version_that_fits_best_is_chosen() {
        let docs = docs();
        let of = |version| choose(&docs, Wanted::Repository("https://github.com/Shop/shop.git"), version).map(|(d, fit)| (d.slug.as_str(), fit));
        assert_eq!(of("1.9.7"), Some(("shop~1.9", Fit::Minor)));
        assert_eq!(of("1.8.0"), Some(("shop~1.8", Fit::Minor)));
        assert_eq!(of("2.0.0"), Some(("shop~2", Fit::Minor)));
        assert_eq!(of("1.2.0"), Some(("shop~1.9", Fit::Major)));
        assert_eq!(of("7.0.0"), Some(("shop~2", Fit::Other)));
        assert_eq!(choose(&docs, Wanted::Name("pay"), "3.0.2").map(|(d, f)| (d.describes(), f)), Some(("3.1", Fit::Major)));
        assert!(choose(&docs, Wanted::Repository("https://github.com/other/shop"), "1.0").is_none());
    }

    #[test]
    fn a_page_becomes_sections() {
        let html = r#"<h1>Pay</h1><p>An order is paid with a card or with a voucher.</p><h2>Cards</h2><p>Each card needs its number and its code.</p><pre><code>order.pay(card)</code></pre>"#;
        let page = page("guide/pay", "Pay", html);
        assert_eq!(page.sections.iter().map(|s| s.trail.join(" > ")).collect::<Vec<_>>(), ["Pay", "Pay > Cards"]);
        assert!(page.sections[1].text.contains("order.pay(card)"));
    }
}
