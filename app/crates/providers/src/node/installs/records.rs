//! The files of npm, pnpm, Yarn and Bun that say where each package came from. A reader takes the
//! state that an install left in `node_modules`, because the lock file can be newer than the install.
//! A checksum or a commit counts only if the lock file has it too: the other work trees see the lock
//! file, and not the state. Bun leaves no state, so only its lock file tells about its packages, and
//! nothing tells whether another package manager ran after it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use scratchcrew_sandbox::nuget::is_registry_of;
use serde::Deserialize;
use serde::de::IgnoredAny;

use crate::exact::{is_digest, is_in_index};
use crate::{files, set};

const NPM_STATE: &str = ".package-lock.json";
const PNPM_STATE: &str = ".pnpm/lock.yaml";
const YARN_STATE: &str = ".yarn-state.yml";
const YARN_1_STATE: &str = ".yarn-integrity";
/// The lock files of Bun. The older one is binary, and this module does not read it.
const BUN_LOCKS: [&str; 2] = ["bun.lock", "bun.lockb"];

const NPM_LOCKS: [&str; 2] = ["npm-shrinkwrap.json", "package-lock.json"];
const PNPM_LOCK: &str = "pnpm-lock.yaml";
const YARN_LOCK: &str = "yarn.lock";
/// The hosts that serve the public npm registry.
const PUBLIC: [&str; 2] = ["registry.npmjs.org", "registry.yarnpkg.com"];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Source {
    /// A release of the public registry.
    Release,
    /// A release of a registry that only the settings of the user or the environment can name, with its
    /// checksum. Most often it is the public one.
    Unnamed { content: Option<String> },
    /// Any other package, with the commit or the checksum of it that the lock file names.
    Other { address: String, content: Option<String> },
}

impl Source {
    /// True for two packages with one content.
    pub(super) fn is(&self, other: &Source) -> bool {
        match (self, other) {
            (Source::Release, Source::Release) | (Source::Unnamed { .. }, Source::Unnamed { .. }) => true,
            (Source::Other { content: Some(one), .. }, Source::Other { content: Some(two), .. }) => one == two,
            (Source::Release | Source::Unnamed { .. } | Source::Other { .. }, _) => false,
        }
    }

    /// `address` is the one of the archive of the package `name`, or of its registry. A project can give the archive of a
    /// public package another name, and then the address proves nothing about this name.
    fn of(name: &str, address: &str, content: Option<String>) -> Source {
        let content = content.filter(|content| !content.is_empty());
        if is_public_registry(address) && package_in(address).is_none_or(|package| package.eq_ignore_ascii_case(name)) {
            Source::Release
        } else {
            Source::Other { address: address.into(), content: content.or_else(|| pinned(address)) }
        }
    }

    /// True if this source proves that the package `name` came from the public registry.
    pub(super) fn is_public(&self, name: &str) -> bool {
        match self {
            Source::Release => true,
            Source::Unnamed { content } => content.as_ref().is_some_and(|content| is_in_metadata(name, content)),
            Source::Other { .. } => false,
        }
    }

    /// The same source, without a content that only the state of the install names.
    fn checked(self, is_in_lock: bool) -> Source {
        match self {
            Source::Release | Source::Unnamed { .. } => self,
            Source::Other { address, content } => Source::Other { address, content: content.filter(|_| is_in_lock) },
        }
    }
}

/// True for the name of a lock file.
pub(super) fn is_lock(file: &str) -> bool {
    [NPM_LOCKS[0], NPM_LOCKS[1], PNPM_LOCK, YARN_LOCK].contains(&file) || BUN_LOCKS.contains(&file)
}

/// A package that an install or a lock file names.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Known {
    /// The path of its folder below the root of the install, if the package manager writes it.
    pub(super) place: Option<String>,
    pub(super) name: String,
    /// Its version, if the package manager writes it.
    pub(super) version: Option<String>,
    pub(super) source: Source,
    /// The packages that its manifest names, if the lock file has the manifest.
    pub(super) others: Vec<String>,
}

/// Reads the packages of the install in a folder. None if a file that it needs is missing or broken.
type Reader = fn(&Path) -> Option<Vec<Known>>;

const READERS: [(&str, Reader); 4] = [(NPM_STATE, npm), (PNPM_STATE, pnpm), (YARN_STATE, yarn), (YARN_1_STATE, yarn_1)];

/// True for a folder that a package manager installed packages in.
pub(super) fn is_install(root: &Path) -> bool {
    READERS.iter().any(|(state, _)| root.join("node_modules").join(state).is_file()) || is_of_bun(root)
}

fn is_of_bun(root: &Path) -> bool {
    BUN_LOCKS.iter().any(|lock| root.join(lock).is_file())
}

/// The file with the newest state of an install in `root`, and the function that reads it.
fn newest(root: &Path) -> Option<(PathBuf, &'static Reader)> {
    let written = |state: &Path| std::fs::metadata(state).and_then(|meta| meta.modified()).ok();
    let states = READERS.iter().map(|(state, reader)| (root.join("node_modules").join(state), reader));
    states.filter_map(|(state, reader)| Some((written(&state)?, state, reader))).max_by_key(|(at, ..)| *at).map(|(_, state, reader)| (state, reader))
}

/// The file that the last install in `root` wrote after the packages. Bun writes none.
pub(super) fn note(root: &Path) -> Option<PathBuf> {
    newest(root).filter(|_| !is_of_bun(root)).map(|(state, _)| state)
}

/// The packages of each install in `root` that can be the last one. A project that changed its package
/// manager can hold two states, and the newest one is of a later install than the other. An install
/// of Bun changes no state, so it can be older or newer than the newest one.
pub(super) fn read(root: &Path) -> Vec<Vec<Known>> {
    let found = [newest(root).map(|(_, reader)| reader(root)), is_of_bun(root).then(|| bun(root))];
    // A file that cannot be read names no package, so each one counts as one of its work tree.
    found.into_iter().flatten().map(Option::unwrap_or_default).collect()
}

/// The commit or checksum at the end of an address, as in `git+ssh://git@host/a/b.git#COMMIT`,
/// `https://host/lib.tgz#SHA1` and `https://host/a/b/tar.gz/COMMIT`.
fn pinned(address: &str) -> Option<String> {
    address.rsplit(|c: char| !c.is_ascii_alphanumeric()).next().filter(|last| is_digest(last)).map(String::from)
}

/// The package that an address of a registry names, such as `ms` for `https://registry.npmjs.org/ms/-/ms-2.1.3.tgz`. None for
/// the address of the registry itself.
fn package_in(address: &str) -> Option<String> {
    let url = url::Url::parse(address).ok()?;
    let path = url.path().trim_matches('/');
    let package = path.split_once("/-/").map_or(path, |(package, _)| package);
    Some(package.replace("%2F", "/").replace("%2f", "/").replace("%40", "@")).filter(|package| !package.is_empty())
}

fn is_public_registry(address: &str) -> bool {
    is_registry_of(&PUBLIC, address)
}

/// A package as `name@reference`, whose name can start with the `@` of a scope.
fn split(package: &str) -> Option<(&str, &str)> {
    let at = package.get(1..)?.find('@')? + 1;
    Some((package.get(..at)?, package.get(at + 1..)?))
}

/// The name of the package that a pattern of a project asks for. It can have an alias, as in `ui@npm:@scope/name@1.0`.
pub(in crate::node) fn asked(pattern: &str) -> Option<&str> {
    let (name, range) = split(pattern)?;
    Some(range.strip_prefix("npm:").and_then(split).map_or(name, |(name, _)| name))
}
/// The packages of an install, with only the contents that the lock file names too.
fn checked(state: Vec<Known>, lock: Option<Vec<Known>>) -> Vec<Known> {
    let lock = lock.unwrap_or_default();
    let named = |known: Known| Known { source: known.source.clone().checked(lock.contains(&known)), ..known };
    state.into_iter().map(named).collect()
}

/// `package-lock.json`, `npm-shrinkwrap.json` and the state of npm.
#[derive(Deserialize)]
struct NpmLock {
    packages: BTreeMap<String, NpmPackage>,
}

#[derive(Deserialize)]
struct NpmPackage {
    /// The name of the package itself, if the folder has an alias.
    name: Option<String>,
    version: Option<String>,
    #[serde(default)]
    resolved: String,
    integrity: Option<String>,
    #[serde(flatten)]
    others: Others,
}

/// The names that a lock file copies from the manifest of a package.
#[derive(Default, Clone, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Others {
    dependencies: BTreeMap<String, IgnoredAny>,
    peer_dependencies: BTreeMap<String, IgnoredAny>,
    optional_dependencies: BTreeMap<String, IgnoredAny>,
    bin: serde_json::Value,
}

impl Others {
    fn names(self) -> Vec<String> {
        let bin = if let serde_json::Value::Object(programs) = self.bin { programs.into_iter().map(|(name, _)| name).collect() } else { Vec::new() };
        [self.dependencies, self.peer_dependencies, self.optional_dependencies].into_iter().flat_map(BTreeMap::into_keys).chain(bin).collect()
    }
}

fn npm_packages(file: &Path) -> Option<Vec<Known>> {
    let lock: NpmLock = serde_json::from_str(&files::text(file).ok()?).ok()?;
    let known = |(place, package): (String, NpmPackage)| {
        let name = package.name.unwrap_or(place.rsplit_once("node_modules/")?.1.to_string());
        let source = Source::of(&name, &package.resolved, package.integrity);
        Some(Known { name, place: Some(place), version: package.version, source, others: package.others.names() })
    };
    Some(lock.packages.into_iter().filter_map(known).collect())
}

fn npm_lock(root: &Path) -> Option<Vec<Known>> {
    // npm reads the first one of these files that is there.
    NPM_LOCKS.iter().find_map(|lock| npm_packages(&root.join(lock)))
}

fn npm(root: &Path) -> Option<Vec<Known>> {
    let state = npm_packages(&root.join("node_modules").join(NPM_STATE))?;
    Some(checked(state, npm_lock(root)))
}

/// A package with its version in a lock file or in the state of an install.
pub(in crate::node) struct Pinned {
    /// As in [`Known`].
    pub(in crate::node) place: Option<String>,
    pub(in crate::node) name: String,
    pub(in crate::node) version: String,
}

/// What the lock file of the last install in `root` has now. A project can also keep the lock file of an earlier package
/// manager, which nobody brings up to date. Bun leaves no state, so its lock file always counts too.
pub(in crate::node) fn in_lock(root: &Path) -> Vec<Pinned> {
    let state = newest(root).and_then(|(state, _)| Some(state.strip_prefix(root.join("node_modules")).ok()?.to_string_lossy().into_owned()));
    let none = Registries::default;
    let known = match state.as_deref() {
        Some(NPM_STATE) => npm_lock(root),
        Some(PNPM_STATE) => pnpm_lock(root, &none()),
        Some(YARN_STATE | YARN_1_STATE) => return yarn_versions(&files::text(&root.join(YARN_LOCK)).unwrap_or_default()),
        _ => None,
    };
    with_versions(known.into_iter().chain(bun(root)).flatten())
}

fn with_versions(known: impl Iterator<Item = Known>) -> Vec<Pinned> {
    known.filter_map(|known| Some(Pinned { place: known.place, name: known.name, version: known.version? })).collect()
}

/// The packages of the last install, as its state names them.
pub(in crate::node) fn in_state(root: &Path) -> Vec<Pinned> {
    with_versions(newest(root).and_then(|(_, reader)| reader(root)).into_iter().flatten())
}

/// The versions in a `yarn.lock` of each version of Yarn: `version "1.0.0"` and `version: 1.0.0` below the patterns.
fn yarn_versions(text: &str) -> Vec<Pinned> {
    let mut names: Vec<String> = Vec::new();
    let mut found = Vec::new();
    for line in text.lines() {
        if !line.starts_with([' ', '#']) && line.ends_with(':') {
            let patterns = line.trim_end_matches(':').trim_matches('"').split(", ");
            names = patterns.filter_map(|pattern| Some(asked(pattern.trim_matches('"'))?.to_string())).collect::<BTreeSet<_>>().into_iter().collect();
        } else if let Some(version) = line.strip_prefix("  version").map(|rest| rest.trim_matches([':', ' ', '"'])).filter(|version| !version.is_empty()) {
            found.extend(names.drain(..).map(|name| Pinned { place: None, name, version: version.into() }));
        }
    }
    found
}

/// The packages of the lock files. The one of newer versions of Yarn proves nothing.
pub(super) fn locked(root: &Path) -> Vec<Known> {
    let bun = bun(root).unwrap_or_default().into_iter().chain(pnpm_lock(root, &registries_of(root)).unwrap_or_default());
    npm_lock(root).into_iter().flatten().chain(yarn_1_lock(&files::text(&root.join(YARN_LOCK)).unwrap_or_default())).chain(bun).collect()
}

/// The lock file of Yarn 1 has a format of its own: a line `"name@range", "name@range":` at the start of each
/// package, and below it a line `resolved "ADDRESS"`.
fn yarn_1_lock(text: &str) -> Vec<Known> {
    let mut names: Vec<String> = Vec::new();
    let mut found = Vec::new();
    for line in text.lines() {
        if !line.starts_with([' ', '#']) && line.ends_with(':') {
            names = line.trim_end_matches(':').split(", ").filter_map(|pattern| Some(asked(pattern.trim_matches('"'))?.to_string())).collect();
        } else if let Some(address) = line.trim().strip_prefix("resolved \"").and_then(|rest| rest.strip_suffix('"')) {
            found.extend(names.drain(..).map(|name| Known { place: None, source: Source::of(&name, address, None), name, version: None, others: Vec::new() }));
        }
    }
    found
}

/// The registries of a project. pnpm and Yarn do not write the registry of a package.
#[derive(Default)]
struct Registries {
    default: Option<String>,
    /// The registry of each scope, with the `@`.
    scopes: BTreeMap<String, String>,
}

impl Registries {
    /// As pnpm writes them, with the name `default` among the scopes.
    fn from_table(mut table: BTreeMap<String, String>) -> Registries {
        Registries { default: table.remove("default"), scopes: table }
    }

    /// None if no file of the project names the registry of a package.
    fn of(&self, name: &str) -> Option<&String> {
        let scope = name.split_once('/').and_then(|(scope, _)| self.scopes.get(scope));
        scope.or(self.default.as_ref())
    }

    /// The registries that only the files of a project name. The settings of the user can name another one for a
    /// scope, and the environment another one for each package, so the public one here proves nothing.
    fn without_public(mut self) -> Registries {
        self.default = self.default.filter(|address| !is_public_registry(address));
        self.scopes.retain(|_, address| !is_public_registry(address));
        self
    }
}

/// `pnpm-lock.yaml` and the state of pnpm.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PnpmLock {
    #[serde(default)]
    packages: BTreeMap<String, PnpmPackage>,
    /// The patched packages, with the hash of each patch in a form that changed between versions.
    #[serde(default)]
    patched_dependencies: BTreeMap<String, serde_json::Value>,
}

#[derive(Deserialize)]
struct PnpmPackage {
    #[serde(flatten)]
    others: Others,
    version: Option<String>,
    resolution: Resolution,
}

#[derive(Deserialize)]
struct Resolution {
    integrity: Option<String>,
    tarball: Option<String>,
    directory: Option<String>,
    repo: Option<String>,
    commit: Option<String>,
}

impl PnpmLock {
    fn known(self, registries: &Registries) -> Vec<Known> {
        let patch =
            |name: &str| self.patched_dependencies.iter().find(|(key, _)| *key == name || split(key).is_some_and(|(own, _)| own == name)).map(|(_, patch)| patch.to_string());
        let known = |(key, package): (&String, &PnpmPackage)| {
            // Older versions write `/name@1.0.0(peer@1.0.0)`.
            let (name, reference) = split(key.strip_prefix('/').unwrap_or(key))?;
            let reference = reference.split_once('(').map_or(reference, |(reference, _)| reference);
            let from = &package.resolution;
            let place = from.tarball.as_ref().or(from.directory.as_ref()).or(from.repo.as_ref());
            let address = place.or_else(|| registries.of(name));
            let content = from.integrity.clone().or_else(|| from.commit.clone());
            let source = match (address, patch(name)) {
                (Some(address), None) => Source::of(name, address, content),
                (None, None) => Source::Unnamed { content },
                (_, Some(patch)) => Source::Other { address: address.cloned().unwrap_or_default(), content: content.map(|content| format!("{content} {patch}")) },
            };
            let version = package.version.clone().or_else(|| place.is_none().then(|| reference.to_string()));
            Some(Known { place: None, name: name.into(), version, source, others: package.others.clone().names() })
        };
        self.packages.iter().filter_map(known).collect()
    }
}

/// `.modules.yaml` in `node_modules`, and `pnpm-workspace.yaml`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PnpmSettings {
    registries: Option<BTreeMap<String, String>>,
    virtual_store_dir: Option<PathBuf>,
}

const PNPM_MODULES: &str = ".modules.yaml";

/// The folder of the installed packages that pnpm shares between projects, if the project uses it. The
/// `node_modules` folder then has only links to it.
pub(super) fn shared_store(root: &Path) -> Option<PathBuf> {
    let modules = root.join("node_modules");
    Some(modules.join(files::yaml::<PnpmSettings>(&modules.join(PNPM_MODULES))?.virtual_store_dir?))
}

fn pnpm(root: &Path) -> Option<Vec<Known>> {
    let modules = root.join("node_modules");
    // Newer versions leave the registries out of their state, which are those of all settings together.
    let registries = written(&root.join("node_modules").join(PNPM_MODULES)).unwrap_or_else(|| registries_of(root));
    let state = files::yaml::<PnpmLock>(&modules.join(PNPM_STATE))?.known(&registries);
    Some(checked(state, pnpm_lock(root, &registries)))
}

/// The registries that a pnpm-workspace.yaml or a .npmrc names, except for the public one, whose name proves nothing.
fn registries_of(root: &Path) -> Registries {
    written(&root.join("pnpm-workspace.yaml")).unwrap_or_else(|| npmrc(root)).without_public()
}

fn written(file: &Path) -> Option<Registries> {
    files::yaml::<PnpmSettings>(file).and_then(|settings| settings.registries).map(Registries::from_table)
}

fn pnpm_lock(root: &Path, registries: &Registries) -> Option<Vec<Known>> {
    files::yaml::<PnpmLock>(&root.join(PNPM_LOCK)).map(|lock| lock.known(registries))
}

/// The folders in which pnpm keeps what the public registry said about each package, in the form of several
/// versions: `metadata-v1.3/registry.npmjs.org` and `v12/metadata/https%3A+registry.npmjs.org`.
pub(super) fn pnpm_metadata() -> Vec<PathBuf> {
    let cache = set("XDG_CACHE_HOME").map(PathBuf::from).or_else(|| Some(scratchcrew_base::paths::home().ok()?.join(".cache")));
    let is_metadata = |name: &str| name.starts_with("metadata");
    let caches = cache.map(|cache| cache.join("pnpm")).into_iter().flat_map(|pnpm| {
        let of_versions = files::entries(&pnpm, |name| name.starts_with('v')).into_iter().flat_map(|version| files::entries(&version, is_metadata));
        files::entries(&pnpm, is_metadata).into_iter().chain(of_versions).collect::<Vec<_>>()
    });
    caches.flat_map(|metadata| files::entries(&metadata, |name| name.rsplit('+').next() == Some(PUBLIC[0]))).collect()
}

/// True if the public registry has the package with this checksum, as far as pnpm asked it on this computer.
fn is_in_metadata(name: &str, checksum: &str) -> bool {
    pnpm_metadata().iter().any(|folder| ["json", "jsonl"].iter().any(|end| is_in_index(&folder.join(format!("{name}.{end}")), checksum)))
}

/// The registries in the `.npmrc` of a project: `registry=ADDRESS` and `@scope:registry=ADDRESS`.
fn npmrc(root: &Path) -> Registries {
    let mut found = Registries::default();
    for (key, value) in files::text(&root.join(".npmrc")).unwrap_or_default().lines().filter_map(|line| line.split_once('=')) {
        let value = value.trim().trim_matches('"').to_string();
        if key.trim() == "registry" {
            found.default = Some(value);
        } else if let Some(scope) = key.trim().strip_suffix(":registry") {
            found.scopes.insert(scope.into(), value);
        }
    }
    found
}

/// An entry of the `yarn.lock` of Yarn 2 and later, and one of its state. The first entry of each file
/// tells about the file and has none of these fields.
#[derive(Deserialize)]
struct YarnPackage {
    resolution: Option<String>,
    checksum: Option<String>,
    #[serde(default)]
    locations: Vec<String>,
}

/// The settings of Yarn 2 and later.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct YarnSettings {
    npm_registry_server: Option<String>,
    npm_scopes: BTreeMap<String, YarnScope>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct YarnScope {
    npm_registry_server: Option<String>,
}

/// The reference of a package in the state of Yarn as the lock file has it. Yarn puts `virtual:HASH#`
/// before that of a package with peers, one for each set of peers.
fn without_peers(reference: &str) -> &str {
    reference.strip_prefix("virtual:").and_then(|rest| rest.split_once('#')).map_or(reference, |(_, own)| own)
}

fn yarn(root: &Path) -> Option<Vec<Known>> {
    let state: BTreeMap<String, YarnPackage> = files::yaml(&root.join("node_modules").join(YARN_STATE))?;
    let lock: BTreeMap<String, YarnPackage> = files::yaml(&root.join(YARN_LOCK)).unwrap_or_default();
    let checksums: BTreeMap<String, String> = lock.into_values().filter_map(|package| Some((package.resolution?, package.checksum?))).collect();
    let settings: YarnSettings = files::yaml(&root.join(".yarnrc.yml")).unwrap_or_default();
    let scopes = settings.npm_scopes.into_iter().filter_map(|(scope, of)| Some((format!("@{scope}"), of.npm_registry_server?)));
    let registries = Registries { default: settings.npm_registry_server, scopes: scopes.collect() }.without_public();
    let known = |(resolution, package): (&String, &YarnPackage)| {
        let (name, reference) = split(resolution).map(|(name, reference)| (name, without_peers(reference)))?;
        let release = reference.strip_prefix("npm:").filter(|version| !version.contains("::"));
        let content = checksums.get(&format!("{name}@{reference}")).cloned();
        let source = match release {
            Some(_) if registries.of(name).is_none() => Source::Unnamed { content },
            Some(_) | None => Source::Other { address: reference.into(), content },
        };
        let known = Known { place: None, name: name.into(), version: None, source, others: Vec::new() };
        Some(package.locations.iter().map(move |place| Known { place: Some(place.clone()), ..known.clone() }).collect::<Vec<_>>())
    };
    Some(state.iter().filter_map(known).flatten().collect())
}

/// The state of Yarn 1.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Yarn1State {
    /// The address of each package, with its commit or checksum.
    lockfile_entries: BTreeMap<String, String>,
}

fn yarn_1(root: &Path) -> Option<Vec<Known>> {
    let state: Yarn1State = serde_json::from_str(&files::text(&root.join("node_modules").join(YARN_1_STATE)).ok()?).ok()?;
    // Its lock file has a format of its own, with a line `resolved "ADDRESS"` for each package.
    let lock = files::text(&root.join(YARN_LOCK)).unwrap_or_default();
    let named: BTreeSet<&str> = lock.lines().filter_map(|line| line.trim().strip_prefix("resolved \"")?.strip_suffix('"')).collect();
    let known = |(pattern, address): (String, String)| {
        let name = asked(&pattern)?;
        let source = Source::of(name, &address, None);
        Some(Known { place: None, name: name.into(), version: None, source: source.checked(named.contains(address.as_str())), others: Vec::new() })
    };
    Some(state.lockfile_entries.into_iter().filter_map(known).collect())
}

/// `bun.lock`, which is JSON with commas at the end of a list, and so also YAML.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BunLock {
    /// For each package its `name@version`. For one of a registry then the address of the archive, which
    /// is empty for the public registry, a table and the checksum.
    packages: BTreeMap<String, Vec<serde_json::Value>>,
    #[serde(default)]
    patched_dependencies: BTreeMap<String, String>,
}

fn bun(root: &Path) -> Option<Vec<Known>> {
    let lock: BunLock = files::yaml(&root.join(BUN_LOCKS[0]))?;
    let known = |package: &Vec<serde_json::Value>| {
        let id = package.first()?.as_str()?;
        let (name, version) = split(id)?;
        let archive = package.get(1).and_then(serde_json::Value::as_str);
        let checksum = package.get(3).and_then(serde_json::Value::as_str).map(String::from);
        let source = match archive {
            _ if lock.patched_dependencies.contains_key(id) => Source::Other { address: version.into(), content: None },
            Some("") => Source::Release,
            // A registry keeps the archive of a version, so the installed one has this checksum.
            Some(archive) => Source::of(name, archive, checksum),
            // The lock file can name a newer archive or commit than the installed one, under the same version.
            None => Source::Other { address: version.into(), content: None },
        };
        let others: Others = package.get(2).and_then(|table| serde_json::from_value(table.clone()).ok()).unwrap_or_default();
        Some(Known { place: None, name: name.into(), version: archive.map(|_| version.into()), source, others: others.names() })
    };
    Some(lock.packages.values().filter_map(known).collect())
}
