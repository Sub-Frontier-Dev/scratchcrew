//! Which pages of a website are the documentation of a library in one version. Everything here decides
//! from addresses alone, without a request.

use std::collections::{BTreeMap, BTreeSet};

use url::Url;

use crate::devdocs::{Fit, fit};
use crate::repository;

/// Parts of a path below which everything is documentation.
const WHOLE: [&str; 8] = ["doc", "docs", "documentation", "manual", "book", "reference", "userguide", "user-guide"];
/// Parts of a path that have others of this list beside them, such as `/guide` and `/api`.
const BESIDE: [&str; 11] = ["guide", "guides", "learn", "tutorial", "tutorials", "handbook", "getting-started", "api", "topics", "concepts", "examples"];
/// Parts of a website that tell nothing about how to use a library.
const OTHER: [&str; 22] = [
    "tag",
    "tags",
    "category",
    "categories",
    "author",
    "authors",
    "news",
    "events",
    "pricing",
    "careers",
    "community",
    "showcase",
    "sponsors",
    "search",
    "search.html",
    "genindex.html",
    "py-modindex.html",
    "_modules",
    "_sources",
    "login",
    "terms",
    "privacy",
];
/// Hosts that give each project a name of its own, so two names there are two websites.
const SHARED_HOSTS: [&str; 8] = ["github.io", "gitlab.io", "readthedocs.io", "netlify.app", "vercel.app", "pages.dev", "web.app", "gitbook.io"];

/// What a part of a path says about a version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Version<'a> {
    Number(&'a str),
    Newest,
    Unreleased,
}

fn version_of(part: &str) -> Option<Version<'_>> {
    let plain = part.to_lowercase();
    if ["latest", "stable", "current"].contains(&plain.as_str()) {
        return Some(Version::Newest);
    }
    if ["main", "master", "dev", "devel", "development", "next", "nightly", "edge", "canary", "unreleased"].contains(&plain.as_str()) || plain.contains("snapshot") {
        return Some(Version::Unreleased);
    }
    let number = part.strip_prefix(['v', 'V']).unwrap_or(part);
    // Some versions name a variant, such as 33.4.0-jre. Without a dot, it is a title such as 2-factor.
    let (digits, variant) = number.split_once('-').filter(|(digits, _)| digits.contains('.')).unwrap_or((number, ""));
    let is_number = digits.starts_with(|c: char| c.is_ascii_digit()) && digits.split('.').all(|n| n == "x" || !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    // A year, as in the address of an article.
    let is_year = number == part && number.len() == 4 && !number.contains('.');
    if !is_number || is_year {
        return None;
    }
    let is_early = ["rc", "alpha", "beta", "pre", "m", "cr"].contains(&variant.to_lowercase().trim_end_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '-'));
    Some(if is_early { Version::Unreleased } else { Version::Number(number) })
}

fn parts(path: &str) -> impl Iterator<Item = &str> {
    path.split('/').filter(|p| !p.is_empty())
}

fn is_one_of(list: &[&str], part: &str) -> bool {
    list.iter().any(|word| word.eq_ignore_ascii_case(part.trim_end_matches(".html")))
}

fn host(url: &Url) -> &str {
    url.host_str().unwrap_or_default().trim_start_matches("www.")
}

fn is_docs_host(url: &Url) -> bool {
    let first = host(url).split('.').next().unwrap_or_default();
    ["doc", "docs", "documentation", "learn", "guide", "manual", "devdocs"].contains(&first) || host(url).ends_with(".readthedocs.io")
}

/// True if an address names the documentation itself, and not only the home page of a project.
pub(crate) fn is_docs(url: &Url) -> bool {
    is_docs_host(url) || parts(url.path()).any(|p| is_one_of(&WHOLE, p) || is_one_of(&BESIDE, p) || version_of(p).is_some())
}

/// The part of the host that a project owns.
fn owner(url: &Url) -> String {
    let host = host(url);
    if SHARED_HOSTS.iter().any(|shared| host.ends_with(&format!(".{shared}"))) {
        return host.into();
    }
    let labels: Vec<&str> = host.split('.').collect();
    // Some countries have names such as example.co.uk.
    let takes = if matches!(labels.as_slice(), [_, .., second, last] if ["co", "com", "org", "net"].contains(second) && last.len() == 2) { 3 } else { 2 };
    labels.get(labels.len().saturating_sub(takes)..).unwrap_or_default().join(".")
}

/// The documentation that a home page links to, from its links with their texts.
pub(crate) fn docs_link(home: &Url, links: &[(Url, String)]) -> Option<Url> {
    let rank = |(url, text): &(Url, String)| -> Option<usize> {
        let is_named = ["docs", "documentation", "read the docs", "user guide", "reference documentation"].contains(&text.trim().to_lowercase().as_str());
        let is_own = owner(url) == owner(home);
        // Pages for a version that nobody can use yet.
        if parts(url.path()).any(|p| version_of(p) == Some(Version::Unreleased)) {
            return None;
        }
        // The host of the code has pages that are no documentation, such as a wiki or a folder.
        if !is_own && (!is_named || ["github.com", "gitlab.com", "docs.rs"].contains(&host(url))) || parts(url.path()).any(is_left_out) {
            return None;
        }
        let first = parts(url.path()).find_map(|p| if is_one_of(&WHOLE, p) { Some(0) } else { BESIDE.iter().position(|w| p.eq_ignore_ascii_case(w)).map(|at| at + 1) });
        if is_docs_host(url) || is_named { Some(0) } else { first }
    };
    let found = links.iter().filter_map(|link| rank(link).map(|rank| (rank, link.0.path().len(), &link.0)));
    found.min_by_key(|(rank, length, _)| (*rank, *length)).map(|(_, _, url)| url.clone())
}

/// The start of the paths of a documentation, from the address of one of its pages. All versions lie
/// below it.
pub(crate) fn scope(start: &Url) -> String {
    let mut all: Vec<&str> = parts(start.path()).collect();
    if !start.path().ends_with('/') && all.last().is_some_and(|last| last.contains('.') && version_of(last).is_none()) {
        all.pop();
    }
    let kept = if let Some(at) = all.iter().position(|p| version_of(p).is_some()) {
        at
    } else if let Some(at) = all.iter().rposition(|p| is_one_of(&WHOLE, p)) {
        at + 1
    } else if let Some(at) = all.iter().position(|p| is_one_of(&BESIDE, p)) {
        at
    } else {
        all.len()
    };
    all.iter().take(kept).fold("/".to_string(), |path, part| path + part + "/")
}

fn is_left_out(part: &str) -> bool {
    is_one_of(&OTHER, part) || OTHER.contains(&part) || repository::is_left_out(part)
}

/// True for a page, and false for a picture, an archive or data.
fn is_page(path: &str) -> bool {
    let last = path.rsplit('/').next().unwrap_or_default();
    match last.rsplit_once('.') {
        Some((_, ending)) => {
            ["html", "htm", "md", "mdx"].contains(&ending.to_lowercase().as_str()) || version_of(last).is_some() || ending.contains(|c: char| !c.is_ascii_alphanumeric())
        }
        None => true,
    }
}

/// The pages to read, and the version that their addresses name.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Chosen {
    pub pages: Vec<Url>,
    pub version: Option<String>,
    /// True if some pages are only for a certain version.
    pub has_versions: bool,
}

/// The pages below `scope` on the host of `start` that fit a version of the library best.
pub(crate) fn choose(all: &[Url], start: &Url, scope: &str, version: &str) -> Chosen {
    let mut pages: BTreeMap<String, Url> = BTreeMap::new();
    for url in all {
        let is_inside = host(url) == host(start) && (url.path().starts_with(scope) || format!("{}/", url.path()) == scope);
        let below = url.path().get(scope.len()..).unwrap_or_default();
        if is_inside && is_page(url.path()) && !parts(below).any(is_left_out) {
            let mut url = url.clone();
            url.set_fragment(None);
            url.set_query(None);
            pages.entry(url.path().trim_end_matches('/').to_string()).or_insert(url);
        }
    }
    let pages = without_translations(pages);
    let has_versions = pages.iter().any(|p| parts(p.path().get(scope.len()..).unwrap_or_default()).any(|part| matches!(version_of(part), Some(Version::Number(_)))));
    let (pages, version) = of_version(pages, scope, version);
    let has_word = |url: &Url| parts(url.path()).any(|p| is_one_of(&WHOLE, p) || is_one_of(&BESIDE, p));
    // A home page with articles and other pages beside its documentation.
    let is_mixed = !is_docs_host(start) && version.is_none() && !parts(scope).any(|p| is_one_of(&WHOLE, p)) && pages.iter().filter(|p| has_word(p)).count() >= super::LEAST_PAGES;
    let mut pages: Vec<Url> = pages.into_iter().filter(|p| !is_mixed || has_word(p)).collect();
    // The first pages of each part matter most if there are too many.
    pages.sort_by_cached_key(|p| (parts(p.path()).count(), p.path().to_string()));
    Chosen { pages, version, has_versions }
}

/// The pages without those that another page has in English.
fn without_translations(pages: BTreeMap<String, Url>) -> Vec<Url> {
    let paths: BTreeSet<String> = pages.keys().cloned().collect();
    let is_translation = |path: &str| {
        let all: Vec<&str> = path.split('/').collect();
        all.iter().enumerate().any(|(at, part)| {
            let with = |other: Option<&str>| all.iter().take(at).copied().chain(other).chain(all.iter().skip(at + 1).copied()).collect::<Vec<_>>().join("/");
            *part != "en" && repository::is_language(part) && (paths.contains(&with(None)) || paths.contains(&with(Some("en"))))
        })
    };
    pages.iter().filter(|(path, _)| !is_translation(path)).map(|(_, url)| url.clone()).collect()
}

/// The pages for a version: those that name it, else those without a version or of the newest one,
/// else those of the nearest version.
fn of_version(pages: Vec<Url>, scope: &str, wanted: &str) -> (Vec<Url>, Option<String>) {
    let named = |url: &Url| parts(url.path().get(scope.len()..).unwrap_or_default()).find(|p| version_of(p).is_some()).map(String::from);
    let mut by_name: BTreeMap<Option<String>, Vec<Url>> = BTreeMap::new();
    for page in pages {
        by_name.entry(named(&page)).or_default().push(page);
    }
    let rank = |name: &Option<String>, count: usize| match name.as_deref().map(version_of) {
        Some(Some(Version::Number(number))) => match fit(number, wanted) {
            Fit::Minor => 5,
            Fit::Major => 2,
            Fit::Other => 1,
        },
        // A page or two without a version are only the way to the versions.
        None if count >= super::LEAST_PAGES => 4,
        Some(Some(Version::Newest)) => 3,
        None | Some(None | Some(Version::Unreleased)) => 0,
    };
    let numbers = |name: &Option<String>| -> Vec<u64> {
        name.iter().flat_map(|n| n.split(|c: char| !c.is_ascii_digit())).filter_map(|n| if n.is_empty() { None } else { Some(n.parse().unwrap_or(u64::MAX)) }).collect()
    };
    let best = by_name.iter().max_by_key(|(name, pages)| (rank(name, pages.len()), numbers(name))).map(|(name, _)| name.clone());
    let Some(name) = best else { return (Vec::new(), None) };
    let pages = by_name.remove(&name).unwrap_or_default();
    let version = name.as_deref().and_then(version_of).and_then(|v| match v {
        Version::Number(number) => Some(number.to_string()),
        Version::Unreleased => name.clone(),
        Version::Newest => None,
    });
    (pages, version)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    fn chosen(start: &str, paths: &[&str], version: &str) -> (Vec<String>, Option<String>) {
        let start = url(start);
        let all: Vec<Url> = paths.iter().map(|p| start.join(p).unwrap()).collect();
        let found = choose(&all, &start, &scope(&start), version);
        (found.pages.iter().map(|p| p.path().to_string()).collect(), found.version)
    }

    #[test]
    fn the_scope_holds_all_versions_of_one_documentation() {
        for (start, expected) in [
            ("https://shop.example/", "/"),
            ("https://shop.example/docs/intro", "/docs/"),
            ("https://shop.example/docs/pay/latest/get-started/", "/docs/pay/"),
            ("https://docs.shop.example/en/stable/", "/en/"),
            ("https://docs.shop.example/pay/reference/cards/new.html", "/pay/reference/"),
            ("https://shop.example/guide/intro.html", "/"),
            ("https://shop.example/pay", "/pay/"),
            ("https://shop.example/pay/index.html", "/pay/"),
            ("https://shop.example/docs/2.4/cart", "/docs/"),
        ] {
            assert_eq!(scope(&url(start)), expected, "{start}");
        }
    }

    #[test]
    fn a_home_page_leads_to_its_documentation() {
        let home = url("https://www.shop.example/");
        let link = |address: &str, text: &str| (home.join(address).unwrap(), text.to_string());
        let found = |links: &[(Url, String)]| docs_link(&home, links).map(|u| u.to_string());
        let blog = link("/blog/docs/new", "Docs of 2.0");
        assert_eq!(found(&[blog.clone(), link("/api/cart", "API"), link("/guide/cards", "Cards"), link("/guide", "Start")]).as_deref(), Some("https://www.shop.example/guide"));
        assert_eq!(found(&[link("/guide", "Start"), link("https://docs.shop.example/", "Read more")]).as_deref(), Some("https://docs.shop.example/"));
        assert_eq!(found(&[link("https://shop.readthedocs.io/", "Documentation")]).as_deref(), Some("https://shop.readthedocs.io/"));
        assert_eq!(found(&[blog, link("https://other.example/docs", "A friend"), link("https://github.com/shop/shop/docs", "Docs"), link("/pricing", "Pricing")]), None);
        assert_eq!(
            found(&[link("/releases/snapshot-jre/docs", "Docs"), link("/next/docs", "Docs"), link("/releases/2.4/docs", "2.4")]).as_deref(),
            Some("https://www.shop.example/releases/2.4/docs")
        );
    }

    #[test]
    fn two_projects_on_a_shared_host_are_strangers() {
        assert_ne!(owner(&url("https://a.github.io/x")), owner(&url("https://b.github.io/x")));
        assert_eq!(owner(&url("https://docs.shop.co.uk")), owner(&url("https://www.shop.co.uk")));
    }

    #[test]
    fn the_pages_of_the_version_win() {
        let paths = ["/docs/a", "/docs/b", "/docs/c", "/docs/2.4/a", "/docs/v1.9/a", "/docs/3.0-SNAPSHOT/a", "/docs/next/a"];
        let of = |version| chosen("https://shop.example/docs/", &paths, version);
        assert_eq!(of("2.4.1"), (vec!["/docs/2.4/a".into()], Some("2.4".into())));
        assert_eq!(of("1.9.0"), (vec!["/docs/v1.9/a".into()], Some("1.9".into())));
        assert_eq!(of("3.0.0"), (vec!["/docs/a".into(), "/docs/b".into(), "/docs/c".into()], None));
        let numbered = ["/docs/", "/docs/1.8/a", "/docs/1.10/a"];
        assert_eq!(chosen("https://shop.example/docs/", &numbered, "1.2.0"), (vec!["/docs/1.10/a".into()], Some("1.10".into())));
        // Pages for an unreleased version are better than none, and the answer names it.
        assert_eq!(chosen("https://shop.example/docs/", &["/docs/", "/docs/snapshot-jre/a"], "1.2.0"), (vec!["/docs/snapshot-jre/a".into()], Some("snapshot-jre".into())));
        let newest = ["/docs/latest/a", "/docs/1.0/a", "/docs/dev/a"];
        assert_eq!(chosen("https://shop.example/docs/latest/", &newest, "2.0.0"), (vec!["/docs/latest/a".into()], None));
    }

    #[test]
    fn a_part_of_a_path_can_be_a_version() {
        for number in ["1.2", "v2", "3", "4.x", "33.4.0-jre", "2.0.0.1"] {
            assert!(matches!(version_of(number), Some(Version::Number(_))), "{number}");
        }
        for early in ["next", "2.0-SNAPSHOT", "snapshot-jre", "2.0.0-rc.1", "v3.0-beta2"] {
            assert_eq!(version_of(early), Some(Version::Unreleased), "{early}");
        }
        for none in ["2-factor", "2024", "cards", "v", "1.2.html", "x86", "3d-secure"] {
            assert_eq!(version_of(none), None, "{none}");
        }
    }

    #[test]
    fn only_the_documentation_of_a_website_counts() {
        let paths = ["/", "/about", "/blog/2024/new", "/guide/a", "/guide/a#cards", "/guide/a?x=1", "/api/b", "/learn/c", "/logo.png", "/docs.json", "/changelog"];
        assert_eq!(chosen("https://shop.example/", &paths, "1.0").0, ["/api/b", "/guide/a", "/learn/c"]);
        assert_eq!(chosen("https://shop.example/", &["/", "/cards", "/cart.html", "https://other.example/x"], "1.0").0, ["/", "/cards", "/cart.html"]);
    }

    #[test]
    fn a_translation_counts_only_without_the_english_page() {
        let paths = ["/docs/a", "/docs/de/a", "/docs/pt-br/a", "/docs/go/a", "/docs/go/setup"];
        // A part such as "go" is also the name of a topic, so a page that only it has stays.
        assert_eq!(chosen("https://shop.example/docs/", &paths, "1.0").0, ["/docs/a", "/docs/go/setup"]);
    }
}
