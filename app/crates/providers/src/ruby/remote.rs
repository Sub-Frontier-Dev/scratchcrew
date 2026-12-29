//! Gems from a gem server: what it says about one version, and the files of the gem. A gem is a tar
//! file with the archive `data.tar.gz` of its files, so it unpacks in two steps.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use scratchcrew_index::index::provider::Origin;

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
        at.cache.join(if server().is_public() { "rubygems/names" } else { "rubygems/names-of-another-server" })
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

/// Where the files of a gem lie that a server gave, and beside them what the server said about it.
pub(super) fn place(at: &Place, name: &str, version: &str) -> (PathBuf, PathBuf) {
    let folder = at.cache.join("gems").join(name);
    (folder.join(version), folder.join(format!("{version}.json")))
}

/// The gem server of the calls that download.
pub(super) fn server() -> Address {
    Address::of_registry("SCRATCHCREW_RUBYGEMS_URL", PUBLIC)
}

/// The folder of a gem that an earlier call got.
pub(super) fn held(at: &Place, name: &str, version: &str) -> Option<PathBuf> {
    let (files, about) = place(at, name, version);
    (files.is_dir() && about.is_file()).then_some(files)
}

/// The version and the folder of a gem from the gem server. None if the server has no such gem.
pub(super) fn fetch(at: &Place, name: &str, version: Option<&str>) -> Result<Option<(String, PathBuf)>> {
    if let Some((version, files)) = version.and_then(|version| Some((version, held(at, name, version)?))) {
        return Ok(Some((version.to_string(), files)));
    }
    let server = server();
    let Some(release) = ask(&server, name, version)? else { return Ok(None) };
    if !is_part(&release.version) || !is_part(&release.platform) {
        bail!("{server} gives {name} a version that is no version");
    }
    let sha = release.sha.clone().with_context(|| format!("{server} gives no checksum for {name} {}", release.version))?;
    let is_named = release.platform == "ruby" || release.version.contains('-');
    let full = if is_named { format!("{name}-{}", release.version) } else { format!("{name}-{}-{}", release.version, release.platform) };
    let (target, about) = place(at, name, &release.version);
    let gem = target.with_file_name(format!("{full}.gem"));
    if !registry::download(&server.at(format!("gems/{full}.gem")), &gem, Some(&Checksum::Sha256(sha)))? {
        bail!("{server} has no file of {name} {}", release.version);
    }
    let files = unpack_gem(&gem, &target)?;
    let text = serde_json::to_string(&release).context("cannot write what the gem server said")?;
    std::fs::write(&about, text).with_context(|| format!("cannot write {}", about.display()))?;
    Ok(Some((release.version, files)))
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
    let (_, about) = place(at, name, version);
    let release: Release = serde_json::from_str(&files::text(&about).ok()?).ok()?;
    Some(origin::of(release.source_code_uri.as_deref(), [release.documentation_uri.as_deref(), release.homepage_uri.as_deref()]))
}

/// True if rubygems.org has this version of the gem.
pub(super) fn is_public(name: &str, version: &str) -> Result<bool> {
    let server = server();
    Ok(server.is_public() && ask(&server, name, Some(version))?.is_some())
}
