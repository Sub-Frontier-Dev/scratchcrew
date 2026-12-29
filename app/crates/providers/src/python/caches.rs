//! What the caches of pip and uv say about the origin of an installed package. The package itself does not note
//! its index: a package of another index looks the same. pip keeps each answer under a hash of its address, and
//! uv has a folder of its own for PyPI. So a cache can prove that PyPI gave a release to this computer. An
//! environment can still have the package from a mirror, so the files must be the same too. A cache without the
//! release says nothing.

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::Result;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use sha2::{Digest, Sha224, Sha256};

use super::installed::checksums;
use super::plain;
use crate::registry::{LARGEST, each_file, hex};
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
    of_pips().chain(uv).collect()
}

/// The answers that pip keeps, on its own and as a part of Pipenv.
fn of_pips() -> impl Iterator<Item = PathBuf> {
    [("PIP_CACHE_DIR", "pip"), ("PIPENV_CACHE_DIR", "pipenv")].into_iter().filter_map(|(setting, program)| Some(of(setting, program)?.join(OF_PIP)))
}

/// True if a cache of this computer shows that PyPI gave the version of a package to it.
pub(super) fn show_release(name: &str, version: &str) -> bool {
    !kept(name, version).is_empty()
}

/// True if PyPI gave the version of a package to this computer with these source files, in the form of
/// [`checksums`].
pub(super) fn gave(name: &str, version: &str, sources: &str) -> bool {
    kept(name, version).iter().any(|kept| kept.holds(sources))
}

/// A release of PyPI in a cache.
enum Kept {
    Wheel(PathBuf),
    Archive(PathBuf),
    /// The place of an unpacked wheel, which is a link in the cache of uv.
    Unpacked(PathBuf),
}

impl Kept {
    fn holds(&self, sources: &str) -> bool {
        let same = |record: String| checksums(&record).as_deref() == Some(sources);
        match self {
            Kept::Wheel(wheel) => record_of(wheel).is_some_and(same),
            Kept::Archive(archive) => {
                let files = sums_of(archive).unwrap_or_default();
                let holds = |path: &str, sum: &str| files.iter().any(|(name, of)| of == sum && name.strip_suffix(path).is_some_and(|before| before.ends_with('/')));
                sources.lines().all(|line| line.rsplitn(3, ',').collect::<Vec<_>>().get(1..).is_some_and(|line| matches!(line, [sum, path] if holds(path, sum))))
            }
            // The sandbox of a worker shows the link and not the files of all packages behind it.
            Kept::Unpacked(folder) => !folder.exists() || files::entries(folder, |name| name.ends_with(INFO)).iter().any(|info| files::text(&info.join("RECORD")).is_ok_and(same)),
        }
    }
}

const INFO: &str = ".dist-info";

fn record_of(wheel: &Path) -> Option<String> {
    let mut record = None;
    each_file(wheel, &mut |name, file| {
        if name.strip_suffix("/RECORD").is_some_and(|folder| folder.ends_with(INFO) && !folder.contains('/')) {
            let mut text = String::new();
            file.take(LARGEST).read_to_string(&mut text)?;
            record = Some(text);
        }
        Ok(())
    })
    .ok()?;
    record
}

/// The source files of an archive with their checksums, in the form of a RECORD.
fn sums_of(archive: &Path) -> Result<Vec<(String, String)>> {
    let mut found = Vec::new();
    each_file(archive, &mut |name, file| {
        if name.ends_with(".py") || name.ends_with(".pyi") {
            let mut content = Vec::new();
            file.take(LARGEST).read_to_end(&mut content)?;
            found.push((name.to_string(), format!("sha256={}", URL_SAFE_NO_PAD.encode(Sha256::digest(&content)))));
        }
        Ok(())
    })?;
    Ok(found)
}

fn kept(name: &str, version: &str) -> Vec<Kept> {
    let name = plain(name);
    let of_pip = of_pips().map(|cache| of_pypi_in_pip(&cache, &name, version));
    let of_uv = of("UV_CACHE_DIR", "uv").map(|cache| of_pypi_in_uv(&cache, &name, version));
    of_pip.chain(of_uv).flatten().collect()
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

fn of_pypi_in_pip(cache: &Path, name: &str, version: &str) -> Vec<Kept> {
    let page = body(&answer(cache, &format!("https://pypi.org/simple/{name}/"))).and_then(|body| serde_json::from_slice::<Page>(&body).ok());
    // A file is `name-1.0.tar.gz` or `name-1.0-TAGS.whl`.
    let is_of_version = |file: &File| {
        let rest = file.filename.get(name.len()..).and_then(|rest| rest.strip_prefix('-')?.strip_prefix(version));
        rest.is_some_and(|rest| rest.starts_with('-') || [".tar.gz", ".zip"].contains(&rest))
    };
    let kept = |file: File| {
        let place = answer(cache, &file.url);
        place.is_file().then(|| if file.filename.ends_with(".whl") { Kept::Wheel(place) } else { Kept::Archive(place) })
    };
    page.into_iter().flat_map(|page| page.files).filter(is_of_version).filter_map(kept).collect()
}

/// The folders of uv for the packages of PyPI: `wheels-vN/pypi` and `sdists-vN/pypi`. Those of another index lie
/// below `index`.
fn of_uv(cache: &Path) -> Vec<PathBuf> {
    files::entries(cache, |folder| folder.starts_with("wheels-v") || folder.starts_with("sdists-v")).iter().map(|kind| kind.join("pypi")).collect()
}

/// Below the folder of a package lies `VERSION-TAGS` for a wheel, and `VERSION` for a source archive.
fn of_pypi_in_uv(cache: &Path, name: &str, version: &str) -> Vec<Kept> {
    let is_wheel = |entry: &str| entry.strip_prefix(version).is_some_and(|rest| rest.starts_with('-'));
    let mut found = Vec::new();
    for kind in of_uv(cache) {
        let place = kind.join(name);
        // Beside the link lie files with its name, such as its lock.
        found.extend(files::entries(&place, is_wheel).into_iter().filter(|entry| entry.is_dir() || entry.is_symlink()).map(Kept::Unpacked));
        let built = files::find(&place.join(version), &["src"], 2, &|name| name.ends_with(".whl")).unwrap_or_default();
        found.extend(built.into_iter().map(Kept::Wheel));
    }
    found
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
            let pip_has = |name: &str, version: &str| !of_pypi_in_pip(&cache.0, name, version).is_empty();
            assert!(!pip_has("kiosk", "1.2.0") && !pip_has("other", "1.2.0"), "{form}: no page of PyPI");
            save("https://pypi.org/simple/kiosk/", &page);
            assert!(pip_has("kiosk", "1.2.0"), "{form}");
            for (version, why) in [("1.3.0", "the file did not come"), ("1.2", "another version"), ("9.9", "no version of PyPI")] {
                assert!(!pip_has("kiosk", version), "{form}: {why}");
            }
            save("https://pypi.org/simple/kiosk/", b"\x1f\x8bbroken");
            assert!(!pip_has("kiosk", "1.2.0"), "a broken page proves nothing");
        }
    }
    /// Another index can have other files under the same name and version.
    #[test]
    fn a_cache_proves_only_the_files_that_pypi_gave() {
        let sum = |content: &str| URL_SAFE_NO_PAD.encode(Sha256::digest(content));
        let line = |path: &str, content: &str| format!("{path},sha256={},{}", sum(content), content.len());
        let record = |content: &str| checksums(&format!("{}\n{}\n../../bin/kiosk,,\n", line("kiosk/b.py", "b"), line("kiosk/a.py", content))).unwrap();
        let cache = Folder::new("scratchcrew-pip");
        let wheel = cache.join("wheel");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&wheel).unwrap());
        let text = format!("{}\n{}\nkiosk-1.0.dist-info/METADATA,,\n", line("kiosk/a.py", "ours"), line("kiosk/b.py", "b"));
        for (name, content) in [("kiosk/a.py", "ours"), ("kiosk/b.py", "b"), ("kiosk-1.0.dist-info/RECORD", &*text)] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(content.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(std::fs::File::create(cache.join("archive")).unwrap(), flate2::Compression::default()));
        for (name, content) in [("kiosk-1.0/src/kiosk/a.py", "ours"), ("kiosk-1.0/src/kiosk/b.py", "b"), ("kiosk-1.0/setup.py", "")] {
            let mut head = tar::Header::new_gnu();
            head.set_size(content.len() as u64);
            head.set_mode(0o644);
            tar.append_data(&mut head, name, content.as_bytes()).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
        cache.file("unpacked/kiosk-1.0.dist-info/RECORD", &text);
        for kept in [Kept::Wheel(wheel), Kept::Archive(cache.join("archive")), Kept::Unpacked(cache.join("unpacked"))] {
            assert!(kept.holds(&record("ours")));
            assert!(!kept.holds(&record("theirs")), "a mirror with another file");
            assert!(!kept.holds(&format!("{}\n{}", record("ours"), line("kiosk/more.py", "ours"))), "a mirror with one more file");
        }
        assert!(Kept::Unpacked(cache.join("hidden")).holds(&record("ours")), "a worker sees no more than the link");
        assert!(!Kept::Wheel(cache.join("hidden")).holds(&record("ours")));
    }
}
