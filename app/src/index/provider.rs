//! Providers: small programs that know one language. `scratchcrew` itself knows none.
//! The format is described in `providers/README.md`.

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Library {
    /// File name of the provider that reported it.
    #[serde(skip)]
    pub provider: PathBuf,
    /// It came from `provider resolve`, not from the list of the build.
    #[serde(skip)]
    pub from_registry: bool,
    /// Short name of the language or package system, such as "rust" or "nuget".
    pub ecosystem: String,
    pub name: String,
    pub version: String,
    /// The project names it itself.
    pub direct: bool,
    pub standard: bool,
    pub source: Option<PathBuf>,
    pub parts: Vec<PathBuf>,
    /// Only files whose names end like this. Empty means every text file.
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    /// The provider can make the sources: `provider fetch KEY FOLDER`.
    pub fetch: Option<String>,
    pub missing: Option<String>,
    pub signatures: bool,
    /// Other names that mean this library, such as the import names of a package.
    pub names: Vec<String>,
    /// Libraries that a build can add by name, such as those of a platform. An entry
    /// with this list is not a library itself.
    pub manages: Vec<String>,
    /// The line that imports a name of this library, with the marks of providers/README.md.
    pub import: Option<String>,
    /// Folders at the start of a file path that are not part of the import path.
    pub import_skip: usize,
    /// In the answer of `related`: the direct library that this one sits next to.
    pub near: Option<String>,
}

impl Library {
    /// Name of the graph project. The same library version has the same name in every
    /// repository, so it is indexed once.
    pub fn project(&self) -> String {
        let name = if self.standard && self.name == "std" { "std" } else { &self.name };
        super::project_name(&format!("{}{}-{name}-{}", super::cache::Copy::Library.prefix(), self.ecosystem, self.version))
    }

    pub fn matches(&self, wanted: &str) -> bool {
        let wanted = wanted.trim();
        // Java names come as "group:artifact" or "group:artifact:version" too.
        let dotted = (self.ecosystem == "maven" && wanted.contains(':')).then(|| wanted.strip_suffix(&format!(":{}", self.version)).unwrap_or(wanted).replace(':', "."));
        let wanted = dotted.as_deref().unwrap_or(wanted);
        wanted == self.name
            || self.names.iter().any(|n| n == wanted)
            || wanted == self.project()
            || [format!("{}-{}", self.name, self.version), format!("{}@{}", self.name, self.version), format!("{} {}", self.name, self.version)].contains(&wanted.to_string())
            || (self.standard && (wanted == format!("{}-{}", self.ecosystem, self.name) || (self.name == "std" && wanted == self.ecosystem)))
            // Long names such as "group.artifact" or "host/owner/module": the end is enough.
            || ['.', '/'].iter().any(|s| self.name.ends_with(&format!("{s}{wanted}")))
    }
}

#[derive(Debug, Clone)]
pub struct Call<'a> {
    /// Where the provider keeps results. The same for all work trees of a repository.
    pub state: PathBuf,
    /// Where the provider keeps things that every repository can use.
    pub cache: PathBuf,
    /// The provider may run the build tool in this folder. This runs project files.
    pub build_in: Option<&'a Path>,
    /// The work tree of the workers for which scratchcrew runs the provider outside their sandbox, in the
    /// sandbox of a worker that writes there. None for a run as it is, by hand or in such a sandbox.
    pub for_workers: Option<&'a Path>,
    /// The cache of scratchcrew, where the run makes its room and finds the folders of the workers.
    pub root: PathBuf,
    pub caches: Vec<PathBuf>,
    /// The variables that a run for workers does not get.
    pub secrets: Vec<String>,
}

/// The output of a provider, with the view of the sandbox that it ran in, if it ran in one. The
/// room of that sandbox lasts as long as the answer, so that a source that the provider named in it
/// can be kept before the room goes.
struct Answer {
    text: String,
    view: Option<crate::sandbox::View>,
    _room: Option<crate::sandbox_run::ForWorkers>,
}

/// The providers, by file name. A later folder replaces a provider of an earlier one.
pub fn find(folders: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = BTreeMap::new();
    for folder in folders {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let runnable = entry.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
            let path = entry.path();
            if let (true, Some(name)) = (runnable, path.file_name()) {
                found.insert(name.to_os_string(), path);
            }
        }
    }
    found.into_values().collect()
}

fn name(provider: &Path) -> String {
    provider.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

async fn run(provider: &Path, arguments: &[&std::ffi::OsStr], call: &Call<'_>, writes: &[&Path]) -> Result<Answer> {
    let layout = crate::index::cache::Layout::new(&call.root);
    // The folders of the workers can hold a link that a command left on the way.
    crate::shared_files::make_folders(&layout.state(), &call.state)?;
    crate::shared_files::make_folders(&layout.shared(), &call.cache)?;
    // The sandbox, and with it the room of the run, lasts until the provider ends.
    let mut sandbox = match call.for_workers {
        Some(tree) => {
            let writable: Vec<&Path> = call.build_in.into_iter().chain(writes.iter().copied()).collect();
            Some(crate::sandbox_run::for_workers(&call.root, tree, &writable, &call.caches, provider, arguments).context("it cannot start in the sandbox of a worker")?)
        }
        None => None,
    };
    let mut command = match sandbox.as_mut() {
        Some(sandbox) => tokio::process::Command::from(std::mem::replace(&mut sandbox.command, std::process::Command::new("true"))),
        None => {
            let mut command = tokio::process::Command::new(provider);
            command.args(arguments);
            command
        }
    };
    command
        // Not the repository: nothing in it can change how the provider starts.
        .current_dir("/")
        .env("SCRATCHCREW_STATE", &call.state)
        .env("SCRATCHCREW_CACHE", &call.cache)
        .env_remove("SCRATCHCREW_BUILD_IN")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if let Some(folder) = call.build_in {
        command.env("SCRATCHCREW_BUILD_IN", folder);
    }
    if call.for_workers.is_some() {
        for name in &call.secrets {
            command.env_remove(name);
        }
    }
    let output = tokio::time::timeout(Duration::from_secs(1800), command.output()).await.context("it took longer than 30 minutes")?.context("it does not start")?;
    let errors = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        let mut last: Vec<&str> = errors.lines().rev().filter(|l| !l.trim().is_empty()).take(8).collect();
        last.reverse();
        bail!("{}", last.join("\n"));
    }
    for line in errors.lines() {
        eprintln!("{}: {line}", name(provider));
    }
    Ok(Answer { text: String::from_utf8_lossy(&output.stdout).into_owned(), view: sandbox.as_ref().map(|s| s.view.clone()), _room: sandbox })
}

pub async fn list(provider: &Path, tree: &Path, call: &Call<'_>) -> Result<Vec<Library>> {
    parse(provider, &run(provider, &["list".as_ref(), tree.as_os_str()], call, &[]).await?, &call.cache)
}

/// Ask one provider to get one library from its package registry, whether the
/// repository in `tree` uses it or not. An empty answer means that the provider does
/// not know this kind of name.
pub async fn resolve(provider: &Path, tree: &Path, name: &str, version: Option<&str>, call: &Call<'_>) -> Result<Vec<Library>> {
    let mut arguments: Vec<&std::ffi::OsStr> = vec!["resolve".as_ref(), tree.as_os_str(), name.as_ref()];
    arguments.extend(version.map(std::ffi::OsStr::new));
    parse(provider, &run(provider, &arguments, call, &[]).await?, &call.cache)
}

/// The libraries of the answer of a provider. A source that it names in its sandbox is named by
/// its place on the computer, where scratchcrew copies it.
fn parse(provider: &Path, answer: &Answer, cache: &Path) -> Result<Vec<Library>> {
    // The room of the run holds /tmp and /var/tmp, and the provider's own caches in them.
    let room = answer.view.as_ref().and_then(|v| v.own_tmp.first()).and_then(|tmp| tmp.parent());
    answer
        .text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| {
            let mut library: Library = serde_json::from_str(line).with_context(|| format!("bad line: {line}"))?;
            if library.ecosystem.is_empty() || library.name.is_empty() {
                bail!("a line has no ecosystem or no name: {line}");
            }
            if library.source.as_ref().is_some_and(|s| !s.is_absolute()) {
                bail!("a source is not a full path: {line}");
            }
            library.provider = provider.to_path_buf();
            if let (Some(view), Some(source)) = (&answer.view, &library.source) {
                library.source = Some(view.on_host(source));
            }
            if let (Some(room), Some(source)) = (room, &library.source)
                && source.starts_with(room)
            {
                library.source = super::copy::keep(source, room, &cache.join("kept"))
                    .inspect_err(|e| eprintln!("{}: the sources of {} in the room of its run are not kept: {e:#}", name(provider), library.name))
                    .ok();
            }
            Ok(library)
        })
        .collect()
}

/// Ask one provider for the libraries next to the direct ones: other modules of the same library, and
/// the libraries that the direct ones use. A provider that does not know this call prints nothing.
pub async fn related(provider: &Path, tree: &Path, call: &Call<'_>) -> Result<Vec<Library>> {
    parse(provider, &run(provider, &["related".as_ref(), tree.as_os_str()], call, &[]).await?, &call.cache)
}

/// The file name patterns of the build files of the language of one provider, such as
/// `*.gradle.kts` or `Cargo.toml`. A provider that does not know this call prints nothing.
pub async fn build_files(provider: &Path, call: &Call<'_>) -> Result<Vec<String>> {
    let text = run(provider, &["build-files".as_ref()], call, &[]).await?.text;
    Ok(text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.contains('/')).map(String::from).collect())
}

/// The folders of packages that one provider reads, such as a registry of Cargo or the store of
/// Maven: full paths. A provider that does not know this call prints nothing.
pub async fn caches(provider: &Path, call: &Call<'_>) -> Result<Vec<PathBuf>> {
    let text = run(provider, &["caches".as_ref()], call, &[]).await?.text;
    Ok(text.lines().map(str::trim).filter(|l| !l.is_empty()).map(PathBuf::from).filter(|p| p.is_absolute()).collect())
}

/// True if the file name at the end of `path` matches one of the patterns of [`build_files`]. A `*`
/// stands for any text.
pub fn is_build_file(patterns: &[String], path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    patterns.iter().any(|pattern| glob(pattern.as_bytes(), name.as_bytes()))
}

fn glob(pattern: &[u8], name: &[u8]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some((b'*', rest)) => (0..=name.len()).any(|at| glob(rest, &name[at..])),
        Some((first, rest)) => name.first() == Some(first) && glob(rest, &name[1..]),
    }
}

pub async fn fetch(library: &Library, key: &str, target: &Path, call: &Call<'_>) -> Result<()> {
    run(&library.provider, &["fetch".as_ref(), key.as_ref(), target.as_os_str()], call, &[target]).await.map(drop)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    #[test]
    fn a_source_in_the_room_of_a_provider_is_kept_before_the_room_goes() {
        // The build tool of a worker downloads into the own cache of its room, which it sees at
        // /tmp, and the room goes when the provider ends, before scratchcrew copies the sources.
        let root = std::env::temp_dir().join(format!("scratchcrew-provider-{}", crate::config::random_hex(6)));
        let room = root.join("rooms/coder-x.abc");
        let (tmp, var_tmp, cache) = (room.join("tmp"), room.join("var-tmp"), root.join("shared/jvm"));
        let jar = tmp.join("gradle-home/caches/files-2.1/g/a/1.0/f00d/a-1.0-sources.jar");
        std::fs::create_dir_all(jar.parent().unwrap()).unwrap();
        std::fs::write(&jar, b"PK sources").unwrap();
        std::fs::create_dir_all(var_tmp.join("src/b")).unwrap();
        std::fs::write(var_tmp.join("src/b/B.java"), "class B {}").unwrap();
        // A link that a build script left in its room leads out of it, here to a file of the user.
        std::fs::write(root.join("secret"), "key").unwrap();
        std::os::unix::fs::symlink(root.join("secret"), tmp.join("evil.jar")).unwrap();
        // A work tree below /tmp, which the sandbox shows at its own place.
        let view = crate::sandbox::View { own_tmp: vec![tmp.clone(), var_tmp.clone()], readable: vec!["/tmp/w/tree".into()], ..crate::sandbox::View::default() };
        let line = |name: &str, source: &str| format!(r#"{{"ecosystem":"maven","name":"{name}","version":"1.0","source":"{source}"}}"#);
        let text = [
            line("a", "/tmp/gradle-home/caches/files-2.1/g/a/1.0/f00d/a-1.0-sources.jar"),
            line("b", "/var/tmp/src"),
            line("evil", "/tmp/evil.jar"),
            line("shared", "/opt/maven/c-1.0-sources.jar"),
            line("tree", "/tmp/w/tree/libs/d-1.0-sources.jar"),
        ]
        .join("\n");
        let answer = super::Answer { text, view: Some(view), _room: None };
        let found = super::parse(Path::new("/p/jvm"), &answer, &cache).unwrap();
        std::fs::remove_dir_all(&room).unwrap();
        let source = |name: &str| found.iter().find(|l| l.name == name).and_then(|l| l.source.clone());
        let kept = source("a").unwrap();
        assert!(kept.starts_with(&cache), "{}", kept.display());
        assert_eq!(std::fs::read(&kept).unwrap(), b"PK sources");
        assert_eq!(std::fs::read_to_string(source("b").unwrap().join("b/B.java")).unwrap(), "class B {}");
        assert_eq!(source("evil"), None, "a link out of the room takes nothing along");
        assert_eq!(source("shared"), Some(PathBuf::from("/opt/maven/c-1.0-sources.jar")), "a source outside the room stays where it is");
        assert_eq!(source("tree"), Some(PathBuf::from("/tmp/w/tree/libs/d-1.0-sources.jar")), "a folder shown at its own place stays");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_build_file_is_found_by_the_name_at_the_end_of_its_path() {
        let patterns: Vec<String> = ["*.gradle.kts", "pom.xml", "requirements*.txt"].map(String::from).into();
        for path in ["build.gradle.kts", "app/build.gradle.kts", "pom.xml", "requirements-dev.txt", "requirements.txt"] {
            assert!(super::is_build_file(&patterns, path), "{path}");
        }
        for path in ["src/Main.kt", "pom.xml.bak", "docs/requirements.md", "gradle.kts.txt"] {
            assert!(!super::is_build_file(&patterns, path), "{path}");
        }
    }
}
