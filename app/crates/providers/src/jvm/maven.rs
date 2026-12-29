//! Maven repositories: the files of one library, its newest version and its modules, from the first
//! repository that has them.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context, Result};
use regex::Regex;

use super::build::Coordinate;
use super::{Tool, build_files, safe};
use crate::downloads::{Cache, Shelf};
use crate::registry::Address;
use crate::{Place, exact, files, origin, registry, set, tool, xml};
use scratchcrew_index::index::provider::Origin;

/// Stands between a repository and the one that Maven asks in its place.
const MIRRORED: &str = " mirrored by ";
const CENTRAL: &str = "https://repo1.maven.org/maven2";
const GOOGLE: &str = "https://dl.google.com/dl/android/maven2";
const PLUGINS: &str = "https://plugins.gradle.org/m2";
/// Maven Central under the name that Maven and Gradle use, and Google under its other name.
const ALIASES: [&str; 2] = ["https://repo.maven.apache.org/maven2", "https://maven.google.com"];

/// True for the address of a repository that everyone can read. The name of a repository says nothing: a
/// company can call its own one `central`.
pub(crate) fn is_public_repository(url: &str) -> bool {
    [CENTRAL, GOOGLE, PLUGINS].iter().chain(&ALIASES).any(|public| url.trim_end_matches('/') == *public)
}

/// The repositories of a Maven build: the name and the address of each one, after the mirrors of the
/// settings.
pub(crate) struct Sources {
    named: Vec<(String, String)>,
    /// True if a mirror stands in for one of them.
    are_mirrored: bool,
}

impl Sources {
    /// From the goal `list-repositories` of the dependency plugin, which prints one line for each module and
    /// repository: ` * central (https://host/path, default, releases)`. The one that Maven asks in its place
    /// comes after `mirrored by`.
    pub(crate) fn told(text: &str) -> Sources {
        let of = |line: &str| {
            let asked = line.trim_start().strip_prefix("* ")?.rsplit(MIRRORED).next()?;
            let (name, rest) = asked.split_once(" (")?;
            Some((name.trim().to_string(), rest.split(',').next()?.trim().to_string()))
        };
        Sources { named: text.lines().filter_map(of).collect(), are_mirrored: text.contains(MIRRORED) }
    }

    pub(super) fn are_mirrored(&self) -> bool {
        self.are_mirrored
    }

    /// Each repository by its name, with its address.
    pub(super) fn named(&self) -> impl Iterator<Item = (&str, &str)> {
        self.named.iter().map(|(name, address)| (name.as_str(), address.as_str()))
    }

    pub(super) fn addresses(&self) -> impl Iterator<Item = &str> {
        self.named.iter().map(|(_, address)| address.as_str())
    }

    pub(crate) fn are_public(&self) -> bool {
        !self.named.is_empty() && self.named.iter().all(|(_, url)| is_public_repository(url))
    }

    /// True if each file of a library in the local repository came from a public repository of this build.
    pub(crate) fn gave(&self, store: &Path, at: &Coordinate) -> bool {
        let files: Vec<PathBuf> = [".pom", ".jar"].iter().map(|end| path(store, at, end)).filter(|file| file.is_file()).collect();
        !files.is_empty() && files.iter().all(|file| self.gave_file(file))
    }

    /// Maven notes beside each file which repository gave it: `FILE>NAME=`, and since 3.10 `FILE>NAME-HASH=`
    /// with the SHA-1 of the address. A file that the computer itself installed has no name there. The
    /// name alone counts only if this build has no other address under it.
    pub(crate) fn gave_file(&self, file: &Path) -> bool {
        let notes = files::text(&file.with_file_name("_remote.repositories")).unwrap_or_default();
        let start = format!("{}>", files::name(file));
        notes.lines().filter_map(|line| line.strip_prefix(&start)?.strip_suffix('=')).any(|key| self.is_public(key))
    }

    /// The repository of this build that gave a file of the local repository, by its name and address. None if the
    /// notes name no such one, or if this build has several addresses under the name.
    pub(super) fn giver(&self, file: &Path) -> Option<(&str, &str)> {
        let notes = files::text(&file.with_file_name("_remote.repositories")).ok()?;
        let start = format!("{}>", files::name(file));
        let keys: Vec<&str> = notes.lines().filter_map(|line| line.strip_prefix(&start)?.strip_suffix('=')).collect();
        let is_only = |name: &str, url: &str| self.named().all(|(other, address)| other != name || address == url);
        self.named().find(|(name, url)| keys.iter().any(|key| (key == name && is_only(name, url)) || *key == format!("{name}-{}", exact::hash(url))))
    }

    fn is_public(&self, key: &str) -> bool {
        let is_hashed = |(name, url): &(String, String)| is_public_repository(url) && key == format!("{name}-{}", exact::hash(url));
        let mut same = self.named.iter().filter(|(name, _)| name == key).peekable();
        self.named.iter().any(is_hashed) || (same.peek().is_some() && same.all(|(_, url)| is_public_repository(url)))
    }
}

/// The place of a file of a library below the root of a repository. A snapshot with a time stamp
/// as its version, such as `1.0-20240101.120000-1`, lies in the folder of `1.0-SNAPSHOT`.
pub(crate) fn path(root: &Path, at: &Coordinate, end: &str) -> PathBuf {
    static STAMP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"-\d{8}\.\d{6}-\d+$").expect("the pattern is valid"));
    let folder = STAMP.replace(&at.version, "-SNAPSHOT");
    root.join(at.group.replace('.', "/")).join(&at.artifact).join(folder.as_ref()).join(format!("{}-{}{end}", at.artifact, at.version))
}

/// The local repository of Maven: `SCRATCHCREW_M2`, else the last `-Dmaven.repo.local` in `MAVEN_ARGS`,
/// which Maven reads and scratchcrew adds for the build tools of workers, else `~/.m2/repository`.
pub(crate) fn store() -> Result<PathBuf> {
    if let Some(folder) = set("SCRATCHCREW_M2") {
        return Ok(folder.into());
    }
    let arguments = tool::words(&set("MAVEN_ARGS").unwrap_or_default());
    let named = arguments.iter().rev().find_map(|a| a.strip_prefix("-Dmaven.repo.local="));
    Ok(named.map(PathBuf::from).unwrap_or(scratchcrew_base::paths::home()?.join(".m2/repository")))
}

pub(crate) struct Repositories {
    urls: Vec<Address>,
    /// Those of the project itself, which a private library can come from.
    own: Vec<Address>,
    cache: Cache,
    problems: Vec<String>,
    memory: Option<Memory>,
    is_private: bool,
}

/// What a call that guesses at many names knows about the repositories, so that it does not ask in vain.
#[derive(Default)]
struct Memory {
    /// The addresses where a repository said that it has no such file, also in earlier calls. An
    /// address names its repository, so the answer of one says nothing about another. The list has one
    /// entry for each guess, ending and repository, and each call reads it whole.
    absent: BTreeSet<String>,
    /// The repositories that gave no answer in this call. The next call asks them again.
    silent: BTreeSet<Address>,
}

impl Memory {
    fn skips(&self, repository: &Address, address: &Address) -> bool {
        self.silent.contains(repository) || self.absent.contains(&exact::hash(&address.identity()))
    }

    fn learn(&mut self, repository: &Address, address: &Address, answer: &Result<bool>) {
        match answer {
            Ok(true) => {}
            Ok(false) => {
                self.absent.insert(exact::hash(&address.identity()));
            }
            Err(e) if e.is::<registry::NoAnswer>() => {
                self.silent.insert(repository.clone());
            }
            Err(_) => {}
        }
    }
}

impl Repositories {
    /// Maven Central, the repositories that the build files name, then those of Google (Android) and of
    /// the Gradle plugins.
    pub(crate) fn of(at: &Place) -> Result<Repositories> {
        let (urls, own) = match set("SCRATCHCREW_MAVEN_REPOSITORIES") {
            // Nothing says which of these are public.
            Some(list) => (list.split_whitespace().map(|url| Address::new(url).public_if(is_public_repository)).collect(), Vec::new()),
            None => {
                let files = if Tool::of(&at.tree).is_some() { build_files(&at.tree)? } else { Vec::new() };
                let texts = files.iter().map(|p| files::text(p)).collect::<Result<Vec<_>>>()?;
                let mut urls: Vec<Address> = Vec::new();
                let of_project = texts.iter().flat_map(|text| named(text)).map(|url| Address::of_project(&url));
                for url in std::iter::once(Address::new(CENTRAL)).chain(of_project).chain([GOOGLE, PLUGINS].map(Address::new)) {
                    let url = url.public_only_if(is_public_repository);
                    if !urls.iter().any(|known| known.is_same(&url)) {
                        urls.push(url);
                    }
                }
                let own = urls.iter().filter(|url| !url.is(is_public_repository)).cloned().collect();
                (urls, own)
            }
        };
        Ok(Repositories { urls, own, cache: at.cache.clone(), problems: Vec::new(), memory: None, is_private: at.is_private() })
    }

    /// For a library that is public or not. No public repository learns the name of a private one.
    pub(crate) fn about(&mut self, is_public: bool) -> &mut Repositories {
        self.is_private = !is_public;
        self
    }

    fn asked(&self) -> &[Address] {
        if self.is_private { &self.own } else { &self.urls }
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
        self.cache.absent_in_maven()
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

    fn store_of(&self, url: &Address) -> PathBuf {
        Shelf::of(&self.cache, "maven", url).file("")
    }

    /// True for a file that a public repository gave.
    pub(crate) fn gave_publicly(&self, file: &Path) -> bool {
        self.urls.iter().any(|url| url.is_public() && file.starts_with(self.store_of(url)))
    }

    /// One file of a library, from the first repository that has it, into the cache.
    pub(crate) fn file(&mut self, at: &Coordinate, end: &str) -> Option<PathBuf> {
        let asked = self.asked().to_vec();
        if let Some(kept) = asked.iter().map(|url| path(&self.store_of(url), at, end)).find(|file| file.is_file()) {
            return Some(kept);
        }
        for url in asked {
            let local = path(&self.store_of(&url), at, end);
            let address = url.at(path(Path::new(""), at, end).display());
            if self.memory.as_ref().is_some_and(|memory| memory.skips(&url, &address)) {
                continue;
            }
            let answer = registry::download(&address, &local, None);
            if let Some(memory) = &mut self.memory {
                memory.learn(&url, &address, &answer);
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
        for url in self.asked().to_vec() {
            let body = match registry::get(&url.at(format!("{}/{artifact}/maven-metadata.xml", group.replace('.', "/")))) {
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
        let urls: Vec<String> = self.asked().iter().map(Address::to_string).collect();
        let tried = if urls.is_empty() { "no repository".into() } else { urls.join(", ") };
        let private = match self.is_private {
            true => {
                " Nothing on this computer says that the library is public, so no public repository was asked. If the build did not run, run in the repository: scratchcrew index --build."
            }
            false => "",
        };
        format!(" Tried: {tried}.{private}{problems}")
    }
}

/// The pom file of a library of a build: from the store of Gradle or Maven, which has it from the build, else
/// from a repository.
pub(crate) fn pom(places: &mut Repositories, at: &Coordinate) -> Result<Option<PathBuf>> {
    let name = format!("{}-{}.pom", at.artifact, at.version);
    // Gradle keeps each file in a folder with the checksum of the file as its name.
    let versions = gradle_store()?.join("modules-2/files-2.1").join(&at.group).join(&at.artifact);
    let of_gradle = files::entries(&versions.join(&at.version), |_| true).into_iter().map(|folder| folder.join(&name)).find(|file| file.is_file());
    let of_maven = || Ok::<_, anyhow::Error>(Some(path(&store()?, at, ".pom")).filter(|file| file.is_file()));
    Ok(match of_gradle {
        Some(file) => Some(file),
        None => of_maven()?.or_else(|| places.file(at, ".pom")),
    })
}

pub(crate) fn gradle_store() -> Result<PathBuf> {
    let home = set("GRADLE_USER_HOME").map(PathBuf::from).map_or_else(|| Ok::<_, anyhow::Error>(scratchcrew_base::paths::home()?.join(".gradle")), Ok)?;
    Ok(home.join("caches"))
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
        Some(list) => list.split_whitespace().map(|url| Address::new(url).public_if(is_public_repository)).collect(),
        None => [CENTRAL, GOOGLE, PLUGINS].map(|url| Address::new(url).public_if(is_public_repository)).to_vec(),
    };
    for (at, _) in name.rmatch_indices('.').take(3) {
        let (group, artifact) = name.split_at(at);
        let wanted = Coordinate { group: group.into(), artifact: artifact.strip_prefix('.').unwrap_or(artifact).into(), version: version.into() };
        let file = path(Path::new(""), &wanted, ".pom");
        for url in &urls {
            if registry::is_public(&url.at(file.display()))? {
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
    fn a_snapshot_with_a_time_stamp_lies_in_the_folder_of_its_snapshot_version() {
        let at = |version: &str| Coordinate::new("io.demo", "core", version).unwrap();
        let file = |version: &str, end: &str| path(Path::new("/r"), &at(version), end).display().to_string();
        assert_eq!(file("1.2", ".jar"), "/r/io/demo/core/1.2/core-1.2.jar");
        assert_eq!(file("1.0-SNAPSHOT", "-sources.jar"), "/r/io/demo/core/1.0-SNAPSHOT/core-1.0-SNAPSHOT-sources.jar");
        assert_eq!(file("1.0-20240101.120000-1", ".jar"), "/r/io/demo/core/1.0-SNAPSHOT/core-1.0-20240101.120000-1.jar");
        assert_eq!(file("2.0-20240101", ".pom"), "/r/io/demo/core/2.0-20240101/core-2.0-20240101.pom", "a date alone is a release");
    }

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
}
