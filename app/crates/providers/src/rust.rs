//! Rust: the standard library of the toolchain that the project names, and the crates of
//! `Cargo.lock`. `list` reads files and asks the installed compiler for its version. In a build it
//! also asks `cargo metadata` through the build command of the project where each crate lies, and
//! keeps the answer. A crate that lies in the image of a build, and not on this computer, is read
//! from that image (`build_image.rs`).

mod passed_on;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use toml::{Table, Value};

use super::asked::{Form, Refused};
use super::downloads::{Cache, Shelf};
use super::exact::{Exact, is_digest, is_in_index, is_meant, may_ask_registry};
use super::registry::{self, Address, Checksum};
use super::version_managers::{self, Choice};
use super::{Owners, Place, Provider, build_image, files, is_word, origin, set, strings, tool};
use scratchcrew_index::index::provider::{Library, Origin};
use scratchcrew_index::index::{read_json, write_json};

pub(crate) struct Rust;

/// The names of Rust in the files of version managers.
const NAMES: &[&str] = &["rust"];

const SKIP: [&str; 4] = ["target", "node_modules", "vendor", files::DEPS_OF_CMAKE];
const INCLUDE: [&str; 3] = [".rs", ".md", "Cargo.toml"];

fn safe(text: &str) -> bool {
    is_word(text, "", "._+-")
}

/// The numbers of a version without its pre-release.
fn numbers(version: &str) -> Vec<u64> {
    super::numbers(version.split(['-', '+']).next().unwrap_or_default())
}

fn cargo_home() -> Result<PathBuf> {
    Ok(set("CARGO_HOME").map(PathBuf::from).unwrap_or(scratchcrew_base::paths::home()?.join(".cargo")))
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

/// The addresses of crates.io in a lock file.
const CRATES_IO: [&str; 2] = ["registry+https://github.com/rust-lang/crates.io-index", "sparse+https://index.crates.io/"];
/// The start of the name of the folder that Cargo has for crates.io. Older versions name it after the host
/// `github.com`, where the index of another registry can lie too.
const CRATES_IO_FOLDER: &str = "index.crates.io-";

/// One package of a lock file that comes from a registry or from git.
#[derive(Clone)]
struct Package {
    name: String,
    version: String,
    source: String,
    checksum: String,
    uses: Vec<String>,
}

impl Package {
    fn is_release(&self) -> bool {
        CRATES_IO.contains(&self.source.as_str())
    }

    /// Cargo names crates.io in the lock file also if the settings of the user replace it by another registry.
    fn is_public(&self) -> bool {
        let lower = self.name.to_lowercase();
        let indexes = cargo_home().map(|home| files::entries(&home.join("registry/index"), |name| name.starts_with(CRATES_IO_FOLDER))).unwrap_or_default();
        indexes.iter().any(|index| is_in_index(&index.join(".cache").join(prefix(&lower)).join(&lower), &self.checksum))
    }

    /// The commit of a package from git.
    fn commit(&self) -> Option<&str> {
        self.source.strip_prefix("git+")?.rsplit_once('#').map(|(_, commit)| commit)
    }

    fn exact(&self, tree: &Path) -> Exact {
        if self.is_release() {
            return Exact { public: self.is_public(), ..Exact::release(&self.version) };
        }
        self.by_content(tree)
    }

    /// The version with a mark of the content that the lock file names.
    fn by_content(&self, tree: &Path) -> Exact {
        let content = self.commit().unwrap_or(&self.checksum);
        Exact::marked(&self.version, Some(content).filter(|content| is_digest(content)), &self.source, tree)
    }

    /// The folder of its sources that Cargo made on this computer.
    fn folder(&self, cargo_home: &Path) -> Result<Option<PathBuf>> {
        let name = format!("{}-{}", self.name, self.version);
        if self.source.starts_with("git+") {
            let commit: String = self.commit().unwrap_or_default().chars().take(7).collect();
            return git_source(cargo_home, &commit, &self.name);
        }
        Ok(self.registry(cargo_home).map(|registry| cargo_home.join("registry/src").join(registry).join(&name)).filter(|source| source.is_dir()))
    }

    /// The name of the folder that Cargo has for the registry of this crate, if it downloaded the crate.
    fn registry(&self, cargo_home: &Path) -> Option<String> {
        registry_of(cargo_home, &format!("{}-{}", self.name, self.version), &self.checksum, self.is_release())
    }
}

/// The packages of the lock files. Packages without a source are part of the repository, or a path
/// on this computer.
fn locked(tree: &Path) -> Result<Vec<Package>> {
    let locks = files::of_project(tree, &SKIP, files::DEPTH, &|n| n == "Cargo.lock")?;
    Ok(locks.iter().flat_map(|lock| in_lock(lock)).filter(|package| !package.source.is_empty()).collect())
}

fn in_lock(lock: &Path) -> Vec<Package> {
    let read = |package: &Value| {
        let field = |name: &str| package.get(name).and_then(Value::as_str).unwrap_or_default().to_string();
        let uses = package.get("dependencies").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
        Package { name: field("name"), version: field("version"), source: field("source"), checksum: field("checksum"), uses }
    };
    files::toml(lock).get("package").and_then(Value::as_array).into_iter().flatten().map(read).filter(|package| safe(&package.name) && safe(&package.version)).collect()
}

/// The versions of the lock files that no longer fit their manifests. Cargo itself brings a lock file up to date with the
/// next command, but the list has the versions that are in it now.
fn refused(tree: &Path) -> Result<Refused> {
    let (mut refused, manifests) = (Refused::default(), manifests(tree)?);
    for lock in files::of_project(tree, &SKIP, files::DEPTH, &|n| n == "Cargo.lock")? {
        let packages = in_lock(&lock);
        let (own, others): (Vec<&Package>, Vec<&Package>) = packages.iter().partition(|package| package.source.is_empty());
        let shared =
            files::toml(&lock.with_file_name("Cargo.toml")).remove("workspace").and_then(|workspace| workspace.get("dependencies")?.as_table().cloned()).unwrap_or_default();
        for table in manifests.iter().map(|manifest| files::toml(manifest)) {
            let name = table.get("package").and_then(|package| package.get("name")?.as_str());
            if !own.iter().any(|package| Some(package.name.as_str()) == name) {
                continue;
            }
            for (key, value) in dependencies(&table) {
                let value = if value.get("workspace").is_some() { shared.get(key).unwrap_or(value) } else { value };
                let (name, range) = (package_of(key, value), value.as_str().or_else(|| value.get("version")?.as_str()));
                let versions: Vec<&str> = others.iter().filter(|package| package.name == name).map(|package| package.version.as_str()).collect();
                refused.compare_all(Form::Cargo, name, &versions, range.map(Some));
            }
        }
    }
    Ok(refused)
}

/// The crates that the manifests name, and the crates of the repository itself.
fn named(manifests: &[PathBuf]) -> (BTreeSet<String>, BTreeSet<String>) {
    let own = manifests.iter().filter_map(|manifest| files::toml(manifest).get("package")?.get("name")?.as_str().map(String::from)).collect();
    let mut named = BTreeSet::new();
    each_dependency(manifests, &mut |name, _| {
        named.insert(name.to_string());
    });
    (named, own)
}

/// Calls `take` with the name and the value of each dependency of the manifests.
fn each_dependency(manifests: &[PathBuf], take: &mut dyn FnMut(&str, &Value)) {
    for table in manifests.iter().map(|manifest| files::toml(manifest)) {
        let shared = table.get("workspace").and_then(Value::as_table).into_iter().flat_map(tables_of);
        dependencies(&table).chain(shared).for_each(|(key, value)| take(package_of(key, value), value));
    }
}

/// The dependencies that a crate itself names, by their key.
fn dependencies(manifest: &Table) -> impl Iterator<Item = (&String, &Value)> {
    let targets = manifest.get("target").and_then(Value::as_table).into_iter().flat_map(Table::values).filter_map(Value::as_table);
    [manifest].into_iter().chain(targets).flat_map(tables_of)
}

fn tables_of(holder: &Table) -> impl Iterator<Item = (&String, &Value)> {
    ["dependencies", "dev-dependencies", "build-dependencies"].into_iter().filter_map(|kind| holder.get(kind)?.as_table()).flatten()
}

/// The name of the crate behind the key of a dependency.
fn package_of<'a>(key: &'a str, value: &'a Value) -> &'a str {
    value.get("package").and_then(Value::as_str).unwrap_or(key)
}

fn manifests(tree: &Path) -> Result<Vec<PathBuf>> {
    files::of_project(tree, &SKIP, files::DEPTH, &|n| n == "Cargo.toml")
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

/// The name of the folder that Cargo has for the registry of a crate that it downloaded, whose name and
/// version are `name`. Two registries can lie on one host, and a mirror can replace crates.io, so the name
/// of the folder says only for crates.io itself what it holds. Any other one counts if its archive of the
/// crate has the `checksum` of the lock file.
fn registry_of(cargo_home: &Path, name: &str, checksum: &str, is_release: bool) -> Option<String> {
    let registry = cargo_home.join("registry");
    let archive = |folder: &String| registry.join("cache").join(folder).join(format!("{name}.crate"));
    let folders: BTreeSet<String> = ["src", "cache"].iter().flat_map(|kind| files::entries(&registry.join(kind), |_| true)).map(|folder| files::name(&folder)).collect();
    let of_crates_io =
        |folder: &&String| is_release && folder.starts_with(CRATES_IO_FOLDER) && (registry.join("src").join(folder).join(name).is_dir() || archive(folder).is_file());
    let has_checksum = |folder: &&String| std::fs::read(archive(folder)).is_ok_and(|archive| Checksum::Sha256(checksum.into()).fits(&archive));
    folders.iter().find(of_crates_io).or_else(|| folders.iter().find(has_checksum)).cloned()
}

fn library_of(tree: &Path, package: &Package, direct: bool, near: Option<&str>, seen: &Seen) -> Result<Library> {
    let Exact { version, of_tree, public } = package.exact(tree);
    let source = package.folder(&cargo_home()?)?;
    let mut library = Library { direct, source, of_tree, public, near: near.map(String::from), ..library(&package.name, &version) };
    if library.source.is_none() {
        seen.reach(package, &mut library)?;
    }
    let uses: Vec<&str> = package.uses.iter().filter_map(|used| used.split(' ').next()).collect();
    library.passes_on = library.source.as_ref().and_then(|source| passed_on::of(source, &uses));
    let is_of_crates_io = |source: &PathBuf| source.parent().is_some_and(|registry| files::name(registry).starts_with(CRATES_IO_FOLDER));
    if package.is_release() && !public && library.source.as_ref().is_some_and(|source| !is_of_crates_io(source)) {
        // The lock file names crates.io, but a mirror gave the crate, which can have another content there.
        let Exact { version, of_tree, .. } = package.by_content(tree);
        return Ok(Library { version, of_tree, ..library });
    }
    Ok(library)
}

/// Where the build tool says that a crate lies.
#[derive(Serialize, Deserialize)]
struct Placed {
    name: String,
    version: String,
    /// As in the lock file. Empty in an answer that an older scratchcrew saved, which fits no crate.
    #[serde(default)]
    source: String,
    folder: PathBuf,
}

/// What the last build learned about the folders of the crates. The folders are those of the build
/// tool, so they can lie in the image that the build runs in.
#[derive(Serialize, Deserialize, Default)]
struct Seen {
    folders: Vec<Placed>,
    #[serde(flatten)]
    image: build_image::Found,
}

/// What the key of a crate in an image names besides its folder, for the check of the copy.
#[derive(Serialize, Deserialize)]
struct Crate {
    name: String,
    version: String,
}

impl Seen {
    fn file(at: &Place) -> PathBuf {
        at.state.join("cargo-folders.json")
    }

    /// A file that cannot be read counts as no answer, and the next build writes it again.
    fn saved(at: &Place) -> Seen {
        read_json(&Seen::file(at)).unwrap_or_default()
    }

    /// The answer of the build tool, saved for the calls that run without a build. Without an answer,
    /// the saved one stays.
    fn of(at: &Place) -> Result<Seen> {
        let Some(build) = &at.build_in else { return Ok(Seen::saved(at)) };
        let saved = Seen::saved(at);
        let mut folders: Vec<Placed> = Vec::new();
        let mut answered = false;
        for lock in files::of_project(build, &SKIP, files::DEPTH, &|n| n == "Cargo.lock")? {
            match ask_cargo(lock.parent().unwrap_or(build)) {
                Ok(found) => {
                    answered = true;
                    folders.extend(found);
                }
                Err(e) => eprintln!("{e:#}"),
            }
        }
        if !answered {
            return Ok(saved);
        }
        folders.sort_by(|a, b| (&a.name, &a.version, &a.source).cmp(&(&b.name, &b.version, &b.source)));
        folders.dedup_by(|a, b| (&a.name, &a.version, &a.source) == (&b.name, &b.version, &b.source));
        let outside = folders.iter().find(|p| !p.folder.is_dir()).map(|p| p.folder.join("Cargo.toml"));
        let image = build_image::Found::search(outside.as_deref(), &saved.image, "no image of the container service has the folder of this crate");
        let seen = Seen { folders, image };
        write_json(&Seen::file(at), &seen)?;
        Ok(seen)
    }

    /// Where the sources of a crate lie that Cargo has not downloaded on this computer: in the image of
    /// the build, which `fetch` reads, or nowhere that scratchcrew can read.
    fn reach(&self, package: &Package, library: &mut Library) -> Result<()> {
        let outside = self.folders.iter().find(|p| p.name == package.name && p.version == package.version && p.source == package.source && !p.folder.is_dir());
        match outside {
            Some(placed) => self.image.reach(&placed.folder, None, Crate { name: package.name.clone(), version: package.version.clone() }, library)?,
            None => {
                library.missing = Some("not downloaded".into());
                library.download = Some("run: cargo fetch".into());
            }
        }
        Ok(())
    }
}

/// Fails unless the copy of a folder of an image holds the crate that the key names.
fn same_crate(key: &build_image::Key<Crate>, target: &Path) -> Result<()> {
    let Crate { name, version } = &key.more;
    let manifest = files::toml(&target.join("Cargo.toml"));
    let field = |field: &str| manifest.get("package").and_then(|p| p.get(field)).and_then(Value::as_str);
    // A version that a workspace sets is no text, so only a text can differ.
    if field("name") != Some(name.as_str()) || field("version").is_some_and(|v| v != version) {
        bail!("the folder {} of the image {} is not the crate {name} {version}", key.folder.display(), key.image);
    }
    Ok(())
}

/// One package of the answer of `cargo metadata`.
#[derive(Deserialize)]
struct Reported {
    name: String,
    version: String,
    source: Option<String>,
    manifest_path: PathBuf,
}

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Reported>,
}

/// The folders of the crates of a registry or of git, as the build command of the project says. With
/// `--locked` and `--offline` it writes no lock file and downloads nothing.
fn ask_cargo(folder: &Path) -> Result<Vec<Placed>> {
    let mut command = std::process::Command::new("cargo");
    command.args(["metadata", "--format-version", "1", "--locked", "--offline"]).current_dir(folder).stdin(std::process::Stdio::null());
    let done = tool::run(&mut command).with_context(|| format!("cargo metadata: the build command does not run in {}", folder.display()))?;
    if !done.status.success() {
        bail!("cargo metadata failed in {}: {}", folder.display(), tool::reason(&tool::lines(&done), &["error:", "error["], 12));
    }
    let Metadata { packages } = serde_json::from_slice(&done.stdout).with_context(|| format!("cargo metadata in {} gave no answer that scratchcrew can read", folder.display()))?;
    Ok(packages.into_iter().filter_map(|p| Some(Placed { source: p.source?, folder: p.manifest_path.parent()?.to_path_buf(), name: p.name, version: p.version })).collect())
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

/// The folder of the rustup that belongs to one installation of asdf.
fn rustup_of_asdf(choice: &Choice) -> Option<PathBuf> {
    Some(choice.program("rustc")?.parent()?.parent()?.to_path_buf()).filter(|home| home.join("toolchains").is_dir())
}

/// The folders of toolchains: that of rustup, which mise uses too, and those inside of an installation of asdf.
fn toolchains(choice: Option<&Choice>) -> Result<Vec<PathBuf>> {
    let homes = ["MISE_RUSTUP_HOME", "RUSTUP_HOME"].iter().filter_map(|name| set(name)).map(PathBuf::from);
    Ok(choice.and_then(rustup_of_asdf).into_iter().chain(homes).chain([scratchcrew_base::paths::home()?.join(".rustup")]).map(|home| home.join("toolchains")).collect())
}

fn standard_library(tree: &Path) -> Result<Library> {
    let missing = |version: &str, why: String| Library { version: version.into(), missing: Some(why), include: Vec::new(), ..standard() };
    let choice = version_managers::chosen(tree, tree, NAMES);
    if let Some(unreadable @ Choice::Unreadable(_)) = &choice {
        return Ok(missing("unknown", unreadable.missing("Rust")));
    }
    let of_manager = choice.as_ref().and_then(Choice::version).filter(|channel| safe(channel)).map(String::from);
    let pinned = pinned_channel(tree)?;
    // mise names the toolchain in a variable, which counts more for rustup than the file of the project. asdf runs a
    // rustup of its own, which reads the file.
    let channel = if choice.as_ref().and_then(rustup_of_asdf).is_some() { pinned.or(of_manager) } else { of_manager.or(pinned) };
    let root = match &channel {
        Some(channel) => {
            let of = |store: PathBuf| files::entries(&store, |n| is_toolchain(n, channel)).into_iter().next();
            match toolchains(choice.as_ref())?.into_iter().find_map(of) {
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
fn places(name: &str) -> (Address, String, Address) {
    let index = Address::of_registry("SCRATCHCREW_CRATES_INDEX", "https://index.crates.io");
    let lower = name.to_lowercase();
    let prefix = prefix(&lower);
    let address = index.at(format!("{prefix}/{lower}"));
    (index, prefix, address)
}

fn from_registry(name: &str, version: Option<&str>, cache: &Cache) -> Result<Library> {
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
    let IndexConfig { dl } = registry::json(&index.at("config.json"))?.with_context(|| format!("{index} has no config.json"))?;
    let template = if dl.contains('{') { dl } else { format!("{dl}/{{crate}}/{{version}}/download") };
    let url = [("{crate}", release.name.as_str()), ("{version}", &release.vers), ("{prefix}", &prefix), ("{lowerprefix}", &prefix), ("{sha256-checksum}", &release.cksum)]
        .iter()
        .fold(template, |url, (mark, value)| url.replace(mark, value));
    let url = Address::new(&url);
    let checksum = (!release.cksum.is_empty()).then(|| Checksum::Sha256(release.cksum.clone()));
    let archive = Shelf::of(cache, "crates", &index).get(&url, &format!("{}@{}.crate", release.name, release.vers), checksum.as_ref())?;
    let archive = archive.with_context(|| format!("crates.io has no archive of {name} {}: {url}", release.vers))?;
    let (Exact { version, public, .. }, folder) = archive.unpack(&release.name, &release.vers, 1, registry::LARGEST_SOURCE)?;
    Ok(Library { source: Some(folder), public, ..library(&release.name, &version) })
}

/// The code of a crate that Cargo has only as an archive. Cargo names the folder of the archive after its registry.
fn unpacked(at: &Place, archive: &Path, name: &str, version: &str) -> Result<PathBuf> {
    let registry = archive.parent().map(files::name).unwrap_or_default();
    registry::unpack(archive, &Shelf::named(&at.cache, "cargo", &registry).place(name, version), 1, registry::LARGEST_SOURCE)
}

impl Provider for Rust {
    fn name(&self) -> &'static str {
        "rust"
    }

    fn registry(&self) -> Option<&'static str> {
        Some("rust")
    }

    fn build_files(&self) -> &'static [&'static str] {
        &["Cargo.toml", "Cargo.lock", ".cargo/config.toml", ".cargo/config", "rust-toolchain.toml", "rust-toolchain"]
    }

    /// The files that choose the toolchain.
    fn reads(&self, tree: &Path) -> Result<Vec<PathBuf>> {
        Ok(if manifests(tree)?.is_empty() { Vec::new() } else { version_managers::reads(tree, [tree]) })
    }

    fn build_files_not_in(&self) -> &'static [&'static str] {
        &SKIP
    }

    fn caches(&self) -> Result<Vec<PathBuf>> {
        let home = cargo_home()?;
        Ok([vec![home.join("registry"), home.join("git")], version_managers::installs(NAMES)?].concat())
    }

    fn refused(&self, at: &Place) -> Result<Refused> {
        refused(&at.tree)
    }

    fn list(&self, at: &Place) -> Result<Vec<Library>> {
        let manifests = manifests(&at.tree)?;
        if manifests.is_empty() {
            return Ok(Vec::new());
        }
        let (named, own) = named(&manifests);
        let seen = Seen::of(at)?;
        let mut found = vec![standard_library(&at.tree)?];
        for package in locked(&at.tree)?.iter().filter(|p| !own.contains(&p.name)) {
            found.push(library_of(&at.tree, package, named.contains(&package.name), None, &seen)?);
        }
        Ok(found)
    }

    /// From the lock files.
    fn related(&self, at: &Place, owners: &Owners) -> Result<Vec<Library>> {
        let (named, own) = named(&manifests(&at.tree)?);
        let (packages, seen) = (locked(&at.tree)?, Seen::saved(at));
        let mut told: BTreeSet<&str> = named.iter().chain(&own).map(String::as_str).collect();
        let mut found = Vec::new();
        for package in packages.iter().filter(|p| owners.hold(&p.name, &p.version, named.contains(&p.name))) {
            for used in &package.uses {
                let (name, version) = used.split_once(' ').unwrap_or((used, ""));
                let version = version.split(' ').next().unwrap_or_default();
                if let Some(used) = packages.iter().find(|p| p.name == name && (version.is_empty() || p.version == version))
                    && told.insert(&used.name)
                {
                    found.push(library_of(&at.tree, used, false, Some(&package.name), &seen)?);
                }
            }
        }
        Ok(found)
    }

    /// Copy the folder of a crate out of the image of the build, if it is the crate that the key names.
    fn fetch(&self, key: &str, target: &Path) -> Result<()> {
        build_image::fetch(key, target, |key| same_crate(key, target))
    }

    fn origin(&self, _at: &Place, library: &Library) -> Result<Origin> {
        let table = library.source.as_ref().map(|s| files::toml(&s.join("Cargo.toml"))).unwrap_or_default();
        let field = |name: &str| table.get("package").and_then(|p| p.get(name)).and_then(Value::as_str);
        Ok(origin::of(field("repository"), [field("documentation"), field("homepage")]))
    }

    fn is_public(&self, ecosystem: &str, name: &str, _version: &str) -> Result<bool> {
        Ok(ecosystem == "rust" && safe(name) && registry::is_public(&places(name).2)?)
    }

    /// From the folders of Cargo, else from crates.io.
    fn resolve(&self, at: &Place, name: &str, version: Option<&str>) -> Result<Option<Library>> {
        if !safe(name) {
            return Ok(None);
        }
        let mut packages = locked(&at.tree)?;
        packages.retain(|p| p.name == name && version.is_none_or(|v| is_meant(v, &p.exact(&at.tree).version, |one, other| one == other)));
        let package = packages.into_iter().max_by_key(|p| numbers(&p.version));
        if let Some(package) = package.as_ref().filter(|p| !p.is_release()) {
            return library_of(&at.tree, package, false, None, &Seen::saved(at)).map(Some);
        }
        let checksum = package.as_ref().map(|p| p.checksum.clone()).unwrap_or_default();
        let asked = version;
        let version = version.map(String::from).or(package.map(|p| p.version));
        let cargo_home = cargo_home()?;
        if let Some(version) = version.as_ref().filter(|version| safe(version)) {
            let folder = format!("{name}-{version}");
            let registry = registry_of(&cargo_home, &folder, &checksum, true);
            let place = |kind: &str, file: &str| registry.as_ref().map(|registry| cargo_home.join("registry").join(kind).join(registry).join(file)).filter(|path| path.exists());
            let source = match place("src", &folder) {
                Some(source) => Some(source),
                None => place("cache", &format!("{folder}.crate")).map(|archive| unpacked(at, &archive, name, version)).transpose()?,
            };
            if source.is_some() {
                return Ok(Some(Library { source, public: !at.is_private(), ..library(name, version) }));
            }
        }
        may_ask_registry(at, name, asked)?;
        if asked.is_some_and(|v| !safe(v)) {
            return Ok(None);
        }
        from_registry(name, version.as_deref(), &at.cache).map(Some)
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
