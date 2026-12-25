//! Read one web page as Markdown, over plain HTTP. Each answer says what it found out about the way
//! to the web (`reach::Outcome`), so that the server can tell a closed way from a site that refuses.

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::header;

use crate::reach::{self, Cause};
use scratchcrew_base::guard::{Guard, NoAddress, PublicResolver, Unchecked};

const MAX_BYTES: usize = 5 * 1024 * 1024;
const MAX_REDIRECTS: usize = 10;
const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36";

#[derive(Debug, Clone)]
pub struct Page {
    pub url: String,
    pub title: String,
    pub text: String,
    pub via: &'static str,
    pub form: Form,
}

/// How the text of a page came.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Form {
    /// A page of a site, turned into Markdown. Its lines are those of the Markdown, not of the site.
    Markdown,
    /// A file as the server sent it, such as source code. Its lines are the lines of the file.
    Plain,
}

/// The part of a page that a call asks for.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub struct Asked {
    /// The first character, for a long page.
    pub start: usize,
    pub max_chars: Option<usize>,
    pub find: Option<String>,
    /// The first line, from 1, and the most lines. With one of them the answer numbers its lines.
    pub offset: Option<usize>,
    pub limit: Option<usize>,
}

/// The default and the bounds of the characters of one answer.
const PIECE_CHARS: usize = 12_000;
const FEWEST_CHARS: usize = 500;
const MOST_CHARS: usize = 40_000;

/// The part of `page` that a call asks for, and the note on how to get what follows. A file comes
/// with the numbers of its lines, because a reader of source code cites lines. A page of a site
/// comes as text, unless the call asks for lines.
pub fn piece(page: &Page, asked: &Asked) -> (String, Option<String>) {
    let max = asked.max_chars.unwrap_or(PIECE_CHARS).clamp(FEWEST_CHARS, MOST_CHARS);
    if let Some(word) = asked.find.as_deref().map(str::trim).filter(|w| !w.is_empty()) {
        return (find(&page.text, word, max), None);
    }
    let by_lines = asked.offset.is_some() || asked.limit.is_some() || (page.form == Form::Plain && asked.start == 0);
    if by_lines {
        let (text, next) = lines(&page.text, asked.offset.unwrap_or(1), asked.limit, max);
        return (text, next.map(|n| format!("More lines follow. Call web_fetch again with offset={n}.")));
    }
    let (text, next) = part(&page.text, asked.start, max);
    (text, next.map(|n| format!("More text follows. Call web_fetch again with start={n}.")))
}

/// The lines of a text from line `offset`, which counts from 1, each with its number in front, as
/// the read tool of a worker shows a file. At most `limit` lines and `max` characters. The second
/// value is the number of the next line, if the text has more.
pub fn lines(text: &str, offset: usize, limit: Option<usize>, max: usize) -> (String, Option<usize>) {
    let first = offset.max(1);
    let mut out = String::new();
    for (index, line) in text.lines().enumerate().skip(first - 1) {
        let shown = index + 1 - first;
        let numbered = format!("{}: {line}\n", index + 1);
        let full = limit.is_some_and(|most| shown >= most) || (shown > 0 && out.chars().count() + numbered.chars().count() > max);
        if full {
            return (out, Some(index + 1));
        }
        // One line that is longer than the answer is cut, so that the next call does not get it again.
        out.extend(numbered.chars().take(max));
    }
    (out, None)
}

#[derive(Debug)]
pub enum Outcome {
    Page(Page),
    NeedsBrowser { reason: String, reach: reach::Outcome },
}

/// A page that could not be read: the text for the agent, and what the call found out about the
/// way to the web. None: the call did not go out, as an address rule refused it.
#[derive(Debug, Clone)]
pub struct Unread {
    pub text: String,
    pub reach: Option<reach::Outcome>,
}

impl Unread {
    fn of_site(text: String) -> Unread {
        Unread { text, reach: Some(reach::Outcome::Reached) }
    }
}

/// The most bytes of the page of a refusal that its cause compares.
const PAGE_START: usize = 2048;

pub struct Fetcher {
    client: reqwest::Client,
    guard: Arc<Guard>,
    /// Recently read pages, so that reading the next part does not load the page again.
    pub cache: moka::future::Cache<String, Arc<Page>>,
}

/// A client that reaches only the addresses that `guard` allows, and leaves redirects to [`follow`].
pub fn client(guard: &Arc<Guard>, agent: &str) -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(PublicResolver(guard.clone()))
        .timeout(Duration::from_secs(30))
        .user_agent(agent)
        .build()
}

impl Fetcher {
    pub fn new(guard: Arc<Guard>) -> reqwest::Result<Fetcher> {
        let client = client(&guard, USER_AGENT)?;
        let cache = moka::future::Cache::builder().max_capacity(100).time_to_live(Duration::from_secs(600)).build();
        Ok(Fetcher { client, guard, cache })
    }

    /// Read a page over HTTP.
    pub async fn read(&self, address: &str) -> Result<Outcome, Unread> {
        let ready = |request: reqwest::RequestBuilder| {
            request
                .header(header::ACCEPT, "text/html,application/xhtml+xml,text/markdown,text/plain,application/json;q=0.9,*/*;q=0.8")
                .header(header::ACCEPT_LANGUAGE, "en-US,en;q=0.9")
        };
        let (url, response) = match follow(&self.client, &self.guard, address, ready).await {
            Ok(found) => found,
            Err(Failure::Refused(why)) => return Err(Unread { text: why, reach: None }),
            Err(Failure::Unreachable(why, cause)) => return Err(Unread { text: why, reach: Some(reach::Outcome::Failed(cause)) }),
            Err(Failure::NoAnswer(why, cause)) => return Ok(Outcome::NeedsBrowser { reason: why, reach: reach::Outcome::Failed(cause) }),
        };
        let status = response.status();
        if matches!(status.as_u16(), 403 | 429 | 503) {
            let cause = Cause::of_answer(status.as_u16(), &page_start(response).await);
            return Ok(Outcome::NeedsBrowser { reason: format!("the site answered {status}"), reach: reach::Outcome::Failed(cause) });
        }
        if !status.is_success() {
            let text = format!("{url} answered {status}");
            if reach::refuses_client(status.as_u16()) {
                let cause = Cause::of_answer(status.as_u16(), &page_start(response).await);
                return Err(Unread { text, reach: Some(reach::Outcome::Failed(cause)) });
            }
            return Err(Unread::of_site(text));
        }
        let (kind, body) = text_of(&url, response, MAX_BYTES).await.map_err(Unread::of_site)?;
        if !kind.contains("html") {
            return Ok(Outcome::Page(Page { url: url.to_string(), title: String::new(), text: body, via: "http", form: Form::Plain }));
        }
        let url = url.to_string();
        let extracted = tokio::task::spawn_blocking(move || {
            let (title, text) = extract(&body, &url);
            let scripted = body.contains("<script");
            (Page { url, title, text, via: "http", form: Form::Markdown }, scripted)
        })
        .await
        .map_err(|e| Unread::of_site(e.to_string()))?;
        let (page, scripted) = extracted;
        if let Some(marker) = challenge_marker(&page.title, &page.text) {
            return Ok(Outcome::NeedsBrowser { reason: format!("the page is a challenge ({marker})"), reach: reach::Outcome::Reached });
        }
        if scripted && page.text.trim().chars().count() < 200 {
            return Ok(Outcome::NeedsBrowser { reason: "the page needs scripts to show its text".into(), reach: reach::Outcome::Reached });
        }
        Ok(Outcome::Page(page))
    }
}

/// Why an address gave no answer.
pub enum Failure {
    /// An address rule refuses it, or it does not exist.
    Refused(String),
    /// The name of its host does not resolve.
    Unreachable(String, Cause),
    /// The server did not answer as it should.
    NoAnswer(String, Cause),
}

impl Failure {
    fn of_check(unchecked: Unchecked) -> Failure {
        match unchecked {
            Unchecked::Refused(text) => Failure::Refused(text),
            Unchecked::NoName(text) => Failure::Unreachable(text, Cause::NoName),
        }
    }
}

/// Ask an address, and follow its redirects. Each one passes the address rules again. `ready` adds the
/// headers of a request. The client must not follow redirects itself.
pub async fn follow(
    client: &reqwest::Client,
    guard: &Guard,
    address: &str,
    ready: impl Fn(reqwest::RequestBuilder) -> reqwest::RequestBuilder,
) -> Result<(url::Url, reqwest::Response), Failure> {
    let mut url = guard.check(address).await.map_err(Failure::of_check)?;
    for _ in 0..=MAX_REDIRECTS {
        let response = ready(client.get(url.clone())).send().await.map_err(|e| {
            let chain = error_chain(&e);
            let cause = Cause::of_request(&e);
            match NoAddress::of(&e) {
                Some(NoAddress::Private(_)) => Failure::Refused(chain),
                Some(NoAddress::Lookup(_)) => Failure::Unreachable(chain, cause),
                None if e.is_timeout() => Failure::NoAnswer("the request timed out".into(), cause),
                None => Failure::NoAnswer(format!("the request failed: {chain}"), cause),
            }
        })?;
        if !response.status().is_redirection() {
            return Ok((url, response));
        }
        let target = response.headers().get(header::LOCATION).and_then(|v| v.to_str().ok()).and_then(|v| url.join(v).ok());
        let target = target.ok_or_else(|| Failure::Refused(format!("{url} sent a redirect without a usable target")))?;
        url = guard.check(target.as_str()).await.map_err(Failure::of_check)?;
    }
    Err(Failure::Refused(format!("too many redirects from {address}")))
}

/// The content type and the text of an answer, up to `most` bytes. An error if it is no text.
pub async fn text_of(url: &url::Url, response: reqwest::Response, most: usize) -> Result<(String, String), String> {
    let kind = response.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("text/html").to_ascii_lowercase();
    if !["text/", "json", "xml", "javascript"].iter().any(|t| kind.contains(t)) {
        return Err(format!("{url} is not a text page (content type {kind})"));
    }
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        body.extend_from_slice(&chunk.map_err(|e| format!("the download failed: {}", error_chain(&e)))?);
        if body.len() >= most {
            body.truncate(most);
            break;
        }
    }
    Ok((kind, String::from_utf8_lossy(&body).into_owned()))
}

/// The start of the page of an answer, or less if it breaks off.
async fn page_start(response: reqwest::Response) -> Vec<u8> {
    let mut start = Vec::new();
    let mut stream = response.bytes_stream();
    while start.len() < PAGE_START
        && let Some(Ok(chunk)) = stream.next().await
    {
        start.extend_from_slice(&chunk);
    }
    start.truncate(PAGE_START);
    start
}

fn error_chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(inner) = source {
        text.push_str(": ");
        text.push_str(&inner.to_string());
        source = inner.source();
    }
    text
}

pub fn markdown(html: &str) -> String {
    htmd::HtmlToMarkdown::builder()
        .skip_tags(vec!["script", "style", "noscript", "svg", "template", "iframe", "head"])
        .build()
        .convert(html)
        .map(|text| compact_tables(&text))
        .unwrap_or_default()
}

/// The converter pads table cells to equal width. The padding only costs tokens.
fn compact_tables(text: &str) -> String {
    let mut in_code = false;
    let mut out = Vec::new();
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
        }
        if in_code || !line.starts_with('|') {
            out.push(line.to_string());
            continue;
        }
        let mut short = String::with_capacity(line.len());
        let mut run = (' ', 0);
        for c in line.chars() {
            run = if c == run.0 { (c, run.1 + 1) } else { (c, 1) };
            let extra = (c == ' ' && run.1 > 1) || (c == '-' && run.1 > 3);
            if !extra {
                short.push(c);
            }
        }
        out.push(short);
    }
    out.join("\n")
}

pub fn extract(html: &str, url: &str) -> (String, String) {
    let article = dom_smoothie::Readability::new(keep_bylines(html), Some(url), None).and_then(|mut r| r.parse());
    match article {
        // Readability keeps the main article. For list pages it finds little, then we keep everything.
        Ok(article) if article.text_content.trim().chars().count() >= 500 => (article.title.to_string(), markdown(&article.content)),
        Ok(article) => (article.title.to_string(), markdown(html)),
        Err(_) => (title_of(html), markdown(html)),
    }
}

/// Readability cuts the first author line out of the text, unless the page already
/// names an author in its head. Name a placeholder there, so no text gets lost.
fn keep_bylines(html: &str) -> String {
    const PLACEHOLDER: &str = "<meta name=\"author\" content=\"unknown\">";
    let lower = html.to_ascii_lowercase();
    let head = lower
        .match_indices("<head")
        .find(|(i, _)| matches!(lower.as_bytes().get(i + 5), Some(b'>' | b' ' | b'\n' | b'\t' | b'\r')))
        .and_then(|(i, _)| lower.get(i..)?.find('>').map(|j| i + j + 1));
    let (before, after) = html.split_at_checked(head.unwrap_or(0)).unwrap_or(("", html));
    format!("{before}{PLACEHOLDER}{after}")
}

fn title_of(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let Some(start) = lower.find("<title").and_then(|i| lower.get(i..)?.find('>').map(|j| i + j + 1)) else {
        return String::new();
    };
    let end = lower.get(start..).and_then(|rest| rest.find("</title")).map_or(start, |i| start + i);
    html.get(start..end).unwrap_or_default().trim().to_string()
}

pub fn challenge_marker(title: &str, text: &str) -> Option<&'static str> {
    const TITLES: [&str; 6] = ["just a moment", "attention required", "access denied", "are you a robot", "security check", "captcha"];
    const BODY: [&str; 7] = [
        "verify you are human",
        "verifying you are human",
        "are you a robot",
        "unusual traffic from your computer",
        "complete the security check",
        "enable javascript and cookies to continue",
        "select all squares",
    ];
    let title = title.to_ascii_lowercase();
    if let Some(found) = TITLES.iter().find(|m| title.contains(**m)) {
        return Some(found);
    }
    // A long page that only mentions these words is a normal page.
    if text.chars().count() > 1500 {
        return None;
    }
    let text = text.to_ascii_lowercase();
    BODY.iter().find(|m| text.contains(**m)).copied()
}

/// Cut one part out of a long text. `start` and `max` count characters.
pub fn part(text: &str, start: usize, max: usize) -> (String, Option<usize>) {
    let mut chars = text.chars().skip(start);
    let piece: String = chars.by_ref().take(max).collect();
    let next = chars.next().map(|_| start + max);
    (piece, next)
}

/// The places of a long text that have `word`, each with a few lines around it and the
/// character where it starts. A model then does not read a whole manual in parts.
pub fn find(text: &str, word: &str, max: usize) -> String {
    const BEFORE: usize = 3;
    const AFTER: usize = 12;
    let word = word.to_lowercase();
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut at = Vec::with_capacity(lines.len());
    lines.iter().fold(0, |sum, line| {
        at.push(sum);
        sum + line.chars().count()
    });
    let mut places: Vec<(usize, usize)> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if !line.to_lowercase().contains(&word) {
            continue;
        }
        let (from, to) = (i.saturating_sub(BEFORE), (i + AFTER + 1).min(lines.len()));
        match places.last_mut() {
            Some(last) if from <= last.1 => last.1 = to,
            _ => places.push((from, to)),
        }
    }
    if places.is_empty() {
        return format!("No line of this page has \"{word}\".");
    }
    let mut out = String::new();
    let mut shown = 0;
    for (from, to) in &places {
        let room = max.saturating_sub(out.chars().count());
        if room < 200 {
            break;
        }
        let piece: String = lines.get(*from..*to).unwrap_or_default().concat().chars().take(room).collect();
        out += &format!("[at character {}]\n{}\n\n", at.get(*from).copied().unwrap_or_default(), piece.trim_end());
        shown += 1;
    }
    if shown < places.len() {
        let rest: Vec<String> = places.iter().skip(shown).take(20).filter_map(|(from, _)| at.get(*from)).map(usize::to_string).collect();
        out += &format!("{} more places, at characters {}.\n", places.len() - shown, rest.join(", "));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_failed_request_names_its_cause_from_the_typed_error() {
        let (_held, port) = scratchcrew_testing::closed_port();
        let fetcher = Fetcher::new(Arc::new(Guard::new(&[format!("127.0.0.1:{port}")]))).unwrap();
        let Ok(Outcome::NeedsBrowser { reach, .. }) = fetcher.read(&format!("http://127.0.0.1:{port}/page")).await else { panic!("a refused connection") };
        assert_eq!(reach, reach::Outcome::Failed(Cause::Refused));
        let Err(unread) = fetcher.read("http://no-such-host.invalid/page").await else { panic!("a name that does not resolve") };
        assert_eq!(unread.reach, Some(reach::Outcome::Failed(Cause::NoName)), "{}", unread.text);
        // An allowed name passes the check without a lookup, so the resolver of the request fails on it.
        let allowed = Fetcher::new(Arc::new(Guard::new(&["no-such-host.invalid".to_string()]))).unwrap();
        let Err(unread) = allowed.read("http://no-such-host.invalid/page").await else { panic!("an allowed name that does not resolve") };
        assert_eq!(unread.reach, Some(reach::Outcome::Failed(Cause::NoName)), "{}", unread.text);
        let Err(unread) = fetcher.read("http://localhost/page").await else { panic!("a private name") };
        assert_eq!(unread.reach, None, "the guard refused it before it went out: {}", unread.text);
        assert!(unread.text.starts_with("refused:"), "{}", unread.text);
        // A client without the resolver of the guard, as the one of the search server.
        let plain = reqwest::Client::builder().no_proxy().build().unwrap();
        let error = plain.get(format!("http://127.0.0.1:{port}/")).send().await.unwrap_err();
        assert_eq!(Cause::of_request(&error), Cause::Refused);
    }

    #[test]
    fn a_file_comes_with_the_numbers_of_its_lines_and_a_page_of_a_site_as_text() {
        let file = |text: &str| Page { url: "https://host/a.kt".into(), title: String::new(), text: text.into(), via: "http", form: Form::Plain };
        let source = file("class A {\n    fun one() = 1\n\n    fun two() = 2\n}\n");
        let asked = |offset: Option<usize>, limit: Option<usize>| Asked { offset, limit, ..Asked::default() };
        // A file: numbered from its first line, as the read tool shows a file.
        assert_eq!(piece(&source, &Asked::default()), ("1: class A {\n2:     fun one() = 1\n3: \n4:     fun two() = 2\n5: }\n".to_string(), None));
        // A part of it, with the line that the next call starts at.
        assert_eq!(
            piece(&source, &asked(Some(2), Some(2))),
            ("2:     fun one() = 1\n3: \n".to_string(), Some("More lines follow. Call web_fetch again with offset=4.".to_string()))
        );
        assert_eq!(piece(&source, &asked(Some(4), None)).0, "4:     fun two() = 2\n5: }\n");
        assert_eq!(piece(&source, &asked(None, Some(1))).0, "1: class A {\n");
        // An offset of 0 is the first line, one past the end gives nothing, and a limit of 0 gives the place to go on.
        assert_eq!(piece(&source, &asked(Some(0), Some(1))).0, "1: class A {\n");
        assert_eq!(piece(&source, &asked(Some(9), None)), (String::new(), None));
        assert_eq!(lines(&source.text, 3, Some(0), 100), (String::new(), Some(3)));
        // The characters of one answer bound the lines too, and a line longer than the answer is cut and not sent again.
        let long = file(&format!("{}\nshort\n", "x".repeat(900)));
        let (text, more) = piece(&long, &Asked { max_chars: Some(500), ..Asked::default() });
        assert_eq!((text.chars().count(), more.as_deref()), (500, Some("More lines follow. Call web_fetch again with offset=2.")));
        // A call that names a character to start at gets the text of before, also for a file.
        assert_eq!(piece(&source, &Asked { start: 6, max_chars: Some(500), ..Asked::default() }).0, "A {\n    fun one() = 1\n\n    fun two() = 2\n}\n");
        // A page of a site: text without numbers, and numbers when the call asks for lines.
        let site = Page { form: Form::Markdown, ..file("# Title\n\nText\n") };
        assert_eq!(piece(&site, &Asked::default()), ("# Title\n\nText\n".to_string(), None));
        assert_eq!(piece(&site, &asked(Some(3), None)).0, "3: Text\n");
        // find shows its places, as before, for both.
        assert!(piece(&source, &Asked { find: Some("two".into()), ..Asked::default() }).0.contains("fun two() = 2"));
    }

    #[test]
    fn long_text_comes_in_parts() {
        let (first, next) = part("abcdefgh", 0, 3);
        assert_eq!((first.as_str(), next), ("abc", Some(3)));
        let (last, next) = part("abcdefgh", 6, 3);
        assert_eq!((last.as_str(), next), ("gh", None));
    }

    #[test]
    fn places_with_a_word_come_with_their_position() {
        let text = format!("{}the Needle is here\n{}needle again\n", "hay\n".repeat(40), "hay\n".repeat(40));
        let found = find(&text, "needle", 4000);
        assert!(found.starts_with("[at character 148]\n"), "{found}");
        assert_eq!(found.matches("[at character").count(), 2);
        let short = find(&text, "needle", 250);
        assert!(short.contains("1 more places, at characters"), "{short}");
        assert!(find(&text, "thread", 4000).starts_with("No line"));
    }

    #[test]
    fn challenge_pages_are_found() {
        assert!(challenge_marker("Just a moment...", "").is_some());
        assert!(challenge_marker("Shop", "Please verify you are human").is_some());
        let article = format!("{} verify you are human", "word ".repeat(1000));
        assert!(challenge_marker("How captchas work", "short").is_some());
        assert!(challenge_marker("An article", &article).is_none());
    }

    #[test]
    fn table_padding_is_removed() {
        let table = "| a        | b   |\n| -------- | --- |\n```\n|  keep  |\n```";
        assert_eq!(compact_tables(table), "| a | b |\n| --- | --- |\n```\n|  keep  |\n```");
    }

    #[test]
    fn author_lines_stay_in_the_text() {
        let quote = |who: &str| {
            format!(
                "<div class=\"quote\"><span>{}</span><span>by <small class=\"author\">{who}</small></span></div>",
                "A long quoted sentence, with commas, to count as text. ".repeat(5)
            )
        };
        for head in ["<head><title>Q</title></head>", ""] {
            let html = format!("<html>{head}<body><div>{}{}{}</div></body></html>", quote("Ada First"), quote("Bob Second"), quote("Cy Third"));
            let (_, text) = extract(&html, "https://example.com/");
            assert!(text.contains("Ada First"), "{text}");
        }
    }

    #[test]
    fn html_becomes_markdown_without_scripts() {
        let (title, text) =
            extract("<html><head><title>T</title></head><body><h1>Head</h1><p>Body <a href=\"/x\">link</a></p><script>bad()</script></body></html>", "https://example.com/");
        assert_eq!(title, "T");
        assert!(text.contains("Body"), "{text}");
        assert!(!text.contains("bad()"), "{text}");
    }
}
