//! Python: the standard library and the installed packages of the virtual environment (`.venv`) of
//! the project.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde::Deserialize;
use toml::{Table, Value};

use super::registry::{self, Checksum};
use super::{Place, Provider, files, is_word, origin, set, strings};
use crate::index::provider::{Library, Origin};

pub struct Python;

const SKIP: [&str; 6] = ["target", "node_modules", "dist", "build", "venv", "__pycache__"];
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
    Some(&version[..end]).filter(|v| !v.is_empty())
}

fn is_requirements(name: &str) -> bool {
    name.starts_with("requirements") && name.ends_with(".txt")
}

fn manifests(tree: &Path) -> Result<Vec<PathBuf>> {
    files::find(tree, &SKIP, files::DEPTH, &|n| n == "pyproject.toml" || n == "setup.py" || is_requirements(n))
}

/// The packages that the files of the project name.
fn named(manifests: &[PathBuf]) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for path in manifests {
        let name = files::name(path);
        if is_requirements(&name) {
            names.extend(files::text(path)?.lines().filter_map(required_name));
        } else if name == "pyproject.toml" {
            let table = files::toml(path);
            let below = |path: &[&str]| path.iter().try_fold(&table, |t, name| t.get(*name).and_then(Value::as_table));
            let project = below(&["project"]);
            let mut lists: Vec<&Value> = project.and_then(|p| p.get("dependencies")).into_iter().collect();
            lists.extend(below(&["project", "optional-dependencies"]).into_iter().flat_map(Table::values));
            lists.extend(below(&["dependency-groups"]).into_iter().flat_map(Table::values));
            names.extend(lists.iter().filter_map(|l| l.as_array()).flatten().filter_map(Value::as_str).filter_map(required_name));
            names.extend(below(&["tool", "poetry", "dependencies"]).into_iter().flat_map(Table::keys).filter(|n| *n != "python").map(|n| plain(n)));
        }
    }
    Ok(names)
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
        let standard =
            Library { standard: true, direct: true, include: strings(&[".py", ".pyi"]), exclude: strings(&["site-packages", "test", "tests"]), ..library("std", version) };
        // Fedora and its relatives keep it in lib64.
        let root = settings.get("home").and_then(|h| Path::new(h).parent());
        let source = root.and_then(|root| ["lib", "lib64"].iter().map(|l| root.join(l).join(&name)).find(|s| s.join("os.py").is_file()));
        let missing = source.is_none().then(|| format!("the Python that made {} has no source files", files::name(&self.folder)));
        Ok(Library { source, missing, ..standard })
    }
}

/// A package in a `site-packages` folder.
struct Installed {
    name: String,
    version: String,
    /// The folders and files at the top that it owns.
    parts: Vec<String>,
    /// Its folder with the metadata.
    info: PathBuf,
}

fn installed(site: &Path) -> Vec<Installed> {
    let of = |info: PathBuf| {
        let name = files::name(&info);
        let (name, version) = name.trim_end_matches(".dist-info").split_once('-')?;
        // Without a record, the package is listed without files.
        let record = files::text(&info.join("RECORD")).unwrap_or_default();
        let owned = record.lines().filter_map(|l| l.split(',').next()).filter(|p| p.ends_with(".py") || p.ends_with(".pyi"));
        let tops: BTreeSet<&str> =
            owned.filter(|p| !p.starts_with('/')).filter_map(|p| p.split('/').next()).filter(|t| !t.is_empty() && *t != ".." && site.join(t).exists()).collect();
        Some(Installed { name: plain(name), version: version.into(), parts: tops.into_iter().map(String::from).collect(), info })
    };
    files::entries(site, |n| n.ends_with(".dist-info")).into_iter().filter_map(of).collect()
}

impl Installed {
    fn library(&self, site: &Path) -> Library {
        Library {
            source: Some(site.to_path_buf()),
            parts: self.parts.iter().map(PathBuf::from).collect(),
            names: modules(self.parts.iter().map(String::as_str)),
            ..library(&self.name, &self.version)
        }
    }
}

/// The import names of the top folders and files of a package.
fn modules<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<String> {
    let top = |p: &'a str| p.split('/').next().map(|t| t.strip_suffix(".pyi").or(t.strip_suffix(".py")).unwrap_or(t));
    paths.filter_map(top).filter(|t| !t.is_empty()).collect::<BTreeSet<_>>().into_iter().map(String::from).collect()
}

fn library(name: &str, version: &str) -> Library {
    Library {
        ecosystem: "python".into(),
        name: name.into(),
        version: version.into(),
        include: strings(&INCLUDE),
        import: Some("from {module} import {name}".into()),
        ..Default::default()
    }
}

/// The addresses in the head of the metadata of a package, with their labels in small letters.
fn project_urls(metadata: &str) -> Vec<(String, String)> {
    let head = metadata.lines().take_while(|l| !l.is_empty());
    head.filter_map(|line| match line.strip_prefix("Project-URL:") {
        Some(rest) => rest.split_once(',').map(|(label, url)| (label.trim().to_lowercase(), url.trim().to_string())),
        None => line.strip_prefix("Home-page:").map(|url| ("home-page".to_string(), url.trim().to_string())),
    })
    .collect()
}

/// The version that a lock file or a requirements file pins.
fn locked(tree: &Path, wanted: &str) -> Result<Option<String>> {
    for path in files::find(tree, &SKIP, files::DEPTH, &|n| ["uv.lock", "poetry.lock", "pylock.toml"].contains(&n) || is_requirements(n))? {
        if is_requirements(&files::name(&path)) {
            let text = files::text(&path)?;
            if let Some(version) = text.lines().filter_map(requirement).filter(|(name, _)| plain(name) == wanted).find_map(|(_, rest)| exact(rest)) {
                return Ok(Some(version.to_string()));
            }
            continue;
        }
        let table = files::toml(&path);
        let packages = ["package", "packages"].into_iter().filter_map(|k| table.get(k)?.as_array()).flatten();
        let field = |package: &Value, name: &str| package.get(name).and_then(Value::as_str).unwrap_or_default().to_string();
        if let Some(version) = packages.filter(|p| plain(&field(p, "name")) == wanted).map(|p| field(p, "version")).find(|v| safe(v)) {
            return Ok(Some(version));
        }
    }
    Ok(None)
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
fn about(package: &str, version: Option<&str>) -> Result<(String, Option<About>)> {
    let index = set("SCRATCHCREW_PYPI_URL").unwrap_or("https://pypi.org".into());
    let url = format!("{}/pypi/{package}/{}json", index.trim_end_matches('/'), version.map(|v| format!("{v}/")).unwrap_or_default());
    let about = registry::json(&url)?;
    Ok((url, about))
}

impl Info {
    /// The same list as [`project_urls`].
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

impl Provider for Python {
    fn name(&self) -> &'static str {
        "python"
    }

    fn build_files(&self) -> &'static [&'static str] {
        &["pyproject.toml", "setup.py", "setup.cfg", "requirements*.txt", "uv.lock", "poetry.lock", "pylock.toml", "Pipfile", "Pipfile.lock"]
    }

    fn list(&self, at: &Place) -> Result<Vec<Library>> {
        let manifests = manifests(&at.tree)?;
        if manifests.is_empty() {
            return Ok(Vec::new());
        }
        let Some(environment) = Environment::of(&at.tree) else {
            let (missing, download) = (Some("no .venv in the repository".into()), Some("create it and install the dependencies".into()));
            return Ok(vec![Library { direct: true, missing, download, include: Vec::new(), ..library("dependencies", "missing") }]);
        };
        let Some(lib) = &environment.lib else { return Ok(Vec::new()) };
        let (wanted, site) = (named(&manifests)?, lib.join("site-packages"));
        let mut found = vec![environment.standard_library(lib)?];
        found.extend(installed(&site).iter().map(|package| {
            let direct = wanted.contains(&package.name);
            match package.parts.is_empty() {
                true => Library { direct, missing: Some("the package lists no source files".into()), ..library(&package.name, &package.version) },
                false => Library { direct, ..package.library(&site) },
            }
        }));
        Ok(found)
    }

    /// The installed packages that the direct packages require, one level, from the Requires-Dist
    /// lines of their metadata. Extras do not count.
    fn related(&self, at: &Place) -> Result<Vec<Library>> {
        let manifests = manifests(&at.tree)?;
        let Some(lib) = Environment::of(&at.tree).and_then(|e| e.lib).filter(|_| !manifests.is_empty()) else { return Ok(Vec::new()) };
        let (wanted, site) = (named(&manifests)?, lib.join("site-packages"));
        let packages = installed(&site);
        let mut told = wanted.clone();
        let mut found = Vec::new();
        for owner in packages.iter().filter(|p| wanted.contains(&p.name)) {
            // A package without metadata requires nothing that we know of.
            let metadata = files::text(&owner.info.join("METADATA")).unwrap_or_default();
            for name in metadata.lines().filter_map(|l| l.strip_prefix("Requires-Dist:")).filter(|l| !l.contains("extra ==")).filter_map(required_name) {
                if let Some(used) = packages.iter().find(|p| p.name == name && !p.parts.is_empty())
                    && told.insert(name)
                {
                    found.push(Library { near: Some(owner.name.clone()), ..used.library(&site) });
                }
            }
        }
        Ok(found)
    }

    fn origin(&self, at: &Place, library: &Library) -> Result<Origin> {
        let site = Environment::of(&at.tree).and_then(|e| e.lib).map(|l| l.join("site-packages"));
        let package = site.and_then(|s| installed(&s).into_iter().find(|p| p.name == library.name && p.version == library.version));
        let urls = match package {
            // A package without metadata does not say where it comes from.
            Some(package) => project_urls(&files::text(&package.info.join("METADATA")).unwrap_or_default()),
            None if library.standard || library.source.is_none() => Vec::new(),
            None => about(&library.name, Some(&library.version))?.1.map(|a| a.info.addresses()).unwrap_or_default(),
        };
        let named = |names: &[&str]| names.iter().find_map(|name| urls.iter().find(|(label, _)| label == name)).map(|(_, url)| url.as_str());
        let code = named(&["repository", "source", "source code", "sources", "code", "github"])
            .or_else(|| urls.iter().map(|(_, url)| url.as_str()).find(|u| u.contains("github.com/") || u.contains("gitlab.com/")));
        Ok(origin::of(code, [named(&["documentation", "docs"]), named(&["homepage", "home-page", "home"])]))
    }

    fn is_public(&self, ecosystem: &str, name: &str, version: &str) -> Result<bool> {
        Ok(ecosystem == "python" && safe(name) && safe(version) && about(name, Some(version))?.1.is_some())
    }

    /// The installed copy, else the archive on PyPI. The name is that on PyPI or the import name.
    fn resolve(&self, at: &Place, name: &str, version: Option<&str>) -> Result<Option<Library>> {
        let (name, pinned) = name.split_once("==").map_or((name, None), |(name, version)| (name, Some(version.trim()).filter(|v| !v.is_empty())));
        let name = name.split('[').next().unwrap_or_default().trim();
        let version = version.or(pinned);
        if !safe(name) || version.is_some_and(|v| !safe(v)) {
            return Ok(None);
        }
        if let Some(site) = Environment::of(&at.tree).and_then(|e| e.lib).map(|l| l.join("site-packages")) {
            let top = name.split('.').next().unwrap_or(name);
            let means = |p: &Installed| p.name == plain(name) || modules(p.parts.iter().map(String::as_str)).iter().any(|m| m == top);
            if let Some(package) = installed(&site).iter().find(|p| means(p) && version.is_none_or(|v| v == p.version)) {
                return Ok(Some(package.library(&site)));
            }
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
        let cache = at.cache.join("pypi");
        let archive = cache.join(&offered.filename);
        if !registry::download(&offered.url, &archive, offered.digests.sha256.clone().map(Checksum::Sha256).as_ref())? {
            bail!("PyPI has no archive of {package} {version}: {}", offered.url);
        }
        let name = plain(package);
        let library = Library { exclude: strings(&["tests", "test"]), ..library(&name, &version) };
        if offered.filename.ends_with(".whl") {
            return Ok(Some(Library { names: wheel_modules(&archive)?, source: Some(archive), ..library }));
        }
        let source = registry::unpack(&archive, &cache.join(format!("{name}-{version}")), 1, registry::LARGEST_SOURCE)?;
        Ok(Some(Library { source: Some(source), ..library }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
