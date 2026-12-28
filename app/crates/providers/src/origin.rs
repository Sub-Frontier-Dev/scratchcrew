//! Where a library comes from. Packages write the address of their repository in many forms.

use scratchcrew_index::index::provider::Origin;

/// An origin from the address of the code, and from the addresses of the documentation, best first.
pub(crate) fn of(code: Option<&str>, pages: [Option<&str>; 2]) -> Origin {
    let pages: Vec<&str> = pages.into_iter().flatten().map(str::trim).filter(|p| p.starts_with("https://") || p.starts_with("http://")).collect();
    // Some packages name only a home page, and it is the repository.
    let repository = code.and_then(repository).or_else(|| pages.iter().find_map(|p| repository(p)));
    let is_website = |page: &str| {
        repository_place(page).is_none() && !url::Url::parse(page).is_ok_and(|u| u.host_str().is_some_and(|host| REGISTRIES.contains(&host.trim_start_matches("www."))))
    };
    let pages = pages.iter().find(|p| is_website(p)).map(|p| p.replacen("http://", "https://", 1));
    Origin { repository, pages, ..Default::default() }
}

/// Websites that show the packages of everybody. Their pages hold the comments in the code, which the
/// code index has already.
const REGISTRIES: [&str; 14] = [
    "docs.rs",
    "crates.io",
    "pypi.org",
    "npmjs.com",
    "pkg.go.dev",
    "nuget.org",
    "javadoc.io",
    "central.sonatype.com",
    "search.maven.org",
    "mvnrepository.com",
    "jsdocs.io",
    "luarocks.org",
    "rubygems.org",
    "rubydoc.info",
];

/// The https address of a repository, from forms such as `scm:git:git://github.com/o/r.git`,
/// `git@github.com:o/r`, `github:o/r` or the address of a folder in it.
fn repository(raw: &str) -> Option<String> {
    let place = repository_place(raw)?;
    Some(format!("https://{place}"))
}

const HOSTS: [&str; 5] = ["github.com", "gitlab.com", "codeberg.org", "bitbucket.org", "git.sr.ht"];

/// `host/owner/name` of an address. Only well-known hosts count: for another host, nothing tells an
/// address of a repository from that of a page.
fn repository_place(raw: &str) -> Option<String> {
    let raw = raw.trim();
    for (short, host) in [("github:", "github.com"), ("gitlab:", "gitlab.com"), ("bitbucket:", "bitbucket.org")] {
        if let Some(path) = raw.strip_prefix(short) {
            return repository_place(&format!("{host}/{path}"));
        }
    }
    let start = HOSTS.iter().filter_map(|host| raw.find(host)).min()?;
    // The host stands alone, so `notgithub.com` and `github.com.example.org` are others.
    let (before, from_host) = raw.split_at(start);
    if before.ends_with(|c: char| c.is_ascii_alphanumeric() || c == '-') || before.ends_with('.') && !before.ends_with("www.") {
        return None;
    }
    let mut parts = from_host.split(['/', ':', '#', '?']).filter(|p| !p.is_empty());
    let (host, owner, name) = (parts.next()?, parts.next()?, parts.next()?);
    let word = |text: &str| super::is_word(text, "_~", "._-~");
    let name = name.strip_suffix(".git").unwrap_or(name);
    (HOSTS.contains(&host) && word(owner) && word(name)).then(|| format!("{host}/{owner}/{name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_form_of_an_address_names_its_repository() {
        for raw in [
            "https://github.com/shop/pay",
            "git+https://github.com/shop/pay.git",
            "scm:git:git://github.com/shop/pay",
            "scm:git:git@github.com:shop/pay.git",
            "git@github.com:shop/pay.git",
            "ssh://git@github.com/shop/pay.git",
            "github:shop/pay",
            "http://www.github.com/shop/pay/tree/main/core#readme",
        ] {
            assert_eq!(repository(raw).as_deref(), Some("https://github.com/shop/pay"), "{raw}");
        }
        assert_eq!(repository("gitlab:shop/pay").as_deref(), Some("https://gitlab.com/shop/pay"));
        for raw in [
            "https://pay.example.org/docs",
            "https://github.com/shop",
            "https://notgithub.com/a/b",
            "https://github.com.evil.org/a/b",
            "https://gist.github.com/a/b",
            "",
            "https://github.com/../b",
        ] {
            assert_eq!(repository(raw), None, "{raw}");
        }
    }

    #[test]
    fn a_home_page_can_be_the_repository() {
        assert_eq!(of(None, [Some("https://github.com/shop/pay"), None]), Origin { repository: Some("https://github.com/shop/pay".into()), ..Default::default() });
        let both = of(Some("https://github.com/shop/pay"), [Some("http://pay.example.org"), None]);
        assert_eq!(both.pages.as_deref(), Some("https://pay.example.org"));
        let of_registry = of(None, [Some("https://docs.rs/pay"), Some("https://pay.example.org/guide")]);
        assert_eq!(of_registry.pages.as_deref(), Some("https://pay.example.org/guide"));
    }
}
