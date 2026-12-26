//! Maven repositories: the files of one library, its newest version and its modules, from the first
//! repository that has them.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context, Result};
use regex::Regex;

use super::build::Coordinate;
use super::{Tool, build_files, safe};
use crate::{Place, files, origin, registry, set, xml};
use scratchcrew_index::index::provider::Origin;

const CENTRAL: &str = "https://repo1.maven.org/maven2";
const GOOGLE: &str = "https://dl.google.com/dl/android/maven2";
const PLUGINS: &str = "https://plugins.gradle.org/m2";

/// The place of a file of a library below the root of a repository.
pub(crate) fn path(root: &Path, at: &Coordinate, end: &str) -> PathBuf {
    root.join(at.group.replace('.', "/")).join(&at.artifact).join(&at.version).join(format!("{}-{}{end}", at.artifact, at.version))
}

/// The local repository of Maven: `SCRATCHCREW_M2`, else the last `-Dmaven.repo.local` in `MAVEN_ARGS`,
/// which Maven reads and scratchcrew adds for the build tools of workers, else `~/.m2/repository`.
pub(crate) fn store() -> Result<PathBuf> {
    if let Some(folder) = set("SCRATCHCREW_M2") {
        return Ok(folder.into());
    }
    let arguments = words(&set("MAVEN_ARGS").unwrap_or_default());
    let named = arguments.iter().rev().find_map(|a| a.strip_prefix("-Dmaven.repo.local="));
    Ok(named.map(PathBuf::from).unwrap_or(scratchcrew_base::paths::home()?.join(".m2/repository")))
}

/// The words of a line as a shell splits them, with quotes.
fn words(line: &str) -> Vec<String> {
    let (mut words, mut word, mut quote) = (Vec::new(), None::<String>, None);
    for c in line.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => words.extend(word.take()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

pub(crate) struct Repositories {
    urls: Vec<String>,
    cache: PathBuf,
    problems: Vec<String>,
    memory: Option<Memory>,
}

/// What a call that guesses at many names knows about the repositories, so that it does not ask in vain.
#[derive(Default)]
struct Memory {
    /// The addresses where a repository said that it has no such file, also in earlier calls. An
    /// address names its repository, so the answer of one says nothing about another. The list has one
    /// entry for each guess, ending and repository, and each call reads it whole.
    absent: BTreeSet<String>,
    /// The repositories that gave no answer in this call. The next call asks them again.
    silent: BTreeSet<String>,
}

impl Memory {
    fn skips(&self, repository: &str, address: &str) -> bool {
        self.silent.contains(repository) || without_user(address).is_some_and(|address| self.absent.contains(&address))
    }

    fn learn(&mut self, repository: &str, address: &str, answer: &Result<bool>) {
        match answer {
            Ok(true) => {}
            Ok(false) => self.absent.extend(without_user(address)),
            Err(e) if e.is::<registry::NoAnswer>() => {
                self.silent.insert(repository.to_string());
            }
            Err(_) => {}
        }
    }
}

/// The address without the user and the password that it can hold, because no file may keep them. None
/// for a text that is no address.
fn without_user(address: &str) -> Option<String> {
    let mut url = url::Url::parse(address).ok()?;
    if !url.username().is_empty() || url.password().is_some() {
        url.set_username("").ok()?;
        url.set_password(None).ok()?;
    }
    Some(url.into())
}

impl Repositories {
    /// Maven Central, the repositories that the build files name, then those of Google (Android) and of
    /// the Gradle plugins.
    pub(crate) fn of(at: &Place) -> Result<Repositories> {
        let cache = at.cache.join("maven");
        let urls = match set("SCRATCHCREW_MAVEN_REPOSITORIES") {
            Some(list) => list.split_whitespace().map(String::from).collect(),
            None => {
                let files = if Tool::of(&at.tree).is_some() { build_files(&at.tree)? } else { Vec::new() };
                let texts = files.iter().map(|p| files::text(p)).collect::<Result<Vec<_>>>()?;
                let mut urls: Vec<String> = Vec::new();
                for url in std::iter::once(CENTRAL.to_string()).chain(texts.iter().flat_map(|t| named(t))).chain([GOOGLE.into(), PLUGINS.into()]) {
                    let url = url.trim_end_matches('/').to_string();
                    if !urls.contains(&url) {
                        urls.push(url);
                    }
                }
                urls
            }
        };
        Ok(Repositories { urls, cache, problems: Vec::new(), memory: None })
    }

    /// The repositories for a call that guesses at many names. It asks for no file that was absent in
    /// an earlier call, and a repository that gives no answer once is not asked again in this call. A
    /// list that is missing or broken is empty: this call fills it again.
    pub(crate) fn remembering(at: &Place) -> Result<Repositories> {
        let places = Repositories::of(at)?;
        let absent = files::text(&places.absent_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Ok(Repositories { memory: Some(Memory { absent, ..Memory::default() }), ..places })
    }

    fn absent_file(&self) -> PathBuf {
        self.cache.with_file_name("maven-absent.json")
    }

    /// Keeps the absent files for the next call of `remembering`.
    pub(crate) fn remember(&self) -> Result<()> {
        let Some(memory) = &self.memory else { return Ok(()) };
        let file = self.absent_file();
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder).with_context(|| format!("cannot make the folder {}", folder.display()))?;
        }
        let text = serde_json::to_string(&memory.absent).context("cannot write the list of absent files")?;
        std::fs::write(&file, text).with_context(|| format!("cannot write {}", file.display()))
    }

    /// One file of a library, from the first repository that has it, into the cache.
    pub(crate) fn file(&mut self, at: &Coordinate, end: &str) -> Option<PathBuf> {
        let local = path(&self.cache, at, end);
        if local.is_file() {
            return Some(local);
        }
        for url in &self.urls {
            let address = format!("{url}/{}", path(Path::new(""), at, end).display());
            if self.memory.as_ref().is_some_and(|memory| memory.skips(url, &address)) {
                continue;
            }
            let answer = registry::download(&address, &local, None);
            if let Some(memory) = &mut self.memory {
                memory.learn(url, &address, &answer);
            }
            match answer {
                Ok(false) => continue,
                Err(e) => {
                    self.problems.push(format!("{e:#}"));
                    continue;
                }
                Ok(true) => {}
            }
            // A web page under the same address is no archive.
            if end == ".pom" || std::fs::File::open(&local).is_ok_and(|f| zip::ZipArchive::new(f).is_ok()) {
                return Some(local);
            }
            if let Err(e) = std::fs::remove_file(&local) {
                self.problems.push(format!("cannot remove {}: {e}", local.display()));
            }
        }
        None
    }

    /// The compiled archive of a library. An Android library keeps it in a file `classes.jar`.
    pub(crate) fn compiled(&mut self, at: &Coordinate) -> Result<Option<PathBuf>> {
        if let Some(jar) = self.file(at, ".jar") {
            return Ok(Some(jar));
        }
        let Some(aar) = self.file(at, ".aar") else { return Ok(None) };
        let open = || format!("cannot read {}", aar.display());
        let mut packed = zip::ZipArchive::new(std::fs::File::open(&aar).with_context(open)?).with_context(open)?;
        let Ok(mut classes) = packed.by_name("classes.jar") else { return Ok(None) };
        let jar = aar.with_extension("classes.jar");
        let mut file = std::fs::File::create(&jar).with_context(|| format!("cannot write {}", jar.display()))?;
        std::io::copy(&mut classes, &mut file).with_context(|| format!("cannot write {}", jar.display()))?;
        Ok(Some(jar))
    }

    /// The newest stable version that the first repository with this library knows.
    pub(crate) fn newest(&mut self, group: &str, artifact: &str) -> Option<String> {
        for url in &self.urls {
            let body = match registry::get(&format!("{url}/{}/{artifact}/maven-metadata.xml", group.replace('.', "/"))) {
                Ok(Some(body)) => body,
                Ok(None) => continue,
                Err(e) => {
                    self.problems.push(format!("{e:#}"));
                    continue;
                }
            };
            let text = String::from_utf8_lossy(&body);
            let Some(page) = xml::parse(&text) else { continue };
            let versions = page.descendants().filter(|n| n.tag_name().name() == "version").filter_map(|n| n.text()).map(|t| t.trim().to_string()).filter(|v| safe(v));
            let (stable, other): (Vec<String>, Vec<String>) = versions.partition(|v| !is_unstable(v));
            if let Some(newest) = stable.into_iter().max_by_key(|v| order(v)).or_else(|| other.into_iter().max_by_key(|v| order(v))) {
                return Some(newest);
            }
        }
        None
    }

    /// Where this call looked, for an error message.
    pub(crate) fn tried(&self) -> String {
        let problems =
            if self.problems.is_empty() { String::new() } else { format!(" Problems: {}", self.problems.get(..self.problems.len().min(3)).unwrap_or_default().join("; ")) };
        format!(" Tried: {}.{problems}", self.urls.join(", "))
    }
}

/// The repositories that a build file names.
fn named(text: &str) -> Vec<String> {
    static GRADLE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"maven\s*(?:\(\s*(?:url\s*=\s*)?(?:uri\()?|\{[^}]*?url\s*=?\s*(?:uri\()?)\s*["'](https://[^"'\s]+)["']"#).expect("the pattern is valid"));
    static MAVEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<(?:pluginR|r)epository>.*?<url>\s*(https://[^<\s]+?)\s*</url>").expect("the pattern is valid"));
    GRADLE.captures_iter(text).chain(MAVEN.captures_iter(text)).map(|c| c[1].to_string()).collect()
}

fn is_unstable(version: &str) -> bool {
    static MARKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)snapshot|alpha|beta|preview|[.-](?:rc|cr|m|ea|eap|dev)[.-]?\d*$").expect("the pattern is valid"));
    MARKS.is_match(version)
}

/// A part of a version, to compare two. A word comes after a number, as `1.0.Final` after `1.0`.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Number(u64),
    Word(String),
}

fn order(version: &str) -> Vec<Part> {
    static PARTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+|[A-Za-z]+").expect("the pattern is valid"));
    PARTS.find_iter(version).map(|p| p.as_str().parse().map_or_else(|_| Part::Word(p.as_str().into()), Part::Number)).collect()
}

/// The names of the modules of a parent file.
pub(crate) fn modules(places: &mut Repositories, parent: &Coordinate) -> Result<Vec<String>> {
    let Some(file) = places.file(parent, ".pom") else { return Ok(Vec::new()) };
    let text = files::text(&file)?;
    let found =
        xml::parse(&text).map(|pom| xml::all(pom.root_element(), "modules/module").iter().map(|m| m.text().unwrap_or_default().trim().to_string()).filter(|m| safe(m)).collect());
    Ok(found.unwrap_or_default())
}

/// True if a public repository has a library, whose name joins its group and its artifact with a dot. An
/// artifact can have dots too.
pub(crate) fn is_public(name: &str, version: &str) -> Result<bool> {
    let urls = match set("SCRATCHCREW_MAVEN_REPOSITORIES") {
        Some(list) => list.split_whitespace().map(String::from).collect(),
        None => [CENTRAL, GOOGLE, PLUGINS].map(String::from).to_vec(),
    };
    for (at, _) in name.rmatch_indices('.').take(3) {
        let (group, artifact) = name.split_at(at);
        let wanted = Coordinate { group: group.into(), artifact: artifact.strip_prefix('.').unwrap_or(artifact).into(), version: version.into() };
        let file = path(Path::new(""), &wanted, ".pom");
        for url in &urls {
            if registry::get(&format!("{url}/{}", file.display()))?.is_some() {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// More parents than any library has.
const MOST_PARENTS: usize = 6;

/// The repository and the home page that the pom file of a library names, or the next parent that names
/// one.
pub(crate) fn origin(places: &mut Repositories, at: &Coordinate) -> Result<Origin> {
    let (mut next, mut found) = (Some(at.clone()), Origin::default());
    for _ in 0..MOST_PARENTS {
        let Some(file) = next.take().and_then(|at| places.file(&at, ".pom")) else { break };
        let text = files::text(&file)?;
        let Some(pom) = xml::parse(&text) else { break };
        let root = pom.root_element();
        let code = ["scm/url", "scm/connection", "scm/developerConnection"].map(|path| xml::text(root, path));
        let own = code
            .iter()
            .map(|c| origin::of(Some(c), [Some(&xml::text(root, "url")), None]))
            .find(|o| o.repository.is_some())
            .unwrap_or_else(|| origin::of(None, [Some(&xml::text(root, "url")), None]));
        found.repository = found.repository.or(own.repository);
        found.pages = found.pages.or(own.pages);
        if found.repository.is_some() {
            break;
        }
        next = xml::all(root, "parent").first().and_then(|p| Coordinate::of(*p));
    }
    Ok(found)
}

/// The library behind a Gradle plugin id. Its marker file names it.
pub(crate) fn plugin(places: &mut Repositories, id: &str, version: Option<String>) -> Result<Option<Coordinate>> {
    let artifact = format!("{id}.gradle.plugin");
    let Some(version) = version.or_else(|| places.newest(id, &artifact)) else { return Ok(None) };
    let Some(file) = places.file(&Coordinate { group: id.into(), artifact, version }, ".pom") else { return Ok(None) };
    let text = files::text(&file)?;
    Ok(xml::parse(&text).and_then(|pom| Coordinate::of(*xml::all(pom.root_element(), "dependencies/dependency").first()?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_candidate_is_no_stable_version() {
        for (version, unstable) in [("1.0", false), ("2.0-RC1", true), ("3.0.0.CR2", true), ("1.0-M3", true), ("5.0.0.Final", false), ("1.2-SNAPSHOT", true), ("33.0-jre", false)] {
            assert_eq!(is_unstable(version), unstable, "{version}");
        }
        assert!(order("1.10") > order("1.9") && order("1.0.Final") > order("1.0") && order("1.0.1") > order("1.0"));
    }

    #[test]
    fn a_build_file_names_its_repositories() {
        let text = "repositories { maven { url = uri(\"https://a.example/x\") } maven(\"https://b.example\")\n maven { name = 'c'\n url 'https://c.example/' } }";
        assert_eq!(named(text), ["https://a.example/x", "https://b.example", "https://c.example/"]);
        assert_eq!(named("<repository><id>d</id>\n<url> https://d.example </url></repository>"), ["https://d.example"]);
    }

    #[test]
    fn quotes_keep_a_word_together() {
        assert_eq!(words("-B '-Dmaven.repo.local=/a b' -q"), ["-B", "-Dmaven.repo.local=/a b", "-q"]);
    }
}
