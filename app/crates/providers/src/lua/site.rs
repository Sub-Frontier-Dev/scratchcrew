//! Rocks from luarocks.org, or from a server with the same layout: the versions of a rock, its rockspec
//! and its source rock. The server gives no checksums.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde::de::IgnoredAny;

use super::rocks::Rockspec;
use super::version::{Dependency, newest, split_revision};
use super::{files, is_version, library};
use crate::registry::{self, Address};
use crate::{Place, set, strings};
use scratchcrew_index::index::provider::Library;

/// Lua and C, and the documents beside them.
const CODE: [&str; 11] = [".lua", ".tl", ".moon", ".c", ".h", ".cc", ".cpp", ".hpp", ".rs", ".md", ".rst"];
/// The archives that a source rock can hold beside its rockspec, and that `registry::unpack` reads.
const ARCHIVES: [&str; 4] = [".tar.gz", ".tgz", ".zip", ".tar"];

/// The list of a server: each rock with its versions. What the server has of a version is not read.
#[derive(Deserialize)]
struct Manifest {
    repository: BTreeMap<String, BTreeMap<String, IgnoredAny>>,
}

/// The folder of the server with a rock: a user of luarocks.org has an own one.
fn folder(name: &str) -> (Address, &str) {
    let site = Address::new(&set("SCRATCHCREW_LUAROCKS_URL").unwrap_or("https://luarocks.org".into()));
    match name.split_once('/') {
        Some((user, short)) => (site.at(format!("manifests/{user}")), short),
        None => (site, name),
    }
}

fn rockspec_address(name: &str, version: &str) -> Address {
    let (folder, short) = folder(name);
    folder.at(format!("{short}-{version}.rockspec"))
}

pub(super) fn has(name: &str, version: &str) -> Result<bool> {
    Ok(registry::get(&rockspec_address(name, version))?.is_some())
}

/// The version of a rock on the server: the newest one that fits. `wanted` can lack the revision, and
/// then the newest revision counts. The server lists only what runs with the version of Lua `lua`.
pub(super) fn version(name: &str, wanted: Option<&str>, needed: &[Dependency], lua: Option<&str>) -> Result<String> {
    if let Some(exact) = wanted.filter(|v| split_revision(v).1.is_some()) {
        return Ok(exact.into());
    }
    let (folder, short) = folder(name);
    let url = folder.at(lua.map_or("manifest.json".into(), |lua| format!("manifest-{lua}.json")));
    let place = lua.map_or(String::new(), |lua| format!(" for Lua {lua}"));
    let manifest: Manifest = registry::json(&url)?.with_context(|| format!("luarocks.org has no list of rocks: {url}"))?;
    let Some(versions) = manifest.repository.get(short) else { bail!("luarocks.org has no {name}{place}: {url}") };
    let versions: Vec<&str> = versions.keys().map(String::as_str).filter(|v| is_version(v)).collect();
    let fits = |version: &&str| wanted.map_or_else(|| needed.iter().all(|d| d.allows(version)), |wanted| split_revision(version).0 == wanted);
    let Some(found) = newest(versions.iter().copied().filter(fits)) else {
        bail!("luarocks.org has no fitting version of {name}{place}, and the newest one is {}: {url}", newest(versions.into_iter()).unwrap_or("unknown"));
    };
    Ok(found.into())
}

/// Where the cache keeps what comes from the server about a version.
fn kept(at: &Place, name: &str, version: &str) -> PathBuf {
    at.cache.join("luarocks").join(format!("{}@{version}", name.replace('/', "+")))
}

/// The places for the rockspec of a rock that an earlier call got from the server: in its source rock,
/// or alone. A rockspec alone lies beside the folder, because a folder that exists counts as unpacked.
pub(super) fn rockspecs(at: &Place, name: &str, version: &str) -> [PathBuf; 2] {
    let ((_, short), kept) = (folder(name), kept(at, name, version));
    [kept.join(format!("{short}-{version}.rockspec")), kept.with_file_name(format!("{}.rockspec", files::name(&kept)))]
}

/// A rock from the server. Its source rock holds the rockspec, and the code as files or as one archive.
/// A rock whose code never came to the server has only a rockspec, which names the repository.
pub(super) fn get(at: &Place, name: &str, version: &str) -> Result<Library> {
    let (site, short) = folder(name);
    let folder = kept(at, name, version);
    let rock = folder.with_file_name(format!("{}.src.rock", files::name(&folder)));
    let url = site.at(format!("{short}-{version}.src.rock"));
    // The rockspec names the file of each module. The path of a file alone gives no line for `require`.
    let bare = Library { import: None, ..library(name, version) };
    if registry::download(&url, &rock, None)? {
        registry::unpack(&rock, &folder, 0, registry::LARGEST)?;
        let archive = files::entries(&folder, |file| ARCHIVES.iter().any(|end| file.ends_with(end))).into_iter().find(|file| file.is_file());
        let source = match archive {
            Some(archive) => registry::unpack(&archive, &folder.with_file_name(format!("{}.code", files::name(&folder))), 0, registry::LARGEST_SOURCE)?,
            None => folder,
        };
        return Ok(Library { source: Some(source), include: strings(&CODE), ..bare });
    }
    let [_, path] = rockspecs(at, name, version);
    if !registry::download(&rockspec_address(name, version), &path, None)? {
        bail!("luarocks.org has no {name} {version}: {url}");
    }
    let spec = Rockspec::read(&path)?;
    let code = spec.code.map(|code| format!("whose code is at {code}{}", spec.reference.map(|r| format!(" at {r}")).unwrap_or_default()));
    Ok(Library { missing: Some("luarocks.org has only its rockspec".into()), download: code, ..bare })
}
