//! Go: the standard library of the Go version of the project, and the modules of `go.mod` with the code
//! that a build takes for them. With a build folder it runs `go mod download`.

mod code;
mod manifest;
mod modules;

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use base64::Engine;
use serde::Deserialize;

use self::code::Code;
use self::manifest::{Manifest, VENDORED};
use self::modules::Modules;
use super::downloads::Shelf;
use super::exact::{Exact, may_ask_registry, released};
use super::registry::Address;
use super::version_managers::{self, Choice};
use super::{Owners, Place, Provider, add_unlisted, files, is_word, origin, registry, set, strings, tool};
use scratchcrew_index::index::provider::{Library, Origin};

pub(crate) struct Go;

/// The endings of the files that the index reads.
const KINDS: [&str; 2] = [".go", ".md"];
const SKIP: [&str; 5] = ["target", "node_modules", "vendor", "testdata", files::DEPS_OF_CMAKE];

fn safe(text: &str) -> bool {
    is_word(text, "._+-", "._+-")
}

fn safe_path(path: &str) -> bool {
    path.split('/').all(|part| part != ".." && safe(&part.replace('~', "")))
}

fn numbers(version: &str) -> Vec<u64> {
    super::numbers(version).into_iter().take(3).collect()
}

/// The names of Go in the files of version managers.
const NAMES: &[&str] = &["go", "golang"];

/// The Go for projects without a version manager.
fn go() -> PathBuf {
    set("SCRATCHCREW_GO").map(PathBuf::from).or_else(|| tool::which("go")).unwrap_or("/usr/local/go/bin/go".into())
}

/// What a version manager chooses for the code in `folder`. A Go in the settings of the user counts before it.
fn chosen(tree: &Path, folder: &Path) -> Option<Choice> {
    set("SCRATCHCREW_GO").is_none().then(|| version_managers::chosen(tree, folder, NAMES))?
}

/// A setting of Go, asked outside the repository and without a download of another version.
fn setting(name: &str) -> Option<String> {
    // The settings of the user are the same for each Go, so any answers if a shell of a version manager has the only one.
    let ask = |program: &Path| Some(tool::ask(program, &["env", name], &[("GOTOOLCHAIN", "local")])).filter(|value| !value.is_empty());
    set(name).or_else(|| ask(&go())).or_else(|| ask(&version_managers::newest(NAMES, "go").filter(|_| name != "GOROOT")?))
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

/// The folder of a module in the module cache.
fn cached(path: &str, version: &str) -> String {
    format!("{}@{}", escape(path), escape(version))
}

/// The module cache writes a capital letter as "!" and the small letter.
fn escape(path: &str) -> String {
    path.chars().flat_map(|c| if c.is_ascii_uppercase() { vec!['!', c.to_ascii_lowercase()] } else { vec![c] }).collect()
}

/// A Go file imports a package: the folder of the module path. The name is used with it.
fn library(name: &str, version: &str) -> Library {
    Library {
        ecosystem: "go".into(),
        name: name.into(),
        version: version.into(),
        include: strings(&KINDS),
        exclude: strings(&["testdata"]),
        import: Some(format!("import \"{name}/{{folder/}}\"")),
        ..Default::default()
    }
}

/// The files `go.mod` and `go.work` of a repository with a module.
fn manifests(tree: &Path) -> Result<Vec<Manifest>> {
    let mut found = Manifest::all(tree, "go.mod")?;
    if !found.is_empty() {
        found.extend(Manifest::all(tree, "go.work")?);
    }
    Ok(found)
}

/// The manifest whose Go counts for the repository: the newest one, which can build all others.
fn newest(manifests: &[Manifest]) -> Option<&Manifest> {
    manifests.iter().max_by_key(|m| numbers(m.toolchain.as_deref().or(m.language.as_deref()).unwrap_or("0")))
}

/// The standard library of the Go that a version manager chooses. None if this Go starts a newer one, because the
/// manifest asks for it.
fn of_manager(choice: &Choice, manifest: &Manifest) -> Option<Library> {
    let program = choice.program("go");
    let missing = |version: &str| Library { version: version.into(), missing: Some(choice.missing("Go")), ..standard() };
    match (choice, program) {
        (Choice::Open, _) => None,
        (Choice::Version(version, _), Some(program)) => {
            let source = program.parent()?.parent()?.join("src");
            (!manifest.is_newer_than(version)).then(|| Library { version: version.clone(), source: Some(source), ..standard() })
        }
        (_, _) => Some(missing(choice.version().unwrap_or("unknown"))),
    }
}

/// The code of a Go that another Go downloaded into the module cache.
fn downloaded_go(cache: &Path, version: &str) -> Option<PathBuf> {
    // After the version comes the system, as in `go1.25.0.linux-amd64`.
    let is_it = |name: &str| name.strip_prefix(&format!("toolchain@v0.0.1-{version}.")).is_some_and(|system| system.starts_with(|c: char| c.is_ascii_alphabetic()));
    Some(files::entries(&cache.join("golang.org"), is_it).first()?.join("src"))
}

fn standard_library(tree: &Path, cache: &Path, manifest: &Manifest) -> Library {
    let choice = chosen(tree, &manifest.folder);
    if let Some(library) = choice.as_ref().and_then(|choice| of_manager(choice, manifest)) {
        return library;
    }
    let (language, toolchain) = (manifest.language.as_deref(), manifest.toolchain.as_deref());
    let installed = root();
    let found = |version: &str, source: PathBuf| Library { version: version.trim_start_matches("go").into(), source: Some(source), ..standard() };
    let missing = |version: &str, why: String| Library { version: version.trim_start_matches("go").into(), missing: Some(why), ..standard() };
    // Some distributions leave the file out. A build of theirs adds its settings to the version, as in go1.27.5-X:nodwarf5.
    let stated = files::text(&installed.join("VERSION")).ok().or_else(|| setting("GOVERSION").filter(|_| installed.join("src").is_dir()));
    let have = stated.and_then(|t| t.split_whitespace().next().and_then(|v| v.split("-X:").next()).map(String::from));
    let of_manager = choice.as_ref().and_then(Choice::version);
    // A Go starts one that the manifest asks for from the module cache, if it is newer than itself.
    let is_older = |have: &str| manifest.is_newer_than(have);
    if let Some((version, source)) = manifest.release().and_then(|release| Some((release.clone(), downloaded_go(cache, &release)?)))
        && of_manager.or(have.as_deref()).is_none_or(is_older)
    {
        return found(&version, source);
    }
    let wanted = toolchain.map(String::from).or_else(|| language.map(|l| format!("go{l}")));
    match (have, wanted) {
        (None, Some(wanted)) if of_manager.is_some() => missing(&wanted, format!("the project asks for {wanted}, the version manager has {}", of_manager.unwrap_or_default())),
        (None, wanted) => missing(wanted.as_deref().unwrap_or("unknown"), "no Go installation found".into()),
        (Some(have), Some(wanted)) if is_older(&have) => missing(&wanted, format!("the project asks for {wanted}, this computer has {have}")),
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
    Address::new(first.unwrap_or(PUBLIC_PROXY)).public_only_if(|url| url == PUBLIC_PROXY)
}

/// True if `module` is `path`, or `path` with a major version at its end, such as `/v2`.
fn same_module(module: &str, path: &str) -> bool {
    module.strip_prefix(path).is_some_and(|end| end.is_empty() || end.strip_prefix("/v").is_some_and(is_number))
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_digit())
}

const SUMS: [&str; 2] = ["go.sum", "go.work.sum"];

/// The lines of the files `go.sum` and `go.work.sum`: module, version and hash.
fn sums(tree: &Path) -> Result<Vec<[String; 3]>> {
    let mut found = Vec::new();
    for file in files::of_project(tree, &SKIP, files::DEPTH, &|n| SUMS.contains(&n))? {
        for line in files::text(&file)?.lines() {
            if let [module, version, hash] = line.split_whitespace().collect::<Vec<_>>()[..] {
                found.push([module, version, hash].map(String::from));
            }
        }
    }
    Ok(found)
}

/// The module and the newest version that `go.sum` of the project names for a module path. A module that
/// `go.mod` does not name can be there, such as one that only another module needs.
fn summed(path: &str, sums: &[[String; 3]]) -> (String, Option<String>) {
    let newest = sums.iter().filter(|[m, v, _]| same_module(m, path) && !v.ends_with("/go.mod")).max_by(|[_, one, _], [_, other, _]| code::order(one, other));
    newest.map_or((path.to_string(), None), |[m, v, _]| (m.clone(), Some(v.clone())))
}

/// The folder of a module in the module cache, or in the copy of that cache below `at`, where it comes from
/// the module proxy. None if the proxy does not have it.
fn downloaded(at: &Place, sums: &[[String; 3]], module: &str, version: &str) -> Result<Option<(Exact, PathBuf)>> {
    let installed = module_cache()?.join(cached(module, version));
    if installed.is_dir() {
        return Ok(Some((Exact::plain(version), installed)));
    }
    let base = proxy();
    let url = base.at(format!("{}/@v/{}.zip", escape(module), escape(version)));
    let Some(archive) = Shelf::of(&at.cache, "go", &base).get(&url, &format!("{}@{version}.zip", module.replace('/', "+")), None)? else { return Ok(None) };
    if let Some([_, _, expected]) = sums.iter().find(|[m, v, _]| *m == module && *v == version)
        && hash1(&archive.file).with_context(|| format!("cannot read {}", archive.file.display()))? != *expected
    {
        std::fs::remove_file(&archive.file).with_context(|| format!("cannot remove {}", archive.file.display()))?;
        bail!("the zip of {module} {version} does not match go.sum of the project");
    }
    archive.unpack(module, version, module.split('/').count(), registry::LARGEST_SOURCE).map(Some)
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

    fn registry(&self) -> Option<&'static str> {
        Some("go")
    }

    fn build_files(&self) -> &'static [&'static str] {
        &["go.mod", "go.sum", "go.work", "go.work.sum", VENDORED]
    }

    /// The files that choose the Go.
    fn reads(&self, tree: &Path) -> Result<Vec<PathBuf>> {
        Ok(version_managers::reads(tree, newest(&manifests(tree)?).map(|manifest| manifest.folder.as_path())))
    }

    fn build_files_not_in(&self) -> &'static [&'static str] {
        &SKIP
    }

    fn caches(&self) -> Result<Vec<PathBuf>> {
        Ok([vec![module_cache()?, root()], version_managers::installs(NAMES)?].concat())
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
            // A build whose download fails does not stop the downloads of the others.
            let mut failed = Vec::new();
            for folder in code::downloads(build)? {
                let of_manager = chosen(build, &folder).and_then(|choice| choice.program("go"));
                let mut command = Command::new(of_manager.as_deref().unwrap_or(&go()));
                if of_manager.is_some() {
                    // The variable can belong to another Go, and each one finds its own folder without it.
                    command.env_remove("GOROOT");
                }
                let done = tool::run(command.args(["mod", "download"]).current_dir(folder))?;
                if !done.status.success() {
                    failed.push(tool::lines(&done).join("\n"));
                }
            }
            if !failed.is_empty() {
                bail!("go mod download failed: {}", failed.join("\n"));
            }
        }
        let cache = module_cache()?;
        let mut found: Vec<Library> = newest(&manifests).map(|manifest| standard_library(&at.tree, &cache, manifest)).into_iter().collect();
        let modules = Modules::of(at)?;
        let mut libraries: Vec<Library> = modules.all.iter().filter_map(|module| modules.library(module)).collect();
        libraries.sort_by(|one, other| (&one.name, &one.version).cmp(&(&other.name, &other.version)));
        libraries.dedup_by(|one, other| (&one.name, &one.version) == (&other.name, &other.version));
        found.extend(libraries);
        add_unlisted(self, &mut found, true, modules.proven());
        Ok(found)
    }

    /// The required modules, as far as this repository lists them too.
    fn related(&self, at: &Place, owners: &Owners) -> Result<Vec<Library>> {
        let modules = Modules::of(at)?;
        let (direct, others): (Vec<_>, Vec<_>) = modules.all.iter().partition(|module| module.direct);
        let mut told: BTreeSet<&str> = direct.iter().map(|module| module.name.as_str()).collect();
        let mut found = Vec::new();
        for module in modules.all.iter().filter(|module| owners.hold(&module.name, module.code_version(), module.direct)) {
            let folder = match &module.code {
                Code::Cached { path, version } => modules.cache.join(cached(path, version)),
                Code::Outside(folder) | Code::Own(folder) => folder.clone(),
            };
            for used in Manifest::of(&folder, "go.mod")?.map(|manifest| manifest.modules).unwrap_or_default() {
                if let Some(used) = others.iter().find(|other| other.name == used.path)
                    && told.insert(&used.name)
                {
                    found.extend(modules.library(used).map(|library| Library { near: Some(module.name.clone()), ..library }));
                }
            }
        }
        Ok(found)
    }

    fn origin(&self, at: &Place, library: &Library) -> Result<Origin> {
        let (modules, released) = (Modules::of(at)?, released(&library.version));
        let (name, version) = match modules.all.iter().find(|module| module.name == library.name && module.code_version() == released).map(|module| &module.code) {
            Some(Code::Cached { path, version }) => (path.as_str(), version.as_str()),
            // Nothing says where the code of a folder is from.
            Some(Code::Outside(_) | Code::Own(_)) => return Ok(Origin::default()),
            None => (library.name.as_str(), released),
        };
        // The go command keeps what the proxy said about a version, with the repository of the module.
        let file = modules.cache.join("cache/download").join(escape(name)).join("@v").join(format!("{}.info", escape(version)));
        let info = files::text(&file).ok().and_then(|t| serde_json::from_str::<Info>(&t).ok());
        let told = origin::of(info.and_then(|i| i.origin).map(|o| o.url).as_deref(), [None, None]);
        Ok(if told.repository.is_some() { told } else { origin::of(hosted(name).as_deref(), [None, None]) })
    }

    /// Only the proxy of the Go project is public, and Go must use it for each module.
    fn is_public(&self, ecosystem: &str, name: &str, version: &str) -> Result<bool> {
        let is_plain = setting("GOPROXY").is_some_and(|proxies| proxies.starts_with(PUBLIC_PROXY)) && setting("GONOPROXY").is_none() && setting("GOPRIVATE").is_none();
        if ecosystem != "go" || !is_plain || !name.split('/').all(safe) || !safe(version) {
            return Ok(false);
        }
        Ok(registry::get(&Address::new(PUBLIC_PROXY).at(format!("{}/@v/{}.info", escape(name), escape(version))))?.is_some())
    }

    /// A package path can go on after the version, as in `golang.org/x/text@v0.14.0/language`.
    fn parts<'a>(&self, text: &'a str) -> (Cow<'a, str>, Option<&'a str>) {
        let (module, rest) = text.split_once('@').unwrap_or((text, ""));
        let (version, package) = rest.split_once('/').unwrap_or((rest, ""));
        let name = if package.is_empty() { module.into() } else { format!("{module}/{package}").into() };
        (name, Some(version).filter(|version| !version.is_empty()))
    }

    /// The code that a build of the project takes, else the module from the module cache or the module proxy.
    /// The name is a module or package path.
    fn resolve(&self, at: &Place, name: &str, asked: Option<&str>) -> Result<Option<Library>> {
        let path = name.trim_matches('/');
        // The first part of a module path is a host name, with a dot.
        let is_path = path.split('/').next().is_some_and(|host| host.contains('.')) && path.split('/').all(safe);
        if !is_path || asked.is_some_and(|v| !safe(released(v))) {
            return Ok(None);
        }
        let modules = Modules::of(at)?;
        if let Some(library) = modules.meant(at, path, asked)? {
            return Ok(Some(library));
        }
        may_ask_registry(at, path, asked)?;
        let (path, version) = asked.map_or_else(|| summed(path, &modules.sums), |version| (path.to_string(), Some(version.to_string())));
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
        let (exact, source) = downloaded(at, &modules.sums, &module, &version)?.with_context(|| format!("the module proxy {base} has no zip of {module} {version}"))?;
        Ok(Some(Library { source: Some(source), public: exact.public, ..library(&module, &exact.version) }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
