//! The files of a container image, read through the container service. A provider of a build tool that
//! runs in an image uses it to find the image that holds a folder and to copy the folder out. It
//! starts no program of an image: a container is made, read and removed, and never started. It
//! pulls no image. It knows no build tool.

use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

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

/// A container needs a command to be made, and this one never runs.
const NEVER_STARTED: &str = "/scratchcrew-never-started";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Client {
    Podman,
    Docker,
}

/// The images that a search for a file went through in vain. The next search for the same file looks
/// only at the images that are new.
#[derive(Serialize, Deserialize, Clone)]
pub struct Miss {
    file: PathBuf,
    images: Vec<String>,
}

pub enum Search {
    Found(String),
    Missed(Miss),
}

/// The program that talks to the container service: the one of `PATH`, which uses the socket that
/// the sandbox of the role gives.
pub struct Service {
    program: PathBuf,
    client: Client,
    call_limit: Duration,
    copy_limit: Duration,
}

/// A container that was made and is not running. It goes when this is dropped.
struct Container<'a> {
    service: &'a Service,
    id: String,
}

impl Drop for Container<'_> {
    fn drop(&mut self) {
        // A container that stays is removed with the room of the role, so a failure here is harmless.
        let removed = Command::new(&self.service.program).args(["rm", "--force", &self.id]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        if let Ok(mut child) = removed {
            #[expect(clippy::let_underscore_must_use, reason = "a drop cannot give an error")]
            let _ = tool::wait_within(&mut child, "the removal of a container", self.service.call_limit);
        }
    }
}

impl Container<'_> {
    fn path(&self, path: &Path) -> String {
        format!("{}:{}", self.id, path.display())
    }
}

impl Service {
    pub fn find() -> Result<Service> {
        let (program, client) = match (tool::which("podman"), tool::which("docker")) {
            (Some(program), _) => (program, Client::Podman),
            (None, Some(program)) => (program, Client::Docker),
            (None, None) => bail!("there is no container program, podman or docker, on PATH"),
        };
        Ok(Service { program, client, call_limit: CALL_LIMIT, copy_limit: COPY_LIMIT })
    }

    /// The image that has `file`, the saved one first. Images that an earlier miss for the same file went through stay out.
    pub fn holding(&self, file: &Path, saved: Option<&str>, missed: Option<&Miss>) -> Result<Search> {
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
    pub fn copy(&self, image: &str, folder: &Path, target: &Path) -> Result<()> {
        let folder = plain(folder)?;
        let container = self.container(image)?;
        let mut child = Command::new(&self.program)
            .arg("cp")
            .arg(container.path(folder))
            .arg("-")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("cannot run {}", self.program.display()))?;
        let errors = tool::reader(child.stderr.take());
        let stream = child.stdout.take().context("the copy has no output")?;
        let into = target.to_path_buf();
        // The stream ends at the limit, so a folder that is too big fails and never fills the disk.
        let unpacker = std::thread::spawn(move || {
            let mut stream = stream.take(registry::LARGEST);
            let unpacked = registry::unpack_tar(&mut stream, &into, 1, registry::LARGEST_SOURCE);
            // An archive ends at a mark, and its writer can write on behind it, as tar does to fill its
            // last record. A pipe that closes at the mark would end that writer with a signal.
            #[expect(clippy::let_underscore_must_use, reason = "the archive is whole at its end mark, and what follows is only the fill of the writer")]
            let _ = std::io::copy(&mut stream, &mut std::io::sink());
            unpacked
        });
        // After a timeout the thread is not joined: a program that left a helper with the stream would hold the join past the limit.
        let status = tool::wait_within(&mut child, "the copy out of the image", self.copy_limit)?;
        let unpacked = unpacker.join().map_err(|_panic| anyhow::anyhow!("the copy of the folder stopped by a fault"))?;
        unpacked.with_context(|| format!("cannot read the folder {} of the image {image}, or it is larger than {} bytes", folder.display(), registry::LARGEST))?;
        if !status.success() {
            let errors = String::from_utf8_lossy(&errors.join().unwrap_or_default()).trim().to_string();
            bail!("cannot copy the folder {} out of the image {}: {}", folder.display(), shown(image), first_line(&errors));
        }
        Ok(())
    }

    /// The ids of the images, newest first, without a repeat.
    fn images(&self) -> Result<Vec<String>> {
        let sorted: &[&str] = match self.client {
            Client::Podman => &["--sort", "created"],
            // It lists the newest first.
            Client::Docker => &[],
        };
        let listed = tool::run_within(Command::new(&self.program).arg("images").args(["--no-trunc", "--format", "{{.ID}}"]).args(sorted).stdin(Stdio::null()), self.call_limit)?;
        if !listed.status.success() {
            bail!("cannot list the images: {}", first_line(&tool::lines(&listed).join("\n")));
        }
        Ok(ids(&String::from_utf8_lossy(&listed.stdout)))
    }

    /// True if a container of the image has the file.
    fn has(&self, image: &str, file: &Path) -> bool {
        let Ok(container) = self.container(image) else { return false };
        let started = Command::new(&self.program).arg("cp").arg(container.path(file)).arg("-").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        let found = started.map_err(anyhow::Error::from).and_then(|mut child| tool::wait_within(&mut child, "the search in an image", self.call_limit));
        found.is_ok_and(|s| s.success())
    }

    fn container(&self, image: &str) -> Result<Container<'_>> {
        let image = image_id(image)?;
        let made = tool::run_within(Command::new(&self.program).args(["create", "--pull=never", "--network=none", image, NEVER_STARTED]).stdin(Stdio::null()), self.call_limit)?;
        let id = String::from_utf8_lossy(&made.stdout).lines().next().unwrap_or_default().trim().to_string();
        if !made.status.success() || id.is_empty() {
            bail!("cannot make a container of the image {}: {}", shown(image), first_line(&tool::lines(&made).join("\n")));
        }
        Ok(Container { service: self, id })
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

/// The first line of what a program said, without its `Error: ` mark and cut short.
fn first_line(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    line.trim_start_matches("Error: ").chars().take(MOST_REASON).collect()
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
    use crate::testing::Folder;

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
        assert_eq!(first_line("Error: sha256:abc: image not known\nmore"), "sha256:abc: image not known");
        assert_eq!(first_line("\n  \nsecond\n"), "second");
        assert_eq!(first_line(&"x".repeat(500)).len(), MOST_REASON);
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
        let service = Service { program, client: Client::Podman, call_limit: Duration::from_millis(300), copy_limit: Duration::from_millis(300) };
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
        let service = Service { program: folder.program("podman", &cp), client: Client::Podman, call_limit: Duration::from_secs(20), copy_limit: Duration::from_secs(20) };
        for writer in ["plain", "padded", "late"] {
            let target = folder.0.join(writer);
            let copied = service.copy("sha256:b01dface", &Path::new("/a").join(writer), &target);
            assert!(copied.is_ok(), "{writer}: {:#}", copied.unwrap_err());
            assert_eq!(std::fs::read_to_string(target.join("src/lib.rs")).unwrap(), "pub fn f() {}\n", "{writer}");
        }
    }
}
