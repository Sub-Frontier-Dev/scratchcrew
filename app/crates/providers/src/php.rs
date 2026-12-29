//! PHP: the packages that `composer.lock` pins, as Composer installed them, and signature files of
//! the functions and classes that come with PHP. It never runs Composer, because Composer runs
//! plugins and scripts of the project and writes into its folder.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use scratchcrew_sandbox::nuget::is_public_site;
use scratchcrew_sandbox::sandbox::absolute;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};

use super::asked::{Form, Refused};
use super::downloads::Shelf;
use super::edited::{self, Edits};
use super::exact::{Exact, has_content, hash, is_digest, is_meant, mark, may_ask_registry, released};
use super::registry::{self, Address, Checksum};
use super::{Owners, Place, Provider, add_unlisted, files, is_word, numbers, origin, reads, strings, version_managers};
use archive::Key;
use scratchcrew_index::index::provider::{InstallNote, Library, Origin};
use servers::{Repositories, Servers};

mod archive;
mod servers;
mod version;

pub(crate) struct Php;

const SKIP: [&str; 4] = ["vendor", "node_modules", "target", files::DEPS_OF_CMAKE];
/// PHP has its own functions in C. This package has their signatures and descriptions as PHP files.
const STUBS: &str = "jetbrains/phpstorm-stubs";
/// The folder of [`STUBS`] with hints that only an editor uses.
const HINTS: &str = "meta";
/// Composer writes this address into its files for each package that Packagist gave.
const PACKAGIST: &str = "https://packagist.org/downloads/";

/// The file in the vendor folder in which Composer notes what it installed: see [`Installed`].
static INSTALLED: InstallNote = InstallNote {
    manifest: Cow::Borrowed("composer.json"),
    chosen: Cow::Borrowed(&[Cow::Borrowed("config"), Cow::Borrowed("vendor-dir")]),
    variable: Cow::Borrowed("COMPOSER_VENDOR_DIR"),
    usual: Cow::Borrowed("vendor"),
    file: Cow::Borrowed("composer/installed.json"),
    packages: Cow::Borrowed("packages"),
    folder: Cow::Borrowed("install-path"),
    name: Cow::Borrowed("name"),
};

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
    #[serde(deserialize_with = "or_empty")]
    repositories: Repositories,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct Config {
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
    #[serde(rename = "require-dev", deserialize_with = "or_empty")]
    require_dev: Constraints,
    #[serde(deserialize_with = "or_empty")]
    conflict: Constraints,
    #[serde(deserialize_with = "or_empty")]
    suggest: Constraints,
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
    /// The mirrors that Composer asks before the address, also those from the settings of the user.
    #[serde(deserialize_with = "or_empty")]
    mirrors: Vec<serde::de::IgnoredAny>,
}

impl Code {
    /// The checksum or the commit, which names the content. The reference can also be any word that a
    /// `composer.json` gives, and for a folder it is only a hash of the `composer.json` in it.
    fn content(&self) -> Option<&str> {
        let names_content = |text: &&String| self.kind != "path" && is_digest(text);
        self.shasum.iter().chain(&self.reference).find(names_content).map(String::as_str)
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

    /// True if Packagist gave it, so Packagist knows its name. See [`Servers::signed`]. A mirror copies the
    /// sign of Packagist, but Packagist itself names no mirrors.
    fn is_of_packagist(&self) -> bool {
        let has_mirror = [&self.dist, &self.source].into_iter().flatten().any(|code| !code.mirrors.is_empty());
        self.notification_url.as_deref() == Some(PACKAGIST) && !has_mirror
    }

    /// The other packages that its manifest names.
    fn others(&self) -> impl Iterator<Item = &String> {
        let tables = [&self.require, &self.require_dev, &self.conflict, &self.suggest, &self.replace, &self.provide];
        tables.into_iter().flat_map(BTreeMap::keys)
    }

    /// The version as the index names it. Only a release of Packagist is the same package in each
    /// repository.
    fn exact(&self, tree: &Path) -> Exact {
        let code = self.code();
        if self.is_of_packagist() && !self.is_branch() && code.is_none_or(|code| is_public_site(&code.url)) {
            return Exact::release(&self.version);
        }
        Exact::marked(&self.version, code.and_then(Code::content), code.map_or("", |code| &code.url), tree)
    }

    /// True for a version as a person writes it, or as the index names it.
    fn has_version(&self, wanted: &str, tree: &Path) -> bool {
        is_meant(wanted, &self.exact(tree).version, same_version)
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

/// The file in which Composer notes what it installed. Composer 1 writes the list alone and no folder, as it puts each
/// package into the folder with its name.
#[derive(Deserialize)]
#[serde(untagged)]
enum Installed {
    WithFolders { packages: Vec<Package> },
    Plain(Vec<Package>),
}

impl Installed {
    fn packages(self) -> Vec<Package> {
        match self {
            Installed::WithFolders { packages } => packages,
            Installed::Plain(packages) => packages.into_iter().map(|package| Package { install_path: Some(Path::new("..").join(&package.name)), ..package }).collect(),
        }
    }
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
    servers: Servers,
}

impl Project {
    fn open(folder: &Path) -> Option<Project> {
        let mut manifest: Manifest = or_missing(read(&folder.join("composer.json")))?;
        let servers = Servers::of(std::mem::take(&mut manifest.repositories));
        let vendor = INSTALLED.packages_of(folder);
        let lock = read::<Lock>(&folder.join("composer.lock"));
        let broken_lock = lock.as_ref().err().map(|e| format!("composer.lock is not read: {}", e.root_cause()));
        let lock = or_missing(lock).unwrap_or_default();
        let locked = lock.packages.into_iter().chain(lock.packages_dev.unwrap_or_default()).filter(|p| is_name(&p.name) && !p.version.is_empty());
        let locked = locked.map(|p| servers.signed(p)).collect();
        let installed = or_missing(read(&vendor.join(&*INSTALLED.file))).map_or(Vec::new(), Installed::packages);
        let installed = installed.into_iter().map(|p| (p.name.clone(), servers.signed(p))).collect();
        Some(Project { folder: folder.to_path_buf(), manifest, locked, broken_lock, vendor, installed, servers })
    }

    /// The packages that the project names itself, without PHP and its extensions.
    fn named(&self) -> impl Iterator<Item = &String> {
        self.manifest.require.keys().chain(self.manifest.require_dev.keys()).filter(|name| is_name(name))
    }

    /// True if the project has the package, also if no lock file pins it.
    fn uses(&self, name: &str) -> bool {
        self.named().any(|named| named.eq_ignore_ascii_case(name)) || self.installed.keys().any(|installed| installed.eq_ignore_ascii_case(name))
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
    let manifests = files::of_project(tree, &SKIP, files::DEPTH, &|n| n == "composer.json")?;
    let mut found: Vec<Project> = manifests.iter().filter_map(|manifest| Project::open(manifest.parent()?)).collect();
    let vendors = found.iter().filter(|p| !absolute(&p.folder).starts_with(&p.vendor)).map(|p| p.vendor.clone());
    let packages: Vec<PathBuf> = vendors.chain(found.iter().flat_map(Project::installed_folders)).collect();
    found.retain(|p| !packages.iter().any(|package| absolute(&p.folder).starts_with(package)));
    Ok(found)
}

/// A version as a part of the name of a folder.
fn as_part(version: &str) -> String {
    version.chars().map(|c| if c.is_ascii_alphanumeric() || "._".contains(c) { c } else { '-' }).collect()
}

/// The sources of a package of Packagist without a vendor folder: an archive that this provider or Composer
/// downloaded before. Composer names an archive by its address alone, so only an address that means
/// the same everywhere counts.
fn downloaded(at: &Place, package: &Package) -> Result<Option<PathBuf>> {
    let Some(dist) = package.dist.as_ref().filter(|dist| dist.kind == "zip" && is_public_site(&dist.url)) else { return Ok(None) };
    // The address of the archive names its commit, so two sources of one version have two places.
    let folder = Shelf::named(&at.cache, "composer", &dist.url).place(&package.name, &as_part(&package.version));
    if folder.is_dir() {
        return Ok(Some(folder));
    }
    let Some(archive) = archive::kept(&package.name, &dist.kind, &dist.url)? else { return Ok(None) };
    let unpacked = archive::tops(&archive).and_then(|tops| registry::unpack(&archive, &folder, tops, registry::LARGEST_SOURCE));
    Ok(unpacked.inspect_err(|e| eprintln!("the archive of {} in the cache of Composer is not read: {e:#}", package.name)).ok())
}

fn bare(name: &str, version: &str) -> Library {
    Library { ecosystem: "composer".into(), name: name.into(), version: version.into(), include: strings(&[".php", ".inc", ".md", "composer.json"]), ..Default::default() }
}

fn library(package: &Package, exact: Exact) -> Library {
    let (import, import_skip) = package.import().unzip();
    Library { import, import_skip: import_skip.unwrap_or_default(), of_tree: exact.of_tree, public: exact.public, ..bare(&package.name, &exact.version) }
}

/// A package of a lock file, with its sources or the reason why there are none.
fn locked(at: &Place, project: &Project, package: &Package, edits: &mut Edits) -> Result<Library> {
    let installed = project.folder_of(package, &at.tree);
    let mut library = library(package, package.exact(&at.tree));
    if let Some(folder) = &installed {
        let note = project.vendor.join(&*INSTALLED.file);
        library = edits.checked(library, &edited::Package { version: &package.version, folder, manifest: "composer.json", packages: &project.vendor, note: Some(&note) });
    }
    let source = match installed {
        Some(folder) => Some(folder),
        None if package.is_of_packagist() => downloaded(at, package)?,
        None => None,
    };
    if source.is_some() {
        return Ok(Library { source, ..library });
    }
    if package.kind == "metapackage" {
        return Ok(Library { without_code: true, missing: Some("it only names other packages and has no files".into()), ..library });
    }
    if !package.is_of_packagist()
        && let Some(key) = Key::of(package)
    {
        return Ok(Library { fetch: Some(key.text()?), ..library });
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
    if let Some(newest) = shelf(at).held(STUBS).into_iter().max_by_key(|(exact, _)| numbers(released(&exact.version))) {
        return Ok(Some(newest));
    }
    if at.build_in.is_none() {
        return Ok(None);
    }
    let releases = releases(STUBS)?.with_context(|| format!("Packagist has no package {STUBS}"))?;
    let newest = newest(&releases).with_context(|| format!("Packagist has no release of {STUBS}"))?;
    if !safe(&newest.version) {
        bail!("Packagist gives {STUBS} a strange version: {}", newest.version);
    }
    download(at, newest, STUBS).map(Some)
}

/// The entry of what comes with PHP and its extensions. Its version names the PHP of the project and the
/// release of the signature files.
fn standard(at: &Place, projects: &[Project]) -> Library {
    let php = version::of(projects, &at.tree).unwrap_or("unknown".into());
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

fn server() -> Address {
    Address::of_registry("SCRATCHCREW_PACKAGIST_URL", "https://repo.packagist.org")
}

fn shelf(at: &Place) -> Shelf {
    Shelf::of(&at.cache, "packagist", &server())
}

fn release_list(name: &str) -> Address {
    server().at(format!("p2/{name}.json"))
}

/// All tagged releases of a package. None if Packagist does not have it.
fn releases(name: &str) -> Result<Option<Vec<Package>>> {
    registry::json::<servers::Answer>(&release_list(name))?.map(|mut answer| answer.releases(name)).transpose()
}

/// The newest stable release, else the newest one, which Packagist lists first.
fn newest(releases: &[Package]) -> Option<&Package> {
    let stable = releases.iter().filter(|p| !p.version_normalized.contains('-') || p.version_normalized.contains("-patch"));
    stable.max_by_key(|p| numbers(&p.version_normalized)).or(releases.first())
}

fn chosen<'a>(releases: &'a [Package], wanted: Option<&str>, tree: &Path) -> Option<&'a Package> {
    match wanted {
        Some(wanted) => releases.iter().find(|p| p.has_version(wanted, tree)),
        None => newest(releases),
    }
}

/// The releases of a package on the servers that the projects name. None if they do not have it.
fn from_servers(projects: &[Project], name: &str) -> Result<Option<Vec<Package>>> {
    for project in projects {
        if let Some(found) = project.servers.releases(name)? {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// A package that no lock file pins, from a server that a project names. None if Packagist may learn the
/// name: no server has the package, and the project does not have it either. An error ends the search,
/// because a name of unknown source can be a private one.
fn from_server(projects: &[Project], tree: &Path, name: &str, version: Option<&str>) -> Result<Option<Library>> {
    let Some(releases) = from_servers(projects, name)? else {
        if let Some(broken) = projects.iter().find_map(|project| project.broken_lock.as_ref()) {
            bail!("{broken}. So nothing says whether {name} is a package of the project, and Packagist was not asked");
        }
        let mut locked = projects.iter().flat_map(|project| &project.locked).filter(|package| package.name == name).peekable();
        let is_locked = locked.peek().is_some();
        if let Some(package) = locked.find(|package| !package.is_of_packagist()) {
            bail!("composer.lock pins {name} {}, and no repository of the project has {}", package.exact(tree).version, version.unwrap_or("another version"));
        }
        if is_locked {
            return Ok(None);
        }
        if projects.iter().any(|project| project.uses(name)) {
            bail!("the project has {name}, and no composer.lock says where it comes from. Run: composer update");
        }
        if !projects.iter().all(|project| project.servers.leave_to_packagist(name)) {
            bail!("no repository that composer.json names has {name}, and Packagist was not asked, as the project does not take it from there");
        }
        return Ok(None);
    };
    let release = chosen(&releases, version, tree).with_context(|| format!("the repository of the project has no release {} of {name}", version.unwrap_or_default()))?;
    let key = Key::of(release)
        .with_context(|| format!("the repository of the project names no archive with a checksum or a commit for {name} {}. Run: composer update", release.version))?;
    Ok(Some(Library { fetch: Some(key.text()?), ..library(release, release.exact(tree)) }))
}

/// The archive of a release of Packagist, unpacked under the name `place`.
fn download(at: &Place, release: &Package, place: &str) -> Result<(Exact, PathBuf)> {
    let (name, version) = (&release.name, &release.version);
    let dist = zip_of(release)?;
    let archive = format!("{}@{}.zip", place.replace('/', "+"), as_part(version));
    let checksum = dist.shasum.clone().filter(|sum| !sum.is_empty()).map(Checksum::Sha1);
    let url = Address::new(&dist.url);
    let archive = shelf(at).get(&url, &archive, checksum.as_ref())?.with_context(|| format!("there is no archive of {name} {version}: {url}"))?;
    archive.unpack(place, version, archive::tops(&archive.file)?, registry::LARGEST_SOURCE)
}

fn zip_of(release: &Package) -> Result<&Code> {
    let dist = release.dist.as_ref().filter(|dist| dist.kind == "zip");
    dist.with_context(|| format!("Packagist names no zip archive of {} {}", release.name, release.version))
}

impl Provider for Php {
    fn name(&self) -> &'static str {
        "php"
    }

    fn registry(&self) -> Option<&'static str> {
        Some("composer")
    }

    fn build_files(&self) -> &'static [&'static str] {
        &["composer*.json", "composer*.lock", "patches.json", "patches.lock.json", version::FILES[0], version::FILES[1], version::FILES[2]]
    }

    /// The patches that a plugin of Composer applies to the packages, its further lists of them, and the files that
    /// choose the PHP.
    fn reads(&self, tree: &Path) -> Result<Vec<PathBuf>> {
        let from = files::of_project(tree, &SKIP, files::DEPTH, &|n| n == "composer.json" || n == "patches.json")?;
        let mut found = reads::named(tree, &from, &reads::anywhere, &|n| [".patch", ".diff", ".json"].iter().any(|end| n.ends_with(end)));
        found.extend(version_managers::reads(tree, projects(tree)?.iter().map(|project| project.folder.as_path())));
        Ok(found)
    }

    fn build_files_not_in(&self) -> &'static [&'static str] {
        &SKIP
    }

    fn install_note(&self) -> Option<&'static InstallNote> {
        Some(&INSTALLED)
    }

    fn caches(&self) -> Result<Vec<PathBuf>> {
        archive::folders()
    }

    fn list(&self, at: &Place) -> Result<Vec<Library>> {
        let projects = projects(&at.tree)?;
        if projects.is_empty() {
            return Ok(Vec::new());
        }
        let direct: BTreeSet<&String> = projects.iter().flat_map(Project::named).collect();
        let mut known: BTreeSet<&String> = projects.iter().filter_map(|p| p.manifest.name.as_ref()).collect();
        let (mut found, mut edits): (BTreeMap<(String, String), Library>, _) = (BTreeMap::new(), Edits::default());
        // A name in the manifest of a public package is public already.
        let mut public = BTreeSet::new();
        for project in &projects {
            for package in &project.locked {
                known.extend([&package.name].into_iter().chain(package.replace.keys()).chain(package.provide.keys()));
                if project.is_own(package, &at.tree) {
                    continue;
                }
                let library = Library { direct: direct.contains(&package.name), ..locked(at, project, package, &mut edits)? };
                if library.public {
                    public.extend(package.others().filter(|name| is_name(name)).cloned());
                }
                let entry = found.entry((library.name.clone(), library.version.clone())).or_insert_with(|| library.clone());
                if entry.source.is_none() {
                    *entry = library;
                }
            }
        }
        // The project itself decides where these come from.
        let own = projects.iter().filter_map(|p| p.manifest.name.as_ref()).chain(direct.difference(&known).copied());
        let decided: BTreeSet<&String> = own.chain(projects.iter().flat_map(|p| &p.locked).map(|package| &package.name)).collect();
        public.retain(|name| !decided.contains(name));
        let mut libraries = vec![standard(at, &projects)];
        libraries.extend(found.into_values());
        libraries.extend(direct.difference(&known).map(|name| unlocked(&projects, name)));
        add_unlisted(self, &mut libraries, true, public);
        Ok(libraries)
    }

    /// The versions of a lock file that is older than its `composer.json`. A package that is installed in another version
    /// than the lock file has counts as not installed.
    fn refused(&self, at: &Place) -> Result<Refused> {
        let mut refused = Refused::default();
        for project in projects(&at.tree)? {
            let tables = [&project.manifest.require, &project.manifest.require_dev];
            for package in &project.locked {
                let ranges = tables.iter().flat_map(|table| table.iter()).filter(|(name, _)| name.eq_ignore_ascii_case(&package.name)).map(|(_, range)| range.as_str());
                // `dev-main as 1.0` gives a branch the number of a release.
                refused.compare(Form::Composer, &package.name, &package.version, ranges.filter(|range| !range.contains(" as ")));
            }
        }
        Ok(refused)
    }

    fn related(&self, at: &Place, owners: &Owners) -> Result<Vec<Library>> {
        let projects = projects(&at.tree)?;
        let mut told: BTreeSet<&String> = projects.iter().flat_map(Project::named).collect();
        let direct = told.clone();
        let (mut found, mut edits) = (Vec::new(), Edits::default());
        for project in &projects {
            let by_name: BTreeMap<&String, &Package> = project.locked.iter().map(|p| (&p.name, p)).collect();
            for package in project.locked.iter().filter(|p| owners.hold(&p.name, &p.version, direct.contains(&p.name))) {
                for used in package.require.keys().filter_map(|name| by_name.get(name)).filter(|p| !project.is_own(p, &at.tree)) {
                    if told.insert(&used.name) {
                        found.push(Library { near: Some(package.name.clone()), ..locked(at, project, used, &mut edits)? });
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
        // The lock file has an edited package under the version of its author.
        let is_edited = |p: &Package| library.of_tree && same_version(released(&library.version), &p.version);
        let is_package = |p: &Package| p.exact(&at.tree).version == library.version || is_edited(p);
        let pinned = projects.iter().flat_map(|p| &p.locked).find(|p| p.name == library.name && is_package(p)).cloned();
        let package = match pinned {
            Some(package) => Some(package),
            // `list` names a package without a lock file, and only the lock file and Packagist describe it.
            None if library.missing.is_some() => None,
            None if library.version.contains('#') => from_servers(&projects, &library.name)?.and_then(|all| all.into_iter().find(|p| p.exact(&at.tree).version == library.version)),
            None if at.is_private() => None,
            None => releases(&library.name)?.and_then(|all| all.into_iter().find(|p| same_version(&p.version, &library.version))),
        };
        let Some(package) = package else { return Ok(Origin::default()) };
        Ok(origin::of(package.source.as_ref().map(|s| s.url.as_str()), [package.support.docs.as_deref(), package.homepage.as_deref()]))
    }

    fn is_public(&self, ecosystem: &str, name: &str, version: &str) -> Result<bool> {
        if ecosystem != "composer" || !is_name(name) || !safe(version) {
            return Ok(false);
        }
        Ok(release_list(name).is_public() && releases(name)?.is_some_and(|all| all.iter().any(|p| same_version(&p.version, version))))
    }

    /// Write the archive of a package that Packagist does not have.
    fn fetch(&self, key: &str, target: &Path) -> Result<()> {
        serde_json::from_str::<Key>(key).context("the key names no archive of a package")?.fetch(target)
    }

    /// The installed package, else the archive that a server of the project or Packagist names. The name is
    /// `vendor/name`.
    fn resolve(&self, at: &Place, name: &str, version: Option<&str>) -> Result<Option<Library>> {
        let name = name.to_lowercase();
        if !is_name(&name) {
            return Ok(None);
        }
        if let Some(version) = version.filter(|v| !safe(released(v))) {
            bail!("give an exact version of {name}, such as 1.2.3, not {version}");
        }
        let projects = projects(&at.tree)?;
        let (mut pinned, mut edits) = (None, Edits::default());
        for project in &projects {
            for package in project.locked.iter().filter(|p| p.name == name && version.is_none_or(|v| same_version(released(v), &p.version))) {
                if project.is_own(package, &at.tree) {
                    bail!("{name} is a folder of the repository, and the index has its code from there");
                }
                let library = locked(at, project, package, &mut edits)?;
                if version.is_some_and(|asked| !has_content(asked, &library.version)) {
                    continue;
                }
                if library.source.is_some() || library.fetch.is_some() {
                    return Ok(Some(library));
                }
                if !package.is_of_packagist() {
                    bail!("{name} is not from Packagist, and it has no sources here: {}. Run: composer install", library.missing.unwrap_or_default());
                }
                pinned = Some(package);
            }
        }
        if pinned.is_none()
            && let Some(library) = from_server(&projects, &at.tree, &name, version)?
        {
            return Ok(Some(library));
        }
        // Packagist signed a pinned package, so it knows the name, also if the code comes from another address.
        may_ask_registry(&at.unless(pinned.is_some()), &name, version)?;
        let Some(releases) = releases(&name)? else { bail!("Packagist has no package {name}: {}", release_list(&name)) };
        let wanted = version.or(pinned.map(|p| p.version.as_str()));
        let Some(release) = chosen(&releases, wanted, &at.tree) else { bail!("Packagist has no release {} of {name}: {}", wanted.unwrap_or_default(), release_list(&name)) };
        // A project can take a fork or a changed copy of a package under the same version.
        if pinned.is_some_and(|p| p.reference().is_none() || p.reference() != release.reference()) {
            bail!("composer.lock pins {name} {} to another commit than Packagist has. Run: composer install", release.version);
        }
        if !safe(&release.version) {
            bail!("Packagist gives {name} a strange version: {}", release.version);
        }
        // Packagist follows a tag that moves, and then the version has another commit, which the address names.
        let place = format!("{name}-{}", mark(&hash(&zip_of(release)?.url)));
        let (exact, folder) = download(at, release, &place)?;
        Ok(Some(Library { source: Some(folder), ..library(release, exact) }))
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

    fn package(text: &str) -> Package {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn a_field_in_the_empty_form_of_php_hides_no_other_field() {
        let manifest: Manifest =
            serde_json::from_str(r#"{"name":"a/b","require":[],"require-dev":{"c/d":"1"},"config":{"vendor-dir":"lib","platform":{"php":false,"ext-x":false}}}"#).unwrap();
        assert!(manifest.require.is_empty() && manifest.config.platform.php.is_none());
        assert_eq!(manifest.require_dev.len(), 1);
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
        let mirror = site.replace(r#""shasum""#, r#""mirrors":[{"url":"http://localhost:8000/%package%/%reference%.%type%","preferred":true}],"shasum""#);
        assert_eq!(version(&mirror, "v1.2.0"), "v1.2.0#0123456789ab", "a mirror can have another content");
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
            (r#""dist":{"type":"zip","url":"https://packages.example/latest.zip"}"#, true),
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
