//! What the caches of pip and uv say about the origin of an installed package. The package itself does not note
//! its index: a package of another index looks the same. pip keeps each answer under a hash of its address, and
//! uv has a folder of its own for PyPI. So a cache can prove that PyPI gave a release to this computer, and a
//! cache without it says nothing.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha224};

use super::plain;
use crate::registry::{LARGEST, hex};
use crate::{files, set};

/// The page of PyPI about one package in the cache of pip.
#[derive(Deserialize)]
struct Page {
    files: Vec<File>,
}

#[derive(Deserialize)]
struct File {
    filename: String,
    url: String,
}

/// The folders of the caches that hold a proof.
pub(super) fn folders() -> Vec<PathBuf> {
    let uv = of("UV_CACHE_DIR", "uv").map(|cache| of_uv(&cache)).unwrap_or_default();
    of("PIP_CACHE_DIR", "pip").map(|cache| cache.join(OF_PIP)).into_iter().chain(uv).collect()
}

/// True if a cache of this computer shows that PyPI gave the version of a package to it.
pub(super) fn show_release(name: &str, version: &str) -> bool {
    let name = plain(name);
    of("PIP_CACHE_DIR", "pip").is_some_and(|cache| pip_has(&cache.join(OF_PIP), &name, version)) || of("UV_CACHE_DIR", "uv").is_some_and(|cache| uv_has(&cache, &name, version))
}

fn of(setting: &str, program: &str) -> Option<PathBuf> {
    let shared = || set("XDG_CACHE_HOME").map(PathBuf::from).or_else(|| Some(scratchcrew_base::paths::home().ok()?.join(".cache")));
    set(setting).map(PathBuf::from).or_else(|| Some(shared()?.join(program)))
}

const OF_PIP: &str = "http-v2";

/// The file with the answer of an address. Its name is a hash of the address, and its first five digits are folders.
fn answer(cache: &Path, address: &str) -> PathBuf {
    let key = hex(&Sha224::digest(address));
    key.chars().take(5).fold(cache.to_path_buf(), |folder, digit| folder.join(digit.to_string())).join(format!("{key}.body"))
}

/// pip keeps an answer in the form in which the server sent it, and PyPI usually sends a page compressed.
fn body(file: &Path) -> Option<Vec<u8>> {
    let kept = std::fs::read(file).ok()?;
    if !kept.starts_with(&[0x1f, 0x8b]) {
        return Some(kept);
    }
    let mut body = Vec::new();
    flate2::read::MultiGzDecoder::new(kept.as_slice()).take(LARGEST).read_to_end(&mut body).ok()?;
    Some(body)
}

fn pip_has(cache: &Path, name: &str, version: &str) -> bool {
    let page = body(&answer(cache, &format!("https://pypi.org/simple/{name}/"))).and_then(|body| serde_json::from_slice::<Page>(&body).ok());
    // A file is `name-1.0.tar.gz` or `name-1.0-TAGS.whl`.
    let is_of_version = |file: &File| {
        let rest = file.filename.get(name.len()..).and_then(|rest| rest.strip_prefix('-')?.strip_prefix(version));
        rest.is_some_and(|rest| rest.starts_with('-') || [".tar.gz", ".zip"].contains(&rest))
    };
    page.is_some_and(|page| page.files.iter().any(|file| is_of_version(file) && answer(cache, &file.url).is_file()))
}

/// The folders of uv for the packages of PyPI: `wheels-vN/pypi` and `sdists-vN/pypi`. Those of another index lie
/// below `index`.
fn of_uv(cache: &Path) -> Vec<PathBuf> {
    files::entries(cache, |folder| folder.starts_with("wheels-v") || folder.starts_with("sdists-v")).iter().map(|kind| kind.join("pypi")).collect()
}

/// Below the folder of a package lies `VERSION-TAGS` for a wheel, and `VERSION` for a source archive.
fn uv_has(cache: &Path, name: &str, version: &str) -> bool {
    let is_version = |entry: &str| entry.strip_prefix(version).is_some_and(|rest| rest.is_empty() || rest.starts_with('-'));
    of_uv(cache).iter().any(|kind| !files::entries(&kind.join(name), is_version).is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;
    use std::io::Write;

    #[test]
    fn the_cache_of_pip_shows_a_release_of_pypi_that_this_computer_downloaded() {
        let file = "https://files.pythonhosted.org/packages/aa/kiosk-1.2.0-py3-none-any.whl";
        let page = serde_json::json!({"files": [
            {"filename": "kiosk-1.2.0-py3-none-any.whl", "url": file},
            {"filename": "kiosk-1.3.0.tar.gz", "url": "https://files.pythonhosted.org/packages/bb/kiosk-1.3.0.tar.gz"},
        ]});
        let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        packed.write_all(page.to_string().as_bytes()).unwrap();
        for (form, page) in [("plain", page.to_string().into_bytes()), ("compressed", packed.finish().unwrap())] {
            let cache = Folder::new("scratchcrew-pip");
            let save = |address: &str, body: &[u8]| {
                let place = answer(&cache.0, address);
                std::fs::create_dir_all(place.parent().unwrap()).unwrap();
                std::fs::write(place, body).unwrap();
            };
            save(file, b"wheel");
            save("https://packages.example/simple/other/", &page);
            assert!(!pip_has(&cache.0, "kiosk", "1.2.0") && !pip_has(&cache.0, "other", "1.2.0"), "{form}: no page of PyPI");
            save("https://pypi.org/simple/kiosk/", &page);
            assert!(pip_has(&cache.0, "kiosk", "1.2.0"), "{form}");
            for (version, why) in [("1.3.0", "the file did not come"), ("1.2", "another version"), ("9.9", "no version of PyPI")] {
                assert!(!pip_has(&cache.0, "kiosk", version), "{form}: {why}");
            }
            save("https://pypi.org/simple/kiosk/", b"\x1f\x8bbroken");
            assert!(!pip_has(&cache.0, "kiosk", "1.2.0"), "a broken page proves nothing");
        }
    }
}
