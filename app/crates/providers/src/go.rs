//! Go: the standard library of the Go version of the project, and the modules of `go.mod` in the
//! module cache. With a build folder it runs `go mod download`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use base64::Engine;
use serde::Deserialize;

use super::registry::Address;
use super::{Place, Provider, files, is_word, origin, registry, set, strings, tool};
use scratchcrew_index::index::provider::{Library, Origin};

pub(crate) struct Go;

const SKIP: [&str; 4] = ["target", "node_modules", "vendor", "testdata"];

fn safe(text: &str) -> bool {
    is_word(text, "._+-", "._+-")
}

fn safe_path(path: &str) -> bool {
    path.split('/').all(|part| part != ".." && safe(&part.replace('~', "")))
}

fn numbers(version: &str) -> Vec<u64> {
    super::numbers(version).into_iter().take(3).collect()
}

fn go() -> PathBuf {
    set("SCRATCHCREW_GO").map(PathBuf::from).or_else(|| tool::which("go")).unwrap_or("/usr/local/go/bin/go".into())
}

/// A setting of Go, asked outside the repository and without a download of another version.
fn setting(name: &str) -> Option<String> {
    set(name).or_else(|| Some(tool::ask(&go(), &["env", name], &[("GOTOOLCHAIN", "local")])).filter(|v| !v.is_empty()))
}

fn module_cache() -> Result<PathBuf> {
    Ok(match setting("GOMODCACHE") {
        Some(folder) => folder.into(),
        None => set("GOPATH").map(PathBuf::from).unwrap_or(scratchcrew_base::paths::home()?.join("go")).join("pkg/mod"),
    })
}

/// The installation of Go.
fn root() -> PathBuf {
    setting("GOROOT").unwrap_or("/usr/local/go".into()).into()
}

/// The module cache writes a capital letter as "!" and the small letter.
fn escape(path: &str) -> String {
    path.chars().flat_map(|c| if c.is_ascii_uppercase() { vec!['!', c.to_ascii_lowercase()] } else { vec![c] }).collect()
}

/// What one `go.mod` names.
#[derive(Default)]
struct Manifest {
    language: Option<String>,
    toolchain: Option<String>,
    modules: Vec<Required>,
}

struct Required {
    path: String,
    version: String,
    direct: bool,
}

fn parse(text: &str) -> Manifest {
    let (mut manifest, mut block) = (Manifest::default(), false);
    for line in text.lines() {
        let (code, comment) = line.split_once("//").unwrap_or((line, ""));
        let words: Vec<&str> = code.split_whitespace().collect();
        let mut add = |path: &str, version: &str| manifest.modules.push(Required { path: path.into(), version: version.into(), direct: !comment.contains("indirect") });
        match words[..] {
            [")"] if block => block = false,
            [path, version, ..] if block => add(path, version),
            _ if block => {}
            ["require", "("] => block = true,
            ["require", path, version, ..] => add(path, version),
            ["go", version, ..] => manifest.language = Some(version.into()),
            ["toolchain", name, ..] => manifest.toolchain = Some(name.into()),
            _ => {}
        }
    }
    manifest
}

fn manifests(tree: &Path) -> Result<Vec<Manifest>> {
    files::find(tree, &SKIP, files::DEPTH, &|n| n == "go.mod")?.iter().map(|m| Ok(parse(&files::text(m)?))).collect()
}

/// The modules of all manifests by path and version, and whether the project names them itself.
fn listed(manifests: &[Manifest]) -> BTreeMap<(String, String), bool> {
    let mut modules = BTreeMap::new();
    for module in manifests.iter().flat_map(|m| &m.modules) {
        *modules.entry((module.path.clone(), module.version.clone())).or_default() |= module.direct;
    }
    modules
}

/// A Go file imports a package: the folder of the module path. The name is used with it.
fn library(name: &str, version: &str) -> Library {
    Library {
        ecosystem: "go".into(),
        name: name.into(),
        version: version.into(),
        include: strings(&[".go", ".md"]),
        exclude: strings(&["testdata"]),
        import: Some(format!("import \"{name}/{{folder/}}\"")),
        ..Default::default()
    }
}

/// One module of the module cache. None if its name cannot be a part of a path.
fn module(cache: &Path, path: &str, version: &str, direct: bool, near: Option<&str>) -> Option<Library> {
    if !safe(version) || !safe_path(path) {
        return None;
    }
    let folder = cache.join(format!("{}@{}", escape(path), escape(version)));
    let source = folder.is_dir().then_some(folder);
    let (missing, download) = match source {
        None => (Some("not downloaded".to_string()), Some("run: go mod download".to_string())),
        Some(_) => (None, None),
    };
    Some(Library { direct, source, missing, download, near: near.map(String::from), ..library(path, version) })
}

fn standard_library(cache: &Path, language: Option<&str>, toolchain: Option<&str>) -> Library {
    let installed = root();
    let found = |version: &str, source: PathBuf| Library { version: version.trim_start_matches("go").into(), source: Some(source), ..standard() };
    let missing = |version: &str, why: String| Library { version: version.trim_start_matches("go").into(), missing: Some(why), ..standard() };
    // A pinned toolchain that Go downloaded lies in the module cache.
    if let Some(toolchain) = toolchain.filter(|t| safe(t))
        && let Some(folder) = files::entries(&cache.join("golang.org"), |n| n.starts_with(&format!("toolchain@v0.0.1-{toolchain}."))).first()
    {
        return found(toolchain, folder.join("src"));
    }
    let wanted = toolchain.map(String::from).or_else(|| language.map(|l| format!("go{l}")));
    // Some distributions leave the file out. A build of theirs adds its settings to the version, as in go1.27.5-X:nodwarf5.
    let stated = files::text(&installed.join("VERSION")).ok().or_else(|| setting("GOVERSION").filter(|_| installed.join("src").is_dir()));
    let have = stated.and_then(|t| t.split_whitespace().next().and_then(|v| v.split("-X:").next()).map(String::from));
    match (have, wanted) {
        (None, wanted) => missing(wanted.as_deref().unwrap_or("unknown"), "no Go installation found".into()),
        (Some(have), Some(wanted)) if toolchain.is_some_and(|t| t != have) || language.is_some_and(|l| numbers(&have) < numbers(l)) => {
            missing(&wanted, format!("the project asks for {wanted}, this computer has {have}"))
        }
        (Some(have), _) => found(&have, installed.join("src")),
    }
}

fn standard() -> Library {
    Library { import: Some("import \"{folder/}\"".into()), standard: true, direct: true, ..library("std", "") }
}

const PUBLIC_PROXY: &str = "https://proxy.golang.org";

/// The first module proxy of `GOPROXY` that is an address.
fn proxy() -> Address {
    let list = set("GOPROXY").unwrap_or_default();
    let first = list.split([',', '|']).find(|p| ["https://", "http://", "file://"].iter().any(|s| p.starts_with(s)));
    Address::new(first.unwrap_or(PUBLIC_PROXY))
}

/// True if `module` is `path`, or `path` with a major version at its end, such as `/v2`.
fn same_module(module: &str, path: &str) -> bool {
    module.strip_prefix(path).is_some_and(|end| end.is_empty() || end.strip_prefix("/v").is_some_and(is_number))
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_digit())
}

/// The lines of the `go.sum` files: module, version and hash.
fn sums(tree: &Path) -> Result<Vec<[String; 3]>> {
    let mut found = Vec::new();
    for file in files::find(tree, &SKIP, files::DEPTH, &|n| n == "go.sum")? {
        for line in files::text(&file)?.lines() {
            if let [module, version, hash] = line.split_whitespace().collect::<Vec<_>>()[..] {
                found.push([module, version, hash].map(String::from));
            }
        }
    }
    Ok(found)
}

/// The module and version that `go.mod` or `go.sum` of the project names for a module path.
fn required(tree: &Path, path: &str, sums: &[[String; 3]]) -> Result<(String, Option<String>)> {
    for module in manifests(tree)?.into_iter().flat_map(|m| m.modules) {
        if same_module(&module.path, path) {
            return Ok((module.path, Some(module.version)));
        }
    }
    let newest = sums.iter().filter(|[m, v, _]| same_module(m, path) && !v.ends_with("/go.mod")).max_by_key(|[_, v, _]| numbers(v));
    Ok(newest.map_or((path.to_string(), None), |[m, v, _]| (m.clone(), Some(v.clone()))))
}

/// The modules that a path can mean, longest first. A package path names a module with a shorter
/// path. Since v2, a module has the major version at the end of its path, or it is "+incompatible".
fn candidates(path: &str, version: Option<&str>) -> Vec<(String, Option<String>)> {
    let parts: Vec<&str> = path.split('/').collect();
    let major = version.and_then(|v| v.strip_prefix('v')).and_then(|v| v.split_once('.')).and_then(|(major, _)| major.parse::<u64>().ok()).filter(|m| *m >= 2);
    let mut tried = Vec::new();
    for end in (1..=parts.len()).rev() {
        let module = parts.get(..end).unwrap_or_default().join("/");
        let has_major = module.rsplit_once(['/', '.']).is_some_and(|(_, last)| last.strip_prefix('v').is_some_and(is_number));
        if let (Some(major), Some(version), false) = (major, version, has_major) {
            tried.push((format!("{module}/v{major}"), Some(version.to_string())));
            tried.push((module.clone(), Some(format!("{version}+incompatible"))));
        }
        tried.push((module, version.map(String::from)));
    }
    tried
}

/// The "h1:" hash of a module zip, as in `go.sum`.
fn hash1(archive: &Path) -> Result<String> {
    use ring::digest::{SHA256, digest};
    let mut zip = zip::ZipArchive::new(std::fs::File::open(archive)?)?;
    let mut names = registry::zip_names(archive)?;
    names.sort();
    let mut lines = String::new();
    for name in names {
        let mut content = Vec::new();
        zip.by_name(&name)?.take(registry::LARGEST).read_to_end(&mut content)?;
        lines += &format!("{}  {name}\n", registry::hex(digest(&SHA256, &content).as_ref()));
    }
    Ok(format!("h1:{}", base64::engine::general_purpose::STANDARD.encode(digest(&SHA256, lines.as_bytes()))))
}

/// The answer of a module proxy about one version.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Info {
    version: String,
    #[serde(default)]
    origin: Option<InfoOrigin>,
}

#[derive(Deserialize)]
struct InfoOrigin {
    #[serde(rename = "URL", default)]
    url: String,
}

/// The repository of a module whose path names its host.
fn hosted(module: &str) -> Option<String> {
    if let Some(name) = module.strip_prefix("golang.org/x/") {
        return Some(format!("https://github.com/golang/{}", name.split('/').next()?));
    }
    // gopkg.in/name.v1 is github.com/go-name/name, and gopkg.in/owner/name.v1 is github.com/owner/name.
    if let Some(path) = module.strip_prefix("gopkg.in/") {
        let path = path.rsplit_once(".v").map_or(path, |(path, _)| path);
        return Some(if path.contains('/') { format!("https://github.com/{path}") } else { format!("https://github.com/go-{path}/{path}") });
    }
    let parts: Vec<&str> = module.split('/').take(3).collect();
    matches!(parts[..], ["github.com" | "gitlab.com" | "codeberg.org", _, _]).then(|| format!("https://{}", parts.join("/")))
}

impl Provider for Go {
    fn name(&self) -> &'static str {
        "go"
    }

    fn build_files(&self) -> &'static [&'static str] {
        &["go.mod", "go.sum", "go.work"]
    }

    fn caches(&self) -> Result<Vec<PathBuf>> {
        Ok(vec![module_cache()?, root()])
    }

    fn list(&self, at: &Place) -> Result<Vec<Library>> {
        let manifests = manifests(&at.tree)?;
        if manifests.is_empty() {
            return Ok(Vec::new());
        }
        // While the way to the web is closed, the download could only fail, and the modules that the
        // cache holds come in without it.
        if let Some(build) = &at.build_in
            && scratchcrew_web::reach::refusal_for_unnamed_site().is_none()
        {
            // A module of the repository whose download fails does not stop the downloads of the others.
            let mut failed = Vec::new();
            for manifest in files::find(build, &SKIP, files::DEPTH, &|n| n == "go.mod")? {
                let done = tool::run(Command::new(go()).args(["mod", "download"]).current_dir(manifest.parent().unwrap_or(build)))?;
                if !done.status.success() {
                    failed.push(tool::lines(&done).join("\n"));
                }
            }
            if !failed.is_empty() {
                bail!("go mod download failed: {}", failed.join("\n"));
            }
        }
        let cache = module_cache()?;
        let newest = manifests.iter().max_by_key(|m| numbers(m.toolchain.as_deref().or(m.language.as_deref()).unwrap_or("0")));
        let mut found: Vec<Library> = newest.map(|m| standard_library(&cache, m.language.as_deref(), m.toolchain.as_deref())).into_iter().collect();
        found.extend(listed(&manifests).iter().filter_map(|((path, version), direct)| module(&cache, path, version, *direct, None)));
        Ok(found)
    }

    /// The modules that the direct modules require, one level, as far as this repository lists them too.
    fn related(&self, at: &Place) -> Result<Vec<Library>> {
        let (cache, modules) = (module_cache()?, listed(&manifests(&at.tree)?));
        let versions: BTreeMap<&str, &str> = modules.keys().map(|(path, version)| (path.as_str(), version.as_str())).collect();
        let mut told: BTreeSet<&str> = modules.iter().filter(|(_, direct)| **direct).map(|((path, _), _)| path.as_str()).collect();
        let mut found = Vec::new();
        for ((path, version), _) in modules.iter().filter(|(_, direct)| **direct) {
            let manifest = cache.join(format!("{}@{}", escape(path), escape(version))).join("go.mod");
            if !manifest.is_file() {
                continue;
            }
            for used in parse(&files::text(&manifest)?).modules {
                if let Some((used, version)) = versions.get_key_value(used.path.as_str())
                    && told.insert(used)
                {
                    found.extend(module(&cache, used, version, false, Some(path)));
                }
            }
        }
        Ok(found)
    }

    fn origin(&self, _at: &Place, library: &Library) -> Result<Origin> {
        // The go command keeps what the proxy said about a version, with the repository of the module.
        let file = module_cache()?.join("cache/download").join(escape(&library.name)).join("@v").join(format!("{}.info", escape(&library.version)));
        let info = files::text(&file).ok().and_then(|t| serde_json::from_str::<Info>(&t).ok());
        let told = origin::of(info.and_then(|i| i.origin).map(|o| o.url).as_deref(), [None, None]);
        Ok(if told.repository.is_some() { told } else { origin::of(hosted(&library.name).as_deref(), [None, None]) })
    }

    /// Only the proxy of the Go project is public, and Go must use it for each module.
    fn is_public(&self, ecosystem: &str, name: &str, version: &str) -> Result<bool> {
        let is_plain = setting("GOPROXY").is_some_and(|proxies| proxies.starts_with(PUBLIC_PROXY)) && setting("GONOPROXY").is_none() && setting("GOPRIVATE").is_none();
        if ecosystem != "go" || !is_plain || !name.split('/').all(safe) || !safe(version) {
            return Ok(false);
        }
        Ok(registry::get(&Address::new(PUBLIC_PROXY).at(format!("{}/@v/{}.info", escape(name), escape(version))))?.is_some())
    }

    /// From the module cache, else from the module proxy. The name is a module or package path, with
    /// `@version` or not.
    fn resolve(&self, at: &Place, name: &str, version: Option<&str>) -> Result<Option<Library>> {
        let (path, pinned) = super::at_version(name.trim_matches('/'));
        let version = version.or(pinned);
        // The first part of a module path is a host name, with a dot.
        let is_path = path.split('/').next().is_some_and(|host| host.contains('.')) && path.split('/').all(safe);
        if !is_path || version.is_some_and(|v| !safe(v)) {
            return Ok(None);
        }
        let sums = sums(&at.tree)?;
        let (path, version) = match version {
            Some(version) => (path.to_string(), Some(version.to_string())),
            None => required(&at.tree, path, &sums)?,
        };
        let base = proxy();
        // The proxy has most of the candidates not, and it answers some of them with an error.
        let known = |module: &str, wanted: &Option<String>| {
            let url = match wanted {
                Some(wanted) => base.at(format!("{}/@v/{}.info", escape(module), escape(wanted))),
                None => base.at(format!("{}/@latest", escape(module))),
            };
            registry::json::<Info>(&url).ok().flatten().map(|info| info.version).filter(|v| safe(v))
        };
        let found = candidates(&path, version.as_deref()).into_iter().find_map(|(module, wanted)| known(&module, &wanted).map(|version| (module, version)));
        let Some((module, version)) = found else {
            bail!("{}", format!("the module proxy {base} has no module for {path} {}", version.unwrap_or_default()).trim());
        };
        let folder = format!("{}@{}", escape(&module), escape(&version));
        let installed = module_cache()?.join(&folder);
        if installed.is_dir() {
            return Ok(Some(Library { source: Some(installed), ..library(&module, &version) }));
        }
        let place = at.cache.join("modules").join(&folder);
        let archive = place.with_file_name(format!("{}.zip", files::name(&place)));
        if !registry::download(&base.at(format!("{}/@v/{}.zip", escape(&module), escape(&version))), &archive, None)? {
            bail!("the module proxy {base} has no zip of {module} {version}");
        }
        if let Some([_, _, expected]) = sums.iter().find(|[m, v, _]| *m == module && *v == version)
            && hash1(&archive).with_context(|| format!("cannot read {}", archive.display()))? != *expected
        {
            std::fs::remove_file(&archive).with_context(|| format!("cannot remove {}", archive.display()))?;
            bail!("the zip of {module} {version} does not match go.sum of the project");
        }
        let source = registry::unpack(&archive, &place, module.split('/').count(), registry::LARGEST_SOURCE)?;
        Ok(Some(Library { source: Some(source), ..library(&module, &version) }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manifest_names_its_modules() {
        let manifest = parse("module x\ngo 1.22\ntoolchain go1.22.3\nrequire a.org/one v1.0.0\nrequire (\n  b.org/two v2.0.0 // indirect\n\n)\n");
        assert_eq!((manifest.language.as_deref(), manifest.toolchain.as_deref()), (Some("1.22"), Some("go1.22.3")));
        let modules: Vec<_> = manifest.modules.iter().map(|m| (m.path.as_str(), m.version.as_str(), m.direct)).collect();
        assert_eq!(modules, [("a.org/one", "v1.0.0", true), ("b.org/two", "v2.0.0", false)]);
    }

    #[test]
    fn a_module_path_names_its_repository() {
        for (module, repository) in [
            ("github.com/shop/pay/v2", Some("https://github.com/shop/pay")),
            ("golang.org/x/text", Some("https://github.com/golang/text")),
            ("gopkg.in/yaml.v3", Some("https://github.com/go-yaml/yaml")),
            ("gopkg.in/shop/pay.v1", Some("https://github.com/shop/pay")),
            ("pay.example.org/sdk", None),
        ] {
            assert_eq!(hosted(module).as_deref(), repository, "{module}");
        }
    }

    #[test]
    fn a_package_path_means_its_module() {
        let some = |v: &str| Some(v.to_string());
        assert_eq!(candidates("a.org/m/p", None), [("a.org/m/p".into(), None), ("a.org/m".into(), None), ("a.org".into(), None)]);
        assert_eq!(candidates("a.org", Some("v2.1.0")), [("a.org/v2".into(), some("v2.1.0")), ("a.org".into(), some("v2.1.0+incompatible")), ("a.org".into(), some("v2.1.0"))]);
        assert_eq!(candidates("a.org/v3", Some("v3.0.0"))[0], ("a.org/v3".into(), some("v3.0.0")));
        assert!(same_module("a.org/m/v2", "a.org/m") && !same_module("a.org/m/v2x", "a.org/m") && !same_module("a.org/mx", "a.org/m"));
    }
}
