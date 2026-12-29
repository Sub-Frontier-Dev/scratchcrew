//! The folder of Conan for one work tree. If the user has one, the new folder takes its settings, its servers and
//! its packages, but no login, and Conan writes nothing into the folder of the user. So a package behind a login is in the list only after the user installed it: the
//! project names the packages, and a worker can change the project.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::conan_store;
use crate::{files, set};

pub(super) const PROFILES: &str = "profiles";
const SETTINGS: &str = "global.conf";
const SERVERS: &str = "remotes.json";
/// What else counts for a package, without the files that can hold a login.
const TAKEN: [&str; 6] = [PROFILES, "settings.yml", "settings_user.yml", "editable_packages.json", "version.txt", EXTENSIONS];
const EXTENSIONS: &str = "extensions";
/// The folder of the packages, unless the setting says something else.
const STORE: &str = "p";
pub(super) const STORE_SETTING: &str = "core.cache:storage_path";
/// Settings with a login, or with a folder of the user into which Conan writes.
const NOT_TAKEN: [&str; 3] = ["client_cert", STORE_SETTING, ":download_cache"];
/// The files with the certificates that the programs of the system trust. Conan brings its own ones.
const CERTIFICATES: [&str; 3] = ["/etc/ssl/certs/ca-certificates.crt", "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem", "/etc/ssl/cert.pem"];

/// `remotes.json`. The fields that count for nothing here stay as they are.
#[derive(Serialize, Deserialize)]
struct Servers {
    remotes: Vec<Server>,
}

#[derive(Serialize, Deserialize)]
struct Server {
    url: String,
    #[serde(flatten)]
    more: serde_json::Map<String, serde_json::Value>,
}

/// `url` without a name and a password.
fn public(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else { return url.to_string() };
    let (host, path) = rest.find('/').map_or((rest, ""), |at| rest.split_at(at));
    format!("{scheme}://{}{path}", host.rsplit_once('@').map_or(host, |(_, host)| host))
}

fn write(path: &Path, text: &str) -> Result<()> {
    std::fs::write(path, text).with_context(|| format!("cannot write {}", path.display()))
}

/// The settings of the user, for a folder at another place. Conan reads the file as a template.
fn settings(text: &str, user: &Path) -> String {
    let user = user.display();
    let kept: String = text.lines().filter(|line| !NOT_TAKEN.iter().any(|name| line.contains(name))).map(|line| format!("{line}\n")).collect();
    format!("{{% set conan_home_folder = \"{user}\" %}}\n{kept}core:non_interactive=True\n")
}

/// True if the user has another folder for the packages.
pub(super) fn has_other_store(user: &Path) -> bool {
    files::text(&user.join(SETTINGS)).is_ok_and(|text| text.contains(STORE_SETTING))
}

/// Makes `own` a folder with what the folder `user` has, without the logins. `store` is the folder of the packages
/// of the user, if it is not the usual one.
pub(super) fn without_logins(user: &Path, own: &Path, store: Option<PathBuf>) -> Result<()> {
    // `auth_remote.py` and `auth_source.py` give Conan a login.
    let wanted = |path: &Path| !files::name(path).starts_with("auth_");
    TAKEN.iter().try_for_each(|name| conan_store::copy(&user.join(name), &own.join(name), &wanted))?;
    conan_store::follow(&store.unwrap_or_else(|| user.join(STORE)), &own.join(STORE), &own.join("packages-of-user"))?;
    let text = |name: &str| if user.join(name).is_file() { files::text(&user.join(name)) } else { Ok(String::new()) };
    write(&own.join(SETTINGS), &settings(&text(SETTINGS)?, user))?;
    let servers = text(SERVERS)?;
    if !servers.is_empty() {
        let mut servers: Servers = serde_json::from_str(&servers).with_context(|| format!("cannot read {}", user.join(SERVERS).display()))?;
        for server in &mut servers.remotes {
            // Without the server, Conan asks the next one for a name that can be private.
            server.url = public(&server.url);
        }
        write(&own.join(SERVERS), &serde_json::to_string(&servers)?)?;
    }
    Ok(())
}

/// Prepares `own` for a user without a folder of Conan.
pub(super) fn alone(own: &Path) -> Result<()> {
    let given = ["SSL_CERT_FILE", "REQUESTS_CA_BUNDLE"].iter().filter_map(|name| set(name)).map(PathBuf::from);
    let certificates = given.chain(CERTIFICATES.iter().map(PathBuf::from)).find(|path| path.is_file());
    let line = certificates.map(|path| format!("core.net.http:cacert_path={}\n", path.display())).unwrap_or_default();
    write(&own.join(SETTINGS), &format!("{line}core:non_interactive=True\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_has_what_the_user_has_but_no_login() {
        let root = scratchcrew_testing::Folder::new("conan-home");
        for name in ["profiles/default", "settings.yml", ".conan.db", "credentials.json", "source_credentials.json", "extensions/hooks/a.py"] {
            root.file(&format!("user/{name}"), "");
        }
        for name in ["auth_remote.py", "auth_source.py", "profile.py"] {
            root.file(&format!("user/extensions/plugins/{name}"), "");
        }
        root.file(
            "user/remotes.json",
            r#"{"remotes": [{"name": "a", "url": "https://me:made-up@a.example/x@y", "verify_ssl": false}, {"name": "b", "url": "https://b.example"}]}"#,
        );
        root.file(
            "user/global.conf",
            "tools.build:jobs=2\ncore.net.http:client_cert=/c.pem\ncore.cache:storage_path=/x\ncore.sources:download_cache=/y\ncore.download:download_cache=/z\n",
        );
        root.file("user/p/cache.sqlite3", "");
        let (user, own) = (root.0.join("user"), root.0.join("own"));
        std::fs::create_dir_all(&own).unwrap();
        for _ in 0..2 {
            without_logins(&user, &own, None).unwrap();
        }
        let names = |folder: &str| files::entries(&own.join(folder), |_| true).iter().map(|path| files::name(path)).collect::<Vec<_>>();
        assert_eq!(names(""), ["extensions", "global.conf", "p", "packages-of-user", "profiles", "remotes.json", "settings.yml"]);
        assert_eq!((names("extensions"), names("extensions/plugins")), (vec!["hooks".to_string(), "plugins".into()], vec!["profile.py".to_string()]));
        let servers = files::text(&own.join("remotes.json")).unwrap();
        assert!(servers.contains("https://a.example/x@y") && servers.contains("verify_ssl") && !servers.contains("made-up"), "{servers}");
        let settings = files::text(&own.join("global.conf")).unwrap();
        assert!(settings.contains("jobs=2") && !["c.pem", "storage_path", "download_cache"].iter().any(|name| settings.contains(name)), "{settings}");
        // Conan rewrites its extensions after an update.
        root.file("own/extensions/hooks/a.py", "changed");
        assert_eq!(files::text(&user.join("extensions/hooks/a.py")).unwrap(), "");
    }
}
