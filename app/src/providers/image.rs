//! The files of a container image, read through the container service. A provider of a build tool that
//! runs in an image uses it to find the image that holds a folder and to copy the folder out. It
//! starts no program of an image: a container is made, read and removed, and never started. It
//! pulls no image. It knows no build tool.

use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use super::{registry, tool};

/// The most images that a search looks at, newest first. The image of a build is among the newest.
const MOST_IMAGES: usize = 40;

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
}

/// A container that was made and is not running. It goes when this is dropped.
struct Container<'a> {
    service: &'a Service,
    id: String,
}

impl Drop for Container<'_> {
    fn drop(&mut self) {
        // A container that stays is removed with the room of the role, so a failure here is harmless.
        let _ = Command::new(&self.service.program).args(["rm", "--force", &self.id]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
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
        Ok(Service { program, client })
    }

    /// The image that has `file`, the saved one first. Images that an earlier miss for the same file went through stay out.
    pub fn holding(&self, file: &Path, saved: Option<&str>, missed: Option<&Miss>) -> Result<Search> {
        let file = plain(file)?;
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
        // The stream ends at the limit, so a folder that is too big fails and never fills the disk.
        let unpacked = registry::unpack_tar(stream.take(registry::LARGEST), target, 1, registry::LARGEST_SOURCE);
        let status = child.wait().context("cannot wait for the copy")?;
        unpacked.with_context(|| format!("cannot read the folder {} of the image {image}, or it is larger than {} bytes", folder.display(), registry::LARGEST))?;
        if !status.success() {
            let errors = String::from_utf8_lossy(&errors.join().unwrap_or_default()).trim().to_string();
            bail!("cannot copy the folder {} out of the image {image}: {errors}", folder.display());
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
        let listed = tool::run(Command::new(&self.program).arg("images").args(["--no-trunc", "--format", "{{.ID}}"]).args(sorted).stdin(Stdio::null()))?;
        if !listed.status.success() {
            bail!("cannot list the images: {}", tool::lines(&listed).join(" "));
        }
        Ok(ids(&String::from_utf8_lossy(&listed.stdout)))
    }

    /// True if a container of the image has the file.
    fn has(&self, image: &str, file: &Path) -> bool {
        let Ok(container) = self.container(image) else { return false };
        let found = Command::new(&self.program).arg("cp").arg(container.path(file)).arg("-").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        found.is_ok_and(|s| s.success())
    }

    fn container(&self, image: &str) -> Result<Container<'_>> {
        let made = tool::run(Command::new(&self.program).args(["create", "--pull=never", "--network=none", image, NEVER_STARTED]).stdin(Stdio::null()))?;
        let id = String::from_utf8_lossy(&made.stdout).lines().next().unwrap_or_default().trim().to_string();
        if !made.status.success() || id.is_empty() {
            bail!("cannot make a container of the image {image}: {}", tool::lines(&made).join(" "));
        }
        Ok(Container { service: self, id })
    }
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
}
