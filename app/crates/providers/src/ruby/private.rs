//! Gems of another server than rubygems.org that asks for no login. The lock file names the server, so
//! the download passes the guard for such addresses (`named`). The server can have another gem under the
//! name and version of a public one. So a gem is known by its checksum in the lock file, else only by its
//! work tree.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use super::super::Place;
use super::super::downloads::Shelf;
use super::super::exact::Exact;
use super::super::named::{self, Answer};
use super::super::registry::{Address, Checksum, NoAnswer, keep};
use super::lock::Gem;
use super::remote::unpack_gem;

/// What came of a try to get a gem.
pub(super) enum Got {
    /// It is in the folder that `held` gives.
    Held,
    /// Why there is no gem, for the list.
    Nothing(String),
}

/// The builds of a gem that count: the full name of each one and its checksum. The Ruby files of all
/// builds are the same, but the version has the mark of one checksum. So with a checksum only its build
/// counts, else a lock file could put another build under that mark.
fn builds(gem: &Gem) -> Vec<(String, Option<&String>)> {
    let full = |platform: &String| if platform.is_empty() { format!("{}-{}", gem.name, gem.version) } else { format!("{}-{}-{platform}", gem.name, gem.version) };
    match gem.platforms.iter().find_map(|platform| Some((platform, gem.checksums.get(platform)?))) {
        Some((platform, sum)) => vec![(full(platform), Some(sum))],
        None => gem.platforms.iter().map(|platform| (full(platform), None)).collect(),
    }
}

/// The version of the gem that these servers give.
pub(super) fn exact(gem: &Gem, addresses: &[String], tree: &Path) -> Exact {
    let sum = builds(gem).into_iter().find_map(|(_, sum)| sum);
    Exact::marked(&gem.version, sum.map(String::as_str), &addresses.join(" "), tree)
}

fn place(at: &Place, gem: &Gem, addresses: &[String]) -> PathBuf {
    Shelf::named(&at.cache, "gems", &addresses.join(" ")).place(&gem.name, &exact(gem, addresses, &at.tree).version)
}

/// The folder of a gem that an earlier call got.
pub(super) fn held(at: &Place, gem: &Gem, addresses: &[String]) -> Option<PathBuf> {
    Some(place(at, gem, addresses)).filter(|folder| folder.is_dir())
}

/// Gets the gem from the servers of the lock file. An error is one that another try can solve.
pub(super) fn fetch(at: &Place, gem: &Gem, addresses: &[String]) -> Result<Got> {
    if held(at, gem, addresses).is_some() {
        return Ok(Got::Held);
    }
    let builds = builds(gem);
    if addresses.len() > 1 && builds.iter().all(|(_, sum)| sum.is_none()) {
        return Ok(Got::Nothing("the lock file names several gem servers and no checksum, so nothing says which one has the gem".into()));
    }
    let target = place(at, gem, addresses);
    let mut why = "the gem server does not have it".to_string();
    for (server, (full, sum)) in addresses.iter().map(|address| address.trim_end_matches('/')).flat_map(|server| builds.iter().map(move |build| (server, build))) {
        let body = match named::get(&format!("{server}/gems/{full}.gem")) {
            Ok(Answer::Body(body)) => body,
            Ok(Answer::Absent) => continue,
            Ok(Answer::Login) => {
                why = format!("the gem server {} asks for a login", Address::new(server));
                continue;
            }
            Err(e) if e.is::<NoAnswer>() => return Err(e),
            Err(e) => {
                why = format!("{e:#}");
                continue;
            }
        };
        if sum.is_some_and(|sum| !Checksum::Sha256(sum.to_string()).fits(&body)) {
            bail!("{}: {full} does not have the checksum of the lock file", Address::new(server));
        }
        let file = target.with_file_name(format!("{full}.{}.gem", scratchcrew_base::paths::random_hex(6)));
        keep(&body, &file)?;
        unpack_gem(&file, &target).with_context(|| format!("{}: {full}", Address::new(server)))?;
        return Ok(Got::Held);
    }
    Ok(Got::Nothing(why))
}
