//! The folders of scratchcrew on the computer of the user, and random names for the files and
//! folders that it makes. This module is the one reader of HOME and of the variables that set a
//! folder. It reads no settings, so each module can use it.

use std::ffi::OsString;
use std::path::PathBuf;

use anyhow::{Context, Result};

/// A folder of scratchcrew: the variable `own`, else the folder `scratchcrew` in the variable `xdg`, else
/// `default` in the home folder. An empty variable counts as unset, as the XDG rules and the shell
/// scripts of scratchcrew take it.
fn folder(own: Option<OsString>, xdg: Option<OsString>, home: impl FnOnce() -> Result<PathBuf>, default: &str) -> Result<PathBuf> {
    let set = |v: Option<OsString>| v.filter(|v| !v.is_empty()).map(PathBuf::from);
    match (set(own), set(xdg)) {
        (Some(dir), _) => Ok(dir),
        (None, Some(dir)) => Ok(dir.join("scratchcrew")),
        (None, None) => Ok(home()?.join(default)),
    }
}

/// Folder for things that `scratchcrew` can make again.
pub fn cache_dir() -> Result<PathBuf> {
    folder(std::env::var_os("SCRATCHCREW_CACHE_DIR"), std::env::var_os("XDG_CACHE_HOME"), home, ".cache/scratchcrew")
}

/// Folder for state that `scratchcrew` cannot make again, such as the key of its certificate authority.
pub fn state_dir() -> Result<PathBuf> {
    folder(std::env::var_os("SCRATCHCREW_STATE_DIR"), std::env::var_os("XDG_STATE_HOME"), home, ".local/state/scratchcrew")
}

/// The home folder of the user, from HOME. This is the one reader of HOME.
pub fn home() -> Result<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from).context("HOME is not set")
}

pub fn config_dir() -> Result<PathBuf> {
    folder(std::env::var_os("SCRATCHCREW_CONFIG_DIR"), std::env::var_os("XDG_CONFIG_HOME"), home, ".config/scratchcrew")
}

/// A random string of lowercase hex digits.
pub fn random_hex(bytes: usize) -> String {
    (0..bytes).map(|_| format!("{:02x}", rand::random::<u8>())).collect()
}

/// A stable number for some bytes (FNV-1a), for a name of a file or a folder that stands for them.
pub fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_folder_variable_counts_as_unset() {
        let home = || Ok(PathBuf::from("/h"));
        let v = |s: &str| Some(OsString::from(s));
        assert_eq!(folder(v("/own"), v("/xdg"), home, ".cache/scratchcrew").unwrap(), PathBuf::from("/own"));
        assert_eq!(folder(None, v("/xdg"), home, ".cache/scratchcrew").unwrap(), PathBuf::from("/xdg/scratchcrew"));
        assert_eq!(folder(v(""), v("/xdg"), home, ".cache/scratchcrew").unwrap(), PathBuf::from("/xdg/scratchcrew"), "an empty own variable");
        assert_eq!(folder(v(""), v(""), home, ".cache/scratchcrew").unwrap(), PathBuf::from("/h/.cache/scratchcrew"), "both empty");
        assert_eq!(folder(None, None, home, ".config/scratchcrew").unwrap(), PathBuf::from("/h/.config/scratchcrew"));
    }
}
