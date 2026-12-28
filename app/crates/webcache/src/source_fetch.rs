//! Downloads of library code that the code index answers better: a package archive from a
//! registry, or single files or an archive of a public repository at a ref. This module is the one
//! place that recognizes them.
//!
//! A list of versions, a POM or a BOM is not code, so it gets no hint. The registries are the ones
//! whose libraries `scratchcrew index` reads.

use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fetch {
    Package { library: String },
    Source { repository: String, reference: Option<String> },
}

impl Fetch {
    pub fn hint(&self) -> String {
        const READ: &str = "Then find names with mcp__web__code_lookup and read them with mcp__web__get_code_snippet. The index holds the whole source with its comments.";
        match self {
            Fetch::Package { library } => format!(
                "Code index: this downloads the library {library} by hand. Call mcp__web__code_index with library \"{library}\" and the folder of the repository instead. {READ}"
            ),
            Fetch::Source { repository, reference } => {
                let source = reference.as_ref().map_or(repository.clone(), |r| format!("{repository}@{r}"));
                format!(
                    "Code index: this reads the source of {repository} by hand, file by file. Call mcp__web__code_index with source \"{source}\" once. It indexes the whole repository at that ref. For a large repository, also give path with the folder that you need. {READ}"
                )
            }
        }
    }
}

/// The host and the path segments of an http or https address, without query and fragment.
fn parts(url: &str) -> Option<(String, Vec<&str>, &str)> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let (rest, query) = match rest.split_once('?') {
        Some((rest, query)) => (rest, query),
        None => (rest, ""),
    };
    let rest = rest.split('#').next().unwrap_or_default();
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.rsplit('@').next().unwrap_or(host).split(':').next().unwrap_or(host).to_ascii_lowercase();
    Some((host, path.split('/').filter(|s| !s.is_empty()).collect(), query))
}

const ARCHIVES: [&str; 6] = [".jar", ".aar", ".war", ".zip", ".tar.gz", ".tgz"];

fn is_archive(file: &str) -> bool {
    ARCHIVES.iter().any(|end| file.ends_with(end))
}

/// A Maven layout: group parts, artifact, version, file. The file must be an archive of that
/// artifact and version.
fn maven(path: &[&str]) -> Option<Fetch> {
    let [group @ .., artifact, version, file] = path else { return None };
    if group.is_empty() || !file.starts_with(&format!("{artifact}-{version}")) || !is_archive(file) {
        return None;
    }
    Some(Fetch::Package { library: format!("{}:{artifact}:{version}", group.join(".")) })
}

fn npm(path: &[&str]) -> Option<Fetch> {
    let (name, file) = match path {
        [scope, name, "-", file] if scope.starts_with('@') => (format!("{scope}/{name}"), *file),
        [name, "-", file] => (name.to_string(), *file),
        _ => return None,
    };
    let base = name.rsplit('/').next().unwrap_or(&name);
    let version = file.strip_prefix(&format!("{base}-"))?.strip_suffix(".tgz")?;
    Some(Fetch::Package { library: format!("{name}@{version}") })
}

fn pypi(file: &str) -> Option<Fetch> {
    let (name, version) = if let Some(wheel) = file.strip_suffix(".whl") {
        let mut fields = wheel.split('-');
        (fields.next()?.to_string(), fields.next()?.to_string())
    } else {
        let stem = file.strip_suffix(".tar.gz").or_else(|| file.strip_suffix(".zip"))?;
        let (name, version) = stem.rsplit_once('-')?;
        (name.to_string(), version.to_string())
    };
    Some(Fetch::Package { library: format!("{}=={version}", name.replace('_', "-")) })
}

/// A Go module path in the proxy: an upper case letter is written as "!" and the lower case one.
fn go_module(escaped: &str) -> String {
    let mut out = String::new();
    let mut upper = false;
    for c in escaped.chars() {
        if c == '!' {
            upper = true;
        } else if upper {
            out.extend(c.to_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// The ref and the rest of a path that starts with a ref. "refs/heads/x" and "refs/tags/x"
/// name the ref x.
fn reference<'a>(path: &'a [&'a str]) -> Option<&'a str> {
    match path {
        ["refs", "heads" | "tags", name, ..] => Some(name),
        [name, ..] => Some(name),
        [] => None,
    }
}

fn source(host: &str, owner: &str, repo: &str, reference: Option<&str>) -> Fetch {
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    Fetch::Source { repository: format!("https://{host}/{owner}/{repo}"), reference: reference.map(str::to_string) }
}

fn archive_ref(file: &str) -> Option<&str> {
    file.strip_suffix(".tar.gz").or_else(|| file.strip_suffix(".zip"))
}

/// What a download address stands for: a package of a registry, or a source repository at a ref.
pub fn classify(url: &str) -> Option<Fetch> {
    let (host, path, query) = parts(url)?;
    let (host, path, query) = (host.as_str(), path.as_slice(), query);
    package(host, path).or_else(|| github(host, path, query)).or_else(|| forge(host, path)).or_else(|| mirror(host, path, query))
}

/// A file of a package registry.
fn package(host: &str, path: &[&str]) -> Option<Fetch> {
    match host {
        "repo1.maven.org" | "repo.maven.apache.org" => maven(path.strip_prefix(&["maven2"])?),
        "plugins.gradle.org" => maven(path.strip_prefix(&["m2"])?),
        "registry.npmjs.org" | "registry.yarnpkg.com" => npm(path),
        "files.pythonhosted.org" => pypi(path.last()?),
        "static.crates.io" => match path {
            ["crates", name, file] => {
                let version = file.strip_prefix(&format!("{name}-"))?.strip_suffix(".crate")?;
                Some(Fetch::Package { library: format!("{name}@{version}") })
            }
            _ => None,
        },
        "crates.io" => match path {
            ["api", "v1", "crates", name, version, "download"] => Some(Fetch::Package { library: format!("{name}@{version}") }),
            _ => None,
        },
        "proxy.golang.org" => {
            let at = path.iter().position(|s| *s == "@v")?;
            let version = path.get(at + 1)?.strip_suffix(".zip")?;
            Some(Fetch::Package { library: format!("{}@{version}", go_module(&path.get(..at)?.join("/"))) })
        }
        "api.nuget.org" => match path {
            ["v3-flatcontainer", id, version, file] if file.ends_with(".nupkg") => Some(Fetch::Package { library: format!("{id}@{version}") }),
            _ => None,
        },
        "luarocks.org" => match path {
            [file] => Some(Fetch::Package { library: rock(file)? }),
            ["manifests", user, file] => Some(Fetch::Package { library: format!("{user}/{}", rock(file)?) }),
            _ => None,
        },
        "rubygems.org" => match path {
            ["gems" | "downloads", file] => gem(file),
            _ => None,
        },
        _ => None,
    }
}

/// The rock in an archive of LuaRocks, whose name ends with the version, its revision and what it is for.
fn rock(file: &str) -> Option<String> {
    let (rest, revision) = file.strip_suffix(".rock")?.rsplit_once('.')?.0.rsplit_once('-')?;
    let (name, version) = rest.rsplit_once('-')?;
    Some(format!("{name}@{version}-{revision}"))
}

/// `name-version.gem` or `name-version-platform.gem`. The name can have hyphens, and a version starts
/// with a digit and has a dot.
fn gem(file: &str) -> Option<Fetch> {
    let parts: Vec<&str> = file.strip_suffix(".gem")?.split('-').collect();
    let at = parts.iter().position(|part| part.starts_with(|c: char| c.is_ascii_digit()) && part.contains('.')).filter(|at| *at > 0)?;
    Some(Fetch::Package { library: format!("{}@{}", parts.get(..at)?.join("-"), parts.get(at)?) })
}

/// A file, an archive or an API answer of GitHub.
fn github(host: &str, path: &[&str], query: &str) -> Option<Fetch> {
    match host {
        "raw.githubusercontent.com" => match path {
            [owner, repo, rest @ ..] if rest.len() >= 2 => Some(source("github.com", owner, repo, reference(rest))),
            _ => None,
        },
        "github.com" => match path {
            [owner, repo, "blob" | "raw" | "tree", rest @ ..] if !rest.is_empty() => Some(source("github.com", owner, repo, reference(rest))),
            [owner, repo, "archive", rest @ ..] => {
                let file = rest.last()?;
                Some(source("github.com", owner, repo, Some(archive_ref(file)?)))
            }
            _ => None,
        },
        "codeload.github.com" => match path {
            [owner, repo, "tar.gz" | "zip" | "legacy.tar.gz" | "legacy.zip", rest @ ..] => Some(source("github.com", owner, repo, reference(rest))),
            _ => None,
        },
        "api.github.com" => match path {
            ["repos", owner, repo, "contents", ..] => {
                let reference = query.split('&').find_map(|pair| pair.strip_prefix("ref="));
                Some(source("github.com", owner, repo, reference))
            }
            ["repos", owner, repo, "git", "trees" | "blobs", rest @ ..] if !rest.is_empty() => {
                Some(source("github.com", owner, repo, rest.first().copied().filter(|r| r.len() != 40)))
            }
            ["repos", owner, repo, "tarball" | "zipball", rest @ ..] => Some(source("github.com", owner, repo, reference(rest))),
            _ => None,
        },
        _ => None,
    }
}

/// A file or an archive of a forge that marks them in the path.
fn forge(host: &str, path: &[&str]) -> Option<Fetch> {
    match host {
        "gitlab.com" | "codeberg.org" => {
            let at = path.iter().position(|s| *s == "-" || *s == "raw" || *s == "src")?;
            let (owner_repo, rest) = path.split_at(at);
            let rest = if let ["-", after @ ..] = rest { after } else { rest };
            match (owner_repo, rest) {
                ([owner, repo], ["raw" | "blob" | "archive" | "src", kind @ ..]) if !kind.is_empty() => {
                    // Codeberg writes /src/branch/NAME and /raw/tag/NAME.
                    let kind = match kind {
                        ["branch" | "tag" | "commit", more @ ..] => more,
                        other => other,
                    };
                    Some(source(host, owner, repo, kind.first().copied()))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// A site that shows the code of a repository of GitHub.
fn mirror(host: &str, path: &[&str], query: &str) -> Option<Fetch> {
    match host {
        // A wiki of a repository, made from its source.
        "deepwiki.com" => match path {
            [owner, repo, ..] => Some(source("github.com", owner, repo, None)),
            _ => None,
        },
        // A search of code. Only a search in one repository has a library to index.
        "grep.app" => {
            let repo = query.split('&').find_map(|pair| pair.strip_prefix("f.repo=").or_else(|| pair.strip_prefix("filter[repo][0]=")))?;
            let (owner, repo) = repo.replace("%2F", "/").split_once('/').map(|(o, r)| (o.to_string(), r.to_string()))?;
            Some(source("github.com", &owner, &repo, None))
        }
        "cdn.jsdelivr.net" => match path {
            ["gh", owner, repo_ref, ..] => {
                let (repo, reference) = repo_ref.split_once('@').map_or((*repo_ref, None), |(r, v)| (r, Some(v)));
                Some(source("github.com", owner, repo, reference))
            }
            _ => None,
        },
        _ => None,
    }
}

pub fn urls(command: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = command;
    const START: &str = "http";
    while let Some(at) = rest.find(START) {
        let (_, tail) = rest.split_at(at);
        if tail.starts_with("http://") || tail.starts_with("https://") {
            let end = tail.find(|c: char| c.is_whitespace() || "'\"`;|&<>()".contains(c)).unwrap_or(tail.len());
            let (url, after) = tail.split_at(end);
            found.push(url.trim_end_matches(['.', ',']));
            rest = after;
        } else {
            rest = tail.strip_prefix(START).unwrap_or_default();
        }
    }
    found
}

pub fn hints(command: &str) -> Vec<String> {
    let fetches: BTreeSet<Fetch> = urls(command).into_iter().filter_map(classify).collect();
    fetches.iter().map(Fetch::hint).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(url: &str) -> Option<String> {
        match classify(url)? {
            Fetch::Package { library } => Some(library),
            Fetch::Source { .. } => None,
        }
    }

    fn repository(url: &str) -> Option<(String, Option<String>)> {
        match classify(url)? {
            Fetch::Source { repository, reference } => Some((repository, reference)),
            Fetch::Package { .. } => None,
        }
    }

    #[test]
    fn package_archives_of_each_registry_name_their_library() {
        let cases = [
            ("https://repo1.maven.org/maven2/org/flywaydb/flyway-core/12.0.0/flyway-core-12.0.0.jar", "org.flywaydb:flyway-core:12.0.0"),
            ("https://repo.maven.apache.org/maven2/io/quarkus/quarkus-core/3.40.2/quarkus-core-3.40.2-sources.jar", "io.quarkus:quarkus-core:3.40.2"),
            ("https://plugins.gradle.org/m2/io/quarkus/gradle-application-plugin/3.40.2/gradle-application-plugin-3.40.2.jar", "io.quarkus:gradle-application-plugin:3.40.2"),
            ("https://registry.npmjs.org/react/-/react-19.1.0.tgz", "react@19.1.0"),
            ("https://registry.npmjs.org/@types/node/-/node-22.0.0.tgz", "@types/node@22.0.0"),
            ("https://files.pythonhosted.org/packages/f9/9b/x/requests-2.32.3-py3-none-any.whl", "requests==2.32.3"),
            ("https://files.pythonhosted.org/packages/ab/cd/typing_extensions-4.12.2.tar.gz", "typing-extensions==4.12.2"),
            ("https://static.crates.io/crates/serde/serde-1.0.228.crate", "serde@1.0.228"),
            ("https://crates.io/api/v1/crates/tokio/1.48.0/download", "tokio@1.48.0"),
            ("https://proxy.golang.org/github.com/!burnt!sushi/toml/@v/v1.4.0.zip", "github.com/BurntSushi/toml@v1.4.0"),
            ("https://api.nuget.org/v3-flatcontainer/newtonsoft.json/13.0.3/newtonsoft.json.13.0.3.nupkg", "newtonsoft.json@13.0.3"),
            ("https://luarocks.org/lua-cjson-2.1.0.10-1.src.rock", "lua-cjson@2.1.0.10-1"),
            ("https://luarocks.org/manifests/leafo/etlua-1.3.0-1.all.rock", "leafo/etlua@1.3.0-1"),
            ("https://rubygems.org/gems/rspec-core-3.13.2.gem", "rspec-core@3.13.2"),
            ("https://rubygems.org/downloads/nokogiri-1.16.0-x86_64-linux-gnu.gem", "nokogiri@1.16.0"),
        ];
        for (url, library) in cases {
            assert_eq!(package(url).as_deref(), Some(library), "{url}");
        }
    }

    #[test]
    fn version_lists_poms_and_pages_get_no_hint() {
        for url in [
            "https://repo1.maven.org/maven2/io/quarkus/quarkus-bom/3.40.2/quarkus-bom-3.40.2.pom",
            "https://plugins.gradle.org/m2/io/quarkus/io.quarkus.gradle.plugin/maven-metadata.xml",
            "https://registry.npmjs.org/react",
            "https://proxy.golang.org/github.com/x/y/@v/list",
            "https://github.com/quarkusio/quarkus",
            "https://github.com/quarkusio/quarkus/releases/tag/3.40.2",
            "https://quarkus.io/version/3.40/guides/kotlin",
            "https://docs.quarkiverse.io/quarkus-wiremock/dev/index.html",
            "https://grep.app/api/search?q=QuarkusTestResource",
            "https://deepwiki.com/",
        ] {
            assert_eq!(classify(url), None, "{url}");
        }
    }

    #[test]
    fn source_files_and_archives_of_a_repository_name_it_and_its_ref() {
        let quarkus = || "https://github.com/quarkusio/quarkus".to_string();
        let cases = [
            ("https://raw.githubusercontent.com/quarkusio/quarkus/3.40.2/core/src/Main.java", quarkus(), Some("3.40.2")),
            ("https://raw.githubusercontent.com/quarkusio/quarkus/refs/tags/3.40.2/pom.xml", quarkus(), Some("3.40.2")),
            ("https://github.com/quarkusio/quarkus/blob/main/README.md", quarkus(), Some("main")),
            ("https://github.com/quarkusio/quarkus/archive/refs/tags/3.40.2.tar.gz", quarkus(), Some("3.40.2")),
            ("https://codeload.github.com/quarkusio/quarkus/tar.gz/refs/tags/3.40.2", quarkus(), Some("3.40.2")),
            ("https://api.github.com/repos/quarkusio/quarkus/contents/core/pom.xml?ref=3.40.2", quarkus(), Some("3.40.2")),
            ("https://api.github.com/repos/quarkusio/quarkus/git/trees/3.40.2?recursive=1", quarkus(), Some("3.40.2")),
            ("https://cdn.jsdelivr.net/gh/quarkusio/quarkus@3.40.2/README.md", quarkus(), Some("3.40.2")),
            ("https://gitlab.com/owner/tool/-/raw/v2.0/src/a.c", "https://gitlab.com/owner/tool".to_string(), Some("v2.0")),
            ("https://codeberg.org/owner/tool/raw/tag/v2.0/src/a.c", "https://codeberg.org/owner/tool".to_string(), Some("v2.0")),
            ("https://deepwiki.com/quarkusio/quarkus/7.2-devtools-project-scaffolding-and-cli", quarkus(), None),
            ("https://grep.app/api/search?q=Dockerfile&f.repo=quarkusio/quarkus&f.path=devtools", quarkus(), None),
            ("https://grep.app/search?q=x&filter[repo][0]=quarkusio%2Fquarkus", quarkus(), None),
            ("https://api.github.com/repos/quarkusio/quarkus/git/trees/e50799f751f1d0d1ec26863bd8c92fa475a0f477?recursive=1", quarkus(), None),
        ];
        for (url, repo, reference) in cases {
            assert_eq!(repository(url), Some((repo, reference.map(String::from))), "{url}");
        }
    }

    #[test]
    fn a_command_gives_one_hint_for_each_library_or_repository() {
        let command = r#"for f in a.java b.java; do curl -sf "https://raw.githubusercontent.com/quarkiverse/quarkus-wiremock/1.8.1/runtime/src/$f"; done; curl -s https://raw.githubusercontent.com/quarkiverse/quarkus-wiremock/1.8.1/pom.xml | grep x"#;
        let found = hints(command);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains(r#"source "https://github.com/quarkiverse/quarkus-wiremock@1.8.1""#), "{}", found[0]);
        let jar = hints("curl -s 'https://repo1.maven.org/maven2/org/flywaydb/flyway-core/12.0.0/flyway-core-12.0.0.jar' | python3 -c 'import zipfile'");
        assert!(jar[0].contains(r#"library "org.flywaydb:flyway-core:12.0.0""#), "{jar:?}");
        assert!(hints("curl -s https://repo1.maven.org/maven2/io/quarkus/quarkus-bom/3.40.2/quarkus-bom-3.40.2.pom; echo https").is_empty());
        assert_eq!(urls("wget -q -O- 'https://a.b/c'; x=(https://d.e/f) http"), vec!["https://a.b/c", "https://d.e/f"]);
    }
}
