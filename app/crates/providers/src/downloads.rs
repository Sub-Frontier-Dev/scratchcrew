//! Owns where scratchcrew keeps what it downloads itself from a package server, and which version such a library
//! has. Two servers can have different code under one name and version, so each server has a folder of its own.
//! Only the code of a public registry has the plain version. Any other code has a mark of its content.

use std::path::PathBuf;

use anyhow::{Context, Result};
use ring::digest::{SHA256, digest};
use scratchcrew_sandbox::cache_layout::SERVERS;

use super::exact::{self, Exact};
use super::files;
use super::registry::{self, Address, Checksum};

/// The folder that all repositories share. Only this module and the files that have a name of their own here reach into it.
#[derive(Clone)]
pub(crate) struct Cache(PathBuf);

impl Cache {
    pub(crate) fn at(folder: PathBuf) -> Cache {
        Cache(folder)
    }

    /// The addresses where a repository of Maven had no file, which name their repository themselves.
    pub(crate) fn absent_in_maven(&self) -> PathBuf {
        self.0.join("maven-absent.json")
    }
}

/// What scratchcrew got from one server.
pub(crate) struct Shelf {
    folder: PathBuf,
    is_public: bool,
}

/// An archive of a library.
pub(crate) struct Download {
    pub(crate) file: PathBuf,
    folder: PathBuf,
    is_public: bool,
}

impl Shelf {
    /// `kind` is the name of the registry, such as `npm`.
    pub(crate) fn of(cache: &Cache, kind: &str, server: &Address) -> Shelf {
        Shelf { is_public: server.is_public(), ..Shelf::named(cache, kind, &server.identity()) }
    }

    /// For code whose place `address` says what it holds, such as the servers of a lock file or an address with a commit.
    pub(crate) fn named(cache: &Cache, kind: &str, address: &str) -> Shelf {
        Shelf { folder: cache.0.join(SERVERS).join(format!("{kind}-{}", exact::mark(&exact::hash(address)))), is_public: false }
    }

    /// A file beside the libraries, such as a list of the server.
    pub(crate) fn file(&self, name: &str) -> PathBuf {
        self.folder.join(name)
    }

    /// The folder with the code of a library. `version` is the one of its entry, with its mark.
    pub(crate) fn place(&self, name: &str, version: &str) -> PathBuf {
        self.folder.join(place(name, version))
    }

    /// The code that earlier calls got of a library, each with its version. The folder of an unpack that is not finished starts
    /// with a dot, so it does not count.
    pub(crate) fn held(&self, name: &str) -> Vec<(Exact, PathBuf)> {
        let start = place(name, "");
        let folders = files::entries(&self.folder, |entry| entry.starts_with(&start)).into_iter().filter(|folder| folder.is_dir());
        let of = |folder: PathBuf| {
            let version = files::name(&folder).strip_prefix(&start).unwrap_or_default().to_string();
            (Exact { public: self.is_public, ..Exact::plain(&version) }, folder)
        };
        folders.map(of).filter(|(exact, _)| self.is_public != exact.version.contains('#')).collect()
    }

    /// The version of a library whose archive has the `digest`.
    pub(crate) fn exact(&self, version: &str, digest: &str) -> Exact {
        if self.is_public { Exact::release(version) } else { Exact::of_files(version, digest, false) }
    }

    /// The file `name` from an address that the server names. None if the server has no such file.
    pub(crate) fn get(&self, url: &Address, name: &str, checksum: Option<&Checksum>) -> Result<Option<Download>> {
        let file = self.file(name);
        let is_there = registry::download(url, &file, checksum)?;
        Ok(is_there.then(|| Download { file, folder: self.folder.clone(), is_public: self.is_public }))
    }
}

impl Download {
    /// The version of a library whose code is this file.
    pub(crate) fn exact(&self, version: &str) -> Result<Exact> {
        if self.is_public {
            return Ok(Exact::release(version));
        }
        let body = std::fs::read(&self.file).with_context(|| format!("cannot read {}", self.file.display()))?;
        Ok(Exact::of_files(version, &registry::hex(digest(&SHA256, &body).as_ref()), false))
    }

    /// Unpacks the archive of a library, with its version. See [`registry::unpack`].
    pub(crate) fn unpack(&self, name: &str, version: &str, strip: usize, largest: u64) -> Result<(Exact, PathBuf)> {
        let exact = self.exact(version)?;
        let folder = registry::unpack(&self.file, &self.folder.join(place(name, &exact.version)), strip, largest)?;
        Ok((exact, folder))
    }
}

/// One folder for each name, also for a name with a scope or a path.
fn place(name: &str, version: &str) -> String {
    format!("{}@{version}", name.replace('/', "+"))
}
