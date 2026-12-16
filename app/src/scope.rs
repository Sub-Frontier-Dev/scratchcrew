//! Tokens for workers. A worker gets a token that names its repository, and `scratchcrew serve`
//! gives it the code index of that repository only. The token holds a keyed hash of the
//! name with the main token, so a worker cannot make a token for another repository.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::hmac;

const PREFIX: &str = "repo.";

#[derive(Debug, Clone, PartialEq)]
pub enum Caller {
    /// The holder of the main token, such as the orchestrator.
    Owner,
    /// A worker. The path is the git folder that all work trees of its repository share.
    Repo(PathBuf),
}

fn key(main: &str) -> hmac::Key {
    hmac::Key::new(hmac::HMAC_SHA256, main.as_bytes())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len()).step_by(2).map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok()).collect()
}

pub fn token(main: &str, git_home: &Path) -> String {
    let name = git_home.as_os_str().as_encoded_bytes();
    let tag = hmac::sign(&key(main), name);
    format!("{PREFIX}{}.{}", URL_SAFE_NO_PAD.encode(name), hex(tag.as_ref()))
}

pub fn caller(main: &str, sent: &str) -> Option<Caller> {
    if same(sent.as_bytes(), main.as_bytes()) {
        return Some(Caller::Owner);
    }
    let (name, tag) = sent.strip_prefix(PREFIX)?.split_once('.')?;
    let name = URL_SAFE_NO_PAD.decode(name).ok()?;
    hmac::verify(&key(main), &name, &unhex(tag)?).ok()?;
    Some(Caller::Repo(PathBuf::from(OsString::from_vec(name))))
}

/// Compare without an early exit, so the time does not show how much matched.
pub fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worker_token_names_its_repository() {
        let home = Path::new("/work/demo/.git");
        let sent = token("main", home);
        assert_eq!(caller("main", &sent), Some(Caller::Repo(home.into())));
        assert_eq!(caller("main", "main"), Some(Caller::Owner));
        assert_eq!(caller("other", &sent), None, "another main token");
        assert_eq!(caller("main", "wrong"), None);
        assert_eq!(caller("main", ""), None);
    }

    #[test]
    fn a_changed_name_is_refused() {
        let sent = token("main", Path::new("/work/demo/.git"));
        let tag = sent.rsplit_once('.').unwrap().1;
        let forged = format!("{PREFIX}{}.{tag}", URL_SAFE_NO_PAD.encode("/work/other/.git"));
        assert_eq!(caller("main", &forged), None);
        assert_eq!(caller("main", &format!("{sent}0")), None);
        assert_eq!(caller("main", &sent.replace(PREFIX, "")), None);
    }
}
