//! The files of a container image, read through the container service. A provider of a build tool that
//! runs in an image uses it to find the image that holds a folder, and to copy folders and files
//! out. It starts no program of an image: a container is made, read and removed, and never started. It
//! pulls no image. It knows no build tool.

use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use scratchcrew_base::engine::Engine;

use super::{registry, tool};

/// The most images that a search looks at, newest first. The image of a build is among the newest.
const MOST_IMAGES: usize = 40;

/// The longest that one call of the container program may take, when it prints a little: a list, a new
/// container, a removal. A service that does not answer ends the call, and the search goes on without it.
const CALL_LIMIT: Duration = Duration::from_secs(60);

/// The longest that the copy of one folder may take.
const COPY_LIMIT: Duration = Duration::from_secs(600);

/// The most characters of what a failed program said, in a reason that a note shows.
const MOST_REASON: usize = 120;

/// The room for the header of a tar stream of one file and the fill behind it.
const READ_ROOM: u64 = 64 * 1024;

/// A container needs a command to be made, and this one never runs.
const NEVER_STARTED: &str = "/scratchcrew-never-started";

/// The images that a search for a file went through in vain. The next search for the same file looks
/// only at the images that are new.
#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct Miss {
    file: PathBuf,
    images: Vec<String>,
}

pub(crate) enum Search {
    Found(String),
    Missed(Miss),
}

/// The program that talks to the container service: the one of `PATH`, which uses the socket that
/// the sandbox of the role gives.
pub(crate) struct Service {
    program: PathBuf,
    client: Engine,
    call_limit: Duration,
    copy_limit: Duration,
}

/// What is left of the limits of one copy, which can read several places of one container.
struct Budget {
    bytes: u64,
    until: Instant,
}

impl Budget {
    fn new(limit: Duration) -> Budget {
        Budget { bytes: registry::LARGEST, until: Instant::now() + limit }
    }

    fn time(&self) -> Duration {
        self.until.saturating_duration_since(Instant::now())
    }
}

/// A container that was made and is not running. It goes when this is dropped.
struct Container<'a> {
    service: &'a Service,
    id: String,
    /// The image that it was made of.
    image: String,
}

impl Drop for Container<'_> {
    fn drop(&mut self) {
        // A container that stays is removed with the room of the role, so a failure here is harmless.
        let removed = Command::new(&self.service.program).args(["rm", "--force", &self.id]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        if let Ok(mut child) = removed {
            #[expect(clippy::let_underscore_must_use, reason = "a drop cannot give an error")]
            let _ = scratchcrew_base::procs::wait_within(&mut child, "the removal of a container", self.service.call_limit);
        }
    }
}

impl Container<'_> {
    fn path(&self, path: &Path) -> String {
        format!("{}:{}", self.id, path.display())
    }
}

impl Service {
    pub(crate) fn find() -> Result<Service> {
        let (client, program) = Engine::first(|engine| tool::which(engine.program())).context("there is no container program, podman or docker, on PATH")?;
        Ok(Service { program, client, call_limit: CALL_LIMIT, copy_limit: COPY_LIMIT })
    }

    /// The image that has `file`, the saved one first. Images that an earlier miss for the same file went through stay out.
    pub(crate) fn holding(&self, file: &Path, saved: Option<&str>, missed: Option<&Miss>) -> Result<Search> {
        let file = plain(file)?;
        saved.map(image_id).transpose()?;
        let images = self.images()?;
        let seen: &[String] = missed.filter(|m| m.file == file).map_or(&[], |m| &m.images);
        let order = saved.map(String::from).into_iter().chain(images.iter().filter(|i| Some(i.as_str()) != saved).cloned());
        match order.filter(|image| !seen.contains(image)).find(|image| self.has(image, file)) {
            Some(image) => Ok(Search::Found(image)),
            None => Ok(Search::Missed(Miss { file: file.to_path_buf(), images })),
        }
    }

    /// Copy the plain files of `folder` of an image into `target`, without the folder itself. Links,
    /// special files and big files stay out, and the copy has an upper limit.
    pub(crate) fn copy(&self, image: &str, folder: &Path, target: &Path) -> Result<()> {
        let folder = plain(folder)?;
        let container = self.container(image)?;
        self.copy_from(&container, folder, target, 1, &mut Budget::new(self.copy_limit))
    }

    /// Copy `entries` of `folder` of an image into `target`, each to its own place: the entry `a/b` of
    /// the folder becomes `target/a/b`. An entry is a relative path of plain names, so no copy leaves
    /// `target`. One container serves all entries, and they share the limits of one copy.
    pub(super) fn copy_entries(&self, image: &str, folder: &Path, entries: &[PathBuf], target: &Path) -> Result<()> {
        let folder = plain(folder)?;
        let entries: Vec<&Path> = entries.iter().map(|entry| relative(entry)).collect::<Result<_>>()?;
        let container = self.container(image)?;
        let mut budget = Budget::new(self.copy_limit);
        for entry in entries {
            let into = entry.parent().map_or(target.to_path_buf(), |above| target.join(above));
            std::fs::create_dir_all(&into).with_context(|| format!("cannot make the folder {}", into.display()))?;
            self.copy_from(&container, &folder.join(entry), &into, 0, &mut budget)?;
        }
        Ok(())
    }

    /// Unpack the copy of the place `from` of a container into `into`, without the first `strip` parts of
    /// each path, and take what it used from `budget`.
    fn copy_from(&self, container: &Container<'_>, from: &Path, into: &Path, strip: usize, budget: &mut Budget) -> Result<()> {
        let mut child = Command::new(&self.program)
            .arg("cp")
            .arg(container.path(from))
            .arg("-")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("cannot run {}", self.program.display()))?;
        let errors = tool::reader(child.stderr.take());
        let stream = child.stdout.take().context("the copy has no output")?;
        let (into, bytes) = (into.to_path_buf(), budget.bytes);
        // The stream ends at the limit, so a copy that is too big fails and never fills the disk.
        let unpacker = std::thread::spawn(move || {
            let mut stream = stream.take(bytes);
            let unpacked = registry::unpack_tar(&mut stream, &into, strip, registry::LARGEST_SOURCE);
            // An archive ends at a mark, and its writer can write on behind it, as tar does to fill its
            // last record. A pipe that closes at the mark would end that writer with a signal.
            #[expect(clippy::let_underscore_must_use, reason = "the archive is whole at its end mark, and what follows is only the fill of the writer")]
            let _ = std::io::copy(&mut stream, &mut std::io::sink());
            (unpacked, stream.limit())
        });
        // After a timeout the thread is not joined: a program that left a helper with the stream would hold the join past the limit.
        let status = scratchcrew_base::procs::wait_within(&mut child, "the copy out of the image", budget.time())?;
        let (unpacked, left) = unpacker.join().map_err(|_panic| anyhow::anyhow!("the copy of the folder stopped by a fault"))?;
        budget.bytes = left;
        let image = &container.image;
        let too_big = || format!("cannot read {} of the image {image}, or the copy is larger than {} bytes", from.display(), registry::LARGEST);
        unpacked.with_context(too_big)?;
        if left == 0 {
            bail!(too_big());
        }
        if !status.success() {
            let errors: Vec<String> = tool::said(&errors.join().unwrap_or_default()).lines().map(String::from).collect();
            bail!("cannot copy {} out of the image {}: {}", from.display(), shown(image), reason(&errors));
        }
        Ok(())
    }

    /// The plain files `files` of an image, each if it has at most `largest` bytes. One container serves
    /// all of them, within the time of one copy. None for a file that the image does not have, that is
    /// no plain file or that is larger.
    pub(super) fn read(&self, image: &str, files: &[PathBuf], largest: u64) -> Result<Vec<Option<Vec<u8>>>> {
        let files: Vec<&Path> = files.iter().map(|file| plain(file)).collect::<Result<_>>()?;
        let container = self.container(image)?;
        let until = Instant::now() + self.copy_limit;
        files.into_iter().map(|file| self.read_one(&container, file, largest, until)).collect()
    }

    fn read_one(&self, container: &Container<'_>, file: &Path, largest: u64, until: Instant) -> Result<Option<Vec<u8>>> {
        let mut child = Command::new(&self.program)
            .arg("cp")
            .arg(container.path(file))
            .arg("-")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("cannot run {}", self.program.display()))?;
        let stream = child.stdout.take().context("the copy has no output")?;
        let reader = std::thread::spawn(move || {
            let mut stream = stream.take(largest.saturating_add(READ_ROOM));
            let content = first_file(&mut stream, largest);
            #[expect(clippy::let_underscore_must_use, reason = "only the fill of the writer follows the file, and a stream that ends early fails the copy")]
            let _ = std::io::copy(&mut stream, &mut std::io::sink());
            content
        });
        let status = scratchcrew_base::procs::wait_within(&mut child, "the read of a file of an image", until.saturating_duration_since(Instant::now()))?;
        let content = reader.join().map_err(|_panic| anyhow::anyhow!("the read of a file of an image stopped by a fault"))?;
        Ok(content.filter(|_| status.success()))
    }

    /// The ids of the images, newest first, without a repeat.
    fn images(&self) -> Result<Vec<String>> {
        let sorted: &[&str] = match self.client {
            Engine::Podman => &["--sort", "created"],
            // It lists the newest first.
            Engine::Docker => &[],
        };
        let listed = tool::run_within(Command::new(&self.program).arg("images").args(["--no-trunc", "--format", "{{.ID}}"]).args(sorted).stdin(Stdio::null()), self.call_limit)?;
        if !listed.status.success() {
            bail!("cannot list the images: {}", reason(&tool::lines(&listed)));
        }
        Ok(ids(&String::from_utf8_lossy(&listed.stdout)))
    }

    /// True if a container of the image has the file.
    fn has(&self, image: &str, file: &Path) -> bool {
        let Ok(container) = self.container(image) else { return false };
        let started = Command::new(&self.program).arg("cp").arg(container.path(file)).arg("-").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        let found = started.map_err(anyhow::Error::from).and_then(|mut child| scratchcrew_base::procs::wait_within(&mut child, "the search in an image", self.call_limit));
        found.is_ok_and(|s| s.success())
    }

    fn container(&self, image: &str) -> Result<Container<'_>> {
        let image = image_id(image)?;
        let made = tool::run_within(Command::new(&self.program).args(["create", "--pull=never", "--network=none", image, NEVER_STARTED]).stdin(Stdio::null()), self.call_limit)?;
        let id = String::from_utf8_lossy(&made.stdout).lines().next().unwrap_or_default().trim().to_string();
        if !made.status.success() || id.is_empty() {
            bail!("cannot make a container of the image {}: {}", shown(image), reason(&tool::lines(&made)));
        }
        Ok(Container { service: self, id, image: image.to_string() })
    }
}

/// The image, if it is an id as `images` prints it: hexadecimal digits, with `sha256:` before them or
/// not. An id can come from a file that a command wrote, and it reaches the container program as an
/// argument, so a text that the program could read as an option or as a name is refused.
fn image_id(image: &str) -> Result<&str> {
    let digits = image.strip_prefix("sha256:").unwrap_or(image);
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("{image:?} is no id of an image");
    }
    Ok(image)
}

/// The error line of Podman or Docker, without its `Error: ` mark and cut short. Warnings can come before it.
fn reason(lines: &[String]) -> String {
    tool::reason(lines, &["Error: ", "Error response from daemon: "], 1).trim().trim_start_matches("Error: ").chars().take(MOST_REASON).collect()
}

/// The start of an image id, as `images` prints it without `--no-trunc`.
fn shown(image: &str) -> String {
    image.strip_prefix("sha256:").unwrap_or(image).chars().take(12).collect()
}

fn ids(listing: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for id in listing.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if !found.iter().any(|f| f == id) {
            found.push(id.to_string());
        }
    }
    found.truncate(MOST_IMAGES);
    found
}

/// The entry, if it is a relative path of plain names, which stays below each folder that it is joined to.
fn relative(entry: &Path) -> Result<&Path> {
    if entry.as_os_str().is_empty() || !entry.components().all(|c| matches!(c, Component::Normal(_))) {
        bail!("{} is no entry of a folder that scratchcrew copies", entry.display());
    }
    Ok(entry)
}

/// The content of the first entry of a tar stream, if it is a plain file of at most `largest` bytes. A
/// stream that cannot be read counts as no file: the caller names the file as one that it lacks.
fn first_file(stream: impl Read, largest: u64) -> Option<Vec<u8>> {
    let mut archive = tar::Archive::new(stream);
    let mut entry = archive.entries().ok()?.next()?.ok()?;
    if !entry.header().entry_type().is_file() || entry.size() > largest {
        return None;
    }
    let mut bytes = Vec::new();
    entry.read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// The path, if it names a place inside an image: absolute, with names only, and more than one level.
fn plain(path: &Path) -> Result<&Path> {
    let names_only = path.components().all(|c| matches!(c, Component::RootDir | Component::Normal(_)));
    if !path.is_absolute() || !names_only || path.components().count() < 3 {
        bail!("{} is no place in an image that scratchcrew reads", path.display());
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn the_images_come_once_each_and_at_most_a_fixed_number() {
        assert_eq!(ids("sha256:a\n\n sha256:b \nsha256:a\n"), ["sha256:a", "sha256:b"]);
        let many: String = (0..MOST_IMAGES + 5).map(|n| format!("sha256:{n}\n")).collect();
        assert_eq!(ids(&many).len(), MOST_IMAGES);
        assert!(ids("").is_empty());
    }

    #[test]
    fn only_a_place_of_names_below_the_top_is_read() {
        for (path, good) in [
            ("/usr/local/cargo/registry/src/x/serde-1.0.0", true),
            ("/opt/vendor", true),
            ("/", false),
            ("/usr", false),
            ("usr/local/x", false),
            ("/usr/../etc/x", false),
            ("/usr/local/..", false),
            ("", false),
        ] {
            assert_eq!(plain(Path::new(path)).is_ok(), good, "{path}");
        }
    }

    #[test]
    fn a_reason_is_one_short_line_without_the_mark_of_the_program() {
        let of = |text: &str| reason(&text.lines().map(String::from).collect::<Vec<_>>());
        assert_eq!(of("Error: sha256:abc: image not known\nmore"), "sha256:abc: image not known");
        assert_eq!(of("WARN[0000] the setting x is old\nError: no such image"), "no such image");
        assert_eq!(of("level=warning msg=\"x is old\"\nError response from daemon: no such image"), "Error response from daemon: no such image");
        assert_eq!(of("first\nsecond"), "second");
        assert_eq!(of(&"x".repeat(500)).len(), MOST_REASON);
        assert_eq!(shown("sha256:0123456789abcdef0123"), "0123456789ab");
    }

    #[test]
    fn only_an_id_as_the_service_prints_it_reaches_the_container_program() {
        for (image, good) in [
            ("sha256:0123abcdef", true),
            ("0123ABCDEF", true),
            ("--volume=/:/x", false),
            ("-v", false),
            ("localhost/app:latest", false),
            ("sha256:", false),
            ("sha256:xyz", false),
            ("", false),
            ("abc def", false),
        ] {
            assert_eq!(image_id(image).is_ok(), good, "{image:?}");
        }
    }

    /// A container program that hangs on one verb and answers the others.
    fn hanging(on: &str) -> (Folder, Service) {
        let folder = Folder::new("scratchcrew-image-unit");
        let program =
            folder.program("podman", &format!("#!/bin/sh\n[ \"$1\" != {on} ] || exec sleep 30\ncase \"$1\" in\n  create) echo c1 ;;\n  images) echo sha256:b01dface ;;\nesac\n"));
        let service = Service { program, client: Engine::Podman, call_limit: Duration::from_millis(300), copy_limit: Duration::from_millis(300) };
        (folder, service)
    }

    #[test]
    fn a_service_that_hangs_ends_each_call_at_its_limit() {
        let begun = std::time::Instant::now();
        let file = Path::new("/a/b/Cargo.toml");
        let (folder, service) = hanging("cp");
        assert!(matches!(service.holding(file, None, None).unwrap(), Search::Missed(_)), "a search goes on without an image that does not answer");
        let error = service.copy("sha256:b01dface", Path::new("/a/b"), &folder.0.join("out")).unwrap_err();
        assert!(format!("{error:#}").contains("took longer than"), "{error:#}");
        let error = service.copy_entries("sha256:b01dface", Path::new("/a/b"), &[PathBuf::from("c"), PathBuf::from("d")], &folder.0.join("entries")).unwrap_err();
        assert!(format!("{error:#}").contains("took longer than"), "{error:#}");
        assert!(service.read("sha256:b01dface", &[file.to_path_buf(), file.to_path_buf()], 100).is_err());
        let (_folder, service) = hanging("images");
        assert!(format!("{:#}", service.holding(file, None, None).err().unwrap()).contains("took longer than"));
        let (_folder, service) = hanging("create");
        assert!(service.container("sha256:b01dface").is_err());
        assert!(begun.elapsed() < Duration::from_secs(10), "{:?}", begun.elapsed());
    }

    #[test]
    fn a_copy_reads_what_the_program_writes_behind_the_end_of_the_archive() {
        let folder = Folder::new("scratchcrew-image-unit");
        folder.file("image/crate/src/lib.rs", "pub fn f() {}\n");
        let image = folder.0.join("image");
        // Three writers of one archive: tar as it is, tar with a last record that is larger than a
        // pipe holds, and a program that writes more zero bytes a moment after the end.
        let cp = format!(
            "#!/bin/sh\ncase \"$1 $2\" in\n  create*) echo c1 ;;\n  'cp c1:/a/plain') tar -C '{0}' -cf - crate ;;\n  'cp c1:/a/padded') tar -b 4096 -C '{0}' -cf - crate ;;\n  'cp c1:/a/late') tar -C '{0}' -cf - crate; sleep 0.3; head -c 65536 /dev/zero ;;\nesac\n",
            image.display()
        );
        let service = Service { program: folder.program("podman", &cp), client: Engine::Podman, call_limit: Duration::from_secs(20), copy_limit: Duration::from_secs(20) };
        for writer in ["plain", "padded", "late"] {
            let target = folder.0.join(writer);
            let copied = service.copy("sha256:b01dface", &Path::new("/a").join(writer), &target);
            assert!(copied.is_ok(), "{writer}: {:#}", copied.unwrap_err());
            assert_eq!(std::fs::read_to_string(target.join("src/lib.rs")).unwrap(), "pub fn f() {}\n", "{writer}");
        }
    }

    /// A container program over the folder `image`, as `app/tests/image.rs` has it. The place `/a/b/evil`
    /// gives the archive `evil.tar` of the folder.
    fn serving(folder: &Folder) -> Service {
        let cp = format!(
            "#!/bin/sh\ncase \"$1\" in\n  create) echo c1 ;;\n  cp) place=${{2#c1:}}\n    [ \"$place\" != /a/b/evil ] || exec cat '{0}/evil.tar'\n    tar -C '{0}/image'\"$(dirname \"$place\")\" -cf - \"$(basename \"$place\")\" 2>/dev/null ;;\nesac\n",
            folder.0.display()
        );
        Service { program: folder.program("podman", &cp), client: Engine::Podman, call_limit: Duration::from_secs(20), copy_limit: Duration::from_secs(20) }
    }

    #[test]
    fn each_entry_lands_at_its_own_place_below_the_target() {
        let folder = Folder::new("scratchcrew-image-unit");
        folder.file("image/a/site/ns/one/__init__.py", "one = 1\n");
        folder.file("image/a/site/ns/two/__init__.py", "two = 2\n");
        folder.file("image/a/site/single.py", "single = 1\n");
        let service = serving(&folder);
        let target = folder.0.join("out");
        let entries = [PathBuf::from("ns/one"), PathBuf::from("single.py")];
        service.copy_entries("sha256:b01dface", Path::new("/a/site"), &entries, &target).unwrap();
        assert_eq!(std::fs::read_to_string(target.join("ns/one/__init__.py")).unwrap(), "one = 1\n");
        assert_eq!(std::fs::read_to_string(target.join("single.py")).unwrap(), "single = 1\n");
        assert!(!target.join("ns/two").exists(), "a folder that another package shares stays out");
    }

    #[test]
    fn an_entry_that_could_leave_the_target_is_refused_before_a_container_is_made() {
        let folder = Folder::new("scratchcrew-image-unit");
        let program = folder.program("podman", "#!/bin/sh\necho \"$*\" >> \"$0.calls\"\nexit 1\n");
        let service = Service { program, client: Engine::Podman, call_limit: Duration::from_secs(20), copy_limit: Duration::from_secs(20) };
        for entry in ["../etc", "a/../../etc", "/etc/passwd", "", "./a", "a/./../b"] {
            let refused = service.copy_entries("sha256:b01dface", Path::new("/a/site"), &[PathBuf::from("good"), PathBuf::from(entry)], &folder.0.join("out"));
            assert!(format!("{:#}", refused.unwrap_err()).contains("is no entry of a folder"), "{entry:?}");
        }
        assert!(!folder.0.join("podman.calls").exists(), "the container program ran");
    }

    #[test]
    fn an_archive_of_an_entry_writes_nothing_outside_the_target() {
        let folder = Folder::new("scratchcrew-image-unit");
        let mut tar = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(2);
        header.set_mode(0o644);
        tar.append_data(&mut header, "evil/ok.py", &b"ok"[..]).unwrap();
        for name in ["evil/../../../escaped", "/abs/escaped"] {
            let mut header = tar::Header::new_gnu();
            header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            header.set_size(3);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append(&header, &b"bad"[..]).unwrap();
        }
        let mut link = tar::Header::new_gnu();
        link.set_entry_type(tar::EntryType::Symlink);
        link.set_size(0);
        tar.append_link(&mut link, "evil/link.py", "/etc/passwd").unwrap();
        std::fs::write(folder.0.join("evil.tar"), tar.into_inner().unwrap()).unwrap();
        let service = serving(&folder);
        let target = folder.0.join("deep/out");
        service.copy_entries("sha256:b01dface", Path::new("/a/site"), &[PathBuf::from("..").join("evil")], &target).unwrap_err();
        service.copy_entries("sha256:b01dface", Path::new("/a/b"), &[PathBuf::from("evil")], &target).unwrap();
        assert_eq!(std::fs::read_to_string(target.join("evil/ok.py")).unwrap(), "ok");
        assert_eq!(std::fs::read_to_string(target.join("abs/escaped")).unwrap(), "bad", "an absolute name lands below the target");
        assert!(!target.join("evil/link.py").exists());
        for outside in ["escaped", "deep/escaped", "../escaped"] {
            assert!(!folder.0.join(outside).exists(), "{outside}");
        }
    }

    #[test]
    fn a_read_gives_each_small_plain_file_and_nothing_for_the_others() {
        let folder = Folder::new("scratchcrew-image-unit");
        folder.file("image/a/site/x.dist-info/RECORD", "x/__init__.py,,\n");
        folder.file("image/a/site/big/RECORD", &"y".repeat(200));
        folder.file("image/a/site/folder/RECORD/inside", "z");
        let service = serving(&folder);
        let files: Vec<PathBuf> = ["x.dist-info/RECORD", "missing/RECORD", "big/RECORD", "folder/RECORD"].iter().map(|f| Path::new("/a/site").join(f)).collect();
        let read = service.read("sha256:b01dface", &files, 100).unwrap();
        assert_eq!(read, [Some(b"x/__init__.py,,\n".to_vec()), None, None, None]);
        assert!(service.read("sha256:b01dface", &[PathBuf::from("/a/../etc/passwd")], 100).is_err());
    }
}
