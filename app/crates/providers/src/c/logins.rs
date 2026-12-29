//! The logins of the user, which Conan and vcpkg cannot use when the provider downloads packages with them. The
//! project names the packages, and a worker can change the project. A package behind a login comes from the
//! installation of the user. A build tool of the project, such as CMake, runs with the settings of the user.

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result};
use scratchcrew_base::git::{LOGINS, WITHOUT_LOGINS};

use super::build::add_links;
use crate::files;

/// The file with passwords for servers. An older Git finds it only by the home folder.
const PASSWORDS: &str = ".netrc";
/// The other variables with a login, by the start of their names.
const OF_PACKAGES: [&str; 4] = ["CONAN_LOGIN_", "CONAN_PASSWORD", "VCPKG_BINARY_SOURCES", "X_VCPKG_ASSET_SOURCES"];
/// What a program prints if a server asks for a login, or if the address is one of SSH, which needs a key.
const ASKED: [&str; 6] =
    ["terminal prompts disabled", "Authentication failed", "interactive mode disabled", "returned error: 401", "response code 401", "transport 'ssh' not allowed"];

/// Takes the logins from `command`. `own` is the folder of the provider for the work tree.
pub(super) fn remove(command: &mut Command, own: &Path) -> Result<()> {
    let home = scratchcrew_base::paths::home()?;
    remove_from(command, own, &home)
}

fn remove_from(command: &mut Command, own: &Path, home: &Path) -> Result<()> {
    for (name, _) in std::env::vars_os().filter(|(name, _)| OF_PACKAGES.iter().any(|start| name.to_string_lossy().starts_with(start))) {
        command.env_remove(name);
    }
    for name in LOGINS {
        command.env_remove(name);
    }
    command.envs(WITHOUT_LOGINS).env("GIT_ALLOW_PROTOCOL", "https:http:file:git").env("NETRC", "/dev/null");
    if home.join(PASSWORDS).symlink_metadata().is_ok() {
        // The other files stay in reach, such as the settings and the caches.
        let place = own.join("home");
        std::fs::create_dir_all(&place).with_context(|| format!("cannot make {}", place.display()))?;
        add_links(home, &place, |path| files::name(path) != PASSWORDS)?;
        command.env("HOME", place);
    }
    Ok(())
}

/// The reason `why` of a program that failed. If a server asked for a login, it says so and names `command`,
/// with which the user gets the sources.
pub(super) fn told(why: &str, command: &str) -> String {
    if !ASKED.iter().any(|asked| why.contains(asked)) {
        return why.to_string();
    }
    format!("a server asks for a login, and scratchcrew uses none. Run {command} in the project first. {why}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_gets_no_login_and_keeps_the_rest_of_the_home_folder() {
        let root = scratchcrew_testing::Folder::new("c-logins");
        let set = |command: &Command, name: &str| command.get_envs().find(|(own, _)| *own == name).and_then(|(_, value)| value).map(|value| value.to_string_lossy().into_owned());
        let home = root.0.join("home");
        root.file("home/.cache/a", "");
        let mut command = Command::new("true");
        remove_from(&mut command, &root.0.join("own"), &home).unwrap();
        assert_eq!((set(&command, "HOME"), set(&command, "GIT_CONFIG_GLOBAL")), (None, Some("/dev/null".into())));
        assert!(command.get_envs().any(|(name, value)| name == "SSH_AUTH_SOCK" && value.is_none()));
        root.file("home/.netrc", "");
        for _ in 0..2 {
            remove_from(&mut command, &root.0.join("own"), &home).unwrap();
        }
        let own = root.0.join("own/home");
        assert_eq!(set(&command, "HOME"), Some(own.display().to_string()));
        assert!(own.join(".cache/a").is_file() && !own.join(".netrc").exists());
    }

    #[test]
    fn only_a_server_that_asks_for_a_login_gives_that_reason() {
        for why in
            ["fatal: could not read Username for 'https://a.example': terminal prompts disabled", "The requested URL returned error: 401", "fatal: transport 'ssh' not allowed"]
        {
            assert!(told(why, "conan install").contains("Run conan install in the project first") && told(why, "conan install").ends_with(why));
        }
        assert_eq!(told("no such file", "conan install"), "no such file");
    }
}
