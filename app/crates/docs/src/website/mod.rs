//! Documentation from the official website of a library, for one that has no other source. This finds
//! the list of its pages, reads those that fit the version, and keeps to the rules that the website has
//! for programs. Like all addresses from outside, each one must be public.

mod addresses;
mod robots;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use futures_util::stream::{self, StreamExt};
use url::Url;

use self::addresses::Chosen;
use self::robots::Robots;
use super::sections::{self, Format};
use super::store::Page;
use super::{LEAST_PAGES, is_thin};
use scratchcrew_base::guard::Guard;
use scratchcrew_web::fetch::{self, Failure};

/// The name that a website sees, and that its rules can name.
const AGENT: &str = "scratchcrew";
const MOST_PAGES: usize = 1500;
/// Requests to one website at the same time.
const AT_ONCE: usize = 4;
/// The time for all pages of a website. What is read by then counts.
const LONGEST: Duration = Duration::from_secs(480);
/// The longest wait between two requests that a website can ask for.
const LONGEST_DELAY: Duration = Duration::from_secs(10);
const LARGEST_PAGE: usize = 4_000_000;
/// A list of pages can name more lists.
const MOST_LISTS: usize = 20;
/// How often the first page of a website can have moved.
const MOST_MOVES: usize = 3;
/// How many links away from the start a page can be, if the website has no list of its pages.
const DEEPEST: usize = 3;

/// The documentation of a website.
pub(crate) struct Site {
    /// A name for people, such as `docs.shop.example/pay`.
    pub place: String,
    pub pages: Vec<Page>,
    /// The version that the addresses of its pages name.
    pub version: Option<String>,
    /// The address before the path of a page.
    pub base: String,
    /// False if the same pages are for all versions.
    pub has_versions: bool,
    /// Where the start page leads to.
    pub links: Vec<String>,
}

/// One answer of a website.
struct Answer {
    url: Url,
    is_html: bool,
    body: String,
}

pub(crate) struct Web {
    client: reqwest::Client,
    guard: Arc<Guard>,
}

impl Web {
    /// `allow_hosts` are the private hosts that agents may open.
    pub(crate) fn new(allow_hosts: &[String]) -> Result<Web> {
        let guard = Arc::new(Guard::new(allow_hosts));
        Ok(Web { client: fetch::client(&guard, AGENT).context("cannot make a client for websites")?, guard })
    }

    async fn get(&self, url: &str) -> Result<Answer> {
        if scratchcrew_web::reach::refusal_for(url).is_some() {
            anyhow::bail!("{url} was not asked, as the way to the web is closed");
        }
        let (url, response) = fetch::follow(&self.client, &self.guard, url, |request| request).await.map_err(|failure| match failure {
            Failure::Refused(why) | Failure::Unreachable(why, _) | Failure::NoAnswer(why, _) => anyhow::anyhow!("cannot read {url}: {why}"),
        })?;
        if !response.status().is_success() {
            bail!("{url} answered {}", response.status());
        }
        let (kind, body) = fetch::text_of(&url, response, LARGEST_PAGE).await.map_err(anyhow::Error::msg)?;
        Ok(Answer { url, is_html: kind.contains("html"), body })
    }

    /// The page behind an address. A page that moved can say so in its text, for browsers.
    async fn start(&self, address: &str) -> Result<Answer> {
        let mut page = self.get(address).await?;
        for _ in 0..MOST_MOVES {
            let Some(next) = moved_to(&page) else { break };
            page = self.get(next.as_str()).await?;
        }
        Ok(page)
    }

    async fn robots(&self, url: &Url) -> Robots {
        match url.join("/robots.txt") {
            // Without the file, a website has no rules.
            Ok(file) => self.get(file.as_str()).await.map(|a| Robots::parse(&a.body, AGENT)).unwrap_or_default(),
            Err(_) => Robots::default(),
        }
    }

    /// Read the documentation of a library from the address that its package names, in the version that
    /// fits best.
    pub(crate) async fn read(&self, address: &str, version: &str) -> Result<Site> {
        let mut start = self.start(address).await?;
        if !addresses::is_docs(&start.url)
            && let Some(link) = addresses::docs_link(&start.url, &links(&start))
        {
            // Without its documentation, the home page is still the best start.
            start = self.start(link.as_str()).await.unwrap_or(start);
        }
        let robots = self.robots(&start.url).await;
        if !robots.allows(start.url.path()) {
            bail!("{} does not let programs read its pages", start.url);
        }
        let scope = addresses::scope(&start.url);
        let begun = Instant::now();
        let place = format!("{}{}", start.url.host_str().unwrap_or_default().trim_start_matches("www."), scope.trim_end_matches('/'));
        let leads: Vec<String> = links(&start).into_iter().map(|(url, _)| url.into()).collect();
        let listed = self.listed(&start.url, &scope, &robots, version).await;
        // Pages of the exact version are better than one file about the newest one.
        if listed.version.is_none()
            && let Some((page, base)) = self.whole(&start.url, &scope, &robots).await
        {
            return Ok(Site { place, pages: vec![page], version: None, base, has_versions: listed.has_versions, links: leads });
        }
        let (chosen, known) = if listed.pages.len() >= LEAST_PAGES { (listed, BTreeMap::new()) } else { self.linked(&start, &scope, &robots, version).await };
        let delay = robots.delay.map(|d| d.min(LONGEST_DELAY));
        let allowed: Vec<Url> = chosen.pages.into_iter().filter(|p| robots.allows(p.path())).take(MOST_PAGES).collect();
        let at_once = if delay.is_some() { 1 } else { AT_ONCE };
        let mut reading = stream::iter(allowed.iter().map(|url| {
            let known = known.get(url.path()).cloned();
            async move {
                if let Some(page) = known {
                    return Ok(page);
                }
                tokio::time::sleep(delay.unwrap_or_default()).await;
                self.page(url).await
            }
        }))
        .buffered(at_once);
        let (mut pages, mut problem) = (Vec::new(), None);
        while let Some(page) = reading.next().await {
            match page {
                Ok(page) => pages.push(page),
                // One page that is gone is no reason to lose the others.
                Err(e) => problem = problem.or(Some(e)),
            }
            if begun.elapsed() > LONGEST {
                break;
            }
        }
        if pages.iter().all(|p| p.sections.is_empty()) {
            let why = problem.map_or("its pages need scripts to show their text".to_string(), |e| format!("{e:#}"));
            bail!("{} has no text that scratchcrew can read: {why}", start.url);
        }
        if is_thin(&pages) {
            bail!("{} has only a short text", start.url);
        }
        Ok(Site { place, pages, version: chosen.version, base: base(&start.url), has_versions: chosen.has_versions, links: leads })
    }

    async fn page(&self, url: &Url) -> Result<Page> {
        self.linking(url).await.map(|(page, _)| page)
    }

    /// A page, and where it leads to.
    async fn linking(&self, url: &Url) -> Result<(Page, Vec<Url>)> {
        let answer = self.get(url.as_str()).await?;
        tokio::task::spawn_blocking(move || (page_of(&answer), links(&answer).into_iter().map(|(url, _)| url).collect())).await.context("a page stopped the reader")
    }

    /// One file with the text of the whole documentation, which some websites have for programs, and the
    /// address before its path.
    async fn whole(&self, start: &Url, scope: &str, robots: &Robots) -> Option<(Page, String)> {
        for path in places(scope, "llms-full.txt") {
            let Some(url) = start.join(&path).ok().filter(|_| robots.allows(&path)) else { continue };
            // Most websites do not have it.
            let Ok(answer) = self.get(url.as_str()).await else { continue };
            let sections = sections::split(&answer.body, Format::Markdown, start.host_str().unwrap_or_default());
            if !answer.is_html && sections.len() >= LEAST_PAGES {
                return Some((Page { path: below(&answer.url), sections }, base(&answer.url)));
            }
        }
        None
    }

    /// The pages that the lists of a website name: its sitemaps, else its file for language models.
    async fn listed(&self, start: &Url, scope: &str, robots: &Robots, version: &str) -> Chosen {
        let own = places(scope, "sitemap.xml").into_iter().filter_map(|path| start.join(&path).ok()).map(String::from);
        let mut open: Vec<String> = robots.sitemaps.iter().cloned().chain(own).rev().collect();
        let (mut seen, mut pages): (BTreeSet<String>, Vec<Url>) = (BTreeSet::new(), Vec::new());
        while let Some(list) = open.pop() {
            if seen.len() >= MOST_LISTS || !seen.insert(list.clone()) {
                continue;
            }
            let Ok(answer) = self.get(&list).await else { continue };
            let (found, more) = sitemap(&answer.body);
            pages.extend(found);
            // Lists of the same part of the website come first.
            let (near, far): (Vec<String>, Vec<String>) = more.into_iter().partition(|url| url.contains(scope.trim_end_matches('/')));
            open.extend(far.into_iter().chain(near));
        }
        let chosen = addresses::choose(&pages, start, scope, version);
        if chosen.pages.len() >= LEAST_PAGES {
            return chosen;
        }
        for path in places(scope, "llms.txt") {
            let Some(url) = start.join(&path).ok().filter(|_| robots.allows(&path)) else { continue };
            let Ok(answer) = self.get(url.as_str()).await else { continue };
            let chosen = addresses::choose(&markdown_links(&answer.body, &answer.url), start, scope, version);
            if !answer.is_html && chosen.pages.len() >= LEAST_PAGES {
                return chosen;
            }
        }
        chosen
    }

    /// The pages that the start page leads to, for a website without a list, and those that were read on
    /// the way, by their paths.
    async fn linked(&self, start: &Answer, scope: &str, robots: &Robots, version: &str) -> (Chosen, BTreeMap<String, Page>) {
        let mut all: Vec<Url> = links(start).into_iter().map(|(url, _)| url).chain([start.url.clone()]).collect();
        let mut seen: BTreeSet<String> = BTreeSet::from([start.url.path().to_string()]);
        let mut known = BTreeMap::new();
        for _ in 1..DEEPEST {
            let next: Vec<Url> =
                addresses::choose(&all, &start.url, scope, version).pages.into_iter().filter(|p| robots.allows(p.path()) && seen.insert(p.path().into())).collect();
            if next.is_empty() || seen.len() > MOST_PAGES || robots.delay.is_some() {
                break;
            }
            let mut reading = stream::iter(next.iter().take(MOST_PAGES).map(|url| async move { (url, self.linking(url).await) })).buffered(AT_ONCE);
            while let Some((url, found)) = reading.next().await {
                // The page is asked for again later, and then its error counts.
                let Ok((page, links)) = found else { continue };
                known.insert(url.path().to_string(), page);
                all.extend(links);
            }
        }
        (addresses::choose(&all, &start.url, scope, version), known)
    }
}

/// A file in the folder of the documentation, and the same one at the top of the website.
fn places(scope: &str, name: &str) -> BTreeSet<String> {
    BTreeSet::from([format!("{scope}{name}"), format!("/{name}")])
}

fn base(url: &Url) -> String {
    url.join("/").map(String::from).unwrap_or_default()
}

fn below(url: &Url) -> String {
    url.path().trim_start_matches('/').to_string()
}

/// The links of a page with their texts.
fn links(page: &Answer) -> Vec<(Url, String)> {
    if !page.is_html {
        return markdown_links(&page.body, &page.url).into_iter().map(|url| (url, String::new())).collect();
    }
    let document = dom_smoothie::dom_query::Document::from(page.body.as_str());
    let found = document.select("a[href]");
    found.iter().filter_map(|link| Some((page.url.join(&link.attr("href")?).ok()?, link.text().trim().to_string()))).filter(|(url, _)| url.scheme().starts_with("http")).collect()
}

/// Where a page sends each browser at once, such as `<meta http-equiv="refresh" content="0; url=/new/">`.
fn moved_to(page: &Answer) -> Option<Url> {
    if !page.is_html {
        return None;
    }
    let document = dom_smoothie::dom_query::Document::from(page.body.as_str());
    let refresh = document.select("meta[http-equiv]").iter().find(|meta| meta.attr("http-equiv").is_some_and(|kind| kind.eq_ignore_ascii_case("refresh")))?.attr("content")?;
    let (_, target) = refresh.split_once(['=']).filter(|(before, _)| before.trim_end().to_lowercase().ends_with("url"))?;
    page.url.join(target.trim().trim_matches(['"', '\''])).ok().filter(|next| *next != page.url)
}

fn markdown_links(text: &str, at: &Url) -> Vec<Url> {
    text.split("](").skip(1).filter_map(|rest| rest.split([')', ' ', '\n']).next()).filter_map(|link| at.join(link).ok()).collect()
}

/// The pages that a sitemap names, and the other sitemaps that it names.
fn sitemap(text: &str) -> (Vec<Url>, Vec<String>) {
    let Ok(document) = roxmltree::Document::parse(text) else { return (Vec::new(), Vec::new()) };
    let root = document.root_element();
    let entries = root.children().filter_map(|entry| entry.children().find(|c| c.tag_name().name() == "loc")?.text()).map(|text| text.trim().to_string());
    if root.tag_name().name() == "sitemapindex" { (Vec::new(), entries.collect()) } else { (entries.filter_map(|text| Url::parse(&text).ok()).collect(), Vec::new()) }
}

fn page_of(answer: &Answer) -> Page {
    let (title, text) = if answer.is_html { fetch::extract(&answer.body, answer.url.as_str()) } else { (String::new(), answer.body.clone()) };
    // Many websites add their own name to each title.
    let title = title.split(" | ").next().unwrap_or_default().trim();
    let name = if title.is_empty() { answer.url.path() } else { title };
    let is_empty = answer.is_html && fetch::challenge_marker(title, &text).is_some();
    let has_title = text.lines().any(|line| line.starts_with("# "));
    let text = if has_title || title.is_empty() { text } else { format!("# {title}\n\n{text}") };
    Page { path: below(&answer.url), sections: if is_empty { Vec::new() } else { sections::split(&text, Format::Markdown, name) } }
}

#[cfg(test)]
mod tests;
