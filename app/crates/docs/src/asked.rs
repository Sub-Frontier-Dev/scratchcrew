//! Documentation on request: of a library, a language or a tool that the build of a repository does not
//! use, such as one that a plan may choose. A job of its own fetches it, so it goes on after the answer
//! to the agent that asked. What it finds stays with the repository.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use super::choice::{self, Listed, Pick};
use super::devdocs::{self, Doc, Fit, Wanted};
use super::{Docs, Group, Used, groups};
use scratchcrew_base::clock::now_secs;
use scratchcrew_base::flock::Held;
use scratchcrew_index::index::provider::{self, Library, Origin, Program};
use scratchcrew_index::index::{self, Catalog, related, source};

/// How long a question waits for a documentation that is not here yet. The worker harness ends a tool
/// call after 120 seconds.
const LONGEST_WAIT: Duration = Duration::from_secs(110);

/// The wait of `LONGEST_WAIT`, or the seconds of `SCRATCHCREW_DOCS_WAIT`. A caller without the
/// limit of a tool call, such as a test, sets a long time, so that its answer does not depend on
/// how fast the computer fetches.
pub(super) fn longest_wait() -> Duration {
    std::env::var("SCRATCHCREW_DOCS_WAIT").ok().and_then(|v| v.trim().parse().ok()).map_or(LONGEST_WAIT, Duration::from_secs)
}
/// After this time, a library without documentation is looked up again: a server can have been away.
const TRY_AGAIN: Duration = Duration::from_secs(600);

/// Maven Central finds nothing by a short name, and people call a Java library by one.
const JAVA_NAMES: &str = "A library of Java or Kotlin needs its group and artifact, such as com.google.guava:guava.";

/// What the agents of a repository asked for.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Asked {
    /// The shared git folder of the repository.
    pub home: PathBuf,
    pub requests: Vec<Request>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Request {
    /// The library as the agent named it, in small letters.
    pub library: String,
    pub docs: Vec<Used>,
    /// Why there is no documentation.
    pub problem: Option<String>,
    /// When it was looked up, in seconds since 1970.
    at: u64,
}

impl Request {
    /// True if the answer still counts, so that nothing needs to be looked up.
    pub(crate) fn is_settled(&self) -> bool {
        !self.docs.is_empty() || now_secs().saturating_sub(self.at) < TRY_AGAIN.as_secs()
    }
}

/// How a wait for a documentation ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Waited {
    Finished,
    StillRunning,
    /// No job can start, as documentation is off.
    Off,
}

/// The form of a name that a request is kept under.
pub(crate) fn plain(library: &str) -> String {
    library.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// `name`, `name 1.2`, `name@1.2` or `group:artifact:1.2` as a name and a version.
pub(crate) fn name_and_version(library: &str) -> (&str, Option<&str>) {
    let is_version = |text: &str| text.trim_start_matches('v').starts_with(|c: char| c.is_ascii_digit());
    match library.trim().rsplit_once([' ', '@', ':']).filter(|(name, version)| !name.is_empty() && is_version(version)) {
        Some((name, version)) => (name.trim(), Some(version)),
        None => (library.trim(), None),
    }
}

/// A documentation of the collection DevDocs by its name, such as `postgresql` or `Next.js`. With a version,
/// only one that describes the same major version.
fn of_devdocs(docs: &[Doc], name: &str, version: Option<&str>) -> Option<Doc> {
    let squeezed = |text: &str| text.to_lowercase().replace([' ', '.', '-', '_'], "");
    let known = docs.iter().find(|doc| squeezed(doc.name()) == squeezed(name))?.name();
    let (doc, fit) = devdocs::choose(docs, Wanted::Name(known), version.unwrap_or_default())?;
    (version.is_none() || fit >= Fit::Major).then(|| doc.clone())
}

/// True for the first part of a version, such as `18` or `4.1`.
fn is_part(version: &str) -> bool {
    version.split('.').count() < 3
}

/// The newest versions, if they belong to the part of a version that an agent named.
fn with_part(newest: Vec<Origin>, part: &str) -> Result<Vec<Origin>> {
    let part = part.trim_start_matches('v');
    let belongs = |version: &str| version.trim_start_matches('v').strip_prefix(part).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'));
    match newest.iter().find(|o| !belongs(&o.version)) {
        Some(other) => bail!("the newest version of {} is {}. For {part}, name a whole version", other.name, other.version),
        None => Ok(newest),
    }
}

/// Why no registry has a name. The first words are what an agent can act on: the answers of the single
/// registries name whichever was asked first, often one of another language.
fn unknown(name: &str, failed: Vec<String>) -> String {
    let first = failed.into_iter().next();
    match first {
        Some(first) if name.contains([':', '/']) => first,
        Some(first) => format!("no package registry has a library with the name {name}. {JAVA_NAMES} The first registry says: {first}"),
        None => format!("no package registry has a library {name}"),
    }
}

/// The origins that one name means. A name that several registries have must say which one it means, as
/// libraries of the same name have nothing else in common.
fn one_registry(found: Vec<Origin>, name: &str) -> Result<Vec<Origin>> {
    let mut names: Vec<String> = found.iter().map(|o| format!("{}:{name}", o.ecosystem)).collect();
    names.sort();
    names.dedup();
    if names.len() > 1 {
        bail!("several package registries have a {name}. Name one of them: {}. {JAVA_NAMES}", names.join(", "));
    }
    Ok(found)
}

impl Docs {
    pub(super) fn asked(&self, home: &Path) -> Asked {
        index::read_json(&self.docs().asked(home)).unwrap_or_default()
    }

    /// Fetch the documentation of a library and wait for it, but not longer than [`longest_wait`].
    pub(super) async fn wait_for_asked(&self, tree: &Path, home: &Path, library: &str) -> Waited {
        let Some(mut job) = self.index.start_asked(tree, library) else { return Waited::Off };
        let lock = self.docs().asked_job(home, &plain(library));
        let (start, longest) = (tokio::time::Instant::now(), longest_wait());
        // A job ends at once if another one fetches the same library, and that one holds the lock.
        while !matches!(job.try_wait(), Ok(Some(_))) || related::running(&lock) {
            if start.elapsed() > longest {
                return Waited::StillRunning;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        Waited::Finished
    }

    /// The job: look up one library, and index its documentation.
    pub async fn index_asked(&self, tree: &Path, library: &str) -> Result<String> {
        let (layout, home, name) = (self.docs(), index::git_home(tree)?, plain(library));
        layout.make()?;
        let lock = layout.asked_job(&home, &name).with_extension("lock");
        let Some(_lock) = Held::try_take(scratchcrew_base::flock::open(&lock)?)? else {
            return Ok("Another job indexes this documentation now.\n".into());
        };
        let (docs, problem) = match self.fetch_asked(tree, library).await {
            Ok(docs) => (docs, None),
            Err(e) => (Vec::new(), Some(index::short(&format!("{e:#}")))),
        };
        let told = match &problem {
            Some(problem) => format!("No documentation: {library} ({problem})\n"),
            None => format!("Documentation: {}\n", docs.iter().filter_map(|d| self.about(&d.id)).map(|a| a.title).collect::<Vec<_>>().join(", ")),
        };
        let file = layout.asked(&home);
        let turn = scratchcrew_base::flock::open(&file.with_extension("lock"))?;
        let _turn = tokio::task::spawn_blocking(move || Held::wait(turn)).await??;
        let mut asked = self.asked(&home);
        asked.home = home;
        asked.requests.retain(|r| r.library != name);
        asked.requests.push(Request { library: name, docs, problem, at: now_secs() });
        index::write_json(&file, &asked)?;
        Ok(told)
    }

    async fn fetch_asked(&self, tree: &Path, library: &str) -> Result<Vec<Used>> {
        let mut problems = Vec::new();
        let (lists, docs) = self.doc_lists(&mut problems).await?;
        let groups = self.groups_of(tree, library, &lists, &docs).await?;
        let (mut found, mut problem): (Vec<Used>, Option<anyhow::Error>) = (Vec::new(), None);
        for group in groups {
            match self.first_of(tree, &group).await {
                Ok(id) => found.push(Used { id, libraries: group.names() }),
                Err(e) => problem = problem.or(Some(e)),
            }
        }
        match (found.is_empty(), problem) {
            (false, _) => Ok(found),
            (true, Some(problem)) => Err(problem),
            (true, None) => bail!("{}", problems.into_iter().next().unwrap_or_else(|| "the code index has all that is known about it".into())),
        }
    }

    /// The documentations that a request can mean: an address, a library of the repository, a name of
    /// DevDocs, the name of a repository of the list of sources, or a library of a package registry, in
    /// this order. DevDocs comes before the registries, as
    /// people chose what it has, and a registry can have any package under a well-known name.
    pub(super) async fn groups_of(&self, tree: &Path, library: &str, lists: &[Listed], docs: &[Doc]) -> Result<Vec<Group>> {
        if library.trim().to_lowercase().starts_with("https://") {
            let source = source::parse(library)?;
            let version = source.reference.unwrap_or_else(|| "newest".into());
            let origin = Origin { ecosystem: "source".into(), name: source.place, version, repository: Some(source.url), ..Default::default() };
            return Ok(groups(vec![origin], lists, docs));
        }
        let (name, version) = name_and_version(library);
        if super::is_dotnet(name) {
            let origin = Origin { ecosystem: "dotnet".into(), name: "std".into(), version: version.unwrap_or("newest").into(), ..Default::default() };
            return Ok(groups(vec![origin], lists, docs));
        }
        let (libraries, _) = self.index.libraries(tree, None).await;
        let used: Vec<&Library> = libraries.iter().filter(|l| l.manages.is_empty() && (l.matches(name) || l.matches(library))).collect();
        if used.is_empty()
            && let Some(doc) = of_devdocs(docs, name, version)
        {
            let origin = Origin { ecosystem: "devdocs".into(), name: name.to_lowercase(), version: version.unwrap_or(doc.describes()).into(), ..Default::default() };
            let repository = doc.repository().map(|url| Pick::Repository { url: url.into(), folders: Vec::new() });
            let picks = [Pick::DevDocs { doc, skip: Vec::new() }].into_iter().chain(repository).collect();
            return Ok(vec![Group { picks, libraries: vec![origin] }]);
        }
        if used.is_empty()
            && !name.contains(':')
            && let Some(address) = choice::address_of(lists, name)
        {
            let source = source::parse(&address)?;
            let origin = Origin { ecosystem: "source".into(), name: source.place, version: version.unwrap_or("newest").into(), repository: Some(source.url), ..Default::default() };
            return Ok(groups(vec![origin], lists, docs));
        }
        let version = version.or(used.first().map(|l| l.version.as_str()).filter(|v| v.contains(|c: char| c.is_ascii_digit())));
        // Only the registries of the languages of the repository, else a name fits by chance.
        let programs = self.index.providers_for(&libraries);
        let (ecosystem, name) = match name.split_once(':') {
            Some((ecosystem, rest)) if ["npm", "python", "rust", "go", "maven", "nuget", "composer", "luarocks", "rubygems"].contains(&ecosystem) => (Some(ecosystem), rest),
            _ => (None, name),
        };
        let programs = if ecosystem.is_some() { self.index.providers.find() } else { programs };
        let mut found = self.registries(&programs, tree, name, version, ecosystem).await;
        // A registry knows whole versions only, and people say "react 18".
        if let (Err(_), Some(part)) = (&found, version.filter(|v| is_part(v))) {
            found = self.registries(&programs, tree, name, None, ecosystem).await.and_then(|newest| with_part(newest, part));
        }
        Ok(groups(one_registry(found?, name)?, lists, docs))
    }

    /// Where the package registries say that a library comes from. An error if none knows it.
    async fn registries(&self, programs: &[Program], tree: &Path, name: &str, version: Option<&str>, ecosystem: Option<&str>) -> Result<Vec<Origin>> {
        let (mut found, mut failed) = (Vec::new(), Vec::new());
        for program in programs {
            match provider::origin(program, tree, name, version, &self.index.call(program, tree, None).await).await {
                Ok(origins) => found.extend(origins.into_iter().filter(|o| ecosystem.is_none_or(|e| e == o.ecosystem))),
                Err(e) => failed.push(format!("{e:#}").trim_start_matches("Error: ").to_string()),
            }
        }
        if found.is_empty() {
            bail!("{}", unknown(name, failed));
        }
        Ok(found)
    }

    /// The lists of sources, and what DevDocs has.
    pub(super) async fn doc_lists(&self, problems: &mut Vec<String>) -> Result<(Vec<Listed>, Vec<Doc>)> {
        let own = scratchcrew_base::paths::config_dir()?.join("docs.toml");
        let own = own.is_file().then(|| std::fs::read_to_string(&own).with_context(|| format!("cannot read {}", own.display()))).transpose()?;
        let lists = choice::lists(own.as_deref())?;
        // Without the list of DevDocs, the repositories still have most pages.
        let docs = tokio::task::spawn_blocking(devdocs::list).await?.unwrap_or_else(|e| {
            problems.push(format!("{e:#}"));
            Vec::new()
        });
        Ok((lists, docs))
    }
}

/// A work tree for the providers: that of an index, else the main checkout of the repository.
pub(super) fn tree_of(catalogs: &[Catalog], home: &Path) -> PathBuf {
    let main = || if home.ends_with(".git") { home.parent().unwrap_or(home) } else { home }.to_path_buf();
    catalogs.iter().map(|c| c.root.clone()).find(|root| root.is_dir()).unwrap_or_else(main)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_names_a_library_with_a_version_or_without() {
        for (text, parts) in [
            ("redis", ("redis", None)),
            ("redis 5.1", ("redis", Some("5.1"))),
            (" @shop/pay@2.0.0", ("@shop/pay", Some("2.0.0"))),
            ("@shop/pay", ("@shop/pay", None)),
            ("io.shop:pay:2.1", ("io.shop:pay", Some("2.1"))),
            ("io.shop:pay", ("io.shop:pay", None)),
            ("github.com/shop/pay v2.1.0", ("github.com/shop/pay", Some("v2.1.0"))),
            ("Spring Boot 4", ("Spring Boot", Some("4"))),
        ] {
            assert_eq!(name_and_version(text), parts, "{text}");
        }
    }

    #[test]
    fn a_tool_of_the_collection_is_known_by_its_name() {
        let docs: Vec<Doc> = serde_json::from_str(
            r#"[{"slug":"postgresql~18","version":"18","release":"18.1"},{"slug":"postgresql~17","version":"17","release":"17.7"},{"slug":"nextjs","release":"16.5.1"}]"#,
        )
        .unwrap();
        let of = |name, version| of_devdocs(&docs, name, version).map(|d| d.describes().to_string());
        assert_eq!(of("PostgreSQL", None).as_deref(), Some("18.1"));
        assert_eq!(of("postgresql", Some("17")).as_deref(), Some("17.7"));
        assert_eq!(of("postgresql", Some("9.6")), None);
        assert_eq!(of("Next.js", None).as_deref(), Some("16.5.1"));
        assert_eq!(of("next", None), None);
    }

    #[test]
    fn a_name_of_two_registries_is_a_question() {
        let of = |ecosystem: &str| Origin { ecosystem: ecosystem.into(), name: "pay".into(), version: "1.0".into(), ..Default::default() };
        assert_eq!(one_registry(vec![of("npm")], "pay").unwrap().len(), 1);
        let error = one_registry(vec![of("python"), of("npm")], "pay").unwrap_err().to_string();
        assert!(error.contains("npm:pay, python:pay. A library of Java"), "{error}");
    }

    #[test]
    fn a_short_name_that_no_registry_has_gets_the_form_of_a_java_library() {
        let error = unknown("cart", vec!["nuget.org has no package cart".into()]);
        assert!(error.starts_with("no package registry has a library with the name cart. A library of Java or Kotlin needs its group and artifact"), "{error}");
        assert!(error.ends_with("nuget.org has no package cart"), "a failed request stays visible: {error}");
        assert_eq!(unknown("org.shop:cart", vec!["no org.shop:cart".into()]), "no org.shop:cart");
    }

    #[test]
    fn a_part_of_a_version_means_the_newest_one_that_starts_with_it() {
        let newest = |version: &str| vec![Origin { name: "pay".into(), version: version.into(), ..Default::default() }];
        assert!(is_part("18") && is_part("4.1") && !is_part("4.1.0"));
        assert!(with_part(newest("18.3.1"), "18").is_ok() && with_part(newest("v2.1.0"), "2.1").is_ok());
        let error = with_part(newest("180.0.1"), "18").unwrap_err().to_string();
        assert_eq!(error, "the newest version of pay is 180.0.1. For 18, name a whole version");
    }

    #[test]
    fn a_failed_request_is_tried_again_later() {
        let request = |at: u64, docs: Vec<Used>| Request { library: "pay".into(), docs, problem: None, at };
        assert!(request(now_secs(), Vec::new()).is_settled());
        assert!(!request(now_secs() - 601, Vec::new()).is_settled());
        assert!(request(0, vec![Used { id: "x".into(), libraries: Vec::new() }]).is_settled());
    }
}
