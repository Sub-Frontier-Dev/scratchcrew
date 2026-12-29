//! The servers that gave a build no answer, such as those of a company while its VPN is closed. Maven and
//! Gradle then also give up on libraries that another server has. So the build runs again without them.

use std::collections::{BTreeMap, BTreeSet};
use std::process::Output;
use std::sync::LazyLock;

use anyhow::Result;
use regex::Regex;
use scratchcrew_index::index::source::servers_only;
use url::Url;

/// How `sources.gradle` starts a line about such a server: its address and the reason follow.
const SILENT: &str = "SCRATCHCREW-SILENT\t";

/// For each server, as `host:port`, how it failed.
#[derive(Debug, Default)]
pub(super) struct Silent(BTreeMap<String, Problem>);

#[derive(Debug, Clone)]
struct Problem {
    /// The address of the server without its path, and the reason.
    why: String,
    /// The server gave an answer, but not the file. So it can give others.
    is_refusal: bool,
}

impl Silent {
    pub(super) fn servers(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// Why each library is missing that no other server has. None if each server gave an answer.
    pub(super) fn why(&self) -> Option<String> {
        (!self.0.is_empty()).then(|| self.0.values().map(|problem| problem.why.as_str()).collect::<Vec<_>>().join(", "))
    }

    /// The options for a Maven that asks only these hosts, and none that gave no answer. Such a server fails the
    /// whole build, but one that Maven does not ask only lacks its own libraries. The option of Maven knows no port,
    /// so it leaves out each server of the same host.
    pub(super) fn options_of_maven(&self, asked: &BTreeSet<String>) -> Vec<String> {
        let silent: BTreeSet<&str> = self.servers().map(host_of).collect();
        let hosts: BTreeSet<&str> = asked.iter().map(|server| host_of(server)).filter(|host| !silent.contains(host)).collect();
        vec!["-o".into(), "-Daether.offline.protocols=file".into(), format!("-Daether.offline.hosts={}", Vec::from_iter(hosts).join(","))]
    }

    /// The options for a Maven that also asks the servers that only refused a file. None if there is none of them.
    pub(super) fn options_with_refusing(&self, asked: &BTreeSet<String>) -> Option<Vec<String>> {
        let silent = Silent(self.0.iter().filter(|(_, problem)| !problem.is_refusal).map(|(server, problem)| (server.clone(), problem.clone())).collect());
        (silent.0.len() < self.0.len()).then(|| if silent.0.is_empty() { Vec::new() } else { silent.options_of_maven(asked) })
    }

    /// Adds the servers that the output of a build names. True if one of them is new.
    fn learn(&mut self, done: &Output) -> bool {
        let before = self.0.len();
        let text = [&done.stderr, &done.stdout].map(|text| String::from_utf8_lossy(text).into_owned()).join("\n");
        for (address, cause) in text.lines().filter_map(|line| line.strip_prefix(SILENT)?.split_once('\t')) {
            self.add(address, address, cause);
        }
        if !done.status.success() {
            text.lines().flat_map(told_by_maven).for_each(|(server, address, cause)| self.add(server, address, cause));
            self.told_by_gradle(&text);
        }
        self.0.len() > before
    }

    /// `server` is the address, or the name of the server with its address.
    fn add(&mut self, server: &str, address: &str, cause: &str) {
        if let Some(server_of) = server_of(address) {
            self.0.entry(server_of).or_insert_with(|| Problem { why: no_file(server, cause), is_refusal: is_refusal(cause) });
        }
    }

    /// Gradle gives the cause of a file that it could not get in the lines below, each one deeper than the last.
    fn told_by_gradle(&mut self, text: &str) {
        static FILE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"Could not (?:get resource|GET|HEAD) '(https?://[^']+)'\.?\s*(.*)").expect("the pattern is valid"));
        let mut lines = text.lines();
        while let Some(line) = lines.next() {
            if let Some((_, [address, rest])) = FILE.captures(line).map(|found| found.extract()) {
                let below = lines.clone().map_while(|line| line.trim_start().strip_prefix("> ")).last();
                self.add(address, address, below.unwrap_or(rest));
            }
        }
    }
}

/// The server of an address as `host:port`. One host can have several, such as a proxy beside the server of a team.
pub(super) fn server_of(address: &str) -> Option<String> {
    let url = Url::parse(address).ok()?;
    Some(format!("{}:{}", url.host_str()?, url.port_or_known_default()?))
}

/// True if the cause has a status of HTTP. Maven writes `status code: 401`, `HTTP Status: 401`, or `c-1.0.pom 401` after
/// the address. The port of a server that did not answer is no status.
fn is_refusal(cause: &str) -> bool {
    static STATUS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:status(?: code)?:? |\.[a-z]+ )[45]\d\d\b").expect("the pattern is valid"));
    STATUS.is_match(cause)
}

fn host_of(server: &str) -> &str {
    server.rsplit_once(':').map_or(server, |(host, _)| host)
}

pub(super) fn no_file(server: &str, cause: &str) -> String {
    servers_only(&format!("no file from {server}: {cause}")).into_owned()
}

/// The servers that did not answer Maven: `name (address)`, the address and the cause. Maven says
/// `Could not transfer artifact X from/to name (address): cause`, and one line can hold several of them.
fn told_by_maven(line: &str) -> impl Iterator<Item = (&str, &str, &str)> {
    static SERVER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\S+ \((\S+)\)): (.+)").expect("the pattern is valid"));
    line.split(" from/to ").skip(1).filter_map(|said| {
        let (_, [server, address, cause]) = SERVER.captures(said)?.extract();
        let end = [" (additional failures", "; ", " -> [Help"].iter().filter_map(|mark| cause.find(mark)).min().unwrap_or(cause.len());
        let mut cause = cause.get(..end)?;
        // The bracket around the additional failures ends behind the last of them.
        while cause.ends_with(')') && cause.matches(')').count() > cause.matches('(').count() {
            cause = cause.strip_suffix(')')?;
        }
        Some((server, address, cause))
    })
}

/// What Maven says about a server that did not give a file, without the name of the file.
pub(super) fn said_of_server(line: &str) -> Option<String> {
    told_by_maven(line).next().map(|(server, _, cause)| no_file(server, cause))
}

/// The output of one run, and why the servers that it left out are missing.
pub(super) struct Run {
    pub done: Output,
    pub without: Option<String>,
}

/// Runs a build, and again as long as it names one more server that gave no answer. Gives each run that ended well, the
/// first one first. If none did, the first run is the only one, as it names the real cause.
pub(super) fn run_without(offline: bool, mut run: impl FnMut(&Silent) -> Result<Output>) -> Result<(Vec<Run>, Silent)> {
    let mut silent = Silent::default();
    let mut runs = vec![Run { done: run(&silent)?, without: None }];
    while !offline && runs.last().is_some_and(|last| silent.learn(&last.done)) {
        runs.push(Run { done: run(&silent)?, without: silent.why() });
    }
    if runs.iter().any(|run| run.done.status.success()) {
        runs.retain(|run| run.done.status.success());
    } else {
        runs.truncate(1);
    }
    Ok((runs, silent))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_counts_by_its_host_and_its_port() {
        for (address, server) in [
            ("https://Corp.example/m2", Some("corp.example:443")),
            ("http://corp.example/m2", Some("corp.example:80")),
            ("http://me:word@corp.example:8081/m2?t=1", Some("corp.example:8081")),
            ("http://[::1]:8081/m2", Some("[::1]:8081")),
            ("file:///m2", None),
        ] {
            assert_eq!(server_of(address).as_deref(), server, "{address}");
        }
        let mut silent = Silent::default();
        silent.add("http://corp.example:8081/x", "http://corp.example:8081/x", "refused");
        assert_eq!(silent.servers().collect::<Vec<_>>(), ["corp.example:8081"]);
        let asked = ["corp.example:8082", "other.example:80", "other.example:443"].map(String::from).into();
        assert_eq!(silent.options_of_maven(&asked).last().unwrap(), "-Daether.offline.hosts=other.example");
    }

    #[test]
    fn a_server_that_refused_one_file_is_asked_for_others_and_a_silent_one_is_not() {
        let asked = ["corp.example:443", "gone.example:443"].map(String::from).into();
        for (cause, refuses) in [
            ("status code: 401, reason phrase: Unauthorized (401)", true),
            ("HTTP Status: 500", true),
            ("Authorization failed for https://corp.example/m2/c-1.0.pom 403 Forbidden", true),
            ("Received status code 401 from server: Unauthorized", true),
            ("Connect to corp.example:443 [corp.example/10.0.0.1] failed: Connection refused", false),
            ("corp.example: Name or service not known", false),
            ("Read timed out", false),
        ] {
            let mut silent = Silent::default();
            silent.add("corp (https://corp.example)", "https://corp.example/m2", cause);
            assert_eq!(silent.options_with_refusing(&asked), refuses.then(Vec::new), "{cause}");
            silent.add("gone (https://gone.example)", "https://gone.example/m2", "refused");
            let hosts = silent.options_with_refusing(&asked).map(|options| options.last().unwrap().clone());
            assert_eq!(hosts, refuses.then(|| "-Daether.offline.hosts=corp.example".to_string()), "{cause}");
        }
    }
}
