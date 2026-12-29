//! Python: the standard library and the installed packages of the virtual environment (`.venv`) of
//! the project. A project without `.venv` gets the packages that pip of its build reports
//! (`build.rs`), also those that lie in the image of the build.

mod build;
mod caches;
pub(crate) mod code;
mod installed;
mod locks;
mod refused;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use toml::{Table, Value};

use self::build::Seen;
use self::installed::Package;
use self::locks::{LOCKS, Project};
use super::asked::Refused;
use super::downloads::Shelf;
use super::exact::{Exact, is_meant, may_ask_registry};
use super::last_build::Named;
use super::registry::{self, Address, Checksum};
use super::{Owners, Place, Provider, add_unlisted, at_version, build_image, files, is_word, origin, reads, strings, unproven, version_managers};
use scratchcrew_index::index::provider::{Library, Origin};

pub(crate) struct Python;

const SKIP: [&str; 7] = ["target", "node_modules", "dist", "build", "venv", "__pycache__", files::DEPS_OF_CMAKE];
const INCLUDE: [&str; 3] = [".py", ".pyi", ".md"];
/// Well-known packages whose import name differs from their name on PyPI.
const IMPORTS: [(&str, &str); 26] = [
    ("yaml", "PyYAML"),
    ("PIL", "pillow"),
    ("sklearn", "scikit-learn"),
    ("skimage", "scikit-image"),
    ("cv2", "opencv-python"),
    ("bs4", "beautifulsoup4"),
    ("dateutil", "python-dateutil"),
    ("dotenv", "python-dotenv"),
    ("jwt", "PyJWT"),
    ("jose", "python-jose"),
    ("attr", "attrs"),
    ("Crypto", "pycryptodome"),
    ("OpenSSL", "pyOpenSSL"),
    ("serial", "pyserial"),
    ("usb", "pyusb"),
    ("zmq", "pyzmq"),
    ("socks", "PySocks"),
    ("magic", "python-magic"),
    ("multipart", "python-multipart"),
    ("docx", "python-docx"),
    ("pptx", "python-pptx"),
    ("fitz", "PyMuPDF"),
    ("gi", "PyGObject"),
    ("MySQLdb", "mysqlclient"),
    ("slugify", "python-slugify"),
    ("google.protobuf", "protobuf"),
];

fn safe(text: &str) -> bool {
    is_word(text, "", "._+!-")
}

/// Names compare without case, and with "-" for "_" and ".".
fn plain(name: &str) -> String {
    name.split(['-', '_', '.']).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-").to_lowercase()
}

/// A requirement such as `name[extra] == 1.2` as its name, as written, and the rest.
fn requirement(line: &str) -> Option<(&str, &str)> {
    let line = line.trim_start();
    let end = line.find(|c: char| !c.is_ascii_alphanumeric() && !"._-".contains(c)).unwrap_or(line.len());
    line.starts_with(|c: char| c.is_ascii_alphanumeric()).then(|| line.split_at(end))
}

fn required_name(line: &str) -> Option<String> {
    requirement(line).map(|(name, _)| plain(name))
}

/// The version after `==` in the rest of a requirement.
fn exact(rest: &str) -> Option<&str> {
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('[').and_then(|r| r.split_once(']')).map_or(rest, |(_, rest)| rest);
    let version = rest.trim_start().strip_prefix("==")?.trim_start();
    let end = version.find(|c: char| !c.is_ascii_alphanumeric() && !"._+!-".contains(c)).unwrap_or(version.len());
    version.get(..end).filter(|v| !v.is_empty())
}

/// The file behind an option of pip in a line of a list of requirements.
fn other_list(line: &str) -> Option<&str> {
    let options = ["-r", "-c", "--requirement", "--constraint"];
    let (option, rest) = line.trim().split_at_checked(line.trim().find([' ', '=']).unwrap_or(2))?;
    options.contains(&option).then(|| rest.trim_start_matches([' ', '=']).split(" #").next().unwrap_or_default().trim())
}

/// The file in which Pipenv keeps what a project needs.
const PIPFILE: &str = "Pipfile";

/// The lists of requirements in the form of pip, by the names that projects give them: `requirements-dev.txt`,
/// `test-requirements.in` or `requirements/old/base.pip`. [`is_requirements`] knows the same files.
const REQUIREMENTS: [&str; 6] = ["*requirements*.txt", "*requirements*.in", "*requirements*.pip", "requirements/**/*.txt", "requirements/**/*.in", "requirements/**/*.pip"];

fn is_requirements(tree: &Path, file: &Path) -> bool {
    let below = file.strip_prefix(tree).unwrap_or(file);
    let is_in = || below.parent().is_some_and(|folder| folder.iter().any(|name| name == "requirements"));
    let name = files::name(file);
    is_text(&name) && (name.contains("requirements") || is_in())
}

fn is_text(name: &str) -> bool {
    [".txt", ".in", ".pip"].iter().any(|end| name.ends_with(end))
}

/// The files of a project with one of the `names`, and its lists of requirements.
fn with_requirements(tree: &Path, names: &[&str]) -> Result<Vec<PathBuf>> {
    let mut found = files::of_project(tree, &SKIP, files::DEPTH, &|name| names.contains(&name) || is_text(name))?;
    found.retain(|file| names.contains(&files::name(file).as_str()) || is_requirements(tree, file));
    Ok(found)
}

fn manifests(tree: &Path) -> Result<Vec<PathBuf>> {
    with_requirements(tree, &["pyproject.toml", "setup.py", PIPFILE])
}

/// The packages that the files of the project name.
fn named(tree: &Path, manifests: &[PathBuf]) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for path in manifests {
        let name = files::name(path);
        if is_requirements(tree, path) {
            names.extend(files::text(path)?.lines().filter_map(required_name));
        } else if name == PIPFILE {
            let table = files::toml(path);
            let tables = ["packages", "dev-packages"].into_iter().filter_map(|key| table.get(key)?.as_table());
            names.extend(tables.flat_map(Table::keys).map(|name| plain(name)));
        } else if name == "pyproject.toml" {
            let table = files::toml(path);
            let below = |path: &[&str]| path.iter().try_fold(&table, |t, name| t.get(*name).and_then(Value::as_table));
            let project = below(&["project"]);
            let mut lists: Vec<&Value> = project.and_then(|p| p.get("dependencies")).into_iter().collect();
            lists.extend(below(&["project", "optional-dependencies"]).into_iter().flat_map(Table::values));
            lists.extend(below(&["dependency-groups"]).into_iter().flat_map(Table::values));
            names.extend(lists.iter().filter_map(|l| l.as_array()).flatten().filter_map(Value::as_str).filter_map(required_name));
            let groups = below(&["tool", "poetry", "group"]).into_iter().flat_map(Table::values).filter_map(|group| group.get("dependencies")?.as_table());
            let poetry = [&["tool", "poetry", "dependencies"], &["tool", "poetry", "dev-dependencies"]].into_iter().filter_map(|path| below(path));
            names.extend(poetry.chain(groups).flat_map(Table::keys).filter(|n| *n != "python").map(|n| plain(n)));
        }
    }
    Ok(names)
}

/// The packages of PyPI in the lock files, and those that a file of requirements pins, which names no index, if a
/// cache shows that PyPI gave them.
fn proven(tree: &Path, named: BTreeSet<String>) -> Result<Vec<String>> {
    let project = Project::of(tree)?;
    let in_lock: BTreeSet<String> = project.names().collect();
    let mut public: Vec<String> = in_lock.iter().filter(|name| project.is_release(name)).cloned().collect();
    for name in named.difference(&in_lock) {
        if locked(tree, name)?.is_some_and(|version| caches::show_release(name, &version)) {
            public.push(name.clone());
        }
    }
    Ok(public)
}

/// The virtual environment of the project.
struct Environment {
    folder: PathBuf,
    /// Its folder `lib/pythonX.Y`.
    lib: Option<PathBuf>,
}

impl Environment {
    fn of(tree: &Path) -> Option<Environment> {
        let folder = [".venv", "venv"].iter().map(|n| tree.join(n)).find(|f| f.join("pyvenv.cfg").is_file())?;
        let lib = files::entries(&folder.join("lib"), |n| n.starts_with("python")).into_iter().find(|p| p.join("site-packages").is_dir());
        Some(Environment { folder, lib })
    }

    /// The standard library of the Python that made the environment.
    fn standard_library(&self, lib: &Path) -> Result<Library> {
        let text = files::text(&self.folder.join("pyvenv.cfg"))?;
        let settings: BTreeMap<&str, &str> = text.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim(), v.trim())).collect();
        let name = files::name(lib);
        let version = settings.get("version_info").or(settings.get("version")).copied().unwrap_or(name.trim_start_matches("python"));
        let standard = Library {
            standard: true,
            direct: true,
            include: strings(&[".py", ".pyi"]),
            exclude: strings(&["site-packages", "test", "tests"]),
            ..library("std", &Exact::plain(version))
        };
        // Fedora and its relatives keep it in lib64.
        let root = settings.get("home").and_then(|h| Path::new(h).parent());
        let source = root.and_then(|root| ["lib", "lib64"].iter().map(|l| root.join(l).join(&name)).find(|s| s.join("os.py").is_file()));
        let missing = source.is_none().then(|| format!("the Python that made {} has no source files", files::name(&self.folder)));
        Ok(Library { source, missing, ..standard })
    }
}

/// The import names of the top folders and files of a package.
fn modules<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<String> {
    let top = |p: &'a str| p.split('/').next().map(|t| t.strip_suffix(".pyi").or(t.strip_suffix(".py")).unwrap_or(t));
    paths.filter_map(top).filter(|t| !t.is_empty()).collect::<BTreeSet<_>>().into_iter().map(String::from).collect()
}

fn library(name: &str, version: &Exact) -> Library {
    Library {
        ecosystem: "python".into(),
        name: name.into(),
        version: version.version.clone(),
        of_tree: version.of_tree,
        public: version.public,
        include: strings(&INCLUDE),
        import: Some("from {module} import {name}".into()),
        ..Default::default()
    }
}

/// The version that a lock file or a requirements file pins.
fn locked(tree: &Path, wanted: &str) -> Result<Option<String>> {
    Ok(pins(tree)?.remove(wanted))
}

/// The version that the first lock file or requirements file pins for each package.
fn pins(tree: &Path) -> Result<Named> {
    let mut found = Named::new();
    for path in with_requirements(tree, &LOCKS)? {
        if is_requirements(tree, &path) {
            for (name, version) in files::text(&path)?.lines().filter_map(requirement).filter_map(|(name, rest)| Some((name, exact(rest)?))) {
                found.entry(plain(name)).or_insert_with(|| version.to_string());
            }
            continue;
        }
        for package in locks::packages(&path).into_iter().filter(|package| safe(&package.version)) {
            found.entry(plain(&package.name)).or_insert(package.version);
        }
    }
    Ok(found)
}

/// The answer of PyPI about one package.
#[derive(Deserialize)]
struct About {
    info: Info,
    #[serde(default)]
    urls: Vec<Offered>,
}

#[derive(Deserialize)]
struct Info {
    version: String,
    #[serde(default)]
    project_urls: Option<BTreeMap<String, String>>,
    #[serde(default)]
    home_page: Option<String>,
}

/// What PyPI says about a package, in one version or in the newest one. The address comes with it.
fn about(package: &str, version: Option<&str>) -> Result<(Address, Option<About>)> {
    let url = page(package, version);
    let about = registry::json(&url)?;
    Ok((url, about))
}

fn server() -> Address {
    Address::of_registry("SCRATCHCREW_PYPI_URL", "https://pypi.org")
}

fn page(package: &str, version: Option<&str>) -> Address {
    server().at(format!("pypi/{package}/{}json", version.map(|v| format!("{v}/")).unwrap_or_default()))
}

impl Info {
    /// The same list as [`installed::Metadata::urls`].
    fn addresses(self) -> Vec<(String, String)> {
        let home = self.home_page.filter(|h| !h.is_empty()).map(|h| ("home-page".to_string(), h));
        self.project_urls.into_iter().flatten().map(|(label, url)| (label.to_lowercase(), url)).chain(home).collect()
    }
}

#[derive(Deserialize)]
struct Offered {
    filename: String,
    url: String,
    #[serde(default)]
    packagetype: String,
    #[serde(default)]
    yanked: bool,
    #[serde(default)]
    digests: Digests,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Digests {
    sha256: Option<String>,
}

/// The archive to take. A wheel holds the files under their import names. A source archive often has
/// an extra "src" or "lib" folder, and the C code and build files of the package. The Python files
/// of a wheel for one system are the same for each system.
fn chosen(offered: &[Offered]) -> Option<&Offered> {
    let usable = || offered.iter().filter(|f| safe(&f.filename) && !f.yanked);
    usable().find(|f| f.filename.ends_with("-none-any.whl")).or_else(|| usable().find(|f| f.filename.ends_with(".whl"))).or_else(|| usable().find(|f| f.packagetype == "sdist"))
}

fn wheel_modules(archive: &Path) -> Result<Vec<String>> {
    let names = registry::zip_names(archive)?;
    Ok(modules(names.iter().map(String::as_str).filter(|n| (n.ends_with(".py") || n.ends_with(".pyi")) && !n.contains(".dist-info/"))))
}

/// The packages of `.venv`, else those that the last build reported. None for a `.venv` without packages.
fn known(at: &Place) -> Result<Option<Seen>> {
    let Some(environment) = Environment::of(&at.tree) else { return Ok(Some(Seen::saved(at))) };
    environment.lib.map(|lib| Ok(Seen::here(&at.tree, installed::installed(&lib.join("site-packages"), &Project::of(&at.tree)?)))).transpose()
}

/// The packages that the build reports, for a project without `.venv`.
fn from_build(at: &Place, wanted: &BTreeSet<String>) -> Result<Vec<Library>> {
    let seen = Seen::of(at, &Project::of(&at.tree)?)?;
    if seen.packages.is_empty() {
        let missing = match &seen.failed {
            Some(why) => format!("no .venv in the repository, and the build lists no packages: {why}"),
            None => "no .venv in the repository".into(),
        };
        let download = Some("create it and install the dependencies".into());
        return Ok(vec![Library { direct: true, missing: Some(missing), download, include: Vec::new(), ..library("dependencies", &Exact::plain("missing")) }]);
    }
    seen.packages.iter().filter(|package| !package.own).map(|package| seen.library(&at.tree, package, wanted.contains(&package.name))).collect()
}

impl Provider for Python {
    fn name(&self) -> &'static str {
        "python"
    }

    fn registry(&self) -> Option<&'static str> {
        Some("python")
    }

    fn caches(&self) -> Result<Vec<PathBuf>> {
        Ok(caches::folders())
    }

    fn build_files(&self) -> &'static [&'static str] {
        &[
            REQUIREMENTS[0],
            REQUIREMENTS[1],
            REQUIREMENTS[2],
            REQUIREMENTS[3],
            REQUIREMENTS[4],
            REQUIREMENTS[5],
            "constraints*.txt",
            "pyproject.toml",
            "setup.py",
            "setup.cfg",
            "uv.lock",
            "uv.toml",
            "poetry.lock",
            "pdm.lock",
            "pylock*.toml",
            PIPFILE,
            "Pipfile.lock",
            "hatch.toml",
            "tox.ini",
            "noxfile.py",
            "pixi.toml",
            "pixi.lock",
            "*conda-lock.yml",
            "*conda-lock.yaml",
            "environment*.yml",
            "environment*.yaml",
        ]
    }

    fn other_build(&self, at: &Place) -> Result<Option<Named>> {
        if Environment::of(&at.tree).is_some() || Seen::saved(at).fits(&at.tree)? {
            return Ok(None);
        }
        Ok(Some(pins(&at.tree)?))
    }

    /// Without an environment the packages are those of the last build, whose mark tells.
    fn refused(&self, at: &Place) -> Result<Refused> {
        let Some(Environment { lib: Some(lib), .. }) = Environment::of(&at.tree) else { return Ok(Refused::default()) };
        refused::refused(&at.tree, &installed::installed(&lib.join("site-packages"), &Project::of(&at.tree)?))
    }

    /// The files behind `-r` and `-c` of pip, and those from which a `pyproject.toml` or a `setup.py` takes its requirements.
    fn reads(&self, tree: &Path) -> Result<Vec<PathBuf>> {
        let from = with_requirements(tree, &["pyproject.toml", "setup.py", "setup.cfg"])?;
        let (programs, lists): (Vec<_>, Vec<_>) = from.into_iter().partition(|file| !is_requirements(tree, file));
        let mut found = reads::named(tree, &programs, &reads::anywhere, &reads::is_data);
        let lists: Vec<PathBuf> = lists.into_iter().chain(found.iter().cloned()).collect();
        found.extend(reads::named(tree, &lists, &|_, text| text.lines().filter_map(other_list).collect::<Vec<_>>().join("\n"), &|_| true));
        // The build asks the Python that they choose.
        if !lists.is_empty() || !programs.is_empty() {
            found.extend(version_managers::reads(tree, [tree]));
        }
        Ok(found)
    }

    fn build_files_not_in(&self) -> &'static [&'static str] {
        &SKIP
    }

    fn list(&self, at: &Place) -> Result<Vec<Library>> {
        let manifests = manifests(&at.tree)?;
        if manifests.is_empty() {
            return Ok(Vec::new());
        }
        let wanted = named(&at.tree, &manifests)?;
        let Some(environment) = Environment::of(&at.tree) else {
            let mut found = from_build(at, &wanted)?;
            add_unlisted(self, &mut found, true, proven(&at.tree, wanted)?);
            return Ok(found);
        };
        let Some(lib) = &environment.lib else {
            let mut found = Vec::new();
            add_unlisted(self, &mut found, true, proven(&at.tree, wanted)?);
            return Ok(found);
        };
        let seen = Seen::here(&at.tree, installed::installed(&lib.join("site-packages"), &Project::of(&at.tree)?));
        let mut found = vec![environment.standard_library(lib)?];
        for package in seen.packages.iter().filter(|package| !package.own) {
            found.push(seen.library(&at.tree, package, wanted.contains(&package.name))?);
        }
        add_unlisted(self, &mut found, true, proven(&at.tree, wanted)?);
        Ok(found)
    }

    /// The installed packages from the Requires-Dist lines of the metadata. Extras do not count.
    fn related(&self, at: &Place, owners: &Owners) -> Result<Vec<Library>> {
        let manifests = manifests(&at.tree)?;
        let Some(seen) = known(at)?.filter(|_| !manifests.is_empty()) else { return Ok(Vec::new()) };
        let wanted = named(&at.tree, &manifests)?;
        let has_code = |package: &installed::Package| package.parts.as_ref().is_some_and(|parts| !parts.is_empty());
        let mut told = wanted.clone();
        let mut found = Vec::new();
        for owner in seen.packages.iter().filter(|p| owners.hold(&p.name, &p.version, wanted.contains(&p.name))) {
            for name in owner.about.requires() {
                if let Some(used) = seen.packages.iter().find(|p| p.name == name && !p.own && (has_code(p) || !owners.are_direct()))
                    && told.insert(name)
                {
                    found.push(Library { near: Some(owner.name.clone()), ..seen.library(&at.tree, used, false)? });
                }
            }
        }
        Ok(found)
    }

    fn origin(&self, at: &Place, library: &Library) -> Result<Origin> {
        let package = known(at)?.and_then(|seen| seen.packages.into_iter().find(|p| p.name == library.name && p.exact.version == library.version));
        let urls = match package {
            // A package without metadata does not say where it comes from.
            Some(package) => package.about.urls(),
            None if library.standard || library.source.is_none() => Vec::new(),
            None if at.is_private() => Vec::new(),
            None => about(&library.name, Some(&library.version))?.1.map(|a| a.info.addresses()).unwrap_or_default(),
        };
        let named = |names: &[&str]| names.iter().find_map(|name| urls.iter().find(|(label, _)| label == name)).map(|(_, url)| url.as_str());
        let code = named(&["repository", "source", "source code", "sources", "code", "github"])
            .or_else(|| urls.iter().map(|(_, url)| url.as_str()).find(|u| u.contains("github.com/") || u.contains("gitlab.com/")));
        Ok(origin::of(code, [named(&["documentation", "docs"]), named(&["homepage", "home-page", "home"])]))
    }

    fn is_public(&self, ecosystem: &str, name: &str, version: &str) -> Result<bool> {
        Ok(ecosystem == "python" && safe(name) && safe(version) && registry::is_public(&page(name, Some(version)))?)
    }

    /// Copy the entries of a package out of the image of the build, if it is the package that the key names.
    fn fetch(&self, key: &str, target: &Path) -> Result<()> {
        build_image::fetch(key, target, |key| build::same_package(key, target))
    }

    /// A requirement such as `name==version` names a version too.
    fn parts<'a>(&self, text: &'a str) -> (Cow<'a, str>, Option<&'a str>) {
        let (name, version) = at_version(text);
        let (name, pinned) = name.split_once("==").map_or((name, None), |(name, version)| (name, Some(version.trim()).filter(|v| !v.is_empty())));
        (name.split('[').next().unwrap_or_default().trim().into(), version.or(pinned))
    }

    /// The installed copy, else the archive on PyPI. The name is that on PyPI or the import name.
    fn resolve(&self, at: &Place, name: &str, version: Option<&str>) -> Result<Option<Library>> {
        if !safe(name) {
            return Ok(None);
        }
        if let Some(seen) = known(at)? {
            let top = name.split('.').next().unwrap_or(name);
            let means = |p: &Package| p.name == plain(name) || modules(p.parts.iter().flatten().filter_map(|part| part.to_str())).iter().any(|m| m == top);
            if let Some(package) = seen.packages.iter().find(|p| means(p) && version.is_none_or(|v| is_meant(v, &p.exact.version, |one, other| one == other))) {
                return Ok(Some(seen.library(&at.tree, package, false)?));
            }
            // The name of a module of a private package is as private as its own.
            if seen.packages.iter().any(|p| means(p) && !p.exact.public) {
                may_ask_registry(&Place { private: Some(unproven(name)), ..at.clone() }, name, version)?;
            }
        }
        may_ask_registry(at, name, version)?;
        if version.is_some_and(|v| !safe(v)) {
            return Ok(None);
        }
        let package = IMPORTS.iter().find(|(import, _)| *import == name).map_or(name, |(_, package)| package);
        let version = match version {
            Some(version) => Some(version.to_string()),
            None => locked(&at.tree, &plain(package))?,
        };
        let (url, about) = about(package, version.as_deref())?;
        let Some(about) = about else {
            let known = if package == name { String::new() } else { format!(" The import name {name} belongs to the package {package}.") };
            bail!("PyPI has no package {package}: {url}.{known} If the import name differs from the package name, give the package name.");
        };
        let version = about.info.version;
        let Some(offered) = chosen(&about.urls).filter(|_| safe(&version)) else { bail!("PyPI has no files for {package} {version}: {url}") };
        let url = Address::new(&offered.url);
        let checksum = offered.digests.sha256.clone().map(Checksum::Sha256);
        let archive = Shelf::of(&at.cache, "pypi", &server()).get(&url, &offered.filename, checksum.as_ref())?;
        let archive = archive.with_context(|| format!("PyPI has no archive of {package} {version}: {url}"))?;
        let name = plain(package);
        let library = |exact: &Exact| Library { exclude: strings(&["tests", "test"]), ..library(&name, exact) };
        if offered.filename.ends_with(".whl") {
            return Ok(Some(Library { names: wheel_modules(&archive.file)?, ..library(&archive.exact(&version)?) }).map(|found| Library { source: Some(archive.file), ..found }));
        }
        let (exact, source) = archive.unpack(&name, &version, 1, registry::LARGEST_SOURCE)?;
        Ok(Some(Library { source: Some(source), ..library(&exact) }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    /// The index finds a list by a pattern, and the provider by [`is_requirements`].
    #[test]
    fn the_index_and_the_provider_know_the_same_lists_of_requirements() {
        // A folder above the project says nothing about its files.
        let above = Folder::new("scratchcrew-requirements");
        let at = above.0.join("requirements");
        let lists = [
            "dev-requirements.txt",
            "requirements/base.pip",
            "requirements/base.txt",
            "requirements/more/old/y.txt",
            "requirements/more.in",
            "requirements.in",
            "requirements.pip",
            "requirements.txt",
            "requirements_test.txt",
            "sub/requirements/ci.txt",
        ];
        for file in lists.iter().chain(&["MANIFEST.in", "README.txt", "docs/base.txt", "docs/base.pip", "requirements.md", "requirements/README.md"]) {
            let file = format!("requirements/{file}");
            above.file(&file, "left==1.0\n");
        }
        let below = |found: Vec<PathBuf>| found.iter().map(|file| file.strip_prefix(&at).unwrap().display().to_string()).collect::<Vec<_>>();
        assert_eq!(below(with_requirements(&at, &[]).unwrap()), lists);
        assert_eq!(below(scratchcrew_index::index::build_files::build_files(&at, &crate::built_in_of(&Python).patterns())), lists);
    }

    #[test]
    fn a_requirement_names_a_package_and_maybe_an_exact_version() {
        for (line, name, version) in [
            ("Flask_Login == 0.6.3 ; python_version > '3'", "flask-login", Some("0.6.3")),
            ("uvicorn[standard]==0.30.0", "uvicorn", Some("0.30.0")),
            ("requests>=2", "requests", None),
            ("  zope.interface", "zope-interface", None),
        ] {
            let (found, rest) = requirement(line).unwrap();
            assert_eq!((plain(found).as_str(), exact(rest)), (name, version), "{line}");
        }
        assert!(requirement("# comment").is_none() && requirement("-r other.txt").is_none() && requirement("").is_none());
    }

    #[test]
    fn import_names_come_from_the_top_of_a_package() {
        assert_eq!(modules(["yaml/__init__.py", "yaml/a/b.py", "six.py", "_yaml.pyi"].into_iter()), ["_yaml", "six", "yaml"]);
    }
}
