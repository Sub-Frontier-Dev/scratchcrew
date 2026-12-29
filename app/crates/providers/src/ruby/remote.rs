//! Gems from a gem server: what it says about one version, and the files of the gem. A gem is a tar
//! file with the archive `data.tar.gz` of its files, so it unpacks in two steps.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use scratchcrew_index::index::provider::Origin;

use super::super::downloads::Shelf;
use super::super::exact::{Exact, has_content, released};
use super::super::registry::{self, Address, Checksum};
use super::super::{Place, files, origin};
use super::is_part;

const PUBLIC: &str = "https://rubygems.org";

/// What a gem server says about one version.
#[derive(Debug, Serialize, Deserialize)]
struct Release {
    version: String,
    /// `ruby` for a gem for all platforms. A gem that has only builds for platforms gives one of
    /// them, and their Ruby files are the same.
    platform: String,
    /// The SHA-256 of the gem.
    sha: Option<String>,
    source_code_uri: Option<String>,
    documentation_uri: Option<String>,
    homepage_uri: Option<String>,
}

/// The answer about `version`, or about the newest one. None if the server has no such gem. A version can
/// name a platform, as in `1.16.0-java`, and then only the build for it counts.
fn ask(server: &Address, name: &str, version: Option<&str>) -> Result<Option<Release>> {
    let Some(version) = version else { return registry::json(&server.at(format!("api/v1/gems/{name}.json"))) };
    let Some((number, platform)) = version.split_once('-') else { return registry::json(&server.at(format!("api/v2/rubygems/{name}/versions/{version}.json"))) };
    let release: Option<Release> = registry::json(&server.at(format!("api/v2/rubygems/{name}/versions/{number}.json?platform={platform}")))?;
    Ok(release.filter(|release| release.platform == platform).map(|release| Release { version: version.into(), ..release }))
}

/// The names of all gems of rubygems.org. With a mirror in the settings of the user, Bundler writes rubygems.org
/// into the lock file and into its own cache also for a gem that only the mirror has. So only this list proves
/// that a gem is public.
pub(super) struct Published(BTreeSet<String>);

impl Published {
    /// From the server. See [`registry::whole_list`].
    pub(super) fn now(at: &Place) -> Result<Published> {
        Ok(Published::read(&registry::whole_list(&server().at("names"), &Published::place(at))?))
    }

    pub(super) fn kept(at: &Place) -> Published {
        Published::read(&registry::kept_list(&Published::place(at)))
    }

    fn place(at: &Place) -> PathBuf {
        shelf(at).file("names")
    }

    /// True if the server is a public registry and has the gem.
    pub(super) fn proves(&self, name: &str) -> bool {
        server().is_public() && self.has(name)
    }

    /// One name on each line, after a line with `---`.
    fn read(list: &[u8]) -> Published {
        Published(String::from_utf8_lossy(list).lines().skip_while(|line| *line != "---").skip(1).map(String::from).collect())
    }

    pub(super) fn has(&self, name: &str) -> bool {
        self.0.contains(name)
    }
}

fn shelf(at: &Place) -> Shelf {
    Shelf::of(&at.cache, "rubygems", &server())
}

/// What the server said about a gem whose files an earlier call got, with the version and the folder of the files.
fn known(at: &Place, name: &str, version: &str) -> Option<(Release, Exact, PathBuf)> {
    let shelf = shelf(at);
    let release = told(at, name, version)?;
    let exact = shelf.exact(released(version), release.sha.as_deref()?);
    let files = shelf.place(name, &exact.version);
    (has_content(version, &exact.version) && files.is_dir()).then_some((release, exact, files))
}

fn about(name: &str, version: &str) -> String {
    format!("{name}@{version}.json")
}

/// The gem server of the calls that download.
pub(super) fn server() -> Address {
    Address::of_registry("SCRATCHCREW_RUBYGEMS_URL", PUBLIC)
}

/// The version and the folder of a gem that an earlier call got.
pub(super) fn held(at: &Place, name: &str, version: &str) -> Option<(Exact, PathBuf)> {
    known(at, name, version).map(|(_, exact, files)| (exact, files))
}

/// What the gem server said about this version in an earlier call.
fn told(at: &Place, name: &str, version: &str) -> Option<Release> {
    serde_json::from_str(&files::text(&shelf(at).file(&about(name, released(version)))).ok()?).ok()
}

/// Asks the gem server about this version once, and keeps the answer. False if it has no such gem.
pub(super) fn learn(at: &Place, name: &str, version: &str) -> Result<bool> {
    if told(at, name, version).is_some() {
        return Ok(true);
    }
    let Some(release) = ask(&server(), name, Some(version))? else { return Ok(false) };
    note(at, name, version, &release)?;
    Ok(true)
}

fn note(at: &Place, name: &str, version: &str, release: &Release) -> Result<()> {
    let text = serde_json::to_vec(release).context("cannot write what the gem server said")?;
    registry::keep(&text, &shelf(at).file(&about(name, released(version))))
}

/// True if the public gem server gave this checksum for the version. The settings of the user can name a mirror for
/// rubygems.org, and the lock file then has the checksum of the mirror. So only the server itself can tell.
pub(super) fn is_release(at: &Place, name: &str, version: &str, checksum: &str) -> bool {
    server().is_public() && told(at, name, version).and_then(|release| release.sha).is_some_and(|sha| sha.eq_ignore_ascii_case(checksum))
}

/// The version and the folder of a gem from the gem server. None if the server has no such gem.
pub(super) fn fetch(at: &Place, name: &str, version: Option<&str>) -> Result<Option<(Exact, PathBuf)>> {
    if let Some(held) = version.and_then(|version| held(at, name, version)) {
        return Ok(Some(held));
    }
    let server = server();
    let known = version.and_then(|version| told(at, name, version));
    let Some(release) = known.map_or_else(|| ask(&server, name, version), |release| Ok(Some(release)))? else { return Ok(None) };
    if !is_part(&release.version) || !is_part(&release.platform) {
        bail!("{server} gives {name} a version that is no version");
    }
    let sha = release.sha.clone().with_context(|| format!("{server} gives no checksum for {name} {}", release.version))?;
    let is_named = release.platform == "ruby" || release.version.contains('-');
    let full = if is_named { format!("{name}-{}", release.version) } else { format!("{name}-{}-{}", release.version, release.platform) };
    let shelf = shelf(at);
    let exact = shelf.exact(&release.version, &sha);
    let gem = shelf.get(&server.at(format!("gems/{full}.gem")), &format!("{full}.gem"), Some(&Checksum::Sha256(sha)))?;
    let gem = gem.with_context(|| format!("{server} has no file of {name} {}", release.version))?;
    let files = unpack_gem(&gem.file, &shelf.place(name, &exact.version))?;
    note(at, name, &release.version, &release)?;
    Ok(Some((exact, files)))
}

/// Unpacks the files of a downloaded gem into `target`, and removes the download.
pub(super) fn unpack_gem(gem: &Path, target: &Path) -> Result<PathBuf> {
    let outer = gem.with_extension("parts");
    registry::unpack(gem, &outer, 0, registry::LARGEST)?;
    let files = registry::unpack(&outer.join("data.tar.gz"), target, 0, registry::LARGEST_SOURCE)?;
    for leftover in [std::fs::remove_dir_all(&outer), std::fs::remove_file(gem)] {
        // Another call for the same gem can have removed it.
        if let Err(e) = leftover
            && e.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("cannot remove the download {}: {e}", gem.display());
        }
    }
    Ok(files)
}

/// The origin of a gem that [`fetch`] got.
pub(super) fn origin(at: &Place, name: &str, version: &str) -> Option<Origin> {
    let release = told(at, name, version)?;
    Some(origin::of(release.source_code_uri.as_deref(), [release.documentation_uri.as_deref(), release.homepage_uri.as_deref()]))
}

/// True if rubygems.org has this version of the gem.
pub(super) fn is_public(name: &str, version: &str) -> Result<bool> {
    let server = server();
    Ok(server.is_public() && ask(&server, name, Some(version))?.is_some())
}
