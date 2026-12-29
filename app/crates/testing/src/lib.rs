//! Helpers that the tests of the crate and of `app/tests` share. It owns the rule for a script
//! that a test writes and then runs, the folder of a test, and the servers and the
//! closed port of a test.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

/// Write `text` as an executable script at `path`. A child process writes the file, so this
/// process never holds a handle of it open for writing. Tests run in threads, and a thread that
/// forks copies each open handle into its child until the child starts its program. A script
/// that such a child holds open for writing cannot start ("Text file busy").
pub fn script(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot make {}", dir.display()))?;
    }
    let mut tee = Command::new("tee").arg(path).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().context("cannot run tee")?;
    tee.stdin.take().context("no input of tee")?.write_all(text.as_bytes()).context("cannot write to tee")?;
    let status = tee.wait().context("tee did not end")?;
    if !status.success() {
        bail!("tee could not write {}: {status}", path.display());
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).with_context(|| format!("cannot make {} executable", path.display()))
}

/// A new folder of a test in the temporary folder, which goes away with the value. Its methods
/// panic on an error, as a test does.
pub struct Folder(pub PathBuf);

impl Folder {
    #[expect(clippy::disallowed_methods, reason = "this is the one place that makes the folder of a test, and `Drop` removes it")]
    pub fn new(prefix: &str) -> Folder {
        let path = std::env::temp_dir().join(format!("{prefix}-{}", scratchcrew_base::paths::random_hex(8)));
        std::fs::create_dir_all(&path).expect("a folder of a test");
        Folder(path.canonicalize().expect("a folder of a test"))
    }

    pub fn file(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().expect("a file in the folder")).expect("the folders of a file");
        std::fs::write(&path, text).expect("a file of a test");
        path
    }

    pub fn program(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        script(&path, text).expect("a script of a test");
        path
    }
}

impl std::ops::Deref for Folder {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Folder {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<std::ffi::OsStr> for Folder {
    fn as_ref(&self) -> &std::ffi::OsStr {
        self.0.as_os_str()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        #[expect(clippy::let_underscore_must_use, reason = "a folder that stays behind does not change the result of the test")]
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A port on 127.0.0.1 that is bound but not listening, so each connection is refused while the
/// socket lives. A test that needs a closed port holds it this way. A port that a test frees is
/// not closed: the kernel can give it to the next listener of any other test or program.
pub fn closed_port() -> (tokio::net::TcpSocket, u16) {
    let socket = tokio::net::TcpSocket::new_v4().expect("a socket of a test");
    socket.bind(std::net::SocketAddr::from(([127, 0, 0, 1], 0))).expect("a port of a test");
    let port = socket.local_addr().expect("the address of a bound socket").port();
    (socket, port)
}

/// A server on 127.0.0.1 that lives as long as the test program: its host and port. `answer` gives the
/// status and the body for the path of a request. The body of a redirect is its target.
pub fn http_server(answer: impl Fn(&str) -> (&'static str, Vec<u8>) + Send + 'static) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port of a test");
    let address = listener.local_addr().expect("the address of a bound socket").to_string();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut line = String::new();
            if BufReader::new(&stream).read_line(&mut line).is_err() {
                continue;
            }
            let (status, body) = answer(line.split(' ').nth(1).unwrap_or_default());
            let location = if status.starts_with('3') { format!("Location: {}\r\n", String::from_utf8_lossy(&body)) } else { String::new() };
            let head = format!("HTTP/1.1 {status}\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            if let Err(e) = stream.write_all(&[head.as_bytes(), &body].concat()) {
                eprintln!("the server of a test did not answer: {e}");
            }
        }
    });
    address
}

/// Writes a gem in the form of a gem server to `path`, a tar file with the archive of its files, and
/// gives its SHA-256. The names in a gem have no folder above them.
pub fn gem(path: &Path, entries: &[(&str, &str)]) -> Result<String> {
    let work = Folder::new("scratchcrew-gem");
    for (entry, text) in entries {
        work.file(&format!("files/{entry}"), text);
    }
    work.file("metadata.gz", "");
    std::fs::create_dir_all(path.parent().context("a gem without a folder")?)?;
    let run = |program: &str, arguments: Vec<&std::ffi::OsStr>| -> Result<String> {
        let output = Command::new(program).args(arguments).output().with_context(|| format!("cannot run {program}"))?;
        if !output.status.success() {
            bail!("{program} failed: {}", String::from_utf8_lossy(&output.stderr));
        }
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    };
    let (files, inner) = (work.join("files"), work.join("data.tar.gz"));
    let names = entries.iter().map(|(name, _)| name.as_ref());
    run("tar", ["czf".as_ref(), inner.as_os_str(), "-C".as_ref(), files.as_os_str()].into_iter().chain(names).collect())?;
    run("tar", vec!["cf".as_ref(), path.as_os_str(), "-C".as_ref(), work.0.as_os_str(), "metadata.gz".as_ref(), "data.tar.gz".as_ref()])?;
    let sum = run("sha256sum", vec![path.as_os_str()])?;
    sum.split_whitespace().next().map(String::from).context("no checksum")
}

/// Runs git in `folder` with a fixed author and gives what it printed. A test of a crate above the
/// git wrapper builds its repositories with it.
pub fn git(folder: &Path, arguments: &[&str]) -> Result<String> {
    let output = Command::new("git").arg("-C").arg(folder).args(["-c", "user.name=t", "-c", "user.email=t@example.org"]).args(arguments).output().context("cannot run git")?;
    if !output.status.success() {
        bail!("git {} failed: {}", arguments.join(" "), String::from_utf8_lossy(&output.stderr));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// A repository with one commit and a linked work tree at that commit, in a folder of its own:
/// the folder, the repository, the work tree and the commit. The test keeps the folder as long as it
/// uses the others.
pub fn repo_with_tree(name: &str) -> Result<(Folder, PathBuf, PathBuf, String)> {
    let root = Folder::new(&format!("scratchcrew-test-git-{name}"));
    let (repo, tree) = (root.join("repo"), root.join("tree"));
    std::fs::create_dir_all(&repo)?;
    git(&repo, &["init", "-q"])?;
    std::fs::write(repo.join("a.txt"), "one\ntwo\nthree\n")?;
    std::fs::write(repo.join("b.txt"), "b\n")?;
    git(&repo, &["add", "-A"])?;
    git(&repo, &["commit", "-qm", "start"])?;
    let start = git(&repo, &["rev-parse", "HEAD"])?;
    git(&repo, &["worktree", "add", "-q", "-b", "scratchcrew/tree", &tree.to_string_lossy(), &start])?;
    Ok((root, repo, tree, start))
}

/// Folders that a command left without write permission for the user, as an unpacked file
/// system, a Go module cache or `chmod -R a-w` leave them, each with a file inside.
pub fn leave_read_only_folders(root: &Path) -> Result<()> {
    for (folder, mode) in [("rootfs/usr/sbin", 0o555), ("closed", 0o000), ("a/b", 0o500), ("a", 0o500)] {
        let folder = root.join(folder);
        std::fs::create_dir_all(&folder)?;
        std::fs::write(folder.join("file"), "x")?;
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

/// The answers of a provider, without the lines that are no library: the reason of a failure, and the files that
/// decide a list.
pub fn answers(text: &str) -> Vec<serde_json::Value> {
    let lines = text.lines().map(|line| serde_json::from_str(line).expect("each line is JSON"));
    lines.filter(|line: &serde_json::Value| line["failed"].is_null() && line["reads"].is_null()).collect()
}

/// The answer of a provider whose plain versions are those of its public registry. In a list, only such a
/// library can say that it is public, and a release that somebody edited in the work tree. Any other one with a
/// mark has another source.
pub fn answer_of_registry(text: &str) -> Vec<serde_json::Value> {
    let lines = answers(text);
    for library in lines.iter().filter(|line| line.get("import_skip").is_some() && line["name"] != "" && line["standard"] != true) {
        let version = library["version"].as_str().expect("a library has a version");
        let is_plain = version.contains(|c: char| c.is_ascii_digit()) && !version.contains('#');
        let is_edited = version.contains('#') && library["of_tree"] == true;
        assert!(library["public"] != true || is_plain || is_edited, "{library}");
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_starts_at_once_while_other_threads_fork() {
        let dir = Folder::new("scratchcrew-script");
        // Threads that fork all the time, as other tests do.
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let forks: Vec<_> = (0..4)
            .map(|_| {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                        Command::new("true").status().unwrap();
                    }
                })
            })
            .collect();
        for n in 0..200 {
            let file = dir.join(format!("s{n}"));
            script(&file, "#!/bin/sh\necho \"it's $1\"\n").unwrap();
            let out = Command::new(&file).arg("ok").output().unwrap_or_else(|e| panic!("script {n} cannot start: {e}"));
            assert_eq!(String::from_utf8_lossy(&out.stdout), "it's ok\n");
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        for fork in forks {
            fork.join().unwrap();
        }
    }
}
