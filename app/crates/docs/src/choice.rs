//! Which documentation a library gets. This is the one place with the order of the sources.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use super::devdocs::{self, Doc, Fit, Wanted};
use scratchcrew_index::index::provider::Origin;
use scratchcrew_index::index::source;

/// An entry of the list `sources.toml`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Listed {
    #[serde(rename = "for")]
    libraries: Vec<String>,
    devdocs: Option<String>,
    repository: Option<String>,
    folders: Vec<String>,
    website: Option<String>,
    skip: Vec<String>,
    none: bool,
}

impl Listed {
    /// True if the list says on purpose that the library has no pages to look for.
    pub(crate) fn has_none(&self) -> bool {
        self.none
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    docs: Vec<Listed>,
}

/// An error for an address with a user or a password. It names the library and not the address.
fn without_login(address: Option<&str>, library: &str) -> Result<()> {
    if address.is_some_and(source::has_login) {
        bail!(
            "the documentation of {library} has a user or a password in its address. scratchcrew does not read such an address, and it has no setting for the login of a website"
        );
    }
    Ok(())
}

/// The list of a person, then the one of `scratchcrew`.
pub(crate) fn lists(own: Option<&str>) -> Result<Vec<Listed>> {
    let read = |text: &str, name: &str| toml::from_str::<File>(text).map(|f| f.docs).with_context(|| format!("cannot read {name}"));
    let mut all = own.map(|text| read(text, "docs.toml in the settings folder")).transpose()?.unwrap_or_default();
    for entry in &all {
        for address in [&entry.website, &entry.repository] {
            without_login(address.as_deref(), &entry.libraries.join(", ")).context("cannot use docs.toml in the settings folder")?;
        }
    }
    all.extend(read(include_str!("sources.toml"), "the list of documentations")?);
    Ok(all)
}

/// The entry of a library, by its name or by its repository.
pub(crate) fn listed<'a>(lists: &'a [Listed], library: &Origin) -> Option<&'a Listed> {
    let name = format!("{}:{}", library.ecosystem, library.name);
    let place = library.repository.as_deref().and_then(|r| r.strip_prefix("https://"));
    lists.iter().find(|entry| entry.libraries.iter().any(|wanted| is_like(wanted, &name) || place.is_some_and(|p| is_like(wanted, p))))
}

/// The address of the repository that a short name means: the one entry of the lists whose
/// repository has this name, such as `gradle` for `github.com/gradle/gradle`. People chose these
/// entries, and a package registry can have any package under a well-known name. None if no
/// entry or more than one has the name.
pub(crate) fn address_of(lists: &[Listed], name: &str) -> Option<String> {
    let named = |place: &&str| place.rsplit('/').next().is_some_and(|last| last.eq_ignore_ascii_case(name));
    let mut places: Vec<&str> = lists.iter().flat_map(|entry| &entry.libraries).map(String::as_str).filter(|l| l.contains('/') && !l.contains([':', '*'])).filter(named).collect();
    places.sort_unstable();
    places.dedup();
    match places.as_slice() {
        [one] => Some(format!("https://{one}")),
        _ => None,
    }
}

/// True if `text` is `pattern`, where a `*` at its end stands for any text.
fn is_like(pattern: &str, text: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(start) => text.get(..start.len()).is_some_and(|t| t.eq_ignore_ascii_case(start)),
        None => pattern.eq_ignore_ascii_case(text),
    }
}

/// A documentation to download.
#[derive(Debug, Clone)]
pub(crate) enum Pick {
    DevDocs {
        doc: Doc,
        skip: Vec<String>,
    },
    Repository {
        url: String,
        folders: Vec<String>,
    },
    /// An archive with HTML pages, such as a Javadoc archive.
    Archive(PathBuf),
    /// The address of one page of an official website. It mostly describes only the newest version.
    Website(String),
}

impl Pick {
    /// An error if the address holds a user or a password. A pick has to pass this before its address
    /// gets into a name.
    pub(crate) fn check(&self, library: Option<&Origin>) -> Result<()> {
        let address = match self {
            Pick::Repository { url, .. } | Pick::Website(url) => Some(url.as_str()),
            Pick::DevDocs { .. } | Pick::Archive(_) => None,
        };
        let name = library.map_or("a library".to_string(), |library| format!("{}:{}", library.ecosystem, library.name));
        without_login(address, &name)
    }
}

/// The documentations that a library can have, best first. The first one that can be read counts.
///
/// DevDocs has the finished pages, so it wins if its version fits. Else the repository has the pages
/// at the exact version, and an older or newer DevDocs is better than nothing. A website comes last,
/// as it rarely says which version it describes.
pub(crate) fn picks(library: &Origin, entry: Option<&Listed>, docs: &[Doc]) -> Vec<Pick> {
    if entry.is_some_and(|e| e.has_none()) {
        return Vec::new();
    }
    let skip = entry.map(|e| e.skip.clone()).unwrap_or_default();
    let listed_repository = entry.and_then(|e| e.repository.clone());
    let url = listed_repository.clone().or_else(|| library.repository.clone());
    let wanted = match (entry.and_then(|e| e.devdocs.as_deref()), &listed_repository, &library.repository) {
        (Some(name), _, _) => Some(Wanted::Name(name)),
        // The list names a repository on purpose, so nothing else counts.
        (None, Some(_), _) => None,
        (None, None, repository) => repository.as_deref().map(Wanted::Repository),
    };
    let found = wanted.and_then(|w| devdocs::choose(docs, w, &library.version));
    let of_devdocs = |least: fn(Fit) -> bool| found.filter(|(_, fit)| least(*fit)).map(|(doc, _)| Pick::DevDocs { doc: doc.clone(), skip: skip.clone() });
    let repository = url.map(|url| Pick::Repository { url, folders: entry.map(|e| e.folders.clone()).unwrap_or_default() });
    let archive = library.archive.clone().map(Pick::Archive);
    let (listed_website, website) = match entry.and_then(|e| e.website.clone()) {
        Some(url) => (Some(Pick::Website(url)), None),
        None => (None, library.pages.clone().map(Pick::Website)),
    };
    [listed_website, of_devdocs(|fit| fit == Fit::Minor), repository, of_devdocs(|fit| fit < Fit::Minor), archive, website].into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library(ecosystem: &str, name: &str, version: &str, repository: Option<&str>) -> Origin {
        Origin { ecosystem: ecosystem.into(), name: name.into(), version: version.into(), repository: repository.map(String::from), ..Default::default() }
    }

    fn shown(library: &Origin) -> Vec<String> {
        let docs: Vec<Doc> = serde_json::from_str(
            r#"[{"slug":"shop","release":"2.4.1","links":{"code":"https://github.com/shop/shop"}},{"slug":"python~3.14","version":"3.14","release":"3.14.8"},{"slug":"rust","release":"1.100"}]"#,
        )
        .unwrap();
        let lists =
            lists(Some("[[docs]]\nfor = [\"npm:own\"]\nrepository = \"https://github.com/own/docs\"\n[[docs]]\nfor = [\"npm:site\"]\nwebsite = \"https://site.example/docs\"\n"))
                .unwrap();
        let name = |pick: &Pick| match pick {
            Pick::DevDocs { doc, skip } => format!("{} {}", doc.slug, skip.len()),
            Pick::Repository { url, folders } => format!("{url} {}", folders.len()),
            Pick::Archive(path) => path.display().to_string(),
            Pick::Website(url) => format!("site {url}"),
        };
        picks(library, listed(&lists, library), &docs).iter().map(name).collect()
    }

    #[test]
    fn finished_pages_of_the_right_version_win_over_the_repository() {
        let url = Some("https://github.com/shop/shop");
        assert_eq!(shown(&library("npm", "shop", "2.4.0", url)), ["shop 0", "https://github.com/shop/shop 0"]);
        assert_eq!(shown(&library("npm", "shop", "1.0.0", url)), ["https://github.com/shop/shop 0", "shop 0"]);
        assert_eq!(shown(&library("npm", "other", "1.0.0", None)), [""; 0]);
    }

    #[test]
    fn the_list_names_languages_and_separate_repositories() {
        assert_eq!(shown(&library("python", "std", "3.14.2", None)), ["python~3.14 0"]);
        assert_eq!(shown(&library("rust", "std", "1.95.0", None)), ["rust 5"]);
        assert_eq!(shown(&library("jdk", "std", "25", None)), [""; 0]);
        assert_eq!(shown(&library("maven", "org.springframework.spring-webmvc", "7.1.0", None)), ["https://github.com/spring-projects/spring-framework 1"]);
        assert_eq!(shown(&library("maven", "io.ktor.ktor-server-core", "3.6.1", Some("https://github.com/ktorio/ktor"))), ["https://github.com/ktorio/ktor-documentation 1"]);
        assert_eq!(shown(&library("npm", "own", "1.0", Some("https://github.com/own/own"))), ["https://github.com/own/docs 0"]);
    }

    #[test]
    fn a_website_comes_after_all_sources_with_a_version() {
        let with_pages = |name: &str, repository| Origin { pages: Some("https://pages.example".into()), ..library("npm", name, "1.0.0", repository) };
        assert_eq!(shown(&with_pages("shop", Some("https://github.com/shop/shop"))), ["https://github.com/shop/shop 0", "shop 0", "site https://pages.example"]);
        assert_eq!(shown(&with_pages("other", None)), ["site https://pages.example"]);
        assert_eq!(shown(&with_pages("site", Some("https://github.com/o/site"))), ["site https://site.example/docs", "https://github.com/o/site 0"]);
    }

    #[test]
    fn a_short_name_means_the_one_repository_of_the_list_with_that_name() {
        let shipped = lists(None).unwrap();
        assert_eq!(address_of(&shipped, "gradle").as_deref(), Some("https://github.com/gradle/gradle"));
        assert_eq!(address_of(&shipped, "Gradle").as_deref(), Some("https://github.com/gradle/gradle"));
        assert_eq!(address_of(&shipped, "no-such-repository"), None);
        assert_eq!(address_of(&shipped, "gradle-api"), None, "a name of a registry is no repository");
        let own = "[[docs]]\nfor = [\"github.com/one/guide\", \"npm:guide*\"]\nnone = true\n[[docs]]\nfor = [\"gitlab.com/two/guide\"]\nnone = true\n";
        let two = lists(Some(own)).unwrap();
        assert_eq!(address_of(&two, "guide"), None, "two repositories with the name");
    }

    #[test]
    fn an_own_entry_with_a_login_is_an_error_that_names_the_entry_and_not_the_address() {
        for key in ["website", "repository"] {
            let own = format!("[[docs]]\nfor = ['npm:good']\nnone = true\n[[docs]]\nfor = ['npm:shop', 'npm:pay']\n{key} = 'https://reader:pass-word@host.example/a'\n");
            let error = format!("{:#}", lists(Some(&own)).unwrap_err());
            assert!(error.contains("docs.toml") && error.contains("npm:shop, npm:pay"), "{error}");
            assert!(!error.contains("reader") && !error.contains("pass-word") && !error.contains("host.example"), "{error}");
        }
    }

    #[test]
    fn a_wrong_list_of_a_person_is_an_error() {
        assert!(lists(Some("[[docs]]\nfro = []\n")).is_err());
    }
}
