//! The service context7 (https://context7.com), for a library without documentation in any other source.
//! It is off unless the settings name it, as it learns which libraries somebody uses, and with `full` also
//! the questions. This module owns what is sent there and how long an answer is kept. Its callers send
//! only libraries that a public registry has.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use url::Url;

use super::choice::Pick;
use super::{Group, repository};
use crate::clock::now_secs;
use crate::index::provider::{self, Origin};
use crate::index::{self, Indexer};

/// What scratchcrew may ask context7.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Context7 {
    #[default]
    Off,
    /// Only where the documentation of a library is. scratchcrew then reads it itself.
    Sites,
    /// Also for an answer to a question, if scratchcrew has none.
    Full,
}

const SERVICE: &str = "https://context7.com";
const LONGEST: Duration = Duration::from_secs(15);
const DAY: u64 = 24 * 3600;
/// How long an answer counts. Without a key, the service allows few requests in a month.
const KEPT: u64 = 30 * DAY;
/// The same for an answer that found nothing, as a library can be added.
const KEPT_NOTHING: u64 = 7 * DAY;
/// How long to wait after a refusal that names no time.
const PAUSE: u64 = 3600;

/// A library in the collection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Found {
    /// `/owner/name` of a repository, or a name below one of [`SITES`].
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    versions: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Results {
    #[serde(default)]
    results: Vec<Found>,
}

/// The start of an id that stands for a website, and not for a repository.
const SITES: [&str; 2] = ["/websites/", "/llmstxt/"];
/// Websites that a program wrote about a repository, or that only show the comments in its code.
const SECOND_HAND: [&str; 2] = ["/websites/deepwiki", "/websites/rs_"];

/// Where the documentation of a library is.
#[derive(Debug, PartialEq)]
pub enum Place {
    Repository(String),
    Website(String),
}

/// An answer to a question.
#[derive(Debug, PartialEq)]
pub struct Answer {
    /// The address for people of what answered.
    pub address: String,
    /// The version that it is about, if the collection has the one of the library.
    pub has_version: bool,
    pub text: String,
}

/// A cached answer.
#[derive(Serialize, Deserialize)]
struct Kept<T> {
    at: u64,
    answer: T,
}

/// The time until which the service refuses requests.
#[derive(Serialize, Deserialize)]
struct Refused {
    until: u64,
}

pub struct Client {
    service: String,
    key: Option<String>,
    cache: PathBuf,
}

fn squeezed(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The names that people use for a library, from its name in the registry and from its repository.
fn names(library: &Origin) -> Vec<&str> {
    fn last(text: &str) -> &str {
        text.rsplit(['/', '.', ':']).next().unwrap_or(text)
    }
    let name = library.name.as_str();
    // The scope of a package is often the name of the project.
    let scope = name.strip_prefix('@').and_then(|n| n.split('/').next());
    let repository = library.repository.as_deref().map(last);
    [repository, scope, Some(last(name)), Some(name)].into_iter().flatten().filter(|n| n.len() > 1).collect()
}

fn is_repository(found: &Found, library: &Origin) -> bool {
    library.repository.as_deref().and_then(|r| r.strip_prefix("https://github.com")).is_some_and(|place| place.eq_ignore_ascii_case(&found.id))
}

/// The entries that are about a library, best first. The service finds similar names too, so its title
/// or its repository must be that of the library.
fn about<'a>(results: &'a [Found], library: &Origin) -> Vec<&'a Found> {
    let names: Vec<String> = names(library).into_iter().map(squeezed).collect();
    let fits = |found: &&Found| !SECOND_HAND.iter().any(|s| found.id.starts_with(s)) && (is_repository(found, library) || names.contains(&squeezed(&found.title)));
    let mut about: Vec<&Found> = results.iter().filter(fits).collect();
    about.sort_by_key(|found| pinned(found, library).is_none());
    about
}

/// Texts of which the documentation of a library holds one: its repository or its full name. A title
/// alone is no proof, as unrelated projects share short names.
pub fn proof(library: &Origin) -> Vec<String> {
    let repository = library.repository.as_deref().and_then(|r| r.strip_prefix("https://"));
    let is_full = |name: &str| name.contains(['.', '/']);
    let name = Some(library.name.as_str()).filter(|n| is_full(n));
    // The name of a Java library ends in its artifact, and its packages start with the rest.
    let group = library.name.rsplit_once('.').map(|(group, _)| group).filter(|g| is_full(g));
    [repository, name, group].into_iter().flatten().map(str::to_lowercase).collect()
}

/// The id of an entry in the version of a library, if the service has it.
fn pinned(found: &Found, library: &Origin) -> Option<String> {
    repository::tag_for(&found.versions, &library.version, &names(library)).map(|version| format!("{}/{version}", found.id))
}

/// The address that the sources of an answer have in common, at the end of a folder.
fn common(text: &str) -> Option<Url> {
    let mut sources = text.lines().filter_map(|l| l.strip_prefix("Source: ")).filter_map(|s| Url::parse(s.trim()).ok());
    let first = sources.next()?;
    let mut path: Vec<String> = first.path().split('/').map(String::from).collect();
    path.pop();
    for other in sources.filter(|other| other.host_str() == first.host_str()) {
        let same = path.iter().zip(other.path().split('/')).take_while(|(a, b)| a == b).count();
        path.truncate(same);
    }
    first.join(&format!("{}/", path.join("/"))).ok()
}

impl Client {
    pub fn new(cache: PathBuf, key: Option<String>) -> Client {
        let service = std::env::var("SCRATCHCREW_CONTEXT7_URL").ok().filter(|v| !v.is_empty()).unwrap_or(SERVICE.into());
        Client { service, key, cache }
    }

    /// The places that can have the documentation of a library, best first.
    pub async fn places(&self, library: &Origin) -> Result<Vec<Place>> {
        let results = self.search(library).await?;
        let mut places = Vec::new();
        // Each website costs one more request, and the first ones are the best.
        for found in about(&results, library).into_iter().filter(|f| !is_repository(f, library)).take(2) {
            if SITES.iter().any(|s| found.id.starts_with(s)) {
                let text = self.context(&found.id, "getting started").await?;
                places.extend(common(&text).map(|url| Place::Website(url.into())));
            } else {
                places.push(Place::Repository(format!("https://github.com{}", found.id)));
            }
        }
        Ok(places)
    }

    /// The text that the service has for a question about a library.
    pub async fn answer(&self, library: &Origin, question: &str) -> Result<Option<Answer>> {
        let results = self.search(library).await?;
        let Some(found) = about(&results, library).into_iter().next() else { return Ok(None) };
        let id = pinned(found, library);
        let text = self.context(id.as_deref().unwrap_or(&found.id), question).await?;
        let has_text = text.contains("Source: ");
        Ok(has_text.then(|| Answer { address: format!("{SERVICE}{}", found.id), has_version: id.is_some(), text }))
    }

    async fn search(&self, library: &Origin) -> Result<Vec<Found>> {
        let name = names(library).first().copied().unwrap_or(&library.name).to_string();
        let query = [("libraryName", name.as_str()), ("query", name.as_str())];
        let found: Results =
            self.kept("search", &query, |r: &Results| r.results.is_empty(), |body| serde_json::from_str(body).context("context7 sent no list of libraries")).await?;
        Ok(found.results)
    }

    async fn context(&self, id: &str, question: &str) -> Result<String> {
        let question = question.split_whitespace().collect::<Vec<_>>().join(" ");
        let query = [("libraryId", id), ("query", question.as_str()), ("type", "txt")];
        self.kept("context", &query, |text: &String| !text.contains("Source: "), |body| Ok(body.to_string())).await
    }

    /// An answer from the cache, else from the service.
    async fn kept<T: Serialize + DeserializeOwned>(&self, call: &str, query: &[(&str, &str)], is_empty: impl Fn(&T) -> bool, read: impl Fn(&str) -> Result<T>) -> Result<T> {
        let address = match call {
            "search" => format!("{}/api/v2/libs/search", self.service),
            _ => format!("{}/api/v2/{call}", self.service),
        };
        let url = Url::parse_with_params(&address, query).with_context(|| format!("{address} is no address"))?;
        let file = self.cache.join(format!("{:016x}.json", crate::paths::hash(url.as_str().as_bytes())));
        if let Some(kept) = index::read_json::<Kept<T>>(&file) {
            let most = if is_empty(&kept.answer) { KEPT_NOTHING } else { KEPT };
            if now_secs().saturating_sub(kept.at) < most {
                return Ok(kept.answer);
            }
        }
        let answer = read(&self.ask(url).await?)?;
        self.clean();
        let kept = Kept { at: now_secs(), answer };
        index::write_json(&file, &kept)?;
        Ok(kept.answer)
    }

    async fn ask(&self, url: Url) -> Result<String> {
        if crate::reach::refusal_for(url.as_str()).is_some() {
            anyhow::bail!("context7 was not asked, as the way to the web is closed");
        }
        let refusal = self.cache.join("refused.json");
        if let Some(refused) = index::read_json::<Refused>(&refusal).filter(|r| r.until > now_secs()) {
            bail!("{}", self.limit(refused.until));
        }
        let client = reqwest::Client::builder().user_agent("scratchcrew").timeout(LONGEST).build().context("cannot make a client for context7")?;
        let mut request = client.get(url);
        if let Some(key) = &self.key {
            request = request.bearer_auth(key);
        }
        // The address holds the question, which must not get into a message or a log.
        let answer = request.send().await.map_err(|e| anyhow::anyhow!("cannot reach context7: {}", e.without_url()))?;
        match answer.status().as_u16() {
            200 => Ok(answer.text().await.map_err(|e| anyhow::anyhow!("context7 stopped in its answer: {}", e.without_url()))?),
            404 => Ok(String::new()),
            401 | 403 => bail!("context7 refuses the key. Check the variable that context7_key_env names"),
            429 => {
                let reset = answer.headers().get("ratelimit-reset").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
                let until = reset.filter(|until| *until > now_secs()).unwrap_or(now_secs() + PAUSE);
                index::write_json(&refusal, &Refused { until })?;
                bail!("{}", self.limit(until))
            }
            other => bail!("context7 answered HTTP {other}"),
        }
    }

    fn limit(&self, until: u64) -> String {
        let hours = until.saturating_sub(now_secs()).div_ceil(3600);
        let wait = match hours {
            1 => "1 hour".to_string(),
            2..=48 => format!("{hours} hours"),
            _ => format!("{} days", hours.div_ceil(24)),
        };
        let help = if self.key.is_none() { ". A key raises the limit: see context7_key_env in the settings" } else { "" };
        format!("context7 allows no more requests for {wait}{help}")
    }

    /// Remove answers that no longer count.
    fn clean(&self) {
        let old = |file: &std::path::Path| file.metadata().and_then(|m| m.modified()).is_ok_and(|at| at.elapsed().is_ok_and(|age| age.as_secs() > KEPT));
        for file in std::fs::read_dir(&self.cache).into_iter().flatten().flatten().map(|e| e.path()).filter(|f| old(f)) {
            #[expect(clippy::let_underscore_must_use, reason = "a file that stays costs only its space")]
            let _ = std::fs::remove_file(file);
        }
    }
}

/// The most text of an answer for each section that an agent gets, in bytes.
const MOST_TEXT: usize = 1600;

/// The first parts of an answer, as many as fit.
fn parts(text: &str, shown: usize) -> String {
    let mut out = String::new();
    for part in text.split("\n--------------------------------\n").map(str::trim).filter(|p| p.contains("Source: ")).take(shown) {
        if !out.is_empty() && out.len() + part.len() > shown * MOST_TEXT {
            break;
        }
        out += part;
        out += "\n\n";
    }
    out
}

impl Indexer {
    fn context7(&self) -> Client {
        Client::new(self.docs().context7(), self.online.context7_key.clone())
    }

    /// Where context7 says that the documentation of a group is, if the settings let scratchcrew ask.
    pub(super) async fn places_of_context7(&self, tree: &Path, group: &Group) -> Result<Vec<Pick>> {
        let Some(library) = group.libraries.first().filter(|_| self.online.context7 >= Context7::Sites) else { return Ok(Vec::new()) };
        if !self.is_public(tree, library).await {
            return Ok(Vec::new());
        }
        let pick = |place| match place {
            Place::Repository(url) => Pick::Repository { url, folders: Vec::new() },
            Place::Website(url) => Pick::Website(url),
        };
        Ok(self.context7().places(library).await?.into_iter().map(pick).collect())
    }

    /// What context7 answers to a question about a library, as a text for an agent.
    pub(super) async fn answer_of_context7(&self, tree: &Path, library: &str, question: &str, shown: usize) -> Result<Option<String>> {
        let mut problems = Vec::new();
        let (lists, docs) = self.doc_lists(&mut problems).await?;
        let groups = self.groups_of(tree, library, &lists, &docs).await?;
        let Some(origin) = groups.iter().find_map(|g| g.libraries.first()) else { return Ok(None) };
        if !self.is_public(tree, origin).await {
            return Ok(None);
        }
        let Some(Answer { address, has_version, text }) = self.context7().answer(origin, question).await? else { return Ok(None) };
        let version = if has_version { String::new() } else { format!(" It does not say whether it describes {} {}.", origin.name, origin.version) };
        Ok(Some(format!("The next parts come from context7 ({address}), a collection of others that a program writes.{version}\n\n{}", parts(&text, shown))))
    }

    /// True if a public registry has a library. Other names never go to context7.
    async fn is_public(&self, tree: &Path, library: &Origin) -> bool {
        for program in self.providers.find() {
            // A registry that does not answer says nothing, so the name stays here.
            if provider::is_public(&program, library, &self.call(&program, tree, None).await).await.unwrap_or(false) {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library(ecosystem: &str, name: &str, version: &str, repository: Option<&str>) -> Origin {
        Origin { ecosystem: ecosystem.into(), name: name.into(), version: version.into(), repository: repository.map(String::from), ..Default::default() }
    }

    fn found(entries: &[(&str, &str, &[&str])]) -> Vec<Found> {
        entries.iter().map(|(id, title, versions)| Found { id: id.to_string(), title: title.to_string(), versions: versions.iter().map(|v| v.to_string()).collect() }).collect()
    }

    #[test]
    fn only_entries_about_the_library_count() {
        let results = found(&[
            ("/websites/deepwiki_shop_pay", "Pay", &[]),
            ("/friend/pay-extras", "Pay Extras", &[]),
            ("/shop/website", "Pay", &[]),
            ("/websites/shop_pay_2_4", "pay", &["2.4.1"]),
            ("/shop/pay-core", "The Shop", &[]),
        ]);
        let ids = |library: Origin| about(&results, &library).into_iter().map(|f| f.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(library("maven", "com.shop.pay", "2.4.1", None)), ["/websites/shop_pay_2_4", "/shop/website"]);
        assert_eq!(ids(library("maven", "com.shop.core", "1.0", Some("https://github.com/Shop/pay-core"))), ["/shop/pay-core"]);
        assert_eq!(ids(library("npm", "@pay/core", "1.0", None)), ["/shop/website", "/websites/shop_pay_2_4"]);
        assert!(ids(library("npm", "cart", "1.0", None)).is_empty());
    }

    #[test]
    fn the_sources_of_an_answer_name_the_website() {
        let text =
            "### A\n\nSource: https://shop.example/docs/pay/cards/new.html\n\ntext\n\n### B\n\nSource: https://shop.example/docs/pay/cash\n\nSource: https://other.example/x\n";
        assert_eq!(common(text).map(String::from).as_deref(), Some("https://shop.example/docs/pay/"));
        assert_eq!(common("Source: https://shop.example/llms.txt\n").map(String::from).as_deref(), Some("https://shop.example/"));
        assert_eq!(common("nothing"), None);
    }
}
