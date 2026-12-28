//! The archives of packages that Packagist does not have. Such code is private to its project, so it goes
//! only into the folder of the index that no worker sees, and never into the cache that all workers share.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use scratchcrew_index::index::source::has_login;
use scratchcrew_sandbox::nuget::is_public_site;
use serde::{Deserialize, Serialize};
use url::Url;

use super::Package;
use crate::exact::hash;
use crate::named::{self, Answer};
use crate::registry::{self, Address, Checksum};
use crate::set;

/// The kinds of archives that this provider unpacks.
const KINDS: [&str; 2] = ["zip", "tar"];

/// What `provider php fetch` needs to get the archive of a package.
#[derive(Serialize, Deserialize)]
pub(super) struct Key {
    package: String,
    kind: String,
    url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    shasum: Option<String>,
}

impl Key {
    /// None if the package has no archive on the web, or if nothing names the content of the archive.
    pub(super) fn of(package: &Package) -> Option<Key> {
        let dist = package.dist.as_ref().filter(|dist| KINDS.contains(&dist.kind.as_str()) && dist.content().is_some())?;
        let is_web = Url::parse(&dist.url).is_ok_and(|url| matches!(url.scheme(), "http" | "https"));
        let shasum = dist.shasum.clone().filter(|sum| !sum.is_empty());
        (is_web && !has_login(&dist.url)).then(|| Key { package: package.name.clone(), kind: dist.kind.clone(), url: dist.url.clone(), shasum })
    }

    pub(super) fn text(&self) -> Result<String> {
        serde_json::to_string(self).context("cannot write the key of an archive")
    }

    /// Write the files of the package into `target`: from the cache of Composer, else from its server.
    pub(super) fn fetch(&self, target: &Path) -> Result<()> {
        let checksum = self.shasum.clone().map(Checksum::Sha1);
        let known = kept(&self.package, &self.kind, &self.url)?.map(std::fs::read).transpose().context("cannot read the cache of Composer")?;
        // An address of this computer or of a private network can mean another archive for each project.
        let known = known.filter(|body| checksum.as_ref().map_or(is_public_site(&self.url), |sum| sum.fits(body)));
        let body = match known {
            Some(body) => body,
            None => self.download(checksum.as_ref())?,
        };
        let archive = target.join(".composer-archive");
        std::fs::write(&archive, body).with_context(|| format!("cannot write {}", archive.display()))?;
        let done = tops(&archive).and_then(|strip| registry::unpack_into(&archive, target, strip, registry::LARGEST_SOURCE));
        std::fs::remove_file(&archive).with_context(|| format!("cannot remove {}", archive.display()))?;
        done
    }

    fn download(&self, checksum: Option<&Checksum>) -> Result<Vec<u8>> {
        let shown = Address::new(&self.url);
        match named::get(&self.url)? {
            Answer::Body(body) if checksum.is_none_or(|sum| sum.fits(&body)) => Ok(body),
            Answer::Body(_) => bail!("{shown} has another checksum than composer.lock"),
            Answer::Absent => bail!("the server has no archive for this project, or it asks for a login. Run: composer install. The address is {shown}"),
            Answer::Login => bail!("{}", asks_for_login(&self.url)),
        }
    }
}

/// The reason for a server that answers only to a login. It names no address, which can hold a key.
pub(super) fn asks_for_login(url: &str) -> String {
    let host = Url::parse(url).ok().and_then(|url| url.host_str().map(String::from)).unwrap_or_else(|| "the server".into());
    format!("{host} asks for a login, and scratchcrew uses none. Run: composer install")
}

/// How many folders at the start of each path hold nothing but one folder. Most archives have one.
pub(super) fn tops(archive: &Path) -> Result<usize> {
    let paths = registry::paths(archive)?;
    let tops: BTreeSet<Option<&String>> = paths.iter().map(|path| path.first().filter(|_| path.len() > 1)).collect();
    Ok(usize::from(tops.len() == 1 && !tops.contains(&None)))
}

/// The folders where Composer keeps the archives of its downloads. The usual ones count also beside a
/// folder that a variable names: for the commands of a worker, that one is the empty cache of its room.
pub(super) fn folders() -> Result<Vec<PathBuf>> {
    let home = scratchcrew_base::paths::home()?;
    let named = set("COMPOSER_CACHE_DIR").map(PathBuf::from).into_iter().chain(set("COMPOSER_HOME").map(|folder| Path::new(&folder).join("cache")));
    let usual = [set("XDG_CACHE_HOME").map_or(home.join(".cache"), PathBuf::from).join("composer"), home.join(".composer/cache")];
    Ok(named.chain(usual).map(|cache| cache.join("files")).collect())
}

/// The archive that Composer downloaded before. Composer names it by its address alone.
pub(super) fn kept(package: &str, kind: &str, url: &str) -> Result<Option<PathBuf>> {
    let file = Path::new(package).join(format!("{}.{kind}", hash(url)));
    Ok(folders()?.into_iter().map(|cache| cache.join(&file)).find(|archive| archive.is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn only_one_folder_that_holds_all_files_is_left_out_of_the_paths() {
        for (names, first) in [
            (vec!["top/", "top/src/", "top/src/A.php", "top/composer.json"], "src/A.php"),
            (vec!["src/A.php", "composer.json"], "src/A.php"),
            (vec!["./", "./src/", "./src/A.php", "./composer.json"], "src/A.php"),
            (vec!["./top/src/A.php", "./top/composer.json"], "src/A.php"),
            (vec!["top\\src\\A.php", "top\\composer.json"], "src/A.php"),
            (vec!["src/A.php", "other/"], "src/A.php"),
        ] {
            for kind in KINDS {
                let at = Folder::new("scratchcrew-tops");
                let archive = at.join("archive");
                let mut tar = tar::Builder::new(Vec::new());
                let mut zip = zip::ZipWriter::new(std::fs::File::create(at.join("zip")).unwrap());
                for name in &names {
                    let mut header = tar::Header::new_gnu();
                    header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
                    header.set_entry_type(if name.ends_with('/') { tar::EntryType::Directory } else { tar::EntryType::Regular });
                    header.set_size(0);
                    header.set_mode(0o644);
                    header.set_cksum();
                    tar.append(&header, std::io::empty()).unwrap();
                    zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
                }
                zip.finish().unwrap();
                match kind {
                    "zip" => std::fs::rename(at.join("zip"), &archive).unwrap(),
                    _ => std::fs::write(&archive, tar.into_inner().unwrap()).unwrap(),
                }
                let folder = registry::unpack(&archive, &at.join("out"), tops(&archive).unwrap(), 100).unwrap();
                assert!(folder.join(first).is_file(), "{kind} {names:?}");
            }
        }
    }
}
