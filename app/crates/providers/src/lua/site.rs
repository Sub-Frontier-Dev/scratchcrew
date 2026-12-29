//! Rocks from luarocks.org, or from a server with the same layout: the versions of a rock, its rockspec
//! and its source rock. The server gives no checksums.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use ring::digest::{SHA256, digest};
use serde::Deserialize;
use serde::de::IgnoredAny;

use super::rocks::Rockspec;
use super::version::{Dependency, moves_on, newest, split_revision};
use super::{code, files, is_version, library, marked, plain};
use crate::downloads::Shelf;
use crate::registry::{self, Address};
use crate::{Place, strings};
use scratchcrew_index::index::provider::Library;

/// Lua and C, and the documents beside them.
const CODE: [&str; 11] = [".lua", ".tl", ".moon", ".c", ".h", ".cc", ".cpp", ".hpp", ".rs", ".md", ".rst"];
/// How many folders deep a source rock can have its code.
const DEEPEST: usize = 12;
/// The archives that a source rock can hold beside its rockspec, and that `registry::unpack` reads.
const ARCHIVES: [&str; 4] = [".tar.gz", ".tgz", ".zip", ".tar"];

/// The list of a server: each rock with its versions. What the server has of a version is not read.
#[derive(Deserialize)]
struct Manifest {
    repository: BTreeMap<String, BTreeMap<String, IgnoredAny>>,
}

/// True if the server is a public registry, so each rock that it has is public.
pub(super) fn is_public() -> bool {
    server().is_public()
}

fn server() -> Address {
    Address::of_registry("SCRATCHCREW_LUAROCKS_URL", "https://luarocks.org")
}

/// The folder of the server with a rock: a user of luarocks.org has an own one.
fn folder(name: &str) -> (Address, &str) {
    let site = server();
    match name.split_once('/') {
        Some((user, short)) => (site.at(format!("manifests/{user}")), short),
        None => (site, name),
    }
}

fn address(name: &str, version: &str, ending: &str) -> Address {
    let (folder, short) = folder(name);
    folder.at(format!("{short}-{version}{ending}"))
}

/// The rocks of luarocks.org. Its whole list is one small file, so a look into it tells the server no name.
pub(super) struct Published(BTreeMap<String, BTreeMap<String, IgnoredAny>>);

impl Published {
    /// From the server. See [`registry::whole_list`].
    pub(super) fn now(at: &Place) -> Result<Published> {
        Ok(Published::read(&registry::whole_list(&Published::address(), &Published::place(at))?))
    }

    pub(super) fn kept(at: &Place) -> Published {
        Published::read(&registry::kept_list(&Published::place(at)))
    }

    /// From the server, for a call that knows no folder to keep it in.
    pub(super) fn once() -> Result<Published> {
        Ok(Published::read(&registry::get(&Published::address())?.unwrap_or_default()))
    }

    fn address() -> Address {
        server().at("manifest.json")
    }

    fn place(at: &Place) -> PathBuf {
        shelf(at).file("manifest.json")
    }

    /// A list that cannot be read has no rock.
    fn read(list: &[u8]) -> Published {
        Published(serde_json::from_slice::<Manifest>(list).map(|manifest| manifest.repository).unwrap_or_default())
    }

    /// True if the server is a public registry and has the rock.
    pub(super) fn proves(&self, name: &str, version: Option<&str>) -> bool {
        is_public() && self.has(name, version)
    }

    /// True if the server has a rock, in the version if one is given. The rock of a user has a list of its own, and to ask for that
    /// one tells the name of the user.
    pub(super) fn has(&self, name: &str, version: Option<&str>) -> bool {
        self.0.get(name).is_some_and(|versions| version.is_none_or(|version| versions.keys().any(|known| known == version || split_revision(known).0 == version)))
    }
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

const ROCK: &str = ".src.rock";
const ROCKSPEC: &str = ".rockspec";

fn shelf(at: &Place) -> Shelf {
    Shelf::of(&at.cache, "luarocks", &server())
}

/// Where the cache keeps what comes from the server about a version: a file with this ending, or a folder.
fn kept(at: &Place, name: &str, version: &str, ending: &str) -> PathBuf {
    shelf(at).place(name, &format!("{version}{ending}"))
}

/// A file of the server, and the version that says which content it has. The cache keeps the file of a
/// release for good. A version in development has another file after each upload, so it has a mark also on
/// the public server.
fn stored(at: &Place, name: &str, version: &str, ending: &str) -> Result<Option<(String, PathBuf)>> {
    let url = address(name, version, ending);
    if !moves_on(version) {
        let file = files::name(&kept(at, name, version, ending));
        let found = if ending == ROCK { shelf(at).get(&url, &file, None) } else { shelf(at).text(&url, &file, None) }?;
        return found.map(|found| Ok((found.exact(version)?.version, found.file))).transpose();
    }
    let Some(body) = registry::get(&url)? else { return Ok(None) };
    let version = marked(version, &registry::hex(digest(&SHA256, &body).as_ref())).version;
    let path = kept(at, name, &version, ending);
    registry::keep(&body, &path)?;
    Ok(Some((version, path)))
}

/// The places for the rockspec of a rock that an earlier call got from the server: in its source rock,
/// or alone. A rockspec alone lies beside the folder, because a folder that exists counts as unpacked.
/// The mark of a version can be that of the code from another host, and then the rockspec has none.
pub(super) fn rockspecs(at: &Place, name: &str, version: &str) -> [PathBuf; 4] {
    let (_, short) = folder(name);
    let inside = |of: &str| kept(at, name, of, "").join(format!("{short}-{}{ROCKSPEC}", plain(version)));
    [inside(version), kept(at, name, version, ROCKSPEC), inside(plain(version)), kept(at, name, plain(version), ROCKSPEC)]
}

/// A rock from the server. Its source rock holds the rockspec, and the code as files or as one archive.
/// A rock whose code never came to the server has only a rockspec, which names the repository.
pub(super) fn get(at: &Place, name: &str, version: &str) -> Result<Library> {
    // The rockspec names the file of each module. The path of a file alone gives no line for `require`.
    let bare = |version: &str| Library { import: None, ..library(name, version) };
    if let Some((version, rock)) = stored(at, name, version, ROCK)? {
        let folder = registry::unpack(&rock, &kept(at, name, &version, ""), 0, registry::LARGEST)?;
        let archive = files::entries(&folder, |file| ARCHIVES.iter().any(|end| file.ends_with(end))).into_iter().find(|file| file.is_file());
        let source = match archive {
            Some(archive) => registry::unpack(&archive, &kept(at, name, &version, ".code"), 0, registry::LARGEST_SOURCE)?,
            None => folder,
        };
        if !files::find(&source, &[], DEEPEST, &|file| CODE.iter().any(|end| file.ends_with(end)))?.is_empty() {
            return Ok(Library { source: Some(source), include: strings(&CODE), ..bare(&version) });
        }
        let [spec, ..] = rockspecs(at, name, &version);
        let held: Vec<String> = files::entries(&source, |file| !file.ends_with(ROCKSPEC)).iter().map(|file| files::name(file)).collect();
        let why = format!("its source rock has no code that scratchcrew can read, only: {}", held.join(", "));
        return if spec.is_file() { elsewhere(at, name, &version, &spec, &why) } else { Ok(Library { missing: Some(why), ..bare(&version) }) };
    }
    let Some((version, path)) = stored(at, name, version, ROCKSPEC)? else { bail!("luarocks.org has no {name} {version}: {}", address(name, version, ROCK)) };
    elsewhere(at, name, &version, &path, "luarocks.org has only its rockspec")
}

/// A rock whose code the server does not have, for the reason `why`: from the address in its rockspec. The
/// version gets the mark of the code, as the host of the code can change it. The cache keeps the code of
/// a release, so a later call needs no host.
fn elsewhere(at: &Place, name: &str, version: &str, rockspec: &Path, why: &str) -> Result<Library> {
    let bare = |version: &str| Library { import: None, ..library(name, version) };
    let with = |content: &str| marked(plain(version), content).version;
    let folder = |content: &str| kept(at, name, &with(content), ".code");
    let note = kept(at, name, version, ".content");
    let known = files::text(&note).ok().filter(|content| !moves_on(version) && folder(content).is_dir());
    let spec = Rockspec::read(rockspec)?;
    let content = match known.map_or_else(|| code::get(&spec, folder), Ok) {
        Ok(content) => content,
        Err(e) if e.is::<registry::NoAnswer>() => return Err(e),
        Err(e) => {
            let address = spec.code.map(|code| format!("whose code is at {code}{}", spec.reference.map(|r| format!(" at {r}")).unwrap_or_default()));
            return Ok(Library { missing: Some(format!("{why}, and {e:#}")), download: address, ..bare(version) });
        }
    };
    registry::keep(content.as_bytes(), &note)?;
    Ok(Library { source: Some(folder(&content)), include: strings(&CODE), ..bare(&with(&content)) })
}
