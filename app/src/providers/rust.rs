//! Rust: the standard library of the toolchain that the project names, and the crates of
//! `Cargo.lock`. `list` only reads files, and asks the installed compiler for its version.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use toml::{Table, Value};

use super::registry::{self, Checksum};
use super::{Place, Provider, at_version, files, is_word, origin, set, strings, tool};
use crate::index::provider::{Library, Origin};

pub struct Rust;

const SKIP: [&str; 3] = ["target", "node_modules", "vendor"];
const INCLUDE: [&str; 3] = [".rs", ".md", "Cargo.toml"];

fn safe(text: &str) -> bool {
    is_word(text, "", "._+-")
}

/// The numbers of a version without its pre-release.
fn numbers(version: &str) -> Vec<u64> {
    super::numbers(version.split(['-', '+']).next().unwrap_or_default())
}

fn cargo_home() -> Result<PathBuf> {
    Ok(set("CARGO_HOME").map(PathBuf::from).unwrap_or(crate::config::home()?.join(".cargo")))
}

/// A library with the import line of a crate: the crate name with "_" for "-", then the module
/// path below "src".
fn library(name: &str, version: &str) -> Library {
    Library {
        ecosystem: "rust".into(),
        name: name.into(),
        version: version.into(),
        include: strings(&INCLUDE),
        import: Some(format!("use {}::{{module::}}::{{name}};", name.replace('-', "_"))),
        import_skip: 1,
        ..Default::default()
    }
}

/// One package of a lock file that comes from a registry or from git.
#[derive(Clone)]
struct Package {
    name: String,
    version: String,
    source: String,
    uses: Vec<String>,
}

/// The packages of the lock files. Packages without a source are part of the repository, or a path
/// on this computer.
fn locked(tree: &Path) -> Result<Vec<Package>> {
    let mut found = Vec::new();
    for lock in files::find(tree, &SKIP, files::DEPTH, &|n| n == "Cargo.lock")? {
        for package in files::toml(&lock).get("package").and_then(Value::as_array).into_iter().flatten() {
            let field = |name: &str| package.get(name).and_then(Value::as_str).unwrap_or_default().to_string();
            let uses = package.get("dependencies").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
            let package = Package { name: field("name"), version: field("version"), source: field("source"), uses };
            if !package.source.is_empty() && safe(&package.name) && safe(&package.version) {
                found.push(package);
            }
        }
    }
    Ok(found)
}

/// The crates that the manifests name, and the crates of the repository itself.
fn named(manifests: &[PathBuf]) -> (BTreeSet<String>, BTreeSet<String>) {
    let (mut named, mut own) = (BTreeSet::new(), BTreeSet::new());
    for manifest in manifests {
        let table = files::toml(manifest);
        own.extend(table.get("package").and_then(|p| p.get("name")).and_then(Value::as_str).map(String::from));
        let targets = table.get("target").and_then(Value::as_table).into_iter().flat_map(Table::values).filter_map(Value::as_table);
        for holder in [Some(&table), table.get("workspace").and_then(Value::as_table)].into_iter().flatten().chain(targets) {
            for kind in ["dependencies", "dev-dependencies", "build-dependencies"] {
                for (key, value) in holder.get(kind).and_then(Value::as_table).into_iter().flatten() {
                    named.insert(value.get("package").and_then(Value::as_str).unwrap_or(key).to_string());
                }
            }
        }
    }
    (named, own)
}

fn manifests(tree: &Path) -> Result<Vec<PathBuf>> {
    files::find(tree, &SKIP, files::DEPTH, &|n| n == "Cargo.toml")
}

/// The folder of a git dependency in the checkouts of Cargo.
fn git_source(cargo_home: &Path, commit: &str, name: &str) -> Result<Option<PathBuf>> {
    if commit.is_empty() || !commit.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Ok(None);
    }
    for checkout in files::entries(&cargo_home.join("git/checkouts"), |_| true).iter().map(|c| c.join(commit)).filter(|c| c.is_dir()) {
        for manifest in manifests(&checkout)? {
            if files::toml(&manifest).get("package").and_then(|p| p.get("name")).and_then(Value::as_str) == Some(name) {
                return Ok(manifest.parent().map(Path::to_path_buf));
            }
        }
    }
    Ok(None)
}

/// The folder or the archive of a crate version that Cargo downloaded.
fn downloaded(cargo_home: &Path, kind: &str, name: &str) -> Option<PathBuf> {
    files::entries(&cargo_home.join("registry").join(kind), |_| true).iter().map(|r| r.join(name)).find(|p| p.exists())
}

fn library_of(package: &Package, direct: bool, near: Option<&str>) -> Result<Library> {
    let (cargo_home, mut version) = (cargo_home()?, package.version.clone());
    let source = if package.source.starts_with("git+") {
        let commit: String = package.source.rsplit('#').next().unwrap_or_default().chars().take(7).collect();
        version = format!("{version}-git-{commit}");
        git_source(&cargo_home, &commit, &package.name)?
    } else {
        downloaded(&cargo_home, "src", &format!("{}-{version}", package.name))
    };
    let (missing, download) = match source {
        None => (Some("not downloaded".to_string()), Some("run: cargo fetch".to_string())),
        Some(_) => (None, None),
    };
    Ok(Library { direct, source, missing, download, near: near.map(String::from), ..library(&package.name, &version) })
}

/// The toolchain that the project asks for. Only a plain name counts: a "path" entry could name
/// any program.
fn pinned_channel(tree: &Path) -> Result<Option<String>> {
    for name in ["rust-toolchain.toml", "rust-toolchain"] {
        let path = tree.join(name);
        if !path.is_file() {
            continue;
        }
        let table = files::toml(&path);
        let mut channel = table.get("toolchain").and_then(|t| t.get("channel")).and_then(Value::as_str).map(String::from);
        if channel.is_none() && name == "rust-toolchain" {
            channel = Some(files::text(&path)?.trim().to_string());
        }
        if let Some(channel) = channel.filter(|c| safe(c)) {
            return Ok(Some(channel));
        }
    }
    Ok(None)
}

/// True if a folder of the toolchains belongs to the channel: `1.9.0-x86_64-unknown-linux-gnu` does
/// for `1.9.0`, and `1.90.0-…` does not.
fn is_toolchain(folder: &str, channel: &str) -> bool {
    match folder.strip_prefix(channel) {
        Some("") => true,
        Some(host) => ["x86_64", "aarch64", "i686", "armv7", "riscv64gc"]
            .iter()
            .any(|cpu| host.strip_prefix('-').and_then(|h| h.strip_prefix(cpu)).is_some_and(|rest| rest.len() > 1 && rest.starts_with('-'))),
        None => false,
    }
}

fn standard_library(tree: &Path) -> Result<Library> {
    let missing = |version: &str, why: String| Library { version: version.into(), missing: Some(why), include: Vec::new(), ..standard() };
    let channel = pinned_channel(tree)?;
    let root = match &channel {
        Some(channel) => {
            let store = set("RUSTUP_HOME").map(PathBuf::from).unwrap_or(crate::config::home()?.join(".rustup")).join("toolchains");
            match files::entries(&store, |n| is_toolchain(n, channel)).into_iter().next() {
                Some(root) => root,
                None => {
                    let download = Some(format!("run: rustup toolchain install {channel} --component rust-src"));
                    return Ok(Library { download, ..missing(channel, format!("the project asks for Rust {channel}")) });
                }
            }
        }
        None => match tool::ask(Path::new("rustc"), &["--print", "sysroot"], &[]) {
            found if found.is_empty() => return Ok(missing("unknown", "no Rust toolchain found".into())),
            found => PathBuf::from(found),
        },
    };
    let told = tool::ask(&root.join("bin/rustc"), &["--version"], &[]);
    let version = told.split_whitespace().nth(1).map(String::from).or(channel.clone()).unwrap_or("unknown".into());
    let source = root.join("lib/rustlib/src/rust/library");
    if !source.is_dir() {
        let wanted = channel.map(|c| format!(" --toolchain {c}")).unwrap_or_default();
        let download = Some(format!("run: rustup component add rust-src{wanted}"));
        return Ok(Library { download, ..missing(&version, "the sources of the standard library are not installed".into()) });
    }
    Ok(Library { version, source: Some(source), ..standard() })
}

fn standard() -> Library {
    Library { ecosystem: "rust".into(), name: "std".into(), standard: true, direct: true, include: strings(&INCLUDE), ..Default::default() }
}

/// One line of the index of a registry.
#[derive(Deserialize)]
struct Release {
    name: String,
    vers: String,
    #[serde(default)]
    cksum: String,
    #[serde(default)]
    yanked: bool,
}

#[derive(Deserialize)]
struct IndexConfig {
    dl: String,
}

/// The folders of a crate in the index of a registry.
fn prefix(name: &str) -> String {
    let part = |from: usize, to: usize| name.get(from..to).unwrap_or_default();
    match name.len() {
        1 => "1".into(),
        2 => "2".into(),
        3 => format!("3/{}", part(0, 1)),
        _ => format!("{}/{}", part(0, 2), part(2, 4)),
    }
}

/// The release to take: the wanted one, else the newest that is stable and not yanked.
fn chosen(releases: Vec<Release>, version: Option<&str>) -> Option<Release> {
    match version {
        Some(version) => releases.into_iter().find(|r| r.vers == version),
        None => {
            let (stable, other): (Vec<_>, Vec<_>) = releases.into_iter().filter(|r| !r.yanked).partition(|r| !r.vers.contains('-'));
            let newest = |list: Vec<Release>| list.into_iter().max_by_key(|r| numbers(&r.vers));
            newest(stable).or_else(|| newest(other))
        }
    }
}

/// The index of crates.io, the folders of a crate in it, and the address of its releases.
fn places(name: &str) -> (String, String, String) {
    let index = set("SCRATCHCREW_CRATES_INDEX").unwrap_or("https://index.crates.io".into()).trim_end_matches('/').to_string();
    let lower = name.to_lowercase();
    let prefix = prefix(&lower);
    let address = format!("{index}/{prefix}/{lower}");
    (index, prefix, address)
}

fn from_registry(name: &str, version: Option<&str>, cache: &Path) -> Result<Library> {
    let (index, prefix, address) = places(name);
    let Some(lines) = registry::get(&address)? else { bail!("crates.io has no crate {name}: {address}") };
    let releases = String::from_utf8_lossy(&lines)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<Release>(l).with_context(|| format!("{address} has a line that is no release")))
        .collect::<Result<Vec<_>>>()?;
    let usable = releases.into_iter().filter(|r| safe(&r.name) && safe(&r.vers)).collect();
    let release = chosen(usable, version).with_context(|| match version {
        Some(version) => format!("crates.io has no version {version} of {name}"),
        None => format!("crates.io has no usable version of {name}"),
    })?;
    let IndexConfig { dl } = registry::json(&format!("{index}/config.json"))?.with_context(|| format!("{index} has no config.json"))?;
    let template = if dl.contains('{') { dl } else { format!("{dl}/{{crate}}/{{version}}/download") };
    let url = [("{crate}", release.name.as_str()), ("{version}", &release.vers), ("{prefix}", &prefix), ("{lowerprefix}", &prefix), ("{sha256-checksum}", &release.cksum)]
        .iter()
        .fold(template, |url, (mark, value)| url.replace(mark, value));
    let folder = cache.join(format!("{}-{}", release.name, release.vers));
    let archive = cache.join(format!("{}-{}.crate", release.name, release.vers));
    let checksum = (!release.cksum.is_empty()).then(|| Checksum::Sha256(release.cksum.clone()));
    if !registry::download(&url, &archive, checksum.as_ref())? {
        bail!("crates.io has no archive of {name} {}: {url}", release.vers);
    }
    Ok(Library { source: Some(registry::unpack(&archive, &folder, 1, registry::LARGEST_SOURCE)?), ..library(&release.name, &release.vers) })
}

impl Provider for Rust {
    fn name(&self) -> &'static str {
        "rust"
    }

    fn build_files(&self) -> &'static [&'static str] {
        &["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "rust-toolchain"]
    }

    fn caches(&self) -> Result<Vec<PathBuf>> {
        let home = cargo_home()?;
        Ok(vec![home.join("registry"), home.join("git")])
    }

    fn list(&self, at: &Place) -> Result<Vec<Library>> {
        let manifests = manifests(&at.tree)?;
        if manifests.is_empty() {
            return Ok(Vec::new());
        }
        let (named, own) = named(&manifests);
        let mut found = vec![standard_library(&at.tree)?];
        for package in locked(&at.tree)?.iter().filter(|p| !own.contains(&p.name)) {
            found.push(library_of(package, named.contains(&package.name), None)?);
        }
        Ok(found)
    }

    /// The crates that the direct crates use: one level, from the lock files.
    fn related(&self, at: &Place) -> Result<Vec<Library>> {
        let (named, own) = named(&manifests(&at.tree)?);
        let packages = locked(&at.tree)?;
        let mut told: BTreeSet<&str> = named.iter().chain(&own).map(String::as_str).collect();
        let mut found = Vec::new();
        for package in packages.iter().filter(|p| named.contains(&p.name)) {
            for used in &package.uses {
                let (name, version) = used.split_once(' ').unwrap_or((used, ""));
                let version = version.split(' ').next().unwrap_or_default();
                if let Some(used) = packages.iter().find(|p| p.name == name && (version.is_empty() || p.version == version))
                    && told.insert(&used.name)
                {
                    found.push(library_of(used, false, Some(&package.name))?);
                }
            }
        }
        Ok(found)
    }

    fn origin(&self, _at: &Place, library: &Library) -> Result<Origin> {
        let table = library.source.as_ref().map(|s| files::toml(&s.join("Cargo.toml"))).unwrap_or_default();
        let field = |name: &str| table.get("package").and_then(|p| p.get(name)).and_then(Value::as_str);
        Ok(origin::of(field("repository"), [field("documentation"), field("homepage")]))
    }

    fn is_public(&self, ecosystem: &str, name: &str, _version: &str) -> Result<bool> {
        Ok(ecosystem == "rust" && safe(name) && registry::get(&places(name).2)?.is_some())
    }

    /// From the folders of Cargo, else from crates.io. The name is `name` or `name@version`.
    fn resolve(&self, at: &Place, name: &str, version: Option<&str>) -> Result<Option<Library>> {
        let (name, pinned) = at_version(name);
        if !safe(name) || version.or(pinned).is_some_and(|v| !safe(v)) {
            return Ok(None);
        }
        let version = match version.or(pinned) {
            Some(version) => Some(version.to_string()),
            None => locked(&at.tree)?.into_iter().filter(|p| p.name == name && p.source.starts_with("registry+")).map(|p| p.version).max_by_key(|v| numbers(v)),
        };
        let (cargo_home, cache) = (cargo_home()?, at.cache.join("crates"));
        if let Some(version) = &version {
            let folder = format!("{name}-{version}");
            let source = match downloaded(&cargo_home, "src", &folder) {
                Some(source) => Some(source),
                None => downloaded(&cargo_home, "cache", &format!("{folder}.crate"))
                    .map(|archive| registry::unpack(&archive, &cache.join(&folder), 1, registry::LARGEST_SOURCE))
                    .transpose()?,
            };
            if source.is_some() {
                return Ok(Some(Library { source, ..library(name, version) }));
            }
        }
        from_registry(name, version.as_deref(), &cache).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_channel_fits_only_its_own_toolchain() {
        for (folder, fits) in [("1.9.0", true), ("1.9.0-x86_64-unknown-linux-gnu", true), ("1.90.0-x86_64-unknown-linux-gnu", false), ("1.9.0-beta", false)] {
            assert_eq!(is_toolchain(folder, "1.9.0"), fits, "{folder}");
        }
    }

    #[test]
    fn a_crate_lies_in_the_folder_of_its_first_letters() {
        assert_eq!([prefix("a"), prefix("ab"), prefix("abc"), prefix("serde")], ["1", "2", "3/a", "se/rd"]);
    }

    #[test]
    fn the_newest_stable_release_wins() {
        let release = |vers: &str, yanked| Release { name: "x".into(), vers: vers.into(), cksum: String::new(), yanked };
        let all = || vec![release("1.9.0", false), release("1.10.0", false), release("2.0.0-rc.1", false), release("1.11.0", true)];
        assert_eq!(chosen(all(), None).unwrap().vers, "1.10.0");
        assert_eq!(chosen(all(), Some("1.11.0")).unwrap().vers, "1.11.0");
        assert_eq!(chosen(vec![release("0.1.0-a", false)], None).unwrap().vers, "0.1.0-a");
        assert!(chosen(all(), Some("3.0.0")).is_none());
    }
}
