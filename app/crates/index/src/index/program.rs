//! The graph program codebase-memory-mcp: where scratchcrew finds it, whether its version can serve the
//! code index, and its install from the releases of its project. This module owns the lowest
//! version and the tested version.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

pub const NAME: &str = "codebase-memory-mcp";
/// The first version with the command `daemon`, which scratchcrew starts with a memory limit.
pub const LOWEST: Version = Version(0, 12, 2);
/// The version that scratchcrew was tested with. `scratchcrew graph install` installs it.
pub const TESTED: &str = "0.13.0";
const RELEASES: &str = "https://github.com/DeusData/codebase-memory-mcp/releases/download";
const VERSION_LIMIT: Duration = Duration::from_secs(20);

/// A version of the graph program. A release candidate counts as its release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

pub fn version_in(text: &str) -> Option<Version> {
    let word = text.split_whitespace().map(|w| w.trim_start_matches('v')).find(|w| w.starts_with(|c: char| c.is_ascii_digit()))?;
    let mut parts = word.split(['-', '+']).next()?.split('.').map(|p| p.parse::<u32>().ok());
    Some(Version(parts.next()??, parts.next()??, parts.next()??))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Ready(Version),
    Missing,
    /// It does not start, or does not name its version.
    Broken(String),
    Old(Version),
}

/// The graph program: SCRATCHCREW_GRAPH_BIN, else the first on PATH, else `~/.local/bin`, where
/// `scratchcrew graph install` puts it.
pub fn locate(home: &Path) -> PathBuf {
    let on_path = std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(NAME)).find(|f| f.is_file()));
    std::env::var_os("SCRATCHCREW_GRAPH_BIN").filter(|v| !v.is_empty()).map(PathBuf::from).or(on_path).unwrap_or_else(|| home.join(".local/bin").join(NAME))
}

pub fn check(tool: &Path) -> Found {
    check_with(tool, &[])
}

fn check_with(tool: &Path, first: &[&std::ffi::OsStr]) -> Found {
    if !tool.is_file() {
        return Found::Missing;
    }
    let mut command = std::process::Command::new(tool);
    command.args(first).arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = match scratchcrew_base::procs::spawn_written(&mut command) {
        Ok(child) => child,
        Err(e) => return Found::Broken(format!("it does not start: {e}")),
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < VERSION_LIMIT => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                #[expect(clippy::let_underscore_must_use, reason = "the program can have ended between the two calls")]
                let _ = child.kill();
                #[expect(clippy::let_underscore_must_use, reason = "the answer is that the program did not end in time, whatever its exit says")]
                let _ = child.wait();
                return Found::Broken(format!("its --version did not end within {} s", VERSION_LIMIT.as_secs()));
            }
        }
    }
    let mut out = String::new();
    // The output of --version is one short line, so it never fills the pipe before the end.
    let _ = child.stdout.take().map(|mut s| s.read_to_string(&mut out));
    match version_in(&out) {
        None => Found::Broken(format!("its --version names no version: {}", out.trim())),
        Some(version) if version < LOWEST => Found::Old(version),
        Some(version) => Found::Ready(version),
    }
}

pub fn problem(tool: &Path, found: &Found) -> Option<String> {
    let why = match found {
        Found::Ready(_) => return None,
        Found::Missing => format!("{} does not exist", tool.display()),
        Found::Broken(why) => format!("{} does not work: {why}", tool.display()),
        Found::Old(version) => format!("{} is version {version}", tool.display()),
    };
    Some(format!(
        "The code index needs the graph program {NAME} {LOWEST} or newer, and {why}. Install it with `scratchcrew graph install`, \
         set SCRATCHCREW_GRAPH_BIN to the program, or set SCRATCHCREW_INDEX=0 to work without the code index."
    ))
}

pub fn asset(os: &str, arch: &str) -> Option<String> {
    let arch = match arch {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        _ => return None,
    };
    match os {
        // The portable build needs no particular C library.
        "linux" => Some(format!("{NAME}-linux-{arch}-portable.tar.gz")),
        "macos" => Some(format!("{NAME}-darwin-{arch}.tar.gz")),
        _ => None,
    }
}

pub fn checksum_of(list: &str, file: &str) -> Option<String> {
    list.lines().find_map(|line| {
        let (sum, name) = line.trim().split_once(char::is_whitespace)?;
        (name.trim().trim_start_matches('*') == file).then(|| sum.to_ascii_lowercase())
    })
}

fn sha256_hex(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// `scratchcrew graph install`: downloads release `version` for this system, checks it against the
/// checksums of the release, and puts the program into `dir`. `work` is an empty folder for the
/// download, which is removed at the end. Gives the lines to print.
pub async fn install(version: &str, dir: &Path, work: &Path, home: &Path) -> Result<String> {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let asset = asset(os, arch).with_context(|| format!("{NAME} has no release for {os} on {arch}. Build it from its source and set SCRATCHCREW_GRAPH_BIN"))?;
    let base = format!("{RELEASES}/v{}", version.trim_start_matches('v'));
    let client = reqwest::Client::builder().user_agent("scratchcrew").build()?;
    let get = |name: &str| {
        let url = format!("{base}/{name}");
        let client = client.clone();
        async move {
            let answer = client.get(&url).send().await.with_context(|| format!("cannot download {url}"))?;
            let answer = answer.error_for_status().with_context(|| format!("cannot download {url}"))?;
            anyhow::Ok(answer.bytes().await.with_context(|| format!("cannot download {url}"))?.to_vec())
        }
    };
    let sums = String::from_utf8_lossy(&get("checksums.txt").await?).into_owned();
    let want = checksum_of(&sums, &asset).with_context(|| format!("the checksums of release {version} name no {asset}"))?;
    let archive = get(&asset).await?;
    let got = sha256_hex(&archive);
    if got != want {
        bail!("the SHA-256 of {asset} is {got}, but the release names {want}. Nothing is installed");
    }
    let result = unpack_and_place(&archive, &asset, dir, work);
    #[expect(clippy::let_underscore_must_use, reason = "a work folder that stays does not change the result of the install")]
    let _ = std::fs::remove_dir_all(work);
    let program = result?;
    let mut out = match check(&program) {
        Found::Ready(found) => format!("Installed {NAME} {found} in {}.\n", program.display()),
        other @ (Found::Missing | Found::Broken(_) | Found::Old(_)) => {
            bail!("{} after the install: {}", program.display(), problem(&program, &other).unwrap_or_default())
        }
    };
    let first = locate(home);
    if first != program {
        out += &format!("scratchcrew finds {} first. Set SCRATCHCREW_GRAPH_BIN={} to use the new one.\n", first.display(), program.display());
    }
    out += &format!("If a daemon of another version runs, it blocks the new one: stop it with `{} daemon stop`, and scratchcrew serve starts the new one.\n", program.display());
    Ok(out)
}

fn unpack_and_place(archive: &[u8], asset: &str, dir: &Path, work: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(work).with_context(|| format!("cannot make {}", work.display()))?;
    let file = work.join(asset);
    std::fs::write(&file, archive).with_context(|| format!("cannot write {}", file.display()))?;
    let unpacked = work.join("unpacked");
    std::fs::create_dir_all(&unpacked)?;
    let status = std::process::Command::new("tar").arg("-xzf").arg(&file).arg("-C").arg(&unpacked).stdin(Stdio::null()).status().context("cannot run tar")?;
    if !status.success() {
        bail!("tar could not unpack {asset}");
    }
    let found = unpacked.join(NAME);
    if !found.is_file() {
        bail!("{asset} holds no file {NAME}");
    }
    std::fs::create_dir_all(dir).with_context(|| format!("cannot make {}", dir.display()))?;
    let target = dir.join(NAME);
    let next = dir.join(format!(".{NAME}.new"));
    std::fs::copy(&found, &next).with_context(|| format!("cannot write {}", next.display()))?;
    std::fs::set_permissions(&next, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    std::fs::rename(&next, &target).with_context(|| format!("cannot replace {}", target.display()))?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(dir: &Path, name: &str, version_line: &str) -> PathBuf {
        let file = dir.join(name);
        scratchcrew_testing::script(&file, &format!("#!/bin/sh\n[ \"$1\" = --version ] && echo '{version_line}'\n")).unwrap();
        file
    }

    #[test]
    fn a_version_is_read_from_the_line_of_the_program() {
        assert_eq!(version_in("codebase-memory-mcp 0.13.0\n"), Some(Version(0, 13, 0)));
        assert_eq!(version_in("codebase-memory-mcp 0.12.2-rc.1"), Some(Version(0, 12, 2)), "a release candidate counts as its release");
        assert_eq!(version_in("v1.2.3+build"), Some(Version(1, 2, 3)));
        for none in ["", "codebase-memory-mcp", "codebase-memory-mcp 0.13", "codebase-memory-mcp x.y.z"] {
            assert_eq!(version_in(none), None, "{none}");
        }
        assert!(Version(0, 12, 1) < LOWEST && Version(0, 12, 2) >= LOWEST && Version(1, 0, 0) > LOWEST);
    }

    #[test]
    fn a_missing_old_or_broken_program_is_an_error_that_names_the_fix() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-graph-{}", scratchcrew_base::paths::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        let cases = [
            (dir.join("none"), "does not exist"),
            (program(&dir, "old", "codebase-memory-mcp 0.12.1"), "is version 0.12.1"),
            (program(&dir, "mute", "nothing here"), "names no version"),
        ];
        for (tool, why) in cases {
            let error = problem(&tool, &check(&tool)).unwrap_or_default();
            assert!(error.contains(why) && error.contains("0.12.2 or newer"), "{error}");
            assert!(error.contains("scratchcrew graph install") && error.contains("SCRATCHCREW_INDEX=0"), "{error}");
        }
        let good = program(&dir, "good", "codebase-memory-mcp 0.13.0");
        assert_eq!(check(&good), Found::Ready(Version(0, 13, 0)));
        assert_eq!(problem(&good, &check(&good)), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_release_archive_fits_the_system_and_its_checksum_comes_from_the_list() {
        assert_eq!(asset("linux", "x86_64").as_deref(), Some("codebase-memory-mcp-linux-amd64-portable.tar.gz"));
        assert_eq!(asset("macos", "aarch64").as_deref(), Some("codebase-memory-mcp-darwin-arm64.tar.gz"));
        assert_eq!(asset("windows", "x86_64"), None);
        assert_eq!(asset("linux", "riscv64"), None);
        let list = "AB12  codebase-memory-mcp-linux-amd64.tar.gz\n1d5f  codebase-memory-mcp-linux-amd64-portable.tar.gz\nffff *codebase-memory-mcp-darwin-arm64.tar.gz\n";
        assert_eq!(checksum_of(list, "codebase-memory-mcp-linux-amd64-portable.tar.gz").as_deref(), Some("1d5f"), "the portable build, not its neighbour");
        assert_eq!(checksum_of(list, "codebase-memory-mcp-darwin-arm64.tar.gz").as_deref(), Some("ffff"));
        assert_eq!(checksum_of(list, "codebase-memory-mcp-linux-amd64.tar.gz").as_deref(), Some("ab12"));
        assert_eq!(checksum_of(list, "other.tar.gz"), None);
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn a_program_that_is_held_open_for_writing_a_short_time_still_starts() {
        // A thread of scratchcrew that forks while scratchcrew writes the program gives its child the handle
        // until the child starts its own program. The test holds the handle itself, as that
        // child would. The program is a copy of /bin/sh, so that no other file is busy.
        let dir = std::env::temp_dir().join(format!("scratchcrew-graph-busy-{}", scratchcrew_base::paths::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("version.sh");
        std::fs::write(&script, "echo 'codebase-memory-mcp 0.13.0'\n").unwrap();
        for hold in [Duration::from_millis(20), Duration::from_millis(100), Duration::from_millis(250)] {
            let tool = dir.join(format!("sh-{}", hold.as_millis()));
            let mut file = std::fs::File::create(&tool).unwrap();
            std::io::Write::write_all(&mut file, &std::fs::read("/bin/sh").unwrap()).unwrap();
            std::fs::set_permissions(&tool, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            let holder = std::thread::spawn(move || {
                std::thread::sleep(hold);
                drop(file);
            });
            // /bin/sh with a script as its first argument runs the script, and --version goes after.
            assert_eq!(check_with(&tool, &[script.as_os_str()]), Found::Ready(Version(0, 13, 0)), "held for {hold:?}");
            holder.join().unwrap();
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_checked_archive_is_unpacked_and_placed_in_one_rename() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-graph-install-{}", scratchcrew_base::paths::random_hex(6)));
        let source = dir.join("source");
        std::fs::create_dir_all(&source).unwrap();
        program(&source, NAME, "codebase-memory-mcp 0.13.0");
        let archive = dir.join("a.tar.gz");
        assert!(std::process::Command::new("tar").arg("-czf").arg(&archive).arg("-C").arg(&source).arg(NAME).status().unwrap().success());
        let bin = dir.join("bin");
        let placed = unpack_and_place(&std::fs::read(&archive).unwrap(), "a.tar.gz", &bin, &dir.join("work")).unwrap();
        assert_eq!(placed, bin.join(NAME));
        assert_eq!(check(&placed), Found::Ready(Version(0, 13, 0)));
        assert!(!bin.join(format!(".{NAME}.new")).exists());
        let empty = dir.join("empty.tar.gz");
        assert!(std::process::Command::new("tar").arg("-czf").arg(&empty).arg("-C").arg(&dir).arg("bin").status().unwrap().success());
        let error = unpack_and_place(&std::fs::read(&empty).unwrap(), "empty.tar.gz", &dir.join("bin2"), &dir.join("work2")).unwrap_err();
        assert!(error.to_string().contains("holds no file"), "{error}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
