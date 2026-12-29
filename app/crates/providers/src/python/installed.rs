//! The installed packages of Python: name, version, metadata, and the entries of their folder of
//! packages that hold the source files of each. The RECORD file of a package names its files. The
//! packages come from a `site-packages` folder on this computer, or from the report of pip in a
//! build (`build.rs`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::locks::Project;
use super::{caches, plain, required_name};
use crate::edited;
use crate::exact::Exact;
use crate::files;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// A package in a folder of packages.
#[derive(Serialize, Deserialize)]
pub(super) struct Package {
    /// The name in the form of [`plain`].
    pub(super) name: String,
    pub(super) version: String,
    /// The version that the index gives it.
    pub(super) exact: Exact,
    /// Its code is in the work tree, so the index has it from there.
    #[serde(default)]
    pub(super) own: bool,
    /// Its folder with the metadata. Its parent is the folder of the packages.
    pub(super) info: PathBuf,
    /// The entries of the folder of the packages that hold its source files. None if its list of files
    /// could not be read.
    pub(super) parts: Option<Vec<PathBuf>>,
    pub(super) about: Metadata,
}

impl Package {
    /// The package with the metadata in `info`, without its entries. `direct` is its `direct_url.json`.
    pub(super) fn new(project: &Project, version: &str, info: PathBuf, about: Metadata, name: &str, direct: Option<&Direct>) -> Package {
        let name = plain(name);
        let own = direct.is_some_and(|direct| direct.is_folder_in(project.tree));
        // The index takes no files of it from here, so nothing of one work tree can reach another one.
        let exact = if own { Exact::plain(version) } else { project.exact(&name, version, direct) };
        Package { exact, name, version: version.into(), own, info, parts: None, about }
    }

    /// The package with the origin that a cache proves for the files in its `record`, if no lock file has the
    /// package. Without a proof, the version has a mark of these files: the settings of the user can name a
    /// mirror, which can have another content under the same version. None stands for a record that could not
    /// be read.
    pub(super) fn by_record(self, record: Option<&str>) -> Package {
        if self.own || self.exact != Exact::plain(&self.version) {
            return self;
        }
        let content = record.and_then(checksums);
        let is_release = content.as_ref().is_some_and(|content| caches::gave(&self.name, &self.version, content));
        let exact = if is_release { Exact::release(&self.version) } else { Exact::marked(&self.version, content.as_deref(), "", &self.info) };
        Package { exact, ..self }
    }
}

/// `direct_url.json` in the metadata of a package. An installer writes it only for a package that did
/// not come from a package index: one from an address, a repository or a folder.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Direct {
    url: String,
    vcs_info: Vcs,
    archive_info: Archive,
    /// It is there only for a folder.
    dir_info: Option<serde::de::IgnoredAny>,
}

impl Direct {
    pub(super) fn url(&self) -> &str {
        &self.url
    }

    /// The commit or the checksum of the package.
    pub(super) fn content(&self) -> Option<&str> {
        self.vcs_info.commit_id.as_ref().or_else(|| self.archive_info.hashes.get("sha256")).map(String::as_str)
    }

    fn is_folder_in(&self, tree: &Path) -> bool {
        let folder = self.dir_info.as_ref().and_then(|_| url::Url::parse(&self.url).ok()?.to_file_path().ok());
        folder.is_some_and(|folder| folder.starts_with(tree) || folder.canonicalize().is_ok_and(|folder| folder.starts_with(tree)))
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Vcs {
    commit_id: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Archive {
    hashes: BTreeMap<String, String>,
}

/// The fields of the metadata of a package that the provider reads, with the names that `pip inspect`
/// gives them.
#[derive(Serialize, Deserialize, Default)]
pub(super) struct Metadata {
    #[serde(default)]
    pub(super) name: String,
    #[serde(default)]
    pub(super) version: String,
    #[serde(default)]
    requires_dist: Vec<String>,
    #[serde(default)]
    project_url: Vec<String>,
    #[serde(default)]
    home_page: Option<String>,
}

impl Metadata {
    /// The fields of a METADATA file. They stand in its head, which ends at the first empty line.
    pub(super) fn from_text(text: &str) -> Metadata {
        let mut about = Metadata::default();
        for (field, value) in text.lines().take_while(|l| !l.is_empty()).filter_map(|l| l.split_once(':')) {
            let value = value.trim().to_string();
            match field {
                "Name" => about.name = value,
                "Version" => about.version = value,
                "Requires-Dist" => about.requires_dist.push(value),
                "Project-URL" => about.project_url.push(value),
                "Home-page" => about.home_page = Some(value),
                _ => {}
            }
        }
        about
    }

    /// The packages that it requires, by their plain names. The requirements of an extra do not count.
    pub(super) fn requires(&self) -> impl Iterator<Item = String> + '_ {
        self.requires_dist.iter().filter(|l| !l.contains("extra ==")).filter_map(|l| required_name(l))
    }

    /// The addresses that it names, with their labels in small letters.
    pub(super) fn urls(&self) -> Vec<(String, String)> {
        let labeled = self.project_url.iter().filter_map(|u| u.split_once(',')).map(|(label, url)| (label.trim().to_lowercase(), url.trim().to_string()));
        let home = self.home_page.iter().map(|h| h.trim()).filter(|h| !h.is_empty()).map(|h| ("home-page".to_string(), h.to_string()));
        labeled.chain(home).collect()
    }
}

/// The packages of a folder of packages on this computer. A package without a RECORD lists no files.
pub(super) fn installed(site: &Path, project: &Project) -> Vec<Package> {
    let of = |info: PathBuf| {
        let folder = files::name(&info);
        let (name, version) = folder.trim_end_matches(".dist-info").split_once('-')?;
        // A package without metadata says no more than the name of its folder.
        let about = files::text(&info.join("METADATA")).map(|t| Metadata::from_text(&t)).unwrap_or_default();
        let record = files::text(&info.join("RECORD")).unwrap_or_default();
        // A file that cannot be read still says that the package came from no index.
        let direct = files::text(&info.join("direct_url.json")).ok().map(|t| serde_json::from_str::<Direct>(&t).unwrap_or_default());
        Some((Package::new(project, version, info.clone(), about, name, direct.as_ref()).by_record(Some(&record)), record))
    };
    let found: Vec<(Package, String)> = files::entries(site, |n| n.ends_with(".dist-info")).into_iter().filter_map(of).collect();
    let changed = changed(site, &found.iter().map(|(_, record)| record.as_str()).collect::<Vec<_>>());
    let with_files = |(mut package, record): (Package, String)| {
        let files = owned(&record);
        if !package.own && files.iter().any(|file| changed.contains(file)) {
            let on_disk: Vec<PathBuf> = files.iter().map(|file| site.join(file)).filter(|file| file.is_file()).collect();
            // The package index knows the name all the same.
            package.exact = Exact { public: package.exact.public, ..edited::exact(&package.version, site, &on_disk) };
        }
        (package, Some(files))
    };
    with_parts(found.into_iter().map(with_files).collect())
}

/// The size and the checksum that a RECORD gives a file. None without them.
type Recorded<'a> = Option<(u64, &'a str)>;

/// The source files that are not as an installer wrote them: somebody edited or removed them after the
/// installation. Two packages can bring the same file, and the last one wins, so such a file can be that of any
/// RECORD that names it.
fn changed(site: &Path, records: &[&str]) -> BTreeSet<PathBuf> {
    let mut files: BTreeMap<PathBuf, Vec<Recorded>> = BTreeMap::new();
    for line in records.iter().flat_map(|record| record.lines()) {
        let mut fields = line.rsplitn(3, ',');
        let (Some(size), Some(sum), Some(path)) = (fields.next(), fields.next(), fields.next()) else { continue };
        let recorded = size.parse().ok().zip(sum.strip_prefix("sha256=")).map(|(size, sum)| (size, sum.trim_end_matches('=')));
        owned(path).into_iter().for_each(|file| files.entry(file).or_default().push(recorded));
    }
    let files: Vec<(PathBuf, Vec<Recorded>)> = files.into_iter().collect();
    let threads = std::thread::available_parallelism().map_or(1, usize::from).min(MOST_THREADS);
    let changed = |part: &[(PathBuf, Vec<Recorded>)]| -> Vec<PathBuf> {
        part.iter().filter(|(file, recorded)| !is_as_recorded(&site.join(file), recorded)).map(|(file, _)| file.clone()).collect()
    };
    std::thread::scope(|scope| {
        let parts: Vec<_> = files.chunks(files.len().div_ceil(threads).max(1)).map(|part| scope.spawn(|| changed(part))).collect();
        parts.into_iter().flat_map(|part| part.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))).collect()
    })
}

/// The checksums of large packages take most of the time of a list.
const MOST_THREADS: usize = 8;

fn is_as_recorded(file: &Path, recorded: &[Recorded]) -> bool {
    if recorded.contains(&None) {
        return true;
    }
    let size = file.metadata().map(|about| about.len()).ok();
    if !recorded.iter().flatten().any(|(wanted, _)| size == Some(*wanted)) {
        return false;
    }
    let sum = std::fs::read(file).map(|bytes| URL_SAFE_NO_PAD.encode(ring::digest::digest(&ring::digest::SHA256, &bytes)));
    sum.is_ok_and(|sum| recorded.iter().flatten().any(|(_, wanted)| *wanted == sum))
}

/// The source files that a RECORD names: the paths of `.py` and `.pyi` files inside the folder of the
/// packages. A path that leaves that folder, such as that of a script in `../../bin`, stays out.
pub(super) fn owned(record: &str) -> Vec<PathBuf> {
    record.lines().filter_map(|l| l.split(',').next()).filter(|path| is_source(path)).map(PathBuf::from).collect()
}

/// The lines of a RECORD about source files, in order. They name one content, as each one has a checksum.
pub(super) fn checksums(record: &str) -> Option<String> {
    let mut lines: Vec<&str> = record.lines().filter(|line| line.split(',').next().is_some_and(is_source)).collect();
    lines.sort_unstable();
    let has_checksum = |line: &&str| line.rsplit(',').nth(1).is_some_and(|sum| sum.starts_with("sha"));
    lines.iter().all(has_checksum).then(|| lines.join("\n"))
}

fn is_source(path: &str) -> bool {
    (path.ends_with(".py") || path.ends_with(".pyi")) && Path::new(path).components().all(|c| matches!(c, Component::Normal(_)))
}

/// The packages with their entries, from the files that each one owns. None stands for a list of files
/// that could not be read. For a package on this computer, only the entries that are there count.
pub(super) fn with_parts(found: Vec<(Package, Option<Vec<PathBuf>>)>) -> Vec<Package> {
    let owned: Vec<(PathBuf, &[PathBuf])> = found.iter().map(|(package, files)| (site(package), files.as_deref().unwrap_or_default())).collect();
    let parts = parts(&owned);
    found
        .into_iter()
        .zip(parts)
        .map(|((package, files), parts)| {
            let (site, here) = (site(&package), package.info.is_dir());
            let parts: Option<Vec<PathBuf>> = files.map(|_| parts.into_iter().filter(|part| !here || site.join(part).exists()).collect());
            // Without files, no work tree can read those of another one.
            let is_empty = parts.as_ref().is_some_and(Vec::is_empty);
            let exact = if is_empty { Exact { public: package.exact.public, ..Exact::plain(&package.version) } } else { package.exact };
            Package { parts, exact, ..package }
        })
        .collect()
}

fn site(package: &Package) -> PathBuf {
    package.info.parent().map(Path::to_path_buf).unwrap_or_default()
}

/// For each package, the entries of its folder of packages that hold its files: for each file the first
/// folder on its path that no other package of the same folder has files in, else the file itself. A
/// namespace folder that several packages share is no entry, so the copy of an entry holds only the
/// files of its own package.
fn parts(owned: &[(PathBuf, &[PathBuf])]) -> Vec<Vec<PathBuf>> {
    let mut owners: BTreeMap<(&Path, &Path), BTreeSet<usize>> = BTreeMap::new();
    for (owner, (site, files)) in owned.iter().enumerate() {
        for folder in files.iter().flat_map(|file| folders(file)) {
            owners.entry((site, folder)).or_default().insert(owner);
        }
    }
    let entries = |site: &Path, files: &[PathBuf]| {
        let own = |folder: &&Path| owners.get(&(site, *folder)).is_some_and(|o| o.len() == 1);
        let found: BTreeSet<PathBuf> = files.iter().map(|file| folders(file).find(own).unwrap_or(file).to_path_buf()).collect();
        found.into_iter().collect()
    };
    owned.iter().map(|(site, files)| entries(site, files)).collect()
}

/// The folders on a relative path, the top one first.
fn folders(file: &Path) -> impl Iterator<Item = &Path> {
    let mut above: Vec<&Path> = file.ancestors().skip(1).filter(|a| !a.as_os_str().is_empty()).collect();
    above.reverse();
    above.into_iter()
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    fn paths(list: &[&str]) -> Vec<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn a_record_names_only_source_files_inside_the_folder_of_the_packages() {
        let record = "six.py,sha256=x,34703\n__pycache__/six.cpython-313.pyc,,\nsix-1.17.0.dist-info/METADATA,sha256=y,1658\n../../../bin/tool.py,sha256=z,10\n/usr/lib/abs.py,,\nns/a/__init__.pyi,,\n\"odd,name.py\",,\n";
        assert_eq!(owned(record), paths(&["six.py", "ns/a/__init__.pyi"]));
        assert!(owned("").is_empty());
    }

    /// The installer of the second package writes over the file of the first one.
    #[test]
    fn a_file_that_two_packages_bring_is_changed_only_if_it_is_that_of_neither() {
        let sum = |text: &str| URL_SAFE_NO_PAD.encode(ring::digest::digest(&ring::digest::SHA256, text.as_bytes()));
        let line = |file: &str, text: &str| format!("{file},sha256={},{}\n", sum(text), text.len());
        let of = |shared: &str, own: Option<&str>| {
            let site = Folder::new("scratchcrew-record");
            site.file("both/a.py", shared);
            own.into_iter().for_each(|text| drop(site.file("left/a.py", text)));
            let left = line("both/a.py", "one") + &line("left/a.py", "own") + "left/made.py,,\n";
            changed(&site.0, &[&left, &line("both/a.py", "two")])
        };
        let none = BTreeSet::new();
        assert_eq!((of("one", Some("own")), of("two", Some("own"))), (none.clone(), none));
        assert_eq!(of("six", Some("own")), BTreeSet::from(["both/a.py".into()]), "an edit of the same size");
        assert_eq!(of("two", Some("own and more")), BTreeSet::from(["left/a.py".into()]));
        assert_eq!(of("two", None), BTreeSet::from(["left/a.py".into()]), "a file that is gone");
    }

    #[test]
    fn a_namespace_folder_that_packages_share_gives_each_its_own_folder_below_it() {
        let site = PathBuf::from("/site");
        let other = PathBuf::from("/other");
        let functools = paths(&["jaraco/functools/__init__.py", "jaraco/functools/__init__.pyi"]);
        let context = paths(&["jaraco/context/__init__.py"]);
        let six = paths(&["six.py"]);
        let attrs = paths(&["attr/__init__.py", "attr/sub/x.py", "attrs/__init__.py"]);
        let loose = paths(&["jaraco/loose.py", "jaraco/deep/one/a.py"]);
        // The same folder name in another folder of packages is not shared.
        let elsewhere = paths(&["jaraco/__init__.py"]);
        let owned = [
            (site.clone(), &functools[..]),
            (site.clone(), &context[..]),
            (site.clone(), &six[..]),
            (site.clone(), &attrs[..]),
            (site.clone(), &loose[..]),
            (other, &elsewhere[..]),
        ];
        let found = parts(&owned);
        assert_eq!(found[0], paths(&["jaraco/functools"]));
        assert_eq!(found[1], paths(&["jaraco/context"]));
        assert_eq!(found[2], paths(&["six.py"]));
        assert_eq!(found[3], paths(&["attr", "attrs"]));
        assert_eq!(found[4], paths(&["jaraco/deep", "jaraco/loose.py"]));
        assert_eq!(found[5], paths(&["jaraco"]));
    }

    #[test]
    fn a_package_whose_index_nothing_names_has_a_mark_of_its_source_files() {
        let of = |record: Option<&str>| {
            let site = Folder::new("scratchcrew-python-unit");
            let info = site.join("lib-1.0.dist-info");
            let package = Package::new(&Project::bare(&site.0), "1.0", info, Metadata::default(), "scratchcrew-no-such-package", None).by_record(record);
            assert!(package.exact.version.starts_with("1.0#") && !package.exact.public, "{record:?}: {}", package.exact.version);
            (package.exact.version, package.exact.of_tree)
        };
        let record = "lib/a.py,sha256=x,1\nlib/b.py,sha256=y,2\n";
        let first = of(Some(record));
        assert_eq!(first, of(Some(record)), "two work trees share it");
        assert!(!first.1);
        for same in ["lib/b.py,sha256=y,2\nlib/a.py,sha256=x,1\n", "lib/a.py,sha256=x,1\nlib/b.py,sha256=y,2\n../../bin/lib,sha256=z,3\nlib/a.pyc,,\n"] {
            assert_eq!(first, of(Some(same)), "{same}");
        }
        assert_ne!(first, of(Some("lib/a.py,sha256=x,1\nlib/b.py,sha256=z,2\n")), "a mirror with another content");
        for unknown in [None, Some("lib/a.py,,\n"), Some("lib/shared.py,,\n"), Some("lib/a.py,sha256=x,1\nlib/b.py,,\n")] {
            let (one, two) = (of(unknown), of(unknown));
            assert!(one.1 && one != two, "{unknown:?}: only its folder has it");
        }
    }

    #[test]
    fn the_metadata_of_a_file_and_of_pip_give_the_same_fields() {
        let text = "Metadata-Version: 2.1\nName: attrs\nVersion: 25.3.0\nHome-page: \nProject-URL: Documentation, https://www.attrs.org/\nProject-URL: GitHub, https://github.com/python-attrs/attrs\nRequires-Dist: cloudpickle; extra == 'benchmark'\nRequires-Dist: importlib_metadata; python_version < '3.8'\n\nRequires-Dist: in-the-description\n";
        let about = Metadata::from_text(text);
        assert_eq!((about.name.as_str(), about.version.as_str()), ("attrs", "25.3.0"));
        assert_eq!(about.requires().collect::<Vec<_>>(), ["importlib-metadata"]);
        let urls = [("documentation".to_string(), "https://www.attrs.org/".to_string()), ("github".into(), "https://github.com/python-attrs/attrs".into())];
        assert_eq!(about.urls(), urls);
        let six = Metadata::from_text("Name: six\nVersion: 1.17.0\nHome-page: https://github.com/benjaminp/six\n");
        assert_eq!(six.urls(), [("home-page".to_string(), "https://github.com/benjaminp/six".to_string())]);
    }

    #[test]
    fn a_folder_of_packages_on_this_computer_gives_only_the_entries_that_are_there() {
        let site = Folder::new("scratchcrew-python-unit");
        site.file("six-1.17.0.dist-info/RECORD", "six.py,,\ngone.py,,\n");
        site.file("six-1.17.0.dist-info/METADATA", "Name: six\nVersion: 1.17.0\n");
        site.file("six.py", "");
        site.file("bare-1.0.dist-info/METADATA", "Name: bare\n");
        let found = installed(&site.0, &Project::of(&site.0).unwrap());
        let shown: Vec<(&str, &str, Option<Vec<PathBuf>>)> = found.iter().map(|p| (p.name.as_str(), p.version.as_str(), p.parts.clone())).collect();
        assert_eq!(shown, [("bare", "1.0", Some(Vec::new())), ("six", "1.17.0", Some(paths(&["six.py"])))]);
    }
}
