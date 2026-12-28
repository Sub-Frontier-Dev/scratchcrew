//! PHP: the packages that `composer.lock` pins, as Composer installed them, and signature files of
//! the functions and classes that come with PHP. It never runs Composer, because Composer runs
//! plugins and scripts of the project and writes into its folder.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context, Result, bail};
use regex::Regex;
use scratchcrew_sandbox::nuget::is_public_site;
use scratchcrew_sandbox::sandbox::absolute;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};

use super::registry::{self, Address, Checksum};
use super::{Place, Provider, at_version, files, is_word, numbers, origin, set, strings, tool};
use scratchcrew_index::index::provider::{Library, Origin};

pub(crate) struct Php;

const SKIP: [&str; 3] = ["vendor", "node_modules", "target"];
/// PHP has its own functions in C. This package has their signatures and descriptions as PHP files.
const STUBS: &str = "jetbrains/phpstorm-stubs";
/// The folder of [`STUBS`] with hints that only an editor uses.
const HINTS: &str = "meta";
/// The most characters of a commit or a checksum in a version or in the name of a folder.
const MARK: usize = 12;
/// The digits of a SHA-1, which Git and Composer use. A commit or a checksum has at least as many.
const DIGITS: usize = 40;
/// Composer writes this address into its files for each package that Packagist gave.
const PACKAGIST: &str = "https://packagist.org/downloads/";

fn safe(text: &str) -> bool {
    is_word(text, "", "._+-")
}

/// `vendor/name`. A name of PHP itself or of an extension, such as `ext-json`, has no slash.
fn is_name(name: &str) -> bool {
    name.split_once('/').is_some_and(|(vendor, package)| [vendor, package].iter().all(|part| is_word(part, "", "._-")))
}

fn same_version(one: &str, other: &str) -> bool {
    one.trim_start_matches('v') == other.trim_start_matches('v')
}

fn mark(text: &str) -> String {
    text.chars().filter(char::is_ascii_alphanumeric).take(MARK).collect()
}

/// Names with their version constraints.
type Constraints = BTreeMap<String, String>;

/// A field that counts as empty if it has another form. PHP writes an empty object as an empty list, and
/// `false` can stand for a missing text.
fn or_empty<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(input: D) -> Result<T, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Written<T> {
        Known(T),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Written::deserialize(input)? {
        Written::Known(value) => value,
        Written::Other(_) => T::default(),
    })
}

/// A `composer.json`.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct Manifest {
    name: Option<String>,
    #[serde(deserialize_with = "or_empty")]
    require: Constraints,
    #[serde(deserialize_with = "or_empty")]
    require_dev: Constraints,
    #[serde(deserialize_with = "or_empty")]
    config: Config,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct Config {
    #[serde(deserialize_with = "or_empty")]
    vendor_dir: Option<String>,
    #[serde(deserialize_with = "or_empty")]
    platform: Platform,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Platform {
    #[serde(deserialize_with = "or_empty")]
    php: Option<String>,
}

/// A package as `composer.lock`, the list of the installed packages and Packagist describe it.
#[derive(Default, Clone, Deserialize)]
#[serde(default)]
struct Package {
    name: String,
    version: String,
    version_normalized: String,
    source: Option<Code>,
    dist: Option<Code>,
    #[serde(deserialize_with = "or_empty")]
    require: Constraints,
    #[serde(deserialize_with = "or_empty")]
    replace: Constraints,
    #[serde(deserialize_with = "or_empty")]
    provide: Constraints,
    #[serde(deserialize_with = "or_empty")]
    autoload: Autoload,
    #[serde(deserialize_with = "or_empty")]
    support: Support,
    homepage: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    #[serde(rename = "notification-url", deserialize_with = "or_empty")]
    notification_url: Option<String>,
    /// Only for an installed package: its folder, from the folder `composer` in the vendor folder.
    #[serde(rename = "install-path")]
    install_path: Option<PathBuf>,
}

/// Where the code of a package comes from: a repository, or an archive or folder.
#[derive(Default, Clone, Deserialize)]
#[serde(default)]
struct Code {
    #[serde(rename = "type")]
    kind: String,
    url: String,
    reference: Option<String>,
    shasum: Option<String>,
}

impl Code {
    /// The checksum or the commit, which names the content. The reference can also be any word that a
    /// `composer.json` gives, and for a folder it is only a hash of the `composer.json` in it.
    fn content(&self) -> Option<&str> {
        let names_content = |text: &&String| self.kind != "path" && text.len() >= DIGITS && text.chars().all(|c| c.is_ascii_hexdigit());
        self.shasum.iter().chain(&self.reference).find(names_content).map(String::as_str)
    }
}

/// A version that names one content.
#[derive(PartialEq)]
struct Exact {
    version: String,
    /// Only the work tree tells this content from another one.
    of_tree: bool,
}

impl Exact {
    /// The version of a release of Packagist, which is the same package everywhere.
    fn release(version: &str) -> Exact {
        Exact { version: version.into(), of_tree: false }
    }
}

impl Package {
    /// The place that Composer installs from: the archive before the repository.
    fn code(&self) -> Option<&Code> {
        self.dist.as_ref().or(self.source.as_ref())
    }

    fn reference(&self) -> Option<&str> {
        self.code().and_then(|code| code.reference.as_deref()).filter(|r| !r.is_empty())
    }

    fn is_branch(&self) -> bool {
        self.version.starts_with("dev-") || self.version.ends_with("-dev")
    }

    /// The version as the index names it. The index keeps one copy of each version for all
    /// repositories, and only a release of Packagist is the same package in each of them. Any other
    /// package can be a fork, a branch that moves on or a build of one work tree. It gets a mark, in the
    /// form in which Composer writes a commit: its checksum or commit, else a hash of its address. An
    /// address that is not the one of a public site means another package in each work tree, so the
    /// work tree counts too.
    fn exact(&self, tree: &Path) -> Exact {
        let is_public = |code: &Code| is_public_site(&code.url);
        if self.notification_url.as_deref() == Some(PACKAGIST) && !self.is_branch() && self.code().is_none_or(is_public) {
            return Exact::release(&self.version);
        }
        let (content, of_tree) = match (self.code().and_then(Code::content), self.code()) {
            (Some(content), _) => (content.to_string(), false),
            (None, Some(code)) if is_public(code) => (hash(&code.url), false),
            (None, code) => (hash(&format!("{} {}", tree.display(), code.map_or("", |code| &code.url))), true),
        };
        Exact { version: format!("{}#{}", self.version, mark(&content)), of_tree }
    }

    /// True for the same package with the same commit. A commit that only one of them names is a
    /// difference.
    fn is_same(&self, other: &Package, tree: &Path) -> bool {
        self.exact(tree) == other.exact(tree) && self.reference() == other.reference()
    }

    /// The import line of a class, and how many folders at the start of a path it leaves out. Only a
    /// package with one namespace in one folder has one line for all its files.
    fn import(&self) -> Option<(String, usize)> {
        let mut all = self.autoload.spaces.iter();
        let (Some((space, folders)), None) = (all.next(), all.next()) else { return None };
        let folder = match folders {
            OneOrMore::One(folder) => folder,
            OneOrMore::More(list) => match list.as_slice() {
                [folder] => folder,
                [] | [_, _, ..] => return None,
            },
        };
        let skip = folder.split('/').filter(|part| !part.is_empty() && *part != ".").count();
        (!space.is_empty()).then(|| (format!("use {space}{{folder\\}}\\{{name}};"), skip))
    }
}

#[derive(Default, Clone, Deserialize)]
#[serde(default)]
struct Support {
    #[serde(deserialize_with = "or_empty")]
    docs: Option<String>,
}

/// The folders of each namespace.
#[derive(Default, Clone, Deserialize)]
#[serde(default)]
struct Autoload {
    #[serde(rename = "psr-4", deserialize_with = "or_empty")]
    spaces: BTreeMap<String, OneOrMore>,
}

#[derive(Clone, Deserialize)]
#[serde(untagged)]
enum OneOrMore {
    One(String),
    More(Vec<String>),
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct Lock {
    packages: Vec<Package>,
    packages_dev: Option<Vec<Package>>,
}

/// The file in which Composer notes what it installed.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Installed {
    packages: Vec<Package>,
}

/// A JSON file of a project. None if there is none.
fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    if !path.is_file() {
        return Ok(None);
    }
    serde_json::from_str(&files::text(path)?).map(Some).with_context(|| format!("{} is not read", path.display()))
}

/// A broken file counts as missing, and the other files still count.
fn or_missing<T>(read: Result<Option<T>>) -> Option<T> {
    read.inspect_err(|e| eprintln!("{e:#}")).ok().flatten()
}

/// A folder with a `composer.json`, and what its lock file pins.
struct Project {
    folder: PathBuf,
    manifest: Manifest,
    locked: Vec<Package>,
    /// Why the lock file gives no packages, if it is there and broken.
    broken_lock: Option<String>,
    vendor: PathBuf,
    installed: BTreeMap<String, Package>,
}

impl Project {
    fn open(folder: &Path) -> Option<Project> {
        let manifest: Manifest = or_missing(read(&folder.join("composer.json")))?;
        let vendor = set("COMPOSER_VENDOR_DIR").or(manifest.config.vendor_dir.clone()).unwrap_or("vendor".into());
        let vendor = absolute(&folder.join(vendor));
        let lock = read::<Lock>(&folder.join("composer.lock"));
        let broken_lock = lock.as_ref().err().map(|e| format!("composer.lock is not read: {}", e.root_cause()));
        let lock = or_missing(lock).unwrap_or_default();
        let locked = lock.packages.into_iter().chain(lock.packages_dev.unwrap_or_default()).filter(|p| is_name(&p.name) && !p.version.is_empty()).collect();
        let installed: Installed = or_missing(read(&vendor.join("composer/installed.json"))).unwrap_or_default();
        let installed = installed.packages.into_iter().map(|p| (p.name.clone(), p)).collect();
        Some(Project { folder: folder.to_path_buf(), manifest, locked, broken_lock, vendor, installed })
    }

    /// The packages that the project names itself, without PHP and its extensions.
    fn named(&self) -> impl Iterator<Item = &String> {
        self.manifest.require.keys().chain(self.manifest.require_dev.keys()).filter(|name| is_name(name))
    }

    /// The folders of the installed packages, by their text: a package can be a link to a folder of the
    /// repository.
    fn installed_folders(&self) -> impl Iterator<Item = PathBuf> {
        self.installed.values().filter_map(|package| Some(absolute(&self.vendor.join("composer").join(package.install_path.as_ref()?))))
    }

    /// The folder where Composer installed exactly this package.
    fn folder_of(&self, package: &Package, tree: &Path) -> Option<PathBuf> {
        let installed = self.installed.get(&package.name).filter(|i| i.is_same(package, tree))?;
        self.vendor.join("composer").join(installed.install_path.as_ref()?).canonicalize().ok().filter(|folder| folder.is_dir())
    }

    /// True for a folder of the repository that the project uses as a package. The index has its code
    /// from the repository.
    fn is_own(&self, package: &Package, tree: &Path) -> bool {
        let Some(code) = package.dist.as_ref().filter(|dist| dist.kind == "path") else { return false };
        match self.folder.join(&code.url).canonicalize() {
            Ok(real) => real.starts_with(tree),
            Err(_) => Path::new(&code.url).is_relative() && !code.url.starts_with(".."),
        }
    }
}

/// The projects of the repository. An installed package is none. The vendor folder of a project can hold
/// the project itself, and then only the list of the installed packages tells them apart.
fn projects(tree: &Path) -> Result<Vec<Project>> {
    let manifests = files::find(tree, &SKIP, files::DEPTH, &|n| n == "composer.json")?;
    let mut found: Vec<Project> = manifests.iter().filter_map(|manifest| Project::open(manifest.parent()?)).collect();
    let vendors = found.iter().filter(|p| !absolute(&p.folder).starts_with(&p.vendor)).map(|p| p.vendor.clone());
    let packages: Vec<PathBuf> = vendors.chain(found.iter().flat_map(Project::installed_folders)).collect();
    found.retain(|p| !packages.iter().any(|package| absolute(&p.folder).starts_with(package)));
    Ok(found)
}

/// The folders where Composer keeps the archives of its downloads. The usual ones count also beside a
/// folder that a variable names: for the commands of a worker, that one is the empty cache of its room.
fn archives() -> Result<Vec<PathBuf>> {
    let home = scratchcrew_base::paths::home()?;
    let named = set("COMPOSER_CACHE_DIR").map(PathBuf::from).into_iter().chain(set("COMPOSER_HOME").map(|folder| Path::new(&folder).join("cache")));
    let usual = [set("XDG_CACHE_HOME").map_or(home.join(".cache"), PathBuf::from).join("composer"), home.join(".composer/cache")];
    Ok(named.chain(usual).map(|cache| cache.join("files")).collect())
}

fn hash(text: &str) -> String {
    registry::hex(ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, text.as_bytes()).as_ref())
}

/// The place of the unpacked archive of a package. The address of an archive names its commit, so two
/// sources of one version have two places.
fn unpacked(at: &Place, package: &Package, archive: &Code) -> PathBuf {
    let version: String = package.version.chars().map(|c| if c.is_ascii_alphanumeric() || "._".contains(c) { c } else { '-' }).collect();
    at.cache.join("packages").join(format!("{}@{version}-{}", package.name.replace('/', "+"), mark(&hash(&archive.url))))
}

/// Unpack the archive of a package. Most archives hold one folder with all files.
fn unpack(archive: &Path, folder: &Path) -> Result<PathBuf> {
    let names = registry::zip_names(archive)?;
    let tops: BTreeSet<Option<&str>> = names.iter().map(|name| name.split_once('/').map(|(top, _)| top)).collect();
    let has_top = tops.len() == 1 && !tops.contains(&None);
    registry::unpack(archive, folder, usize::from(has_top), registry::LARGEST_SOURCE)
}

/// The sources of a package without a vendor folder: an archive that this provider or Composer
/// downloaded before. Composer names an archive by its address alone, so only an address that means
/// the same everywhere counts.
fn downloaded(at: &Place, package: &Package) -> Result<Option<PathBuf>> {
    let Some(dist) = package.dist.as_ref().filter(|dist| dist.kind == "zip" && is_public_site(&dist.url)) else { return Ok(None) };
    let folder = unpacked(at, package, dist);
    if folder.is_dir() {
        return Ok(Some(folder));
    }
    let file = Path::new(&package.name).join(format!("{}.zip", hash(&dist.url)));
    let Some(archive) = archives()?.into_iter().map(|cache| cache.join(&file)).find(|archive| archive.is_file()) else { return Ok(None) };
    Ok(unpack(&archive, &folder).inspect_err(|e| eprintln!("the archive of {} in the cache of Composer is not read: {e:#}", package.name)).ok())
}

fn bare(name: &str, version: &str) -> Library {
    Library { ecosystem: "composer".into(), name: name.into(), version: version.into(), include: strings(&[".php", ".inc", ".md", "composer.json"]), ..Default::default() }
}

fn library(package: &Package, exact: Exact) -> Library {
    let (import, import_skip) = package.import().unzip();
    Library { import, import_skip: import_skip.unwrap_or_default(), of_tree: exact.of_tree, ..bare(&package.name, &exact.version) }
}

/// A package of a lock file, with its sources or the reason why there are none.
fn locked(at: &Place, project: &Project, package: &Package) -> Result<Library> {
    let library = library(package, package.exact(&at.tree));
    let source = match project.folder_of(package, &at.tree) {
        Some(folder) => Some(folder),
        None => downloaded(at, package)?,
    };
    if source.is_some() {
        return Ok(Library { source, ..library });
    }
    if package.kind == "metapackage" {
        return Ok(Library { missing: Some("it only names other packages and has no files".into()), ..library });
    }
    let missing = match project.installed.get(&package.name) {
        Some(other) if !other.is_same(package, &at.tree) => format!("composer.lock asks for another version or commit than the installed {}", other.version),
        _ => "not installed".to_string(),
    };
    Ok(Library { missing: Some(missing), download: Some("run: composer install".into()), ..library })
}

/// A package that a project names, and no lock file pins.
fn unlocked(projects: &[Project], name: &str) -> Library {
    let broken = projects.iter().filter(|p| p.named().any(|n| n == name)).find_map(|p| p.broken_lock.clone());
    let (missing, download) = match broken {
        Some(reason) => (reason, None),
        None => ("no composer.lock of the project names it".into(), Some("run: composer update".into())),
    };
    Library { direct: true, missing: Some(missing), download, ..bare(name, "missing") }
}

/// The lowest version that a constraint such as `^8.2 || ~8.4.1` or `>=8.1 <8.4` allows, as its first
/// two numbers. The code must run with it, so a function that came later is none for this code.
fn lowest(constraint: &str) -> Option<String> {
    static TERM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(<=?|!=|<>)?\s*v?(\d+(?:\.\d+)*)").expect("the pattern is valid"));
    let allowed = TERM.captures_iter(constraint).filter(|c| c.get(1).is_none()).map(|c| numbers(&c[2]));
    let two = |version: Vec<u64>| format!("{}.{}", version.first().unwrap_or(&0), version.get(1).unwrap_or(&0));
    allowed.min().map(two)
}

/// The PHP of the projects: the platform that one sets for Composer, else the lowest version that it
/// allows, else the installed PHP.
fn php_version(projects: &[Project]) -> Option<String> {
    let of = |project: &Project| project.manifest.config.platform.php.as_ref().or(project.manifest.require.get("php")).and_then(|c| lowest(c));
    let installed = || tool::which("php").and_then(|php| lowest(&tool::ask(&php, &["-n", "-r", "echo PHP_VERSION;"], &[])));
    projects.iter().filter_map(of).max_by_key(|version| numbers(version)).or_else(installed)
}

/// The signature files of PHP: the release that the project installed, else the one that an earlier build
/// got, else during a build the newest one. Each release describes all versions of PHP.
fn stubs(at: &Place, projects: &[Project]) -> Result<Option<(Exact, PathBuf)>> {
    for project in projects {
        if let Some(package) = project.locked.iter().find(|p| p.name == STUBS)
            && let Some(folder) = project.folder_of(package, &at.tree)
        {
            return Ok(Some((package.exact(&at.tree), folder)));
        }
    }
    // Only releases of Packagist lie here, each in a folder with the name of its version. The folder of an
    // unpack that is not finished starts with a dot, so its name is not `safe`.
    let own = at.cache.join("stubs");
    let kept = files::entries(&own, safe).into_iter().filter(|folder| folder.is_dir());
    if let Some(newest) = kept.max_by_key(|folder| numbers(&files::name(folder))) {
        return Ok(Some((Exact::release(&files::name(&newest)), newest)));
    }
    if at.build_in.is_none() {
        return Ok(None);
    }
    let releases = releases(STUBS)?.with_context(|| format!("Packagist has no package {STUBS}"))?;
    let newest = newest(&releases).with_context(|| format!("Packagist has no release of {STUBS}"))?;
    if !safe(&newest.version) {
        bail!("Packagist gives {STUBS} a strange version: {}", newest.version);
    }
    Ok(Some((Exact::release(&newest.version), download(newest, &own.join(&newest.version))?)))
}

/// The entry of what comes with PHP and its extensions. Its version names the PHP of the project and the
/// release of the signature files.
fn standard(at: &Place, projects: &[Project]) -> Library {
    let php = php_version(projects).unwrap_or("unknown".into());
    let entry = Library { ecosystem: "php".into(), name: "std".into(), standard: true, direct: true, include: strings(&[".php"]), ..Default::default() };
    match stubs(at, projects).inspect_err(|e| eprintln!("cannot get the signature files of PHP: {e:#}")).ok().flatten() {
        Some((release, folder)) => {
            let parts = files::entries(&folder, |name| name != HINTS).into_iter().filter(|part| part.is_dir()).map(|part| PathBuf::from(files::name(&part))).collect();
            Library { version: format!("{php}-stubs-{}", release.version.trim_start_matches('v')), of_tree: release.of_tree, source: Some(folder), parts, ..entry }
        }
        None => Library {
            version: php,
            missing: Some(format!("PHP has its functions in C, and the package {STUBS} with their signatures is not here")),
            download: Some("run once in the repository: scratchcrew index --build".into()),
            ..entry
        },
    }
}

fn release_list(name: &str) -> Address {
    Address::new(&set("SCRATCHCREW_PACKAGIST_URL").unwrap_or("https://repo.packagist.org".into())).at(format!("p2/{name}.json"))
}

/// All tagged releases of a package. None if Packagist does not have it. Packagist writes for each release
/// only what differs from the one before, and marks a field that the release does not have.
fn releases(name: &str) -> Result<Option<Vec<Package>>> {
    #[derive(Deserialize)]
    struct Answer {
        packages: BTreeMap<String, Vec<serde_json::Map<String, serde_json::Value>>>,
    }
    const NONE: &str = "__unset";
    let url = release_list(name);
    let Some(mut answer) = registry::json::<Answer>(&url)? else { return Ok(None) };
    let (mut whole, mut found) = (serde_json::Map::new(), Vec::new());
    for release in answer.packages.remove(name).unwrap_or_default() {
        whole.extend(release);
        whole.retain(|_, value| value.as_str() != Some(NONE));
        found.push(serde_json::from_value(serde_json::Value::Object(whole.clone())).with_context(|| format!("{url} has a release in an unknown form"))?);
    }
    Ok(Some(found))
}

/// The newest stable release, else the newest one, which Packagist lists first.
fn newest(releases: &[Package]) -> Option<&Package> {
    let stable = releases.iter().filter(|p| !p.version_normalized.contains('-') || p.version_normalized.contains("-patch"));
    stable.max_by_key(|p| numbers(&p.version_normalized)).or(releases.first())
}

/// The archive of a release of Packagist, unpacked into `folder`.
fn download(release: &Package, folder: &Path) -> Result<PathBuf> {
    let (name, version) = (&release.name, &release.version);
    let dist = zip_of(release)?;
    let archive = folder.with_file_name(format!("{}.zip", files::name(folder)));
    let checksum = dist.shasum.clone().filter(|sum| !sum.is_empty()).map(Checksum::Sha1);
    let url = Address::new(&dist.url);
    if !registry::download(&url, &archive, checksum.as_ref())? {
        bail!("there is no archive of {name} {version}: {url}");
    }
    unpack(&archive, folder)
}

fn zip_of(release: &Package) -> Result<&Code> {
    let dist = release.dist.as_ref().filter(|dist| dist.kind == "zip");
    dist.with_context(|| format!("Packagist names no zip archive of {} {}", release.name, release.version))
}

impl Provider for Php {
    fn name(&self) -> &'static str {
        "php"
    }

    fn build_files(&self) -> &'static [&'static str] {
        &["composer.json", "composer.lock"]
    }

    fn build_files_not_in(&self) -> &'static [&'static str] {
        &SKIP
    }

    fn caches(&self) -> Result<Vec<PathBuf>> {
        archives()
    }

    fn list(&self, at: &Place) -> Result<Vec<Library>> {
        let projects = projects(&at.tree)?;
        if projects.is_empty() {
            return Ok(Vec::new());
        }
        let direct: BTreeSet<&String> = projects.iter().flat_map(Project::named).collect();
        let mut known: BTreeSet<&String> = projects.iter().filter_map(|p| p.manifest.name.as_ref()).collect();
        let mut found: BTreeMap<(String, String), Library> = BTreeMap::new();
        for project in &projects {
            for package in &project.locked {
                known.extend([&package.name].into_iter().chain(package.replace.keys()).chain(package.provide.keys()));
                if project.is_own(package, &at.tree) {
                    continue;
                }
                let library = Library { direct: direct.contains(&package.name), ..locked(at, project, package)? };
                let entry = found.entry((library.name.clone(), library.version.clone())).or_insert_with(|| library.clone());
                if entry.source.is_none() {
                    *entry = library;
                }
            }
        }
        let mut libraries = vec![standard(at, &projects)];
        libraries.extend(found.into_values());
        libraries.extend(direct.difference(&known).map(|name| unlocked(&projects, name)));
        Ok(libraries)
    }

    /// The packages that a direct package requires, one level.
    fn related(&self, at: &Place) -> Result<Vec<Library>> {
        let projects = projects(&at.tree)?;
        let mut told: BTreeSet<&String> = projects.iter().flat_map(Project::named).collect();
        let direct = told.clone();
        let mut found = Vec::new();
        for project in &projects {
            let by_name: BTreeMap<&String, &Package> = project.locked.iter().map(|p| (&p.name, p)).collect();
            for package in project.locked.iter().filter(|p| direct.contains(&p.name)) {
                for used in package.require.keys().filter_map(|name| by_name.get(name)).filter(|p| !project.is_own(p, &at.tree)) {
                    if told.insert(&used.name) {
                        found.push(Library { near: Some(package.name.clone()), ..locked(at, project, used)? });
                    }
                }
            }
        }
        Ok(found)
    }

    fn origin(&self, at: &Place, library: &Library) -> Result<Origin> {
        if library.standard {
            return Ok(Origin::default());
        }
        let projects = projects(&at.tree)?;
        let pinned = projects.iter().flat_map(|p| &p.locked).find(|p| p.name == library.name && p.exact(&at.tree).version == library.version).cloned();
        let package = match pinned {
            Some(package) => Some(package),
            // `list` names a package without a lock file, and only the lock file and Packagist describe it.
            None if library.missing.is_some() => None,
            None => releases(&library.name)?.and_then(|all| all.into_iter().find(|p| same_version(&p.version, &library.version))),
        };
        let Some(package) = package else { return Ok(Origin::default()) };
        Ok(origin::of(package.source.as_ref().map(|s| s.url.as_str()), [package.support.docs.as_deref(), package.homepage.as_deref()]))
    }

    fn is_public(&self, ecosystem: &str, name: &str, version: &str) -> Result<bool> {
        if ecosystem != "composer" || !is_name(name) || !safe(version) {
            return Ok(false);
        }
        Ok(releases(name)?.is_some_and(|all| all.iter().any(|p| same_version(&p.version, version))))
    }

    /// The installed package, else the archive that Packagist names. The name is `vendor/name`, with
    /// `@version` or not.
    fn resolve(&self, at: &Place, name: &str, version: Option<&str>) -> Result<Option<Library>> {
        let (name, given) = at_version(name);
        let (name, version) = (name.to_lowercase(), version.or(given));
        if !is_name(&name) {
            return Ok(None);
        }
        if let Some(version) = version.filter(|v| !safe(v)) {
            bail!("give an exact version of {name}, such as 1.2.3, not {version}");
        }
        let projects = projects(&at.tree)?;
        let mut pinned = None;
        for project in &projects {
            for package in project.locked.iter().filter(|p| p.name == name && version.is_none_or(|v| same_version(&p.version, v))) {
                if project.is_own(package, &at.tree) {
                    bail!("{name} is a folder of the repository, and the index has its code from there");
                }
                let library = locked(at, project, package)?;
                if library.source.is_some() {
                    return Ok(Some(library));
                }
                pinned = Some(package);
            }
        }
        let Some(releases) = releases(&name)? else { bail!("Packagist has no package {name}: {}", release_list(&name)) };
        let wanted = version.or(pinned.map(|p| p.version.as_str()));
        let release = match wanted {
            Some(wanted) => releases.iter().find(|p| same_version(&p.version, wanted)),
            None => newest(&releases),
        };
        let Some(release) = release else { bail!("Packagist has no release {} of {name}: {}", wanted.unwrap_or_default(), release_list(&name)) };
        // A project can take a fork or a changed copy of a package under the same version.
        if pinned.is_some_and(|p| p.reference().is_none() || p.reference() != release.reference()) {
            bail!("composer.lock pins {name} {} to another commit than Packagist has. Run: composer install", release.version);
        }
        if !safe(&release.version) {
            bail!("Packagist gives {name} a strange version: {}", release.version);
        }
        Ok(Some(Library { source: Some(download(release, &unpacked(at, release, zip_of(release)?))?), ..library(release, Exact::release(&release.version)) }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_name_has_a_vendor_and_no_way_out() {
        for (name, good) in [
            ("monolog/monolog", true),
            ("a.b/c_d-e", true),
            ("ext-json", false),
            ("php", false),
            ("a/b/c", false),
            ("../b", false),
            ("a/..", false),
            ("@scope/x", false),
            ("a/", false),
        ] {
            assert_eq!(is_name(name), good, "{name}");
        }
    }

    #[test]
    fn the_lowest_php_of_a_constraint_is_the_one_that_the_code_must_run_with() {
        for (constraint, version) in [
            ("^8.2", Some("8.2")),
            ("8.3.14", Some("8.3")),
            (">= 8.1 <8.4", Some("8.1")),
            ("<8.4 >=8.1", Some("8.1")),
            ("~8.3.0 || ~8.2.0", Some("8.2")),
            ("^8.4|^7.10|^7.9", Some("7.9")),
            ("8.1 - 8.3", Some("8.1")),
            ("8.*", Some("8.0")),
            (">=8.1,!=8.0.3", Some("8.1")),
            ("^8", Some("8.0")),
            ("*", None),
            ("<8.4", None),
        ] {
            assert_eq!(lowest(constraint).as_deref(), version, "{constraint}");
        }
    }

    fn package(text: &str) -> Package {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn a_field_in_the_empty_form_of_php_hides_no_other_field() {
        let manifest: Manifest =
            serde_json::from_str(r#"{"name":"a/b","require":[],"require-dev":{"c/d":"1"},"config":{"vendor-dir":"lib","platform":{"php":false,"ext-x":false}}}"#).unwrap();
        assert!(manifest.require.is_empty() && manifest.config.platform.php.is_none());
        assert_eq!((manifest.require_dev.len(), manifest.config.vendor_dir.as_deref()), (1, Some("lib")));
        let package = package(r#"{"name":"a/b","version":"1","require":[],"autoload":[],"support":[],"replace":{"c/d":"self.version"}}"#);
        assert!(package.autoload.spaces.is_empty() && package.support.docs.is_none() && package.replace.contains_key("c/d"));
    }

    #[test]
    fn a_version_names_one_content() {
        let version =
            |code: &str, version: &str| package(&format!(r#"{{"name":"a/b","version":"{version}","notification-url":"{PACKAGIST}",{code}}}"#)).exact(Path::new("/w/one")).version;
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let site = &format!(r#""dist":{{"type":"zip","url":"https://api.github.com/repos/a/b/zipball/{sha}","reference":"{sha}","shasum":""}}"#);
        assert_eq!(version(site, "v1.2.0"), "v1.2.0");
        assert_eq!(version(r#""type":"metapackage""#, "v1.2.0"), "v1.2.0", "it has no code");
        assert_eq!(version(site, "dev-main"), "dev-main#0123456789ab");
        assert_eq!(version(site, "2.x-dev"), "2.x-dev#0123456789ab");
        for (place, url) in [("dist", "artifacts/b.zip"), ("dist", "http://localhost:8000/b.zip"), ("source", "./libs/b")] {
            assert_eq!(version(&format!(r#""{place}":{{"type":"x","url":"{url}","reference":"{sha}"}}"#), "1.0.0"), "1.0.0#0123456789ab", "{url}");
        }
    }

    #[test]
    fn a_package_belongs_to_one_work_tree_exactly_if_its_version_differs_in_another_one() {
        let sha = "0123456789abcdef0123456789abcdef01234567";
        for (code, of_tree) in [
            (r#""dist":{"type":"path","url":"../b","reference":"SHA"}"#, true),
            (r#""dist":{"type":"zip","url":"dist/b.zip"}"#, true),
            (r#""dist":{"type":"zip","url":"http://localhost:8000/b.zip","reference":"stable"}"#, true),
            (r#""type":"library""#, true),
            (r#""dist":{"type":"zip","url":"dist/b.zip","shasum":"SHA"}"#, false),
            (r#""source":{"type":"git","url":"../b","reference":"SHA"}"#, false),
            (r#""dist":{"type":"zip","url":"https://packages.example/b.zip"}"#, false),
        ] {
            let package = package(&format!(r#"{{"name":"a/b","version":"1.0.0",{}}}"#, code.replace("SHA", sha)));
            let (one, two) = (package.exact(Path::new("/w/one")), package.exact(Path::new("/w/two")));
            assert_eq!((one.of_tree, one.version != two.version), (of_tree, of_tree), "{code}");
        }
    }

    #[test]
    fn a_package_with_one_namespace_has_an_import_line() {
        let import = |autoload: &str| package(&format!(r#"{{"name":"a/b","version":"1","autoload":{autoload}}}"#)).import();
        assert_eq!(import(r#"{"psr-4":{"Monolog\\":"src/Monolog"}}"#), Some(("use Monolog\\{folder\\}\\{name};".into(), 2)));
        assert_eq!(import(r#"{"psr-4":{"Symfony\\Component\\Console\\":""}}"#), Some(("use Symfony\\Component\\Console\\{folder\\}\\{name};".into(), 0)));
        assert_eq!(import(r#"{"psr-4":{"A\\":["./src/"]}}"#), Some(("use A\\{folder\\}\\{name};".into(), 1)));
        for none in [r#"{"psr-4":{"A\\":"a","B\\":"b"}}"#, r#"{"psr-4":{"A\\":["a","b"]}}"#, r#"{"psr-4":[]}"#, r#"{"classmap":["src/"]}"#, "[]"] {
            assert_eq!(import(none), None, "{none}");
        }
    }

    #[test]
    fn the_newest_release_is_a_stable_one_if_there_is_one() {
        let of = |versions: &[&str]| versions.iter().map(|v| package(&format!(r#"{{"name":"a/b","version":"{v}","version_normalized":"{v}"}}"#))).collect::<Vec<_>>();
        let newest = |versions: &[&str]| newest(&of(versions)).map(|p| p.version.clone());
        assert_eq!(newest(&["3.0.0.0-RC1", "2.9.0.0", "2.10.0.0", "1.0.0.0"]).as_deref(), Some("2.10.0.0"));
        assert_eq!(newest(&["1.0.0.0", "1.0.0.0-patch2"]).as_deref(), Some("1.0.0.0-patch2"));
        assert_eq!(newest(&["0.2.0.0-RC1", "0.2.0.0-beta3"]).as_deref(), Some("0.2.0.0-RC1"));
        assert_eq!(newest(&[]), None);
    }
}
