//! Which requests and answers the web cache may keep. No input or output, so the rules
//! are easy to test.

use hudsucker::hyper::header::{self, HeaderMap, HeaderName};
use hudsucker::hyper::{Method, StatusCode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    Cache,
    /// The client wants a fresh answer: fetch it, and store it for later requests.
    Refresh,
    Pass,
}

/// The User-Agent of a command line tool or of an HTTP library of a script, as a worker uses it
/// by hand. Build tools, package managers and git send their own names, so they pass.
const SCRIPT_AGENTS: [&str; 10] = ["curl/", "wget/", "python-requests/", "python-urllib/", "python-httpx/", "aiohttp/", "httpie/", "node-fetch", "axios/", "libwww-perl/"];

/// The note that refuses a download of library code by a script: a package archive or files of a
/// repository at a ref, which `code_index` reads whole. None for every other request.
pub fn refusal(headers: &HeaderMap, url: &str) -> Option<String> {
    let agent = headers.get(header::USER_AGENT)?.to_str().ok()?.to_ascii_lowercase();
    if !SCRIPT_AGENTS.iter().any(|a| agent.starts_with(a)) {
        return None;
    }
    let fetch = crate::source_fetch::classify(url)?;
    Some(format!("The web cache of scratchcrew refuses this download of library code by a script.\n{}\n", fetch.hint()))
}

/// These request headers always change the body, so they are always part of the key.
const ALWAYS_VARY: [&str; 2] = ["accept", "accept-encoding"];

pub fn for_request(method: &Method, headers: &HeaderMap) -> Use {
    if method != Method::GET {
        return Use::Pass;
    }
    let personal =
        [header::AUTHORIZATION, header::COOKIE, header::RANGE, header::IF_MATCH, header::IF_NONE_MATCH, header::IF_MODIFIED_SINCE, header::IF_UNMODIFIED_SINCE, header::IF_RANGE];
    if personal.iter().any(|name| headers.contains_key(name)) {
        return Use::Pass;
    }
    let control = directives(headers, header::CACHE_CONTROL);
    if control.iter().any(|d| d == "no-store") {
        return Use::Pass;
    }
    let pragma = directives(headers, header::PRAGMA);
    if control.iter().any(|d| d == "no-cache" || d == "max-age=0") || pragma.iter().any(|d| d == "no-cache") {
        return Use::Refresh;
    }
    Use::Cache
}

/// True if the cache may store this answer. A cookie that the answer sets does not stop it:
/// the request had no cookie and no login, so the body is the same for everyone. CDNs such as
/// the one of Maven Central set a bot cookie on every file. The stored copy drops the cookie.
pub fn storable(status: StatusCode, headers: &HeaderMap) -> bool {
    if !matches!(status.as_u16(), 200 | 203 | 301 | 308) || headers.contains_key(header::CONTENT_RANGE) {
        return false;
    }
    let control = directives(headers, header::CACHE_CONTROL);
    if control.iter().any(|d| d == "no-store" || d == "private" || d == "no-cache") {
        return false;
    }
    !directives(headers, header::VARY).iter().any(|d| d == "*")
}

pub fn vary_names(response: &HeaderMap) -> Vec<String> {
    let mut names: Vec<String> = ALWAYS_VARY.iter().map(|s| s.to_string()).collect();
    names.extend(directives(response, header::VARY));
    names.sort();
    names.dedup();
    names
}

pub fn vary_values(names: &[String], request: &HeaderMap) -> Vec<(String, String)> {
    names.iter().map(|name| (name.clone(), value(request, name))).collect()
}

pub fn vary_matches(stored: &[(String, String)], request: &HeaderMap) -> bool {
    stored.iter().all(|(name, wanted)| value(request, name) == *wanted)
}

pub fn key(method: &Method, uri: &str) -> String {
    format!("{method} {uri}")
}

/// All values of one header, joined, so that two lines and one line with a comma compare equal.
fn value(headers: &HeaderMap, name: &str) -> String {
    let Ok(name) = HeaderName::try_from(name) else { return String::new() };
    headers.get_all(name).iter().filter_map(|v| v.to_str().ok()).map(str::trim).collect::<Vec<_>>().join(", ")
}

fn directives(headers: &HeaderMap, name: HeaderName) -> Vec<String> {
    headers
        .get_all(name)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|d| d.trim().to_ascii_lowercase().replace(' ', ""))
        .filter(|d| !d.is_empty())
        .collect()
}

/// Headers that belong to one connection or one client, so a stored answer does not keep them.
pub fn not_stored(name: &str) -> bool {
    matches!(
        name,
        "connection" | "keep-alive" | "proxy-authenticate" | "proxy-authorization" | "te" | "trailer" | "transfer-encoding" | "upgrade" | "set-cookie" | "content-length" | "age"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use hudsucker::hyper::header::HeaderValue;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(HeaderName::try_from(*name).unwrap(), HeaderValue::from_str(value).unwrap());
        }
        map
    }

    #[test]
    fn only_plain_get_requests_use_the_cache() {
        assert_eq!(for_request(&Method::GET, &headers(&[("accept", "*/*")])), Use::Cache);
        assert_eq!(for_request(&Method::HEAD, &HeaderMap::new()), Use::Pass);
        assert_eq!(for_request(&Method::POST, &HeaderMap::new()), Use::Pass);
        for personal in ["authorization", "cookie", "range", "if-none-match", "if-modified-since"] {
            assert_eq!(for_request(&Method::GET, &headers(&[(personal, "x")])), Use::Pass, "{personal}");
        }
        assert_eq!(for_request(&Method::GET, &headers(&[("cache-control", "no-store")])), Use::Pass);
        assert_eq!(for_request(&Method::GET, &headers(&[("cache-control", "max-age=0")])), Use::Refresh);
        assert_eq!(for_request(&Method::GET, &headers(&[("Cache-Control", "No-Cache")])), Use::Refresh);
        assert_eq!(for_request(&Method::GET, &headers(&[("pragma", "no-cache")])), Use::Refresh);
    }

    #[test]
    fn only_shared_answers_are_stored() {
        let ok = StatusCode::OK;
        assert!(storable(ok, &headers(&[("cache-control", "public, max-age=300")])));
        assert!(storable(StatusCode::MOVED_PERMANENTLY, &HeaderMap::new()));
        assert!(storable(StatusCode::PERMANENT_REDIRECT, &HeaderMap::new()));
        for status in [StatusCode::FOUND, StatusCode::NOT_MODIFIED, StatusCode::PARTIAL_CONTENT, StatusCode::NOT_FOUND, StatusCode::INTERNAL_SERVER_ERROR] {
            assert!(!storable(status, &HeaderMap::new()), "{status}");
        }
        assert!(storable(ok, &headers(&[("set-cookie", "__cf_bm=x")])));
        assert!(!storable(ok, &headers(&[("content-range", "bytes 0-1/2")])));
        assert!(!storable(ok, &headers(&[("cache-control", "max-age=60, private")])));
        assert!(!storable(ok, &headers(&[("cache-control", "no-store")])));
        assert!(!storable(ok, &headers(&[("cache-control", "no-cache")])));
        assert!(!storable(ok, &headers(&[("vary", "Accept, *")])));
    }

    #[test]
    fn vary_names_the_headers_that_change_the_body() {
        let names = vary_names(&headers(&[("vary", "Origin"), ("vary", "Accept-Encoding, User-Agent")]));
        assert_eq!(names, ["accept", "accept-encoding", "origin", "user-agent"]);
        let request = headers(&[("accept-encoding", "gzip"), ("user-agent", "curl/8")]);
        let stored = vary_values(&names, &request);
        assert!(vary_matches(&stored, &request));
        assert!(!vary_matches(&stored, &headers(&[("accept-encoding", "br"), ("user-agent", "curl/8")])));
        assert!(!vary_matches(&stored, &headers(&[("accept-encoding", "gzip")])));
        let split = headers(&[("accept", "a"), ("accept", "b")]);
        assert!(vary_matches(&vary_values(&names, &headers(&[("accept", "a, b")])), &split));
    }

    #[test]
    fn a_script_that_downloads_library_code_is_refused() {
        let jar = "https://repo1.maven.org/maven2/org/flywaydb/flyway-core/12.0.0/flyway-core-12.0.0.jar";
        let file = "https://raw.githubusercontent.com/quarkusio/quarkus/3.40.2/pom.xml";
        for agent in ["curl/8.11.1", "Wget/1.25.0", "python-requests/2.32.3", "Python-urllib/3.12"] {
            let by = headers(&[("user-agent", agent)]);
            assert!(refusal(&by, jar).is_some_and(|r| r.contains("library \"org.flywaydb:flyway-core:12.0.0\"")), "{agent}");
            assert!(refusal(&by, file).is_some_and(|r| r.contains("source \"https://github.com/quarkusio/quarkus@3.40.2\"")), "{agent}");
            assert_eq!(refusal(&by, "https://repo1.maven.org/maven2/io/quarkus/quarkus-bom/3.40.2/quarkus-bom-3.40.2.pom"), None, "{agent}");
        }
        for agent in ["Gradle/9.2.0 (Linux;6.0;amd64) (OpenJDK;25)", "Apache-Maven/3.9.11", "pip/25.0", "npm/11.0.0 node/v24", "cargo 1.92.0", "Go-http-client/1.1", "git/2.51.0"] {
            assert_eq!(refusal(&headers(&[("user-agent", agent)]), jar), None, "{agent}");
        }
        assert_eq!(refusal(&headers(&[]), jar), None);
    }
}
