//! Source repositories at a tag, branch or commit: a server, tool or framework that is
//! not a package. `scratchcrew` gets the files with a shallow git fetch over https, copies the
//! text files and indexes them as one project. It never runs code of the repository.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::net::IpAddr;
use std::path::Path;
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use regex::Regex;
use scratchcrew_base::child_text;
use serde::{Deserialize, Serialize};

use super::Indexer;
use super::known::Known;
use super::one_library::Turn;
use super::provider::Library;

const MOST_DOWNLOAD: u64 = 1_000_000_000;
const MOST_FILES: usize = 100_000;
const MOST_TEXT: u64 = 500_000_000;
const GIT_TIME: Duration = Duration::from_secs(600);
/// Folders that hold copies of other projects, in many languages.
const COPIED_IN: [&str; 2] = ["vendor", "third_party"];

#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub url: String,
    pub place: String,
    pub reference: Option<String>,
    /// Checked addresses of the host for git, in the form of `http.curloptResolve`.
    pub pins: Vec<String>,
    /// One folder of the repository, such as `extensions/devservices`. A large repository is
    /// indexed one folder at a time.
    pub path: Option<String>,
}

/// The source with one folder of it. The folder is relative and has no `..`.
pub fn with_path(mut source: Source, path: Option<&str>) -> Result<Source> {
    let Some(path) = path.map(|p| p.trim().trim_matches('/')).filter(|p| !p.is_empty()) else { return Ok(source) };
    let fine = |part: &str| !matches!(part, "" | "." | "..") && part.chars().all(|c| c.is_ascii_alphanumeric() || "-._~@+".contains(c));
    if !path.split('/').all(fine) {
        bail!("path must be a folder of the repository, such as core/runtime, without .. and without the address");
    }
    source.path = Some(path.to_string());
    Ok(source)
}

fn folder_sizes(root: &Path) -> Vec<(String, usize)> {
    fn count(folder: &Path) -> usize {
        std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| match e.file_type() {
                Ok(kind) if kind.is_dir() => count(&e.path()),
                Ok(kind) if kind.is_file() => 1,
                _ => 0,
            })
            .sum()
    }
    let mut sizes: Vec<(String, usize)> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|k| k.is_dir()) && e.file_name() != ".git")
        .map(|e| (e.file_name().to_string_lossy().into_owned(), count(&e.path())))
        .collect();
    sizes.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    sizes
}

/// Read `https://host/owner/repo[.git][@REF]`, without `https://` too, and the address
/// of a tag, branch or commit page of the common hosts.
pub fn parse(raw: &str) -> Result<Source> {
    let raw = raw.trim();
    let use_https = "Give an https address such as https://github.com/owner/repo@v1.2.3";
    let rest = match raw.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("https") => rest,
        Some((scheme, _)) => bail!("only https addresses are allowed, not {scheme}. {use_https}"),
        None if raw.is_empty() || raw.starts_with(['/', '.', '~']) => bail!("not a local path. {use_https}"),
        None => raw,
    };
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    if has_login(raw) {
        bail!("no user name, password or ssh address. {use_https}");
    }
    if path.contains(['?', '#', '\\']) || rest.chars().any(|c| c.is_whitespace() || c.is_control()) {
        bail!("the address has a query, a fragment or a space. {use_https}");
    }
    let url = url::Url::parse(&format!("https://{authority}/")).context("not a valid host")?;
    let host = match url.host() {
        Some(url::Host::Domain(name)) if name.contains('.') => name.to_ascii_lowercase(),
        Some(url::Host::Ipv4(ip)) => ip.to_string(),
        _ => bail!("not a public host name: {authority}. {use_https}"),
    };
    let host = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    };
    let (path, after_at) = match path.split_once('@') {
        Some((path, reference)) => (path, Some(reference)),
        None => (path, None),
    };
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let (repo, from_page) = split_page(&parts)?;
    let reference = match (after_at, from_page) {
        (Some(_), Some(_)) => bail!("give the ref once, after @ or in the address"),
        (Some(r), None) => Some(r.to_string()),
        (None, page) => page,
    };
    if let Some(reference) = &reference
        && !valid_ref(reference)
    {
        bail!("not a valid tag, branch or commit: {reference}");
    }
    if repo.len() < 2 || repo.iter().any(|p| matches!(*p, "." | "..") || !p.chars().all(|c| c.is_ascii_alphanumeric() || "-._~".contains(c))) {
        bail!("the address names no repository. {use_https}");
    }
    let mut repo = repo.join("/");
    let url = format!("https://{host}/{repo}");
    if let Some(short) = repo.strip_suffix(".git") {
        repo = short.to_string();
    }
    Ok(Source { url, place: format!("{host}/{repo}"), reference, pins: Vec::new(), path: None })
}

/// True if an address holds a user or a password. scratchcrew reads no such address, because an address
/// becomes a part of names, errors and texts for workers. A browser also reads an address with too few
/// or too many slashes after its scheme, so the reading of the standard counts too.
pub fn has_login(address: &str) -> bool {
    let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
    let host = rest.split(['/', '\\', '?', '#']).next().unwrap_or_default();
    host.contains('@') || url::Url::parse(address.trim()).is_ok_and(|url| !url.username().is_empty() || url.password().is_some())
}

/// A text without the user and the password of each address in it. The error of a build tool can name the address
/// of a repository as the settings of the user have it.
pub fn without_logins(text: &str) -> Cow<'_, str> {
    static LOGIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"([A-Za-z][A-Za-z0-9+.-]*:\\?/\\?/)[^\s/?#"'<>\\]*@"#).expect("the pattern is valid"));
    LOGIN.replace_all(text, "$1")
}

/// A text with only the scheme and the host of each address in it. A package server can take a login in the user, in the
/// path and in the query of its address, so a text about a server shows none of them. A file has no host and stays.
pub fn servers_only(text: &str) -> Cow<'_, str> {
    static ADDRESS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"([A-Za-z][A-Za-z0-9+.-]*:\\?/\\?/)([^\s"'<>]*[^\s"'<>:,.;)\]}])"#).expect("a pattern in the source code is valid"));
    static HOST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9._-]+(:[0-9]+)?$|^\[[0-9A-Fa-f:.]+\](:[0-9]+)?$").expect("a pattern in the source code is valid"));
    ADDRESS.replace_all(text, |found: &regex::Captures| {
        let (scheme, rest) = (&found[1], &found[2]);
        if scheme.to_ascii_lowercase().starts_with("file:") {
            return found[0].to_string();
        }
        let server = rest.split(['/', '?', '#', '\\']).next().unwrap_or_default();
        let host = server.rsplit('@').next().unwrap_or_default();
        // A password can have a `/`, and then its first half stands where a host stands.
        format!("{scheme}{}", if HOST.is_match(host) { host } else { "..." })
    })
}

/// The repository path and the ref of a page address, such as `/owner/repo/tree/v1`
/// (GitHub), `/group/repo/-/tree/v1` (GitLab) or `/owner/repo/src/tag/v1` (Gitea).
fn split_page<'a>(parts: &[&'a str]) -> Result<(Vec<&'a str>, Option<String>)> {
    let (repo, tail) = match parts.iter().position(|p| *p == "-") {
        Some(at) => {
            let (repo, tail) = parts.split_at(at);
            (repo, tail.get(1..).unwrap_or_default())
        }
        None => match parts {
            [_, _, third, ..] if matches!(*third, "tree" | "blob" | "commit" | "releases" | "src") => parts.split_at(2),
            _ => (parts, &[][..]),
        },
    };
    let reference = match tail {
        [] => None,
        ["tree" | "commit" | "tags", rest @ ..] | ["releases", "tag", rest @ ..] | ["src", "tag" | "branch" | "commit", rest @ ..] if !rest.is_empty() => Some(rest.join("/")),
        _ => bail!("cannot read a ref from this address. Give it as https://host/owner/repo@REF"),
    };
    Ok((repo.to_vec(), reference))
}

fn valid_ref(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with(['-', '/', '.'])
        && !name.ends_with(['/', '.'])
        && !name.ends_with(".lock")
        && !name.contains("..")
        && !name.contains("//")
        && !name.contains("@{")
        && !name.chars().any(|c| c.is_control() || c.is_whitespace() || "~^:?*[\\".contains(c))
}

fn is_commit(name: &str) -> bool {
    (7..=64).contains(&name.len()) && name.chars().all(|c| c.is_ascii_hexdigit())
}

pub fn project(place: &str, label: &str) -> String {
    super::project_name(&format!("{}{place}-{label}", super::cache::Copy::Source.prefix()))
}

/// Refuse a host with a private or local address, and pin its public addresses for git,
/// so that the name cannot point elsewhere between this check and the download.
pub async fn check(source: &mut Source) -> Result<()> {
    let url = url::Url::parse(&source.url)?;
    let (host, port) = (url.host_str().context("no host")?.to_string(), url.port_or_known_default().unwrap_or(443));
    let addresses: Vec<IpAddr> = match host.parse::<IpAddr>() {
        Ok(ip) => vec![ip],
        Err(_) => tokio::net::lookup_host((host.as_str(), port)).await.with_context(|| format!("cannot find {host}"))?.map(|a| a.ip()).collect(),
    };
    if addresses.is_empty() || addresses.iter().any(|ip| !scratchcrew_base::guard::is_public(*ip)) {
        bail!("refused: {host} is a private or local address");
    }
    let listed: Vec<String> = addresses.iter().map(|ip| if ip.is_ipv6() { format!("[{ip}]") } else { ip.to_string() }).collect();
    source.pins = vec![format!("{host}:{port}:{}", listed.join(","))];
    Ok(())
}

#[derive(Debug, Clone)]
struct Remote {
    /// For the project name: the tag or branch, or the start of a commit.
    label: String,
    /// What the answer says: "tag v1", "branch main", "the default branch main".
    kind: String,
    fetch: String,
    id: String,
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
struct Done {
    place: String,
    id: String,
    commit: String,
    files: usize,
    /// The project of the whole repository at this ref, also for a folder of it.
    base: String,
    path: Option<String>,
    url: String,
    reference: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Indexed {
    pub project: String,
    /// The project name of the whole repository at its ref. Folders of one source share it.
    pub base: String,
    pub path: Option<String>,
    pub place: String,
    pub url: String,
    pub reference: Option<String>,
}

/// How long a lookup of `scratchcrew serve` waits for all indexes that it needs. A tool call of a worker ends
/// after 180 s.
pub const FILL_SECONDS: u64 = 100;

const MODULE_FILES: usize = 2000;

fn word_hits(clone: &Path, name: &str) -> Vec<(String, usize)> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(clone)
        // A path with unusual characters comes as it is, ended by a NUL, not quoted.
        .args(["-c", "core.quotePath=false", "grep", "-z", "-c", "-I", "-w", "-F", "-e", name, "HEAD"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    let Ok(output) = output else { return Vec::new() };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|l| {
            let (file, count) = l.strip_prefix("HEAD:")?.split_once('\0')?;
            Some((file.to_string(), count.trim().parse().ok()?))
        })
        .collect()
}

/// The file that most likely defines `name`: one whose file name is the name, else the one that
/// holds it most often.
pub fn defining_file(hits: &[(String, usize)], name: &str) -> Option<String> {
    let stem = |file: &str| Path::new(file).file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    let ending = |file: &str| Path::new(file).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    // A text that describes code defines nothing. A doc file named like the name would win and
    // lead to the wrong folder.
    let code: Vec<&(String, usize)> = hits.iter().filter(|(file, _)| !NOT_CODE.contains(&ending(file).as_str())).collect();
    let lower = name.to_lowercase();
    let most = |list: Vec<&&(String, usize)>| list.into_iter().max_by_key(|(file, count)| (*count, std::cmp::Reverse(file.len()))).map(|(file, _)| file.clone());
    most(code.iter().filter(|(file, _)| stem(file) == lower).collect()).or_else(|| most(code.iter().collect()))
}

const NOT_CODE: [&str; 9] = ["md", "markdown", "txt", "rst", "adoc", "asciidoc", "html", "htm", "log"];

/// The largest folder around `file` with at most `most` files, as `count` counts a folder.
/// None if even the folder of the file has more.
pub fn module_of(file: &str, most: usize, count: impl Fn(&str) -> usize) -> Option<String> {
    let mut best = None;
    let mut folder = Path::new(file).parent()?.to_path_buf();
    while !folder.as_os_str().is_empty() {
        let name = folder.to_string_lossy().into_owned();
        if count(&name) > most {
            break;
        }
        best = Some(name);
        folder = folder.parent().map(Path::to_path_buf).unwrap_or_default();
    }
    best
}

fn files_in(folder: &Path) -> usize {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| match e.file_type() {
            Ok(kind) if kind.is_dir() && e.file_name() != ".git" => files_in(&e.path()),
            Ok(kind) if kind.is_file() => 1,
            _ => 0,
        })
        .sum()
}

impl Indexer {
    /// Index a public source repository at a ref, once. `raw` is the address that an agent
    /// gave. Gives the text for the agent.
    pub async fn source(&self, raw: &str, path: Option<&str>) -> Result<String> {
        let mut source = with_path(parse(raw)?, path)?;
        check(&mut source).await?;
        self.index_source(&source).await
    }

    pub async fn index_source(&self, source: &Source) -> Result<String> {
        let folder = self.layout().src();
        std::fs::create_dir_all(&folder)?;
        let asked = remote(source, &folder).await;
        let label = match (&asked, &source.reference) {
            (Ok(remote), _) => remote.label.clone(),
            (Err(_), Some(reference)) => label_of(reference),
            (Err(e), None) => return Err(anyhow::anyhow!("{e:#}")),
        };
        let name = match &source.path {
            Some(path) => project(&source.place, &format!("{label}-{path}")),
            None => project(&source.place, &label),
        };
        let layout = self.layout();
        // Two workers can ask at the same time.
        let lock = scratchcrew_base::flock::open(&layout.lock(super::cache::Copy::Source, &name))?;
        let lock = tokio::task::spawn_blocking(move || scratchcrew_base::flock::Held::wait(lock)).await??;
        let done_file = layout.done(super::cache::Copy::Source, &name);
        let done: Option<Done> = super::read_json(&done_file).filter(|d: &Done| d.place == source.place);
        let known = done.is_some() && Known::default().has(self, &name).await?;
        let remote = match (asked, &done) {
            (Ok(remote), _) => remote,
            (Err(e), Some(done)) if known => {
                return Ok(format!(
                    "Source {}: project `{name}`, commit {}, {} files. The host did not answer, so this is the copy from an earlier call: {}\n",
                    source.place,
                    done.commit,
                    done.files,
                    super::short(&format!("{e:#}"))
                ));
            }
            (Err(e), _) => return Err(e),
        };
        if let Some(done) = done.as_ref().filter(|d| known && d.id == remote.id) {
            return Ok(answer(source, &remote, &name, done, true));
        }
        self.make_copy(source, &remote, &name, &label, &done_file, lock).await
    }

    /// Fetch a source that has no current copy, copy its text files and index them. `lock` is the
    /// lock of the project, which this holds until the copy is done.
    async fn make_copy(&self, source: &Source, remote: &Remote, name: &str, label: &str, done_file: &Path, lock: scratchcrew_base::flock::Held) -> Result<String> {
        let layout = self.layout();
        scratchcrew_base::shared_files::remove_mark(done_file)?;
        // The clone of the whole repository stays, for the folders that a lookup indexes later.
        // All folders of one source share it, so it has a lock of its own.
        let base = project(&source.place, label);
        let clone = layout.clone(&base);
        let clone_lock = scratchcrew_base::flock::open(&layout.clone_lock(&base))?;
        let clone_lock = tokio::task::spawn_blocking(move || scratchcrew_base::flock::Held::wait(clone_lock)).await??;
        let target = layout.copy(super::cache::Copy::Source, name);
        let made = download(source, remote, &clone, &target).await;
        // Only a source that is indexed one folder at a time needs its clone for later folders. Its
        // lock holds until the clone is gone, so that no folder job copies from it meanwhile.
        if source.path.is_none() && made.is_ok() {
            #[expect(clippy::let_underscore_must_use, reason = "a clone that stays costs only its space, and the next download checks its id")]
            let _ = std::fs::remove_dir_all(&clone);
            #[expect(clippy::let_underscore_must_use, reason = "a clone that stays costs only its space, and the next download checks its id")]
            let _ = std::fs::remove_file(layout.clone_id(&base));
        }
        drop(clone_lock);
        if made.is_err() {
            #[expect(clippy::let_underscore_must_use, reason = "the error of the copy is the answer")]
            let _ = std::fs::remove_dir_all(&target);
        }
        let (commit, files) = made?;
        let place = source.path.as_ref().map_or(source.place.clone(), |p| format!("{} folder {p}", source.place));
        if let Some(limit) = super::memory::max_source_files().filter(|limit| files > *limit) {
            let folders = folder_sizes(&target);
            #[expect(clippy::let_underscore_must_use, reason = "the error below is the answer")]
            let _ = std::fs::remove_dir_all(&target);
            bail!("{}", super::memory::too_many_files(&place, files, limit, &folders));
        }
        let project = self.index_folder(&target, Some(name), &mut Turn::free()).await?;
        let done = Done {
            place: source.place.clone(),
            id: remote.id.clone(),
            commit,
            files,
            base,
            path: source.path.clone(),
            url: source.url.clone(),
            reference: source.reference.clone(),
        };
        super::write_json(done_file, &done)?;
        drop(lock);
        Ok(answer(source, remote, &project, &done, false))
    }

    pub fn sources(&self) -> Vec<Indexed> {
        let folder = self.layout().src();
        let mut found = Vec::new();
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "done") {
                continue;
            }
            let Some(done) = super::read_json::<Done>(&path) else { continue };
            let Some(project) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) else { continue };
            let base = if done.base.is_empty() { project.clone() } else { done.base.clone() };
            found.push(Indexed { project, base, path: done.path, place: done.place, url: done.url, reference: done.reference });
        }
        found.sort_by(|a, b| a.project.cmp(&b.project));
        found
    }

    /// For a name that no indexed project defines: index the folder of a partly indexed source
    /// that holds it, so that the lookup can answer from the index. Gives the note and the new
    /// project, or a note with the file when the folder is too large to index now.
    /// `searched` are the sources that the lookup searches, so a folder of another ref of a
    /// source is never indexed for it.
    pub async fn fill(self: &std::sync::Arc<Self>, name: &str, searched: &[Indexed]) -> Option<std::result::Result<(String, String), String>> {
        let sources = self.sources();
        let mut bases: Vec<&Indexed> = searched.iter().filter(|s| s.path.is_some()).collect();
        bases.dedup_by(|a, b| a.base == b.base);
        let most = super::memory::max_source_files().map_or(MODULE_FILES, |m| m.min(MODULE_FILES));
        for indexed in bases {
            if sources.iter().any(|s| s.base == indexed.base && s.path.is_none()) {
                continue;
            }
            let clone = self.layout().clone(&indexed.base);
            // git grep and the count of files read the disk, so they leave the runtime.
            let (at, word) = (clone.clone(), name.to_string());
            let hits = tokio::task::spawn_blocking(move || word_hits(&at, &word)).await.unwrap_or_default();
            let Some(file) = defining_file(&hits, name) else { continue };
            let covered = sources.iter().any(|s| s.base == indexed.base && s.path.as_ref().is_some_and(|p| file.starts_with(&format!("{p}/"))));
            if covered {
                continue;
            }
            let (at, path) = (clone.clone(), file.clone());
            let module = tokio::task::spawn_blocking(move || module_of(&path, most, |f| files_in(&at.join(f)))).await.ok().flatten();
            let Some(module) = module else {
                return Some(Err(format!(
                    "The source {} holds \"{name}\" in {file}, in a folder that is too large to index during a lookup. Index it with code_index, source {} and path {}.",
                    indexed.place,
                    indexed.url,
                    Path::new(&file).parent().map(|p| p.display().to_string()).unwrap_or_default()
                )));
            };
            let whole = Source { url: indexed.url.clone(), place: indexed.place.clone(), reference: indexed.reference.clone(), pins: Vec::new(), path: None };
            // A folder from the files of the repository gets the check of a path that an agent gives.
            let Ok(mut source) = with_path(whole, Some(&module)) else { continue };
            // An agent gives only https addresses (see parse), and each one gets the check of its host.
            if source.url.starts_with("https://") && check(&mut source).await.is_err() {
                continue;
            }
            // In scratchcrew serve, the index runs on after the answer, because a tool call waits only up
            // to 180 s. On the command line, the process would end and stop it, so it waits.
            let me = self.clone();
            let indexing = tokio::spawn(async move { me.index_source(&source).await });
            let waited = match self.time_left() {
                Some(limit) => tokio::time::timeout(limit, indexing).await,
                None => Ok(indexing.await),
            };
            let indexed_now = match waited {
                Ok(Ok(result)) => result,
                Ok(Err(e)) => Err(anyhow::anyhow!("{e}")),
                Err(_) => {
                    return Some(Err(format!(
                        "The source {} holds \"{name}\" in {file}. Its folder {module} is being indexed now. Look the name up again in a few minutes.",
                        indexed.place
                    )));
                }
            };
            match indexed_now {
                Ok(_) => {
                    let project = self.sources().into_iter().find(|s| s.base == indexed.base && s.path.as_deref() == Some(module.as_str()))?.project;
                    return Some(Ok((format!("Indexed the folder {module} of {} for this lookup, because {file} holds the name.", indexed.place), project)));
                }
                Err(e) => return Some(Err(format!("The source {} holds \"{name}\" in {file}. Indexing its folder {module} failed: {e:#}", indexed.place))),
            }
        }
        None
    }
}

async fn remote(source: &Source, home: &Path) -> Result<Remote> {
    let Some(reference) = &source.reference else {
        let text = git(source, home, None, &["ls-remote", "--symref", "--", &source.url, "HEAD"]).await?;
        let branch = text.lines().find_map(|l| l.strip_prefix("ref: refs/heads/")?.strip_suffix("\tHEAD")).map(String::from);
        let id = text.lines().find_map(|l| l.strip_suffix("\tHEAD").filter(|id| is_commit(id))).context("the host names no default branch")?;
        let label = label_of(branch.as_deref().unwrap_or(id));
        let kind = branch.map_or("the default branch".into(), |b| format!("the default branch {b}"));
        return Ok(Remote { label, kind, fetch: "HEAD".into(), id: id.to_string() });
    };
    let (tag, branch) = (format!("refs/tags/{reference}"), format!("refs/heads/{reference}"));
    let text = git(source, home, None, &["ls-remote", "--", &source.url, &tag, &branch]).await?;
    let found = |wanted: &str| text.lines().find_map(|l| l.split_once('\t').filter(|(_, r)| *r == wanted).map(|(id, _)| id.to_string()));
    let named = |kind: &str, fetch: String, id: String| Remote { label: label_of(reference), kind: format!("{kind} {reference}"), fetch, id };
    if let Some(id) = found(&tag) {
        return Ok(named("tag", tag, id));
    }
    if let Some(id) = found(&branch) {
        return Ok(named("branch", branch, id));
    }
    if is_commit(reference) && matches!(reference.len(), 40 | 64) {
        let commit = reference.to_ascii_lowercase();
        return Ok(Remote { label: commit.get(..12).unwrap_or(&commit).to_string(), kind: format!("commit {commit}"), fetch: commit.clone(), id: commit });
    }
    if is_commit(reference) {
        bail!("the repository has no tag or branch {reference}. For a commit, give the full hash");
    }
    bail!("the repository has no tag or branch {reference}")
}

/// Fetch the ref into `clone` and copy its text files into `target`. Gives the commit
/// and the number of files.
async fn download(source: &Source, remote: &Remote, clone: &Path, target: &Path) -> Result<(String, usize)> {
    // A clone of the same object from an earlier call is used again.
    // The file of the commit, as the layout names it: `<base>.clone-id` next to `<base>.clone`.
    let fetched = clone.with_extension("clone-id");
    if std::fs::read_to_string(&fetched).ok().as_deref() != Some(remote.id.as_str()) || !clone.join(".git").is_dir() {
        scratchcrew_base::shared_files::remove_mark(&fetched)?;
        #[expect(clippy::let_underscore_must_use, reason = "both are usually not there, and create_dir_all below fails if the folder cannot be used")]
        let _ = std::fs::remove_dir_all(clone);
        std::fs::create_dir_all(clone)?;
        if let Err(e) = fill_clone(source, remote, clone, &[]).await {
            #[expect(clippy::let_underscore_must_use, reason = "the error of the fetch is the answer, and the next download starts the clone anew")]
            let _ = std::fs::remove_dir_all(clone);
            return Err(e);
        }
        std::fs::write(&fetched, &remote.id)?;
    }
    let commit = commit_of(source, clone).await?;
    let from = match &source.path {
        Some(path) => clone.join(path),
        None => clone.to_path_buf(),
    };
    if !from.is_dir() {
        let folders: Vec<String> = folder_sizes(clone).into_iter().map(|(name, _)| name).collect();
        bail!("{} at {} has no folder {}. Its top folders: {}", source.place, remote.kind, from.strip_prefix(clone).unwrap_or(&from).display(), folders.join(", "));
    }
    let copied = Library { source: Some(from), exclude: COPIED_IN.map(String::from).to_vec(), ..Library::default() };
    let to = target.to_path_buf();
    let reach = super::copy::Reach::Within(clone.to_path_buf());
    let files = tokio::task::spawn_blocking(move || super::copy_within(&copied, &to, Some((MOST_FILES, MOST_TEXT)), &reach)).await?;
    let files = files.with_context(|| format!("{} at {} cannot be indexed", source.place, remote.kind))?;
    if files == 0 {
        bail!("{} at {} has no text files", source.place, remote.kind);
    }
    Ok((commit, files))
}

/// Gets the files of the ref into the empty folder `clone`. `settings` are more settings for git.
async fn fill_clone(source: &Source, remote: &Remote, clone: &Path, settings: &[&str]) -> Result<()> {
    let (home, at) = (clone.parent().unwrap_or(clone), clone.to_string_lossy().into_owned());
    git(source, home, None, &["-C", &at, "init", "--quiet"]).await?;
    let fetch = ["-C", &at, "fetch", "--quiet", "--depth", "1", "--no-tags", "--no-recurse-submodules", "--", &source.url, &remote.fetch];
    git(source, home, Some(clone), &fetch).await?;
    let checkout = [&["-C", &at, "-c", "advice.detachedHead=false"], settings, &["checkout", "--quiet", "--detach", "FETCH_HEAD"]].concat();
    git(source, home, None, &checkout).await.map(|_| ())
}

async fn commit_of(source: &Source, clone: &Path) -> Result<String> {
    let (home, at) = (clone.parent().unwrap_or(clone), clone.to_string_lossy().into_owned());
    Ok(git(source, home, None, &["-C", &at, "rev-parse", "HEAD"]).await?.trim().to_string())
}

/// Gets the files of a public repository for a provider into the new folder `target`, without the data of
/// git, and gives the commit. The address passes the same rules as one that an agent gives. A link of the
/// repository comes as a plain file with its target as text, because a link can lead out of the folder.
pub async fn files_of(raw: &str, target: &Path) -> Result<String> {
    let mut source = parse(raw)?;
    check(&mut source).await?;
    files_of_source(&source, target).await
}

async fn files_of_source(source: &Source, target: &Path) -> Result<String> {
    std::fs::create_dir_all(target).with_context(|| format!("cannot make {}", target.display()))?;
    let remote = remote(source, target).await?;
    fill_clone(source, &remote, target, &["-c", "core.symlinks=false"]).await?;
    let commit = commit_of(source, target).await?;
    std::fs::remove_dir_all(target.join(".git")).context("cannot remove the data of git")?;
    Ok(commit)
}

fn label_of(reference: &str) -> String {
    if is_commit(reference) && reference.len() >= 40 { reference.get(..12).unwrap_or(reference).to_ascii_lowercase() } else { reference.to_string() }
}

fn answer(source: &Source, remote: &Remote, project: &str, done: &Done, again: bool) -> String {
    let when = if again { " It was indexed before." } else { "" };
    format!(
        "Source {}{} at {}: project `{project}`, commit {}, {} files.{when}\nLook names up in this project with the code tools. Files over 4 MB, binary files and the folders {} are not in it.\n",
        source.place,
        source.path.as_ref().map_or(String::new(), |p| format!(", folder {p}")),
        remote.kind,
        done.commit,
        done.files,
        super::ALWAYS_OUT.iter().chain(&COPIED_IN).copied().collect::<Vec<_>>().join(", ")
    )
}

/// Run git without the settings of this computer, with https only (or the scheme of a
/// test address), no stored passwords, no redirects and the checked host addresses. If
/// `watch` is given, stop when that folder grows past the download limit.
pub async fn git(source: &Source, home: &Path, watch: Option<&Path>, arguments: &[&str]) -> Result<String> {
    let remote = arguments.first().is_some_and(|first| matches!(*first, "ls-remote" | "fetch"));
    if remote && scratchcrew_web::reach::refusal_for(&source.url).is_some() {
        bail!("{} was not asked, as the way to the web is closed", source.url);
    }
    let scheme = source.url.split_once("://").map_or("https", |(s, _)| s);
    let mut command = tokio::process::Command::new("git");
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("LC_ALL", "C")
        .envs(scratchcrew_base::git::WITHOUT_LOGINS)
        .args(["-c", "protocol.allow=never", "-c", &format!("protocol.{scheme}.allow=always")])
        .args(["-c", "http.followRedirects=false", "-c", "credential.helper=", "-c", "core.hooksPath=/dev/null"])
        .current_dir(home)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    for name in ["SSL_CERT_FILE", "SSL_CERT_DIR", "GIT_SSL_CAINFO"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    for pin in &source.pins {
        command.args(["-c", &format!("http.curloptResolve={pin}")]);
    }
    command.args(arguments.iter().map(OsStr::new));
    let output = command.output();
    tokio::pin!(output);
    let deadline = tokio::time::sleep(GIT_TIME);
    tokio::pin!(deadline);
    let output = loop {
        tokio::select! {
            done = &mut output => break done.context("cannot run git")?,
            () = &mut deadline => bail!("git took longer than {} minutes", GIT_TIME.as_secs() / 60),
            () = tokio::time::sleep(Duration::from_secs(2)), if watch.is_some() => {
                let folder = watch.map(Path::to_path_buf).unwrap_or_default();
                let size = tokio::task::spawn_blocking(move || super::copy::folder_bytes(&folder)).await?;
                if size > MOST_DOWNLOAD {
                    bail!("{} is too large: the download passed {} MB", source.place, MOST_DOWNLOAD / 1_000_000);
                }
            }
        }
    };
    if !output.status.success() {
        let said = child_text::last_lines(&child_text::plain(&output.stderr), 3).replace('\n', " ");
        let hint = hint_for(&said);
        let what = arguments.iter().find(|a| ["ls-remote", "init", "fetch", "checkout", "rev-parse"].contains(a)).unwrap_or(&"");
        bail!("git {what} failed: {said}{hint}");
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// What the error text of git means for the caller. A repository that does not exist answers as
/// a private one: the host asks for a login, which git may not ask for here, or says not found.
fn hint_for(said: &str) -> &'static str {
    let lower = said.to_lowercase();
    if lower.contains("redirect") {
        ". The host sends this address elsewhere: give the new address"
    } else if ["could not read username", "terminal prompts disabled", "authentication failed", "repository not found", "not found"].iter().any(|w| lower.contains(w)) {
        ". No public repository is at this address: it does not exist, or it is private. Check the owner and the name of the repository"
    } else {
        ""
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn an_address_with_a_user_or_a_password_has_a_login_in_each_form_that_a_browser_reads() {
        for (address, login) in [
            ("https://reader:word@host.example/a", true),
            ("https://reader@host.example/a", true),
            ("https://:word@host.example/a", true),
            ("https://host.example@other.example/a", true),
            ("https:reader:word@host.example/a", true),
            ("https:///reader:word@host.example/a", true),
            ("https:\\reader:word@host.example/a", true),
            (" https://reader:word@host.example/a", true),
            ("reader@host.example:a/b", true),
            ("https://host.example/a", false),
            ("https://host.example/@scope/a", false),
            ("https://host.example/a?by=x@y.example", false),
            ("host.example/a/b@v1", false),
        ] {
            assert_eq!(has_login(address), login, "{address}");
        }
    }

    #[test]
    fn a_text_about_a_server_shows_only_its_host() {
        for (text, kept) in [
            ("error : no index at https://reader:pass-word@host.example/F/key/v3/index.json: 401", "error : no index at https://host.example: 401"),
            ("(https://host.example:8443/a?token=key).", "(https://host.example:8443)."),
            ("https://host.example#key, http://b.example/key", "https://host.example, http://b.example"),
            (r#"{"u":"https:\/\/host.example\/key\/x"}"#, r#"{"u":"https:\/\/host.example"}"#),
            ("https://reader:pass/word@host.example/x", "https://..."),
            ("https://[::1]:80/key", "https://[::1]:80"),
            ("git+ssh://git@host.example/key.git", "git+ssh://host.example"),
            ("no file:///tmp/feed/a.zip", "no file:///tmp/feed/a.zip"),
        ] {
            assert_eq!(servers_only(text), kept);
        }
    }

    #[test]
    fn a_text_loses_the_login_of_each_address() {
        for (text, kept) in [
            ("cannot get https://reader:pass-word@host.example/a, http://token@b.example:80", "cannot get https://host.example/a, http://b.example:80"),
            ("https://reader:p@ss@host.example", "https://host.example"),
            (r#"{"missing":"no https://reader:pass-word@host.example/a"}"#, r#"{"missing":"no https://host.example/a"}"#),
            (r#"{"u":"https:\/\/reader:pass-word@host.example"}"#, r#"{"u":"https:\/\/host.example"}"#),
            ("https://cdn.example/@scope/a@1.0 by a@b.example", "https://cdn.example/@scope/a@1.0 by a@b.example"),
        ] {
            assert_eq!(without_logins(text), kept);
        }
    }

    #[test]
    fn a_repository_that_does_not_exist_gets_one_clear_answer() {
        let absent = [
            "fatal: could not read Username for 'https://github.com': terminal prompts disabled",
            "remote: Repository not found. fatal: repository 'https://github.com/a/b/' not found",
            "fatal: Authentication failed for 'https://host/a/b/'",
        ];
        for said in absent {
            assert!(hint_for(said).contains("No public repository is at this address"), "{said}");
        }
        assert!(hint_for("error: RPC failed; HTTP 301 redirect").contains("give the new address"));
        assert_eq!(hint_for("fatal: unable to access: Could not resolve host"), "");
    }
    use super::*;
    use scratchcrew_testing::Folder;

    #[tokio::test]
    async fn the_files_for_a_provider_hold_no_link_and_no_data_of_git() {
        let (root, repo, _, commit) = scratchcrew_testing::repo_with_tree("files").unwrap();
        std::os::unix::fs::symlink("/etc/passwd", repo.join("link.lua")).unwrap();
        scratchcrew_testing::git(&repo, &["add", "-A"]).unwrap();
        scratchcrew_testing::git(&repo, &["commit", "-qm", "link"]).unwrap();
        scratchcrew_testing::git(&repo, &["tag", "-a", "v1", "-m", "v1", &commit]).unwrap();
        let source = |reference: Option<&str>| Source {
            url: format!("file://{}", repo.display()),
            place: "x/y".into(),
            reference: reference.map(String::from),
            pins: Vec::new(),
            path: None,
        };
        let (newest, tagged) = (root.join("newest"), root.join("tagged"));
        assert_ne!(files_of_source(&source(None), &newest).await.unwrap(), commit);
        assert_eq!(std::fs::read_to_string(newest.join("link.lua")).unwrap(), "/etc/passwd");
        assert!(!newest.join(".git").exists() && newest.join("a.txt").is_file());
        assert_eq!(files_of_source(&source(Some("v1")), &tagged).await.unwrap(), commit, "the commit and not the tag");
        assert!(files_of_source(&source(Some("v2")), &root.join("none")).await.is_err());
        // The address of a package passes the rules for an address of an agent.
        for refused in ["file:///etc", "https://user:word@example.org/a/b", "https://127.0.0.1/a/b"] {
            assert!(files_of(refused, &root.join("none")).await.is_err(), "{refused}");
        }
    }

    #[test]
    fn a_text_hit_keeps_a_path_with_spaces_and_letters_that_are_not_ascii() {
        let repo = Folder::new("scratchcrew-hits");
        std::fs::create_dir_all(repo.join("my mod/größe")).unwrap();
        std::fs::write(repo.join("my mod/größe/Helper.cs"), "class Helper {}\nHelper h;\n").unwrap();
        let git = |args: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&repo).args(args).status().unwrap().success());
        git(&["init", "--quiet"]);
        git(&["add", "--all"]);
        git(&["-c", "user.name=t", "-c", "user.email=t@localhost", "commit", "--quiet", "-m", "one"]);
        assert_eq!(word_hits(&repo, "Helper"), [("my mod/größe/Helper.cs".to_string(), 2)]);
        let whole = Source { url: "https://h/o/r".into(), place: "h/o/r".into(), reference: None, pins: Vec::new(), path: None };
        assert!(with_path(whole, Some("my mod")).is_err(), "a folder with a space is no path that the index takes");
    }

    #[test]
    fn the_defining_file_and_its_module_are_found() {
        let hits = vec![("a/Use.kt".to_string(), 9), ("lib/x/helper.kt".to_string(), 2), ("docs/HELPER.md".to_string(), 1), ("t/helper.kt".to_string(), 1)];
        assert_eq!(defining_file(&hits, "Helper").as_deref(), Some("lib/x/helper.kt"), "a code file named like the name wins, the one that holds it most");
        let docs = vec![("docs/HELPER.md".to_string(), 5), ("README.txt".to_string(), 2)];
        assert_eq!(defining_file(&docs, "Helper"), None, "a text about code defines nothing");
        let usage = vec![("a/Use.kt".to_string(), 9), ("b/Other.kt".to_string(), 2)];
        assert_eq!(defining_file(&usage, "Helper").as_deref(), Some("a/Use.kt"), "else the file that holds it most");
        assert_eq!(defining_file(&[], "Helper"), None);
        let size = |folder: &str| match folder {
            "big/mod/src" => 40,
            "big/mod" => 90,
            "big" => 5000,
            _ => 0,
        };
        assert_eq!(module_of("big/mod/src/A.kt", 100, size).as_deref(), Some("big/mod"));
        assert_eq!(module_of("big/mod/src/A.kt", 10, size), None, "the folder of the file is too large");
        assert_eq!(module_of("A.kt", 100, size), None, "a file at the top has no folder");
    }

    fn parsed(raw: &str) -> (String, String, Option<String>) {
        let s = parse(raw).unwrap_or_else(|e| panic!("{raw}: {e:#}"));
        (s.url, s.place, s.reference)
    }

    #[test]
    fn common_forms_of_an_address_are_read() {
        let gh = |r: Option<&str>| ("https://github.com/jellyfin/jellyfin".to_string(), "github.com/jellyfin/jellyfin".to_string(), r.map(String::from));
        assert_eq!(parsed("https://github.com/jellyfin/jellyfin"), gh(None));
        assert_eq!(parsed("github.com/jellyfin/jellyfin@v10.11.11"), gh(Some("v10.11.11")));
        assert_eq!(parsed("HTTPS://GitHub.com/jellyfin/jellyfin/"), ("https://github.com/jellyfin/jellyfin".into(), "github.com/jellyfin/jellyfin".into(), None));
        assert_eq!(parsed("https://github.com/jellyfin/jellyfin/tree/release-10.11.z"), gh(Some("release-10.11.z")));
        assert_eq!(parsed("https://github.com/jellyfin/jellyfin/releases/tag/v10.11.11"), gh(Some("v10.11.11")));
        let git = parsed("https://github.com/quarkusio/quarkus.git@3.15.1");
        assert_eq!(git, ("https://github.com/quarkusio/quarkus.git".into(), "github.com/quarkusio/quarkus".into(), Some("3.15.1".into())));
        let lab = parsed("https://gitlab.com/group/sub/project/-/tree/feature/x");
        assert_eq!(lab, ("https://gitlab.com/group/sub/project".into(), "gitlab.com/group/sub/project".into(), Some("feature/x".into())));
        assert_eq!(parsed("gitlab.com/group/sub/project").2, None);
        assert_eq!(parsed("https://codeberg.org/forgejo/forgejo/src/tag/v9.0.0").2.as_deref(), Some("v9.0.0"));
        assert_eq!(parsed("https://git.example.org:8443/a/b@0123456789abcdef0123456789abcdef01234567").1, "git.example.org:8443/a/b");
        // Tags of packages in one repository hold an @.
        assert_eq!(parsed("github.com/o/r@@scope/pkg@1.2.0").2.as_deref(), Some("@scope/pkg@1.2.0"));
    }

    #[test]
    fn unsafe_or_unclear_addresses_are_refused() {
        for raw in [
            "",
            "/home/x/repo",
            "./repo",
            "~/repo",
            "file:///etc/repo",
            "http://github.com/o/r",
            "ssh://git@github.com/o/r",
            "git@github.com:o/r.git",
            "git://github.com/o/r",
            "https://user:token@github.com/o/r",
            "https://token@github.com/o/r",
            "https://github.com/o",
            "https://github.com/o/r?x=1",
            "https://github.com/o/r#v1",
            "https://github.com/o/r@--upload-pack=x",
            "https://github.com/o/r@a..b",
            "https://github.com/o/r@v1 x",
            "https://github.com/o/../r",
            "https://github.com/o/r/tree/v1@v2",
            "https://github.com/o/r/blob/v1/README.md",
            "https://localhost/o/r",
            "https://[::1]/o/r",
        ] {
            assert!(parse(raw).is_err(), "{raw} must be refused");
        }
    }

    #[tokio::test]
    async fn private_hosts_are_refused() {
        for raw in ["https://127.0.0.1/o/r", "https://192.168.1.10/o/r", "https://10.0.0.1:3000/o/r"] {
            let mut source = parse(raw).unwrap();
            assert!(check(&mut source).await.is_err(), "{raw} must be refused");
        }
        let mut public = parse("https://1.1.1.1/o/r").unwrap();
        check(&mut public).await.unwrap();
        assert_eq!(public.pins, ["1.1.1.1:443:1.1.1.1"]);
    }

    #[test]
    fn the_project_names_host_repository_and_ref() {
        assert_eq!(project("github.com/jellyfin/jellyfin", "v10.11.11"), "src-github.com-jellyfin-jellyfin-v10.11.11");
        assert_eq!(project("gitlab.com/g/s/p", &label_of("feature/x")), "src-gitlab.com-g-s-p-feature-x");
        assert_eq!(project("github.com/o/r", &label_of("0123456789ABCDEF0123456789abcdef01234567")), "src-github.com-o-r-0123456789ab");
        assert_eq!(project("host.org:8443/o/r", "@scope/pkg@1.0"), "src-host.org-8443-o-r-scope-pkg-1.0");
    }
}
