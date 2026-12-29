//! The code of a rock from the address in its rockspec. A third of the rocks came to the server without
//! their code. The address passes the rules for an address that someone else wrote (`named`).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use ring::digest::{SHA256, digest};

use super::rocks::Rockspec;
use crate::named::{self, Answer};
use crate::registry::{self, Address, Checksum};

/// Where the code is, as LuaRocks reads the address.
#[derive(Debug, PartialEq, Eq)]
enum From {
    Repository(String),
    File(String),
    /// An address that this provider does not follow, such as one for ssh or for another program than git.
    Other,
}

impl From {
    fn new(address: &str) -> From {
        let Some((scheme, rest)) = address.split_once("://") else { return From::Other };
        let is_git = rest.trim_end_matches('/').ends_with(".git");
        match scheme {
            // Git without a scheme for the transport has no encryption. Its hosts give the same with https.
            "git" | "git+https" | "git+http" | "gitrec+https" | "gitrec+http" => From::Repository(format!("https://{rest}")),
            "http" | "https" if is_git => From::Repository(format!("https://{rest}")),
            "http" | "https" => From::File(address.into()),
            _ => From::Other,
        }
    }
}

/// Gets the code into a folder of its own, and gives the content that it has: a commit or a checksum. The
/// caller names the folder for a content.
pub(super) fn get(spec: &Rockspec, folder: impl Fn(&str) -> PathBuf) -> Result<String> {
    if spec.is_computed {
        bail!("its rockspec computes the address, the version or the checksum of its code");
    }
    let address = spec.code.as_deref().context("its rockspec names no address of the code")?;
    match From::new(address) {
        From::Repository(repository) => {
            let part = folder(&format!("part-{}", scratchcrew_base::paths::random_hex(6)));
            let made = named::repository(&repository, spec.reference.as_deref(), &part).and_then(|commit| settle(&part, &folder(&commit)).map(|()| commit));
            if part.exists() {
                std::fs::remove_dir_all(&part).with_context(|| format!("cannot remove {}", part.display()))?;
            }
            made
        }
        From::File(url) => {
            let shown = Address::new(&url);
            let body = match named::get(&url)? {
                Answer::Body(body) => body,
                Answer::Absent => bail!("{shown} is not there"),
                Answer::Login => bail!("{shown} asks for a login"),
            };
            if spec.md5.as_ref().is_some_and(|md5| !Checksum::Md5(md5.clone()).fits(&body)) {
                bail!("{shown} does not have the checksum of its rockspec");
            }
            let content = registry::hex(digest(&SHA256, &body).as_ref());
            let target = folder(&content);
            let name = url.split(['?', '#']).next().unwrap_or(&url).rsplit('/').next().unwrap_or_default();
            if name.ends_with(".lua") && super::is_name(name) {
                registry::keep(&body, &target.join(name))?;
            } else {
                let archive = target.with_extension("archive");
                registry::keep(&body, &archive)?;
                let unpacked = registry::unpack(&archive, &target, 0, registry::LARGEST_SOURCE);
                std::fs::remove_file(&archive).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }).context("cannot remove an archive")?;
                unpacked?;
            }
            Ok(content)
        }
        From::Other => bail!("scratchcrew does not follow the address of its code"),
    }
}

/// Moves a finished folder to its place. Another call can be faster with the same content.
fn settle(part: &Path, target: &Path) -> Result<()> {
    match std::fs::rename(part, target) {
        Err(_) if target.is_dir() => Ok(()),
        moved => moved.with_context(|| format!("cannot make {}", target.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_of_the_code_is_read_as_luarocks_reads_it() {
        let repository = From::Repository("https://github.com/shop/tool.git".into());
        for address in ["git://github.com/shop/tool.git", "git+https://github.com/shop/tool.git", "gitrec+https://github.com/shop/tool.git", "https://github.com/shop/tool.git"] {
            assert_eq!(From::new(address), repository, "{address}");
        }
        assert_eq!(From::new("git+https://github.com/shop/tool"), From::Repository("https://github.com/shop/tool".into()));
        let file = "http://example.org/tool-1.0.tar.gz";
        assert_eq!(From::new(file), From::File(file.into()));
        for other in [
            "git+ssh://git@github.com/shop/tool.git",
            "git@github.com:shop/tool.git",
            "file:///etc/passwd",
            "git+file:///srv/tool",
            "hg+https://example.org/tool",
            "github.com/shop/tool",
            "",
        ] {
            assert_eq!(From::new(other), From::Other, "{other}");
        }
    }
}
