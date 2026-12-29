//! Downloads from a package registry: one file, its checksum and its archive. Archives come from
//! outside, so only plain files are unpacked, and no path leaves the target folder.

use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};

use super::{named, set};
use scratchcrew_index::index::source::servers_only;

/// A server that sends nothing for this long counts as away. A large archive can still take its time.
const LONGEST_SILENCE: Duration = Duration::from_secs(30);
/// The largest download, and the largest file of an archive that holds compiled libraries.
pub(crate) const LARGEST: u64 = 512 * 1024 * 1024;
/// The largest source file that is worth an index.
pub(crate) const LARGEST_SOURCE: u64 = 4 * 1024 * 1024;

/// A checksum that a registry gives for a file.
pub(crate) enum Checksum {
    /// Hexadecimal digits, as for the next two.
    Md5(String),
    Sha1(String),
    Sha256(String),
    Sha512(Vec<u8>),
}

impl Checksum {
    pub(crate) fn fits(&self, body: &[u8]) -> bool {
        use ring::digest::{SHA1_FOR_LEGACY_USE_ONLY, SHA256, SHA512, digest};
        match self {
            Checksum::Md5(digits) => hex(&<md5::Md5 as md5::Digest>::digest(body)).eq_ignore_ascii_case(digits),
            Checksum::Sha1(digits) => hex(digest(&SHA1_FOR_LEGACY_USE_ONLY, body).as_ref()).eq_ignore_ascii_case(digits),
            Checksum::Sha256(digits) => hex(digest(&SHA256, body).as_ref()).eq_ignore_ascii_case(digits),
            Checksum::Sha512(bytes) => digest(&SHA512, body).as_ref() == bytes,
        }
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The address of a registry or of a file in it. It can hold a login in each of its parts. Its text shows only the
/// server, because an error reaches the log and the workers. Only a download uses the whole address.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Address {
    url: String,
    /// The address stands in a file of the project: see [`super::named`].
    is_of_project: bool,
    /// The registry behind it is known to be public: see [`Address::of_registry`].
    is_public: bool,
}

/// The user says with this variable that each server in a variable is a copy of the public registry.
const ARE_PUBLIC: &str = "SCRATCHCREW_REGISTRIES_ARE_PUBLIC";

impl Address {
    pub fn new(url: &str) -> Address {
        Address { url: url.trim_end_matches('/').to_string(), is_of_project: false, is_public: false }
    }

    pub(crate) fn of_project(url: &str) -> Address {
        Address { is_of_project: true, ..Address::new(url) }
    }

    /// The package registry `public`, or the server that the user names in its place with `variable`. Such a
    /// server can hold private packages, so what it has proves nothing as public.
    pub(crate) fn of_registry(variable: &str, public: &str) -> Address {
        Address::new(&set(variable).unwrap_or(public.into())).public_if(|url| url == public)
    }

    /// The address of a server that a variable names, which is public if `is_known` or if the user says so.
    pub(crate) fn public_if(self, is_known: impl Fn(&str) -> bool) -> Address {
        let is_declared = set(ARE_PUBLIC).is_some_and(|value| value == "1");
        self.public_only_if(|url| is_known(url) || is_declared)
    }

    /// For an address that the word of the user does not reach.
    pub(crate) fn public_only_if(self, is_known: impl Fn(&str) -> bool) -> Address {
        Address { is_public: is_known(&self.url), ..self }
    }

    /// True if the server is a public registry, so each package that it has is public.
    pub(crate) fn is_public(&self) -> bool {
        self.is_public
    }

    pub(crate) fn is_same(&self, other: &Address) -> bool {
        self.url == other.url
    }

    /// The address of a file below this one.
    pub fn at(&self, path: impl std::fmt::Display) -> Address {
        Address { url: format!("{}/{path}", self.url), ..*self }
    }

    /// What tells this server from another one. Two users of a server get the same files, so it holds no login.
    pub(crate) fn identity(&self) -> String {
        let mut url = self.url.clone();
        if let Ok(mut parsed) = url::Url::parse(&self.url)
            && parsed.set_username("").and_then(|()| parsed.set_password(None)).is_ok()
        {
            url = parsed.to_string();
        }
        url.trim_end_matches('/').to_string()
    }

    /// What a rule says about the whole address.
    pub(crate) fn is(&self, rule: impl Fn(&str) -> bool) -> bool {
        rule(&self.url)
    }

    /// The address with all that it holds. Only a download needs it.
    pub(super) fn whole(&self) -> &str {
        &self.url
    }

    /// True if a request to this address does not go out, because the way to the web is closed.
    pub(crate) fn is_closed(&self) -> bool {
        scratchcrew_web::reach::refusal_for(&self.url).is_some()
    }
}

impl std::fmt::Display for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match url::Url::parse(&self.url) {
            Ok(_) => f.write_str(&servers_only(&self.url)),
            Err(_) => f.write_str("(a text that is no address)"),
        }
    }
}

/// The kind of failure where a registry gave no answer about the file: it was not there, too slow or
/// overloaded. Another file of it has the same failure. An error holds it as its context.
#[derive(Debug)]
pub(crate) struct NoAnswer(String);

impl NoAnswer {
    pub(crate) fn from(url: &Address, why: &str) -> anyhow::Error {
        anyhow::Error::msg(NoAnswer(format!("{url}: {why}")))
    }
}

impl std::fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The body behind an address, also a `file://` address. None if the registry has no such file. An
/// error is a [`NoAnswer`] if the registry said nothing about the file.
pub(crate) fn get(url: &Address) -> Result<Option<Vec<u8>>> {
    if url.is_of_project {
        return named::of_project(url);
    }
    let mut body = Vec::new();
    if url.url.starts_with("file://") {
        let path = url::Url::parse(&url.url).ok().and_then(|u| u.to_file_path().ok()).with_context(|| format!("{url} names no file"))?;
        match std::fs::File::open(path) {
            Ok(file) => file.take(LARGEST + 1).read_to_end(&mut body).with_context(|| url.to_string())?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| url.to_string()),
        };
    } else {
        if url.is_closed() {
            bail!("{url} was not asked, as the way to the web is closed");
        }
        let client = reqwest::blocking::Client::builder().user_agent("scratchcrew-provider").timeout(LONGEST_SILENCE).build().context("cannot make a client for downloads")?;
        // The error of the client can name the target of a redirect, which can hold a key.
        let answer = client.get(&url.url).send().map_err(reqwest::Error::without_url).with_context(|| NoAnswer(format!("cannot get {url}")))?;
        if matches!(answer.status().as_u16(), 404 | 410) {
            return Ok(None);
        }
        if answer.status().is_server_error() || answer.status().as_u16() == 429 {
            return Err(NoAnswer::from(url, &format!("HTTP {}", answer.status().as_u16())));
        }
        if !answer.status().is_success() {
            bail!("{url}: HTTP {}", answer.status().as_u16());
        }
        answer.take(LARGEST + 1).read_to_end(&mut body).with_context(|| NoAnswer(format!("cannot read {url}")))?;
    }
    if body.len() as u64 > LARGEST {
        bail!("{url}: larger than {LARGEST} bytes");
    }
    Ok(Some(body))
}

/// The answer behind an address as JSON. None if the registry has no such file.
pub fn json<T: serde::de::DeserializeOwned>(url: &Address) -> Result<Option<T>> {
    get(url)?.map(|body| serde_json::from_slice(&body).with_context(|| format!("{url} is not the JSON of a registry"))).transpose()
}

/// The file in which a public registry names all that it has. A look into it tells the registry no name, so it can
/// say whether a library of the project is public. `path` is its place in the cache, where [`kept_list`] finds it.
pub(crate) fn whole_list(url: &Address, path: &Path) -> Result<Vec<u8>> {
    let body = get(url)?.with_context(|| format!("the registry has no list of its libraries: {url}"))?;
    keep(&body, path)?;
    Ok(body)
}

/// The list that the last [`whole_list`] kept. It is empty if there is none.
pub(crate) fn kept_list(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_default()
}

/// Save an address as `path`, once. False if the registry has no such file. A file from before stays only if it has the
/// `checksum`.
pub(crate) fn download(url: &Address, path: &Path, checksum: Option<&Checksum>) -> Result<bool> {
    if path.is_file() && checksum.is_none_or(|checksum| std::fs::read(path).is_ok_and(|body| checksum.fits(&body))) {
        return Ok(true);
    }
    let Some(body) = get(url)? else { return Ok(false) };
    if checksum.is_some_and(|c| !c.fits(&body)) {
        bail!("{url}: the checksum does not match");
    }
    keep(&body, path)?;
    Ok(true)
}

/// Write a file of the cache as a whole, so that another call never reads a part of it.
pub(crate) fn keep(body: &[u8], path: &Path) -> Result<()> {
    let folder = path.parent().with_context(|| format!("{} has no folder", path.display()))?;
    std::fs::create_dir_all(folder).with_context(|| format!("cannot make the folder {}", folder.display()))?;
    let part = beside(path);
    let saved = std::fs::write(&part, body).and_then(|()| std::fs::rename(&part, path));
    if saved.is_err() {
        #[expect(clippy::let_underscore_must_use, reason = "the part is of no use, and the error below says what went wrong")]
        let _ = std::fs::remove_file(&part);
    }
    saved.with_context(|| format!("cannot write {}", path.display()))
}

/// A name next to `path` that no other call uses.
fn beside(path: &Path) -> PathBuf {
    path.with_file_name(format!(".{}.{}", super::files::name(path), scratchcrew_base::paths::random_hex(6)))
}

/// The names in a zip archive. A name that is not readable is left out.
pub(crate) fn zip_names(archive: &Path) -> Result<Vec<String>> {
    let open = || format!("cannot read {}", archive.display());
    let zip = zip::ZipArchive::new(std::fs::File::open(archive).with_context(open)?).with_context(open)?;
    Ok(zip.file_names().flatten().map(|n| n.into_owned()).collect())
}

/// The path of an entry of an archive, part by part. Archives also have paths such as `./a` or `a\\b`.
fn parts(name: &str) -> impl Iterator<Item = &str> {
    name.split(['/', '\\']).filter(|part| !part.is_empty() && *part != ".")
}

/// The paths in a zip or tar archive, each as its parts. The path of a folder ends with an empty part.
pub(crate) fn paths(archive: &Path) -> Result<Vec<Vec<String>>> {
    let names = match opened(archive)? {
        Opened::Zip(_) => zip_names(archive)?,
        Opened::Tar(reader) => {
            let name = |entry: std::io::Result<tar::Entry<'_, _>>| {
                let entry = entry?;
                let end = if entry.header().entry_type().is_dir() { "/" } else { "" };
                Ok(format!("{}{end}", String::from_utf8_lossy(&entry.path_bytes())))
            };
            tar::Archive::new(reader).entries()?.map(name).collect::<std::io::Result<_>>().with_context(|| format!("cannot read {}", archive.display()))?
        }
    };
    let path = |name: &String| parts(name).chain(name.ends_with(['/', '\\']).then_some("")).map(String::from).collect();
    Ok(names.iter().map(path).filter(|path: &Vec<String>| path.iter().any(|part| !part.is_empty())).collect())
}

/// Fails if a file is no archive, or if its end is missing.
pub(crate) fn is_whole(archive: &Path) -> Result<()> {
    if paths(archive)?.is_empty() {
        bail!("{} is empty", archive.display());
    }
    Ok(())
}

/// Unpack the plain files of a zip or tar archive into the folder `target`, which is there and which no
/// other call uses.
pub(crate) fn unpack_into(archive: &Path, target: &Path, strip: usize, largest: u64) -> Result<()> {
    fill(archive, target, strip, largest).with_context(|| format!("cannot unpack {}", archive.display()))
}

/// Unpack the plain files of a zip or tar archive into `target`, once, without the first `strip`
/// parts of each path. Files over `largest` bytes stay out.
pub(crate) fn unpack(archive: &Path, target: &Path, strip: usize, largest: u64) -> Result<PathBuf> {
    if target.is_dir() {
        return Ok(target.to_path_buf());
    }
    let part = beside(target);
    std::fs::create_dir_all(&part).with_context(|| format!("cannot make the folder {}", part.display()))?;
    let done = fill(archive, &part, strip, largest).with_context(|| format!("cannot unpack {}", archive.display())).and_then(|()| match std::fs::rename(&part, target) {
        // Another call was faster.
        Err(_) if target.is_dir() => Ok(()),
        moved => moved.with_context(|| format!("cannot make the folder {}", target.display())),
    });
    if part.exists() {
        #[expect(clippy::let_underscore_must_use, reason = "only a leftover of this call, which has a random name")]
        let _ = std::fs::remove_dir_all(&part);
    }
    done.map(|()| target.to_path_buf())
}

/// The most KiB of memory for the dictionary of an xz archive, which its author sets. The highest level
/// of the xz program needs 65 MiB.
const MOST_XZ_MEMORY: u32 = 100 * 1024;

enum Opened {
    Zip(Box<zip::ZipArchive<std::fs::File>>),
    Tar(Box<dyn Read>),
}

fn opened(archive: &Path) -> Result<Opened> {
    let mut file = std::fs::File::open(archive)?;
    let mut start = [0; 6];
    let known = file.read(&mut start)?;
    file.rewind()?;
    let start = start.get(..known).unwrap_or_default();
    if start.starts_with(b"PK") {
        return Ok(Opened::Zip(Box::new(zip::ZipArchive::new(file)?)));
    }
    Ok(Opened::Tar(match start {
        [0x1f, 0x8b, ..] => Box::new(flate2::read::MultiGzDecoder::new(file)),
        [b'B', b'Z', b'h', ..] => Box::new(bzip2::read::MultiBzDecoder::new(file)),
        [0xfd, b'7', b'z', b'X', b'Z', 0] => Box::new(lzma_rust2::XzReader::new_mem_limit(std::io::BufReader::new(file), true, MOST_XZ_MEMORY)),
        _ => Box::new(file),
    }))
}

/// True if a public registry has a file at this address. Any other server gets no question.
pub(crate) fn is_public(file: &Address) -> Result<bool> {
    Ok(file.is_public() && get(file)?.is_some())
}

/// Calls `take` with the name and the content of each file in an archive.
pub(crate) fn each_file(archive: &Path, take: &mut dyn FnMut(&str, &mut dyn Read) -> Result<()>) -> Result<()> {
    match opened(archive)? {
        Opened::Zip(mut zip) => {
            for at in 0..zip.len() {
                let mut entry = zip.by_index(at)?;
                let name = entry.name()?.into_owned();
                take(&name, &mut entry)?;
            }
        }
        Opened::Tar(reader) => {
            for entry in tar::Archive::new(reader.take(LARGEST)).entries()? {
                let mut entry = entry?;
                let name = entry.path()?.to_string_lossy().into_owned();
                take(&name, &mut entry)?;
            }
        }
    }
    Ok(())
}

fn fill(archive: &Path, folder: &Path, strip: usize, largest: u64) -> Result<()> {
    let mut zip = match opened(archive)? {
        Opened::Zip(zip) => zip,
        Opened::Tar(reader) => return unpack_tar(reader, folder, strip, largest),
    };
    let mut left_out = 0;
    for at in 0..zip.len() {
        let mut entry = zip.by_index(at)?;
        if entry.is_file() {
            let (name, size) = (entry.name()?.into_owned(), entry.size());
            left_out += usize::from(!place(folder, &name, strip, size, largest, &mut entry)?);
        }
    }
    tell_left_out(left_out);
    Ok(())
}

/// Write the plain files of a tar stream below `folder`, without the first `strip` parts of each
/// path. Links, special files and files over `largest` bytes stay out.
pub(super) fn unpack_tar(reader: impl Read, folder: &Path, strip: usize, largest: u64) -> Result<()> {
    let mut left_out = 0;
    for entry in tar::Archive::new(reader).entries()? {
        let mut entry = entry?;
        if entry.header().entry_type().is_file() {
            let (name, size) = (String::from_utf8_lossy(&entry.path_bytes()).into_owned(), entry.size());
            left_out += usize::from(!place(folder, &name, strip, size, largest, &mut entry)?);
        }
    }
    tell_left_out(left_out);
    Ok(())
}

/// False for a path that leads out of the folder. Such a file is not written.
fn place(folder: &Path, name: &str, strip: usize, size: u64, largest: u64, content: &mut dyn Read) -> Result<bool> {
    if parts(name).any(|part| part == "..") {
        return Ok(false);
    }
    let parts: Vec<&str> = parts(name).skip(strip).collect();
    if parts.is_empty() || size > largest {
        return Ok(true);
    }
    let path = parts.iter().fold(folder.to_path_buf(), |path, part| path.join(part));
    let above = path.parent().unwrap_or(folder);
    // An archive can hold a file and a folder with one name. The first one counts.
    if path.exists() || std::fs::create_dir_all(above).is_err() {
        return Ok(true);
    }
    let mut sink = std::fs::File::create(&path)?;
    std::io::copy(&mut content.take(largest), &mut sink)?;
    Ok(true)
}

/// The other files stay in the index: Composer installs them from such an archive, so a project uses them.
fn tell_left_out(files: usize) {
    if files > 0 {
        eprintln!("{files} files are left out, because their paths lead out of their archive");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn an_archive_writes_only_below_its_folder() {
        let at = Folder::new("scratchcrew-unpack");
        let mut tar = tar::Builder::new(Vec::new());
        for name in ["top/a.txt", "top/sub/b.txt"] {
            let mut header = tar::Header::new_gnu();
            header.set_size(2);
            header.set_mode(0o644);
            tar.append_data(&mut header, name, &b"ok"[..]).unwrap();
        }
        // `append_data` refuses such a name, so it goes into the header by hand.
        let mut header = tar::Header::new_gnu();
        header.as_old_mut().name[..16].copy_from_slice(b"top/../../../bad");
        header.set_size(3);
        header.set_cksum();
        tar.append(&header, &b"bad"[..]).unwrap();
        let mut link = tar::Header::new_gnu();
        link.set_entry_type(tar::EntryType::Symlink);
        link.set_size(0);
        tar.append_link(&mut link, "top/link", "/etc/passwd").unwrap();
        let archive = at.0.join("a.tar");
        std::fs::write(&archive, tar.into_inner().unwrap()).unwrap();
        let target = unpack(&archive, &at.0.join("out"), 1, 100).unwrap();
        assert_eq!(std::fs::read_to_string(target.join("sub/b.txt")).unwrap(), "ok");
        let mut names: Vec<String> = std::fs::read_dir(&target).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
        names.sort();
        assert_eq!(names, ["a.txt", "sub"]);
        assert!(!at.0.join("bad").exists() && !at.0.parent().unwrap().join("bad").exists());
        let left: Vec<_> = std::fs::read_dir(&at.0).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with('.')).collect();
        assert!(left.is_empty(), "{left:?}");
    }

    /// Composer keeps the other files of such an archive too, and a project then uses them.
    #[test]
    fn a_path_that_leaves_its_folder_does_not_hide_the_other_files() {
        let at = Folder::new("scratchcrew-unpack");
        for (n, name) in ["../../bad", "/../bad", "top/../../bad", "..\\..\\bad", "a/../../../bad"].into_iter().enumerate() {
            let archive = at.0.join(format!("{n}.zip"));
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
            for name in ["src/a.txt", name, "b.txt"] {
                zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
                std::io::Write::write_all(&mut zip, b"ok").unwrap();
            }
            zip.finish().unwrap();
            let target = unpack(&archive, &at.0.join(format!("deep/er/{n}")), 0, 100).unwrap();
            assert!(target.join("src/a.txt").is_file() && target.join("b.txt").is_file(), "{name}");
            assert!(super::super::files::find(&at, &[], 9, &|name| name == "bad").unwrap().is_empty(), "{name}");
        }
    }

    /// The files hold `top/a.txt` with the text `ok`, and come from tar with bzip2 and xz.
    #[test]
    fn each_kind_of_compressed_tar_is_unpacked() {
        use base64::Engine as _;
        let at = Folder::new("scratchcrew-unpack");
        for (kind, content) in [
            (
                "bz2",
                "QlpoOTFBWSZTWfIdNjsAAI/7gMmAAAFAAdeAAIRgCN5ACAggAHQShIaaaA0aDagklGjRk0eoDQPu8ZUYgkBxekhFr1HjIMnYiYCEMAy5qcXGCiF4oIdVgIQKTzq0l2gsY4KyFOTx2GNyw7n0bOSmIgfi7kinChIeQ6bHYA==",
            ),
            (
                "xz",
                "/Td6WFoAAATm1rRGBMB1gFAhARwAAAAAAAAAAGukD6zgJ/8AbV0AOhvKYyQElLNKyLzR/kJLYl7X5PdsQYwiCNLnr2E9wVmr2sT5G8k6BU78e0gjET/fBanv+2lAjEf3ChIQ+RKR6Ef4tnQspV5riSa9NXeGsgzRtmBU5TkL7Qz+vw6A1OpQ/9r+LtKgwx9cHlfEAAAAAABQY5h3mciNewABkQGAUAAAAKDqqbHEZ/sCAAAAAARZWg==",
            ),
        ] {
            let archive = at.0.join(kind);
            std::fs::write(&archive, base64::engine::general_purpose::STANDARD.decode(content).unwrap()).unwrap();
            let target = unpack(&archive, &at.0.join(format!("{kind}-out")), 1, 100).unwrap();
            assert_eq!(std::fs::read_to_string(target.join("a.txt")).unwrap(), "ok", "{kind}");
        }
        // Byte 19 is the size of the dictionary in the header of the block, and bytes 28 to 31 are the
        // checksum of that header.
        let mut large = std::fs::read(at.0.join("xz")).unwrap();
        large[19] = 40;
        let mut sum = flate2::Crc::new();
        sum.update(&large[12..28]);
        large[28..32].copy_from_slice(&sum.sum().to_le_bytes());
        std::fs::write(at.0.join("large"), large).unwrap();
        let error = format!("{:#}", unpack(&at.0.join("large"), &at.0.join("large-out"), 1, 100).unwrap_err());
        assert!(error.contains("memory"), "{error}");
    }

    #[test]
    fn a_wrong_checksum_leaves_no_file() {
        let at = Folder::new("scratchcrew-download");
        at.file("a", "hello");
        let folder = Address::new(&format!("file://{}", at.0.display()));
        let url = folder.at("a");
        let good = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        assert!(download(&url, &at.0.join("b"), Some(&Checksum::Sha256("00".into()))).is_err());
        assert!(!at.0.join("b").exists());
        assert!(download(&url, &at.0.join("b"), Some(&Checksum::Sha256(good.to_uppercase()))).unwrap());
        assert!(!download(&folder.at("none"), &at.0.join("c"), None).unwrap());
    }
}
