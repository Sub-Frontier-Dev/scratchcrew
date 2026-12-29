//! The repositories that a `composer.json` names beside Packagist, and what a Composer server among them
//! says about a package. A project takes a package from the first repository that has it.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail};
use regex::Regex;
use scratchcrew_index::index::source::has_login;
use serde::Deserialize;
use serde::de::{DeserializeOwned, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use url::Url;

use super::{Package, archive, or_empty};
use crate::named::{self, Answer as Said};
use crate::registry::Address;

/// The hosts of Packagist itself.
const PACKAGIST: [&str; 3] = ["packagist.org", "repo.packagist.org", "www.packagist.org"];

/// One entry of the field `repositories`.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Entry {
    #[serde(rename = "type")]
    kind: String,
    #[serde(deserialize_with = "or_empty")]
    url: String,
    #[serde(deserialize_with = "or_empty")]
    only: Vec<String>,
    #[serde(deserialize_with = "or_empty")]
    exclude: Vec<String>,
    #[serde(rename = "packagist.org", deserialize_with = "or_empty")]
    packagist_org: Option<bool>,
    #[serde(deserialize_with = "or_empty")]
    packagist: Option<bool>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Written {
    Known(Entry),
    /// `false` turns the repository of this name off.
    Switch(bool),
    Other(IgnoredAny),
}

/// The field `repositories`: a list, or an object with a name for each one. Its order counts.
#[derive(Default)]
pub(super) struct Repositories(Vec<(Option<String>, Written)>);

impl<'de> Deserialize<'de> for Repositories {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct Both;
        impl<'de> Visitor<'de> for Both {
            type Value = Repositories;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("the repositories of Composer")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut list: A) -> Result<Repositories, A::Error> {
                let mut found = Vec::new();
                while let Some(entry) = list.next_element()? {
                    found.push((None, entry));
                }
                Ok(Repositories(found))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Repositories, A::Error> {
                let mut found = Vec::new();
                while let Some((name, entry)) = map.next_entry()? {
                    found.push((Some(name), entry));
                }
                Ok(Repositories(found))
            }
        }
        input.deserialize_any(Both)
    }
}

/// The repositories of one project.
pub(super) struct Servers {
    list: Vec<Server>,
    uses_packagist: bool,
}

struct Server {
    /// The address of its first file. None for a server that is no address of the web, or that has a login
    /// in its address.
    list: Option<Url>,
    /// Also for a server that has a login in its address.
    host: Option<String>,
    /// The names or patterns such as `acme/*` that alone come from here.
    only: Vec<String>,
    exclude: Vec<String>,
}

impl Servers {
    pub(super) fn of(repositories: Repositories) -> Servers {
        let mut servers = Servers { list: Vec::new(), uses_packagist: true };
        for (key, written) in repositories.0 {
            match written {
                Written::Known(entry) => {
                    servers.uses_packagist &= entry.packagist_org != Some(false) && entry.packagist != Some(false);
                    let server = Server::of(entry);
                    // Packagist behind a login can give more than everyone sees, so no name counts as one of Packagist.
                    servers.uses_packagist &= !server.as_ref().and_then(|server| server.host.as_deref()).is_some_and(|host| PACKAGIST.contains(&host));
                    servers.list.extend(server);
                }
                Written::Switch(is_on) => servers.uses_packagist &= is_on || !key.is_some_and(|key| ["packagist", "packagist.org"].contains(&key.as_str())),
                Written::Other(_) => {}
            }
        }
        servers
    }

    /// True if Packagist may learn a name that this project does not have. Without Packagist, or if a
    /// server alone has the names of this form, the name can be a private one.
    pub(super) fn leave_to_packagist(&self, name: &str) -> bool {
        self.uses_packagist && !self.list.iter().any(|server| fits(&server.only, name))
    }

    /// The package as Packagist gave it, or without that sign if it belongs to a server of the project. A
    /// server can copy the sign of Packagist to packages of its own.
    pub(super) fn signed(&self, mut package: Package) -> Package {
        let is_held = || [&package.dist, &package.source].into_iter().flatten().any(|code| self.hold(&code.url));
        if !self.leave_to_packagist(&package.name) || is_held() {
            package.notification_url = None;
        }
        package
    }

    fn hold(&self, address: &str) -> bool {
        let host = Url::parse(address).ok().and_then(|address| address.host_str().map(String::from));
        host.is_some() && self.list.iter().any(|server| server.host == host)
    }

    /// What the first server that has the package says about its releases. None if each server says that
    /// it has none. An error if one does not say it.
    pub(super) fn releases(&self, name: &str) -> Result<Option<Vec<Package>>> {
        for server in self.list.iter().filter(|server| server.may_have(name)) {
            let found = server.releases(name)?;
            if !found.is_empty() {
                return Ok(Some(found.into_iter().map(|package| Package { notification_url: None, ..package }).collect()));
            }
        }
        Ok(None)
    }
}

fn fits(patterns: &[String], name: &str) -> bool {
    patterns.iter().any(|pattern| Regex::new(&format!("(?i)^{}$", regex::escape(pattern).replace("\\*", ".*"))).is_ok_and(|pattern| pattern.is_match(name)))
}

/// The `packages.json` of a server. A server names a file for each package, as Packagist does, or a file
/// for each package with its checksum, or it lists the packages themselves.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct Root {
    metadata_url: Option<String>,
    available_packages: Option<Vec<String>>,
    available_package_patterns: Option<Vec<String>>,
    providers_url: Option<String>,
    #[serde(deserialize_with = "or_empty")]
    provider_includes: BTreeMap<String, Checksum>,
    #[serde(deserialize_with = "or_empty")]
    providers: BTreeMap<String, Checksum>,
    #[serde(deserialize_with = "or_empty")]
    includes: BTreeMap<String, IgnoredAny>,
    #[serde(flatten)]
    answer: Answer,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Checksum {
    sha256: String,
}

/// The releases of packages.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Answer {
    #[serde(deserialize_with = "or_empty")]
    packages: BTreeMap<String, Releases>,
    minified: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Releases {
    List(Vec<Map<String, Value>>),
    ByVersion(BTreeMap<String, Map<String, Value>>),
}

impl Answer {
    /// The releases of one package. A minified answer has for each release only what differs from the one
    /// before, and marks a field that the release does not have.
    pub(super) fn releases(&mut self, name: &str) -> Result<Vec<Package>> {
        const NONE: &str = "__unset";
        let list = match self.packages.remove(name) {
            Some(Releases::List(list)) => list,
            Some(Releases::ByVersion(all)) => all.into_values().collect(),
            None => Vec::new(),
        };
        let (mut whole, mut found) = (Map::new(), Vec::new());
        for release in list {
            if self.minified.is_none() {
                whole.clear();
            }
            whole.extend(release);
            whole.retain(|_, value| value.as_str() != Some(NONE));
            found.push(serde_json::from_value(Value::Object(whole.clone())).with_context(|| format!("a release of {name} has an unknown form"))?);
        }
        Ok(found)
    }
}

/// A JSON file of a server. None if the server has no such file.
fn json<T: DeserializeOwned>(url: &Url) -> Result<Option<T>> {
    let shown = Address::new(url.as_str());
    match named::get(url.as_str())? {
        Said::Body(body) => serde_json::from_slice(&body).map(Some).with_context(|| format!("{shown} is not in the form of a Composer server")),
        Said::Absent => Ok(None),
        Said::Login => bail!("{}", archive::asks_for_login(url.as_str())),
    }
}

impl Server {
    /// None for an entry that is no Composer server, and for Packagist.
    fn of(entry: Entry) -> Option<Server> {
        if entry.kind != "composer" {
            return None;
        }
        // Composer itself reads `https?` as `https` if it can.
        let address = entry.url.replacen("https?://", "https://", 1);
        let is_file = address.split(['?', '#']).next().is_some_and(|path| path.ends_with(".json"));
        let list = if is_file { address } else { format!("{}/packages.json", address.trim_end_matches('/')) };
        let list = Url::parse(&list).ok().filter(|url| matches!(url.scheme(), "http" | "https"));
        let host = list.as_ref().and_then(Url::host_str).map(String::from);
        let list = list.filter(|url| !has_login(url.as_str()));
        let is_packagist = list.as_ref().and_then(Url::host_str).is_some_and(|host| PACKAGIST.contains(&host));
        (!is_packagist).then_some(Server { list, host, only: entry.only, exclude: entry.exclude })
    }

    fn may_have(&self, name: &str) -> bool {
        (self.only.is_empty() || fits(&self.only, name)) && !fits(&self.exclude, name)
    }

    fn releases(&self, name: &str) -> Result<Vec<Package>> {
        let list = self.list.as_ref().context("scratchcrew cannot ask a repository of composer.json, as it is no address of the web or has a login. Run: composer install")?;
        let at = |file: &str| list.join(file).with_context(|| format!("{} names a file that is no address", Address::new(list.as_str())));
        let mut root: Root = json(list)?.with_context(|| format!("{} does not exist", Address::new(list.as_str())))?;
        let of = |file: Url| -> Result<Vec<Package>> { json::<Answer>(&file)?.map_or(Ok(Vec::new()), |mut answer| answer.releases(name)) };
        let mut found = root.answer.releases(name)?;
        if let Some(form) = &root.metadata_url {
            // The second file has the branches.
            for file in [name.to_string(), format!("{name}~dev")].iter().filter(|_| root.may_have(name)) {
                found.extend(of(at(&form.replace("%package%", file))?)?);
            }
            return Ok(found);
        }
        if !root.includes.is_empty() {
            for mut part in parts(&root, &at, &|root| root.includes.keys().cloned().collect())? {
                found.extend(part.answer.releases(name)?);
            }
        }
        if let Some(form) = &root.providers_url {
            for part in parts(&root, &at, &|root| root.provider_includes.iter().map(|(file, sum)| file.replace("%hash%", &sum.sha256)).collect())? {
                root.providers.extend(part.providers);
            }
            if let Some(sum) = root.providers.get(name) {
                found.extend(of(at(&form.replace("%package%", name).replace("%hash%", &sum.sha256))?)?);
            }
        }
        Ok(found)
    }
}

/// How deep a file of a server can lead to others. Those that Satis writes are one deep.
const DEEPEST: usize = 8;

/// The files that `root` leads to, and those that they lead to. `at` gives the address of a file, and `next` the
/// files that one names. Each file counts once, so a circle ends.
fn parts(root: &Root, at: &dyn Fn(&str) -> Result<Url>, next: &dyn Fn(&Root) -> Vec<String>) -> Result<Vec<Root>> {
    let (mut found, mut level, mut seen) = (Vec::new(), next(root), BTreeSet::new());
    for _ in 0..DEEPEST {
        let mut deeper = Vec::new();
        for file in level {
            if seen.insert(file.clone())
                && let Some(part) = json::<Root>(&at(&file)?)?
            {
                deeper.extend(next(&part));
                found.push(part);
            }
        }
        level = deeper;
    }
    if level.iter().any(|file| !seen.contains(file)) {
        bail!("the files of a Composer server lead to others more than {DEEPEST} deep");
    }
    Ok(found)
}

impl Root {
    /// A server can say which packages it has, and then it does not learn the name of another one.
    fn may_have(&self, name: &str) -> bool {
        let (names, patterns) = (&self.available_packages, &self.available_package_patterns);
        let is_named = names.iter().flatten().any(|known| known.eq_ignore_ascii_case(name));
        (names.is_none() && patterns.is_none()) || is_named || patterns.as_ref().is_some_and(|patterns| fits(patterns, name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server can copy the sign of Packagist to a package of its own.
    #[test]
    fn no_package_of_a_server_of_the_project_counts_as_one_of_packagist() {
        let package = || {
            let code = serde_json::json!({"type": "zip", "url": "https://packages.example/dist/a.zip", "reference": "x"});
            serde_json::from_value(serde_json::json!({"name": "corp/secret", "version": "1.0", "notification-url": "https://packagist.org/downloads/", "dist": code})).unwrap()
        };
        for (address, is_signed) in [
            ("https://packages.example", false),
            ("https://reader:pass-word@packages.example/packages.json", false),
            ("https://other.example", true),
            ("https://reader:pass-word@repo.packagist.org", false),
            ("../packages", true),
        ] {
            let servers = Servers::of(serde_json::from_value(serde_json::json!([{"type": "composer", "url": address}])).unwrap());
            assert_eq!(servers.signed(package()).notification_url.is_some(), is_signed, "{address}");
        }
    }
}
