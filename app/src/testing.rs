//! Helpers that the tests of the crate and of `app/tests` share. It owns the rule for a script
//! that a test writes and then runs, the folder of a test, and the port that a test needs closed.

use std::io::Write;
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
    pub fn new(prefix: &str) -> Folder {
        let path = std::env::temp_dir().join(format!("{prefix}-{}", crate::config::random_hex(8)));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_starts_at_once_while_other_threads_fork() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-script-{}", crate::config::random_hex(6)));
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
        std::fs::remove_dir_all(dir).unwrap();
    }
}
