//! The view of the sandbox of the commands of a worker: which folders are hidden, and which
//! come back to read or to write. This is the one place that decides it.
//!
//! The view comes from the environment that `scratchcrew delegate` sets, and from the settings file that
//! `scratchcrew delegate` writes from `[sandbox]` of `scratchcrew.toml`.

use std::collections::BTreeSet;
use std::env;
use std::path::{Component, Path, PathBuf};

use scratchcrew_config::config::RoleSandbox;

/// The exit status of `scratchcrew sandbox check` and `scratchcrew sandbox named` when they find a hidden path.
pub const HIDDEN: i32 = scratchcrew_base::exit::NO;

/// Programs of the common toolchains in the home folder. A folder that does not exist is skipped.
const TOOLCHAINS: [&str; 28] = [
    ".sdkman",
    ".rustup",
    ".cargo/bin",
    ".cargo/env",
    ".cargo/config.toml",
    ".local/bin",
    ".local/lib",
    ".local/share/pnpm",
    ".local/share/fnm",
    ".local/share/mise",
    ".nvm",
    ".volta",
    ".fnm",
    ".bun",
    ".deno",
    ".pyenv",
    ".rbenv",
    ".asdf",
    ".jdks",
    ".dotnet",
    "go/bin",
    ".ghcup",
    ".elan",
    ".juliaup",
    "miniforge3",
    "miniconda3",
    "anaconda3",
    "mambaforge",
];

/// The variables that name the certificate bundle of the web cache. The bundle comes back, not
/// its key.
const CERTIFICATES: [&str; 7] = ["SSL_CERT_FILE", "CURL_CA_BUNDLE", "REQUESTS_CA_BUNDLE", "PIP_CERT", "NODE_EXTRA_CA_CERTS", "CARGO_HTTP_CAINFO", "GIT_SSL_CAINFO"];

/// A folder that a worker that writes can change. With `place`, the folder is shown there.
#[derive(Debug, Clone, PartialEq)]
pub struct Writable {
    pub folder: PathBuf,
    pub place: Option<PathBuf>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct View {
    pub hidden: Vec<PathBuf>,
    pub readable: Vec<PathBuf>,
    pub writable: Vec<Writable>,
    pub containers: bool,
    /// The most memory in MB of each command, with the processes that it starts.
    pub memory_mb: Option<u64>,
    pub network: Network,
    pub host_ports: Vec<u16>,
    /// The /var/tmp of the commands of a worker with a /tmp of its own (SCRATCHCREW_TMP), when a folder
    /// is hidden. Some tools, such as podman load, write large files there.
    pub var_tmp: Option<PathBuf>,
    /// The folders that the commands see as /tmp and /var/tmp. The runner binds them itself, and crewhand
    /// maps a /tmp path of a file tool to them before the fence judges it, so the view only shows them.
    pub own_tmp: Vec<PathBuf>,
    /// Places that the view hides inside a folder that it shows: the files of the main checkout that
    /// git ignores, such as secrets. No mask lies inside the folder of another.
    pub masks: Vec<Mask>,
    /// The folders of the code index that hold all copies of libraries and sources. The view shows
    /// only the copies of the repository, as they are at each call, also those made after the start.
    pub copy_folders: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mask {
    pub path: PathBuf,
    /// A folder becomes an empty folder, a file an empty file.
    pub folder: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Network {
    /// A network namespace of their own, with its own loopback. See `sandbox_net`.
    #[default]
    Own,
    Host,
}

/// The variable that gives the commands the container service ("1") or keeps it from them, in place
/// of the setting `containers` of the role.
pub const CONTAINERS: &str = "SCRATCHCREW_SANDBOX_CONTAINERS";

/// Whether the commands get the container service: the variable `CONTAINERS` if it is set, else the
/// setting of the role.
pub fn gets_containers(variable: Option<&str>, setting: bool) -> bool {
    variable.map_or(setting, |c| c == "1")
}

/// The variable with the file of the [sandbox] settings of the role whose commands run (`config::RoleSandbox`).
/// Without it, a command gets the default settings, and so no container service.
pub const SETTINGS: &str = "SCRATCHCREW_SANDBOX_SETTINGS";

/// The variable with more files and folders that the commands read, joined with `:`.
pub const READ: &str = "SCRATCHCREW_SANDBOX_READ";

#[derive(Debug, Default, Clone)]
pub struct Inputs {
    pub home: PathBuf,
    pub cache: PathBuf,
    pub settings: PathBuf,
    pub settings_file: RoleSandbox,
    pub read: String,
    pub write: String,
    pub hide: String,
    pub containers: Option<String>,
    pub host_network: Option<String>,
    pub hide_home: Option<String>,
    pub runtime: Option<PathBuf>,
    pub path: String,
    pub own: String,
    pub writable: String,
    pub certificates: Vec<String>,
    /// SCRATCHCREW_TMP: the /tmp of the commands of a worker that lasts for its whole run.
    pub tmp: Option<PathBuf>,
    pub copies: Vec<PathBuf>,
}

pub(crate) fn var(name: &str) -> Option<String> {
    env::var(name).ok().filter(|v| !v.is_empty())
}

impl Inputs {
    pub fn from_env(copies: Copies) -> anyhow::Result<Inputs> {
        Inputs::of(&scratchcrew_base::vars::Vars::default(), copies)
    }

    /// The [sandbox] settings of the role whose commands run, from the file that `SETTINGS` names.
    /// A settings file that is named but cannot be read or parsed stops the sandbox: without it,
    /// hidden folders could show.
    pub fn settings_file(vars: &scratchcrew_base::vars::Vars) -> anyhow::Result<RoleSandbox> {
        match vars.get(SETTINGS) {
            Some(file) => {
                let text = std::fs::read_to_string(&file).map_err(|e| anyhow::anyhow!("cannot read the sandbox settings {file}: {e}"))?;
                serde_json::from_str(&text).map_err(|e| anyhow::anyhow!("the sandbox settings {file} are not valid: {e}"))
            }
            None => Ok(RoleSandbox::default()),
        }
    }

    pub fn of(vars: &scratchcrew_base::vars::Vars, copies: Copies) -> anyhow::Result<Inputs> {
        let var = |name: &str| vars.get(name);
        let (home, cache, settings) = (scratchcrew_base::paths::home()?, scratchcrew_base::paths::cache_dir()?, scratchcrew_base::paths::config_dir()?);
        let settings_file = Inputs::settings_file(vars)?;
        let copies = copies_of(copies, &cache, &var("SCRATCHCREW_SANDBOX_OWN").unwrap_or_default());
        Ok(Inputs {
            home,
            cache,
            copies,
            settings,
            settings_file,
            read: var(READ).unwrap_or_default(),
            write: var("SCRATCHCREW_SANDBOX_WRITE").unwrap_or_default(),
            hide: var("SCRATCHCREW_SANDBOX_HIDE").unwrap_or_default(),
            containers: var(CONTAINERS),
            host_network: var("SCRATCHCREW_SANDBOX_HOST_NETWORK"),
            hide_home: var("SCRATCHCREW_SANDBOX_HOME"),
            runtime: var("XDG_RUNTIME_DIR").map(PathBuf::from),
            path: var("PATH").unwrap_or_default(),
            own: var("SCRATCHCREW_SANDBOX_OWN").unwrap_or_default(),
            writable: var("SCRATCHCREW_WRITABLE").unwrap_or_default(),
            certificates: CERTIFICATES.iter().filter_map(|name| var(name)).collect(),
            tmp: var("SCRATCHCREW_TMP").map(PathBuf::from),
        })
    }
}

impl Inputs {
    /// The inputs of a program that scratchcrew runs for the workers of `tree`, outside their sandbox. It may
    /// run code of the work tree, such as a build file, so it sees no more than a worker that writes there.
    pub fn for_workers(cache: &Path, tree: &Path, shown: &[&Path], tmp: &Path, writable: &str, copies: Copies) -> anyhow::Result<Inputs> {
        let own = std::iter::once(tree).chain(shown.iter().copied()).map(|p| p.display().to_string()).collect::<Vec<_>>().join(":");
        let mut inputs = Inputs::from_env(copies)?;
        inputs.cache = cache.to_path_buf();
        inputs.copies = copies_of(copies, &inputs.cache, &own);
        inputs.own = own;
        inputs.writable = writable.to_string();
        inputs.tmp = Some(tmp.to_path_buf());
        Ok(inputs)
    }
}

/// The copies of libraries and sources in the cache `cache` that the repositories of `own` use.
/// The code index knows them. The code that builds the inputs of a sandbox gives this function,
/// so that the sandbox needs no code of the index.
pub type Copies = fn(cache: &Path, own: &[PathBuf]) -> Vec<PathBuf>;

fn copies_of(copies: Copies, cache: &Path, own: &str) -> Vec<PathBuf> {
    copies(cache, &split(own).map(PathBuf::from).collect::<Vec<_>>())
}

fn split(list: &str) -> impl Iterator<Item = &str> {
    list.split(':').filter(|e| !e.is_empty())
}

fn writable(entry: &str) -> Writable {
    match entry.split_once('=') {
        Some((folder, place)) => Writable { folder: folder.into(), place: Some(place.into()) },
        None => Writable { folder: entry.into(), place: None },
    }
}

/// The folders that every command gets its own of, so that none sees those of the computer.
pub const COVERED: [&str; 4] = ["/tmp", "/var/tmp", "/dev", "/proc"];

/// The folders on the computer that entries of a `write` setting or of SCRATCHCREW_SANDBOX_WRITE let the
/// commands change: `~/` for the home folder, the FOLDER of FOLDER=PLACE, and no entry "-PATH".
pub fn written_by_settings(home: &Path, entries: &[String]) -> Vec<PathBuf> {
    entries.iter().filter(|e| !e.is_empty() && !e.starts_with('-')).map(|e| writable(&expand(home, e)).folder).filter(|f| f.is_absolute()).collect()
}

impl Inputs {
    /// The inputs of a worker that reads in `tree`: what any worker of that tree sees. `extra` adds
    /// lists such as the settings of scratchcrew.toml, which a process outside a worker has in no file.
    pub fn reader_of(cache: &Path, tree: &Path, extra: Option<&RoleSandbox>, copies: Copies) -> anyhow::Result<Inputs> {
        let own = tree.display().to_string();
        let mut inputs = Inputs::from_env(copies)?;
        if let Some(extra) = extra {
            inputs.add(extra);
        }
        inputs.cache = cache.to_path_buf();
        inputs.copies = copies_of(copies, cache, &own);
        inputs.own = own;
        inputs.tmp = None;
        Ok(inputs)
    }

    /// The lists of the settings `extra` added to those of the settings file. A setting of the file
    /// for the home folder wins.
    pub fn add(&mut self, extra: &RoleSandbox) {
        let file = &mut self.settings_file;
        file.read.extend(extra.read.iter().cloned());
        file.write.extend(extra.write.iter().cloned());
        file.hide.extend(extra.hide.iter().cloned());
        file.hide_home = file.hide_home.or(extra.hide_home);
    }

    pub fn written(&self) -> Vec<PathBuf> {
        let entries: Vec<String> = self.settings_file.write.iter().cloned().chain(split(&self.write).map(String::from)).collect();
        written_by_settings(&self.home, &entries)
    }
}

fn expand(home: &Path, entry: &str) -> String {
    match entry {
        "~" => home.display().to_string(),
        _ => match entry.strip_prefix("~/") {
            Some(rest) => home.join(rest).display().to_string(),
            None => entry.to_string(),
        },
    }
}

/// The main checkout of a worker whose work folder is another work tree, and the places in it that
/// git ignores. Without the files of the checkout, git would call each of them deleted. The ignored
/// places stay hidden, as they can hold secrets, and without an answer of git all of it stays hidden.
fn main_checkout(own: &str) -> Option<(PathBuf, Vec<Mask>)> {
    let own: Vec<PathBuf> = split(own).map(PathBuf::from).collect();
    let git = own.iter().find(|p| p.file_name().is_some_and(|n| n == ".git") && p.is_dir())?;
    let main = git.parent()?.canonicalize().ok()?;
    if own.iter().any(|p| p.canonicalize().ok().as_ref() == Some(&main)) {
        return None;
    }
    let output = std::process::Command::new("git")
        .arg("--git-dir")
        .arg(git)
        .arg("--work-tree")
        .arg(&main)
        .args(["-c", "core.fsmonitor=false", "ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let masks = String::from_utf8_lossy(&output.stdout)
        .split('\0')
        .filter(|entry| !entry.is_empty())
        .map(|entry| Mask { path: main.join(entry.trim_end_matches('/')), folder: entry.ends_with('/') })
        // bwrap mounts on no link, and the target of a link is in view or hidden by its own place.
        .filter(|mask| !mask.path.is_symlink())
        .collect();
    Some((main, outermost(masks)))
}

/// The masks without those inside a folder that another mask hides. git lists a folder whose files
/// all are ignored, and beside it the files that a .gitignore in that folder ignores. The empty
/// folder of the outer mask hides them already, and it is read-only, so bwrap could make no place
/// there for their mounts.
fn outermost(masks: Vec<Mask>) -> Vec<Mask> {
    let folders: Vec<PathBuf> = masks.iter().filter(|m| m.folder).map(|m| m.path.clone()).collect();
    masks.into_iter().filter(|m| !folders.iter().any(|f| m.path != *f && m.path.starts_with(f))).collect()
}

/// The full paths of the lists `hide`, `read` and `write`, and the default entries that an entry
/// "-PATH" of any list removes. An entry that is no full path is left out.
fn entries(home: &Path, lists: [&[String]; 3]) -> ([Vec<String>; 3], BTreeSet<PathBuf>) {
    let mut removed = BTreeSet::new();
    let sorted = lists.map(|list| {
        let mut kept = Vec::new();
        for entry in list {
            match entry.strip_prefix('-') {
                Some(rest) => {
                    removed.insert(PathBuf::from(expand(home, rest)));
                }
                None => {
                    let entry = expand(home, entry);
                    if entry.starts_with('/') {
                        kept.push(entry);
                    }
                }
            }
        }
        kept
    });
    (sorted, removed)
}

impl View {
    /// The view for these inputs. A setting of the file comes first, then the variables. A
    /// variable wins over a setting. An entry "-PATH" removes a default entry.
    pub fn new(inputs: &Inputs) -> View {
        let set = &inputs.settings_file;
        let (mut reads, mut writes, mut hides) = (set.read.clone(), set.write.clone(), set.hide.clone());
        let memory_mb = set.memory_mb.filter(|mb| *mb > 0);
        reads.extend(split(&inputs.read).map(String::from));
        writes.extend(split(&inputs.write).map(String::from));
        hides.extend(split(&inputs.hide).map(String::from));
        let containers = gets_containers(inputs.containers.as_deref(), set.containers);
        let hide_home = inputs.hide_home.as_deref().map_or(set.hide_home.unwrap_or(true), |h| h != "0");
        // Only "1" shares the network of the computer: any other value keeps the own network.
        let network = match inputs.host_network.as_deref().map_or(set.host_network, |h| h == "1") {
            true => Network::Host,
            false => Network::Own,
        };

        let host_ports = set.host_ports.clone();
        let layout = crate::cache_layout::Layout::new(&inputs.cache);
        let copy_folders = vec![layout.lib(), layout.src()];
        let mut view = View { containers, memory_mb, network, host_ports, copy_folders, ..View::default() };
        if hide_home {
            view.hide_home(inputs, &hides, &reads, &writes);
            if let Some((main, masks)) = main_checkout(&inputs.own) {
                view.readable.push(main);
                view.masks = masks;
            }
        }
        view.writable.extend(split(&inputs.writable).map(writable));
        // Only a worker that writes has a room, and only its commands get the writable folders,
        // so a worker that only reads gets none in its view, for the fence and the file tools too.
        if inputs.tmp.is_none() {
            view.writable.clear();
        }
        view.var_tmp = inputs.tmp.as_deref().and_then(crate::room::Room::of).filter(|_| !view.hidden.is_empty()).map(|room| room.var_tmp);
        view.own_tmp = inputs.tmp.iter().cloned().chain(inputs.tmp.as_deref().and_then(crate::room::Room::of).map(|room| room.var_tmp)).collect();
        view
    }

    fn hide_home(&mut self, inputs: &Inputs, hides: &[String], reads: &[String], writes: &[String]) {
        let home = &inputs.home;
        let ([hides, reads, writes], removed) = entries(home, [hides, reads, writes]);
        self.hidden.push(home.clone());
        if let Some(runtime) = inputs.runtime.as_ref().filter(|r| r.is_dir()) {
            self.hidden.push(runtime.clone());
        }
        self.hidden.extend(hides.iter().map(PathBuf::from).filter(|p| p.is_dir()));
        self.readable.extend(reads.iter().map(PathBuf::from));
        self.writable.extend(writes.iter().map(|w| writable(w)));
        let mut defaults: Vec<PathBuf> = TOOLCHAINS.iter().map(|t| home.join(t)).collect();
        defaults.extend(split(&inputs.path).map(PathBuf::from).filter(|p| p.starts_with(home) && p != home));
        defaults.extend(split(&inputs.own).map(PathBuf::from));
        // "scratchcrew artifacts" and "scratchcrew index" read the lists of the code index and the settings.
        defaults.extend([inputs.cache.join("repos"), inputs.settings.join("scratchcrew.toml"), inputs.settings.join("providers")]);
        // The graph tools name files in the copies of the libraries of the repository.
        defaults.extend(inputs.copies.iter().cloned());
        defaults.extend(inputs.certificates.iter().map(PathBuf::from));
        for entry in defaults {
            if entry.exists() && !removed.contains(&entry) {
                self.readable.push(entry);
            }
        }
        // Workers share their own registry of Cargo. It is not yours, so a bad worker cannot
        // change the sources that your own builds use.
        if home.join(".cargo").is_dir() {
            for entry in ["registry", "git"] {
                let place = home.join(".cargo").join(entry);
                if !removed.contains(&place) {
                    // Not in the writable folder `workers`: a command could swap it for a link.
                    let folder = crate::room::Folders::new(&inputs.cache).cargo(entry);
                    self.writable.push(Writable { folder, place: Some(place) });
                }
            }
        }
    }

    /// The lines of `scratchcrew sandbox view`: "hide", "read" or "write", a tab, the path, and for a folder
    /// shown at another place, a tab and that place. Then "containers" with 0 or 1, and "memory" and
    /// "vartmp" with their value if there is one.
    pub fn lines(&self) -> String {
        let mut out = String::new();
        for path in &self.hidden {
            out.push_str(&format!("hide\t{}\n", path.display()));
        }
        for path in &self.readable {
            out.push_str(&format!("read\t{}\n", path.display()));
        }
        for entry in &self.writable {
            match &entry.place {
                Some(place) => out.push_str(&format!("write\t{}\t{}\n", entry.folder.display(), place.display())),
                None => out.push_str(&format!("write\t{}\n", entry.folder.display())),
            }
        }
        out.push_str(&format!("containers\t{}\n", u8::from(self.containers)));
        if let Some(mb) = self.memory_mb {
            out.push_str(&format!("memory\t{mb}\n"));
        }
        if let Some(folder) = &self.var_tmp {
            out.push_str(&format!("vartmp\t{}\n", folder.display()));
        }
        for mask in &self.masks {
            out.push_str(&format!("mask\t{}\n", mask.path.display()));
        }
        out
    }

    pub fn places(&self) -> Vec<PathBuf> {
        let writable = self.writable.iter().map(|w| w.place.clone().unwrap_or_else(|| w.folder.clone()));
        self.hidden.iter().chain(&self.readable).cloned().chain(writable).collect()
    }

    /// The place on the computer of a path that a command sees. Below a folder that the sandbox shows
    /// at another place, such as the Cargo registry of the workers, the path maps to that folder.
    pub fn on_host(&self, path: &Path) -> PathBuf {
        for entry in &self.writable {
            if let Some(rest) = entry.place.as_deref().and_then(|place| path.strip_prefix(place).ok()) {
                return entry.folder.join(rest);
            }
        }
        self.in_room(path).unwrap_or_else(|| path.to_path_buf())
    }

    /// The place in the room of the view of a path that a command sees below /tmp or /var/tmp. None
    /// for a path elsewhere, for a view without a room, and for a folder that the sandbox shows at
    /// its own place there, such as a work tree below /tmp.
    pub fn in_room(&self, path: &Path) -> Option<PathBuf> {
        let at_own_place = self.readable.iter().any(|f| path.starts_with(f)) || self.writable.iter().any(|w| w.place.is_none() && path.starts_with(&w.folder));
        let places = ["/tmp", "/var/tmp"].iter().zip(&self.own_tmp);
        places.filter(|_| !at_own_place).find_map(|(place, folder)| path.strip_prefix(place).ok().map(|rest| folder.join(rest)))
    }

    pub fn copy_project(&self, path: &Path) -> Option<String> {
        let folder = self.copy_folders.iter().find(|f| path.starts_with(f))?;
        path.strip_prefix(folder).ok()?.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned())
    }

    /// Links are followed, so a link in the work tree to a hidden folder is hidden.
    pub fn visible(&self, path: &Path) -> bool {
        // A path behind too many links is hidden: the check fails closed.
        let Some(target) = resolve_links(path) else { return false };
        if self.own_tmp.iter().any(|folder| target.starts_with(real(folder))) {
            return true;
        }
        if self.masks.iter().any(|mask| target.starts_with(&mask.path)) {
            return false;
        }
        if !self.hidden.iter().any(|folder| target.starts_with(real(folder))) {
            return true;
        }
        let shown = self.readable.iter().chain(self.writable.iter().map(|w| &w.folder));
        shown.into_iter().any(|folder| target.starts_with(real(folder)))
    }
}

pub(crate) fn absolute(path: &Path) -> PathBuf {
    let full = if path.is_absolute() { path.to_path_buf() } else { env::current_dir().unwrap_or_default().join(path) };
    let mut out = PathBuf::new();
    for part in full.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other @ (Component::Prefix(_) | Component::RootDir | Component::Normal(_)) => out.push(other),
        }
    }
    out
}

/// The most links that `real` follows: a loop of links has no end.
const MOST_LINKS: usize = 40;

/// The real path: each link resolved, also a link to a file that does not exist yet, which a write
/// would create at its target. A path behind more than MOST_LINKS links stays as written. A check
/// that must fail closed asks `resolve_links` instead.
pub fn real(path: &Path) -> PathBuf {
    resolve_links(path).unwrap_or_else(|| absolute(path))
}

fn resolve_links(path: &Path) -> Option<PathBuf> {
    // The parts as written, also each "..": the kernel takes a ".." after a link from the target
    // of the link, so it is resolved here after the links before it, not by its text.
    let full = if path.is_absolute() { path.to_path_buf() } else { env::current_dir().unwrap_or_default().join(path) };
    let mut parts: std::collections::VecDeque<std::ffi::OsString> =
        full.components().filter(|c| !matches!(c, Component::RootDir | Component::CurDir)).map(|c| c.as_os_str().to_os_string()).collect();
    let mut out = PathBuf::from("/");
    let mut links = 0;
    while let Some(part) = parts.pop_front() {
        if part == ".." {
            out.pop();
            continue;
        }
        let next = out.join(&part);
        let target = std::fs::symlink_metadata(&next).ok().filter(|m| m.file_type().is_symlink()).and_then(|_| std::fs::read_link(&next).ok());
        match target {
            Some(_) if links == MOST_LINKS => return None,
            Some(target) => {
                links += 1;
                if target.is_absolute() {
                    out = PathBuf::from("/");
                }
                for part in target.components().rev().filter(|c| *c != Component::RootDir && *c != Component::CurDir) {
                    parts.push_front(part.as_os_str().to_os_string());
                }
            }
            None => out = next,
        }
    }
    Some(out)
}

/// The paths that a text names, written as /PATH or ~/PATH after a space, a code mark, a quote or a
/// bracket, or at the start of a line. A final dot, comma or bracket is not part of the path.
pub fn named_paths(text: &str, home: &Path) -> Vec<PathBuf> {
    let part = |c: char| c.is_ascii_alphanumeric() || "._/@+-".contains(c);
    let chars: Vec<char> = text.chars().collect();
    let mut found = BTreeSet::new();
    let mut i = 0;
    while let Some(&first) = chars.get(i) {
        let before = i.checked_sub(1).and_then(|before| chars.get(before));
        let starts = (first == '/' || first == '~') && before.is_none_or(|c| c.is_whitespace() || "`\"'(".contains(*c));
        if !starts {
            i += 1;
            continue;
        }
        let end = i + 1 + chars.iter().skip(i + 1).take_while(|c| part(**c)).count();
        let word: String = chars.iter().take(end).skip(i).collect();
        i = end;
        let word = word.trim_end_matches(['.', ',', ')']);
        if word.len() < 2 {
            continue;
        }
        let path = match word.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            None if word.starts_with('/') => PathBuf::from(word),
            None => continue,
        };
        found.insert(path);
    }
    found.into_iter().collect()
}

/// Folders that many programs share, such as the temporary folders. Each holds files of other
/// programs, sockets and secrets, so it never comes back whole.
const SHARED: [&str; 4] = ["/tmp", "/var/tmp", "/dev/shm", "/run/user"];

/// What the files of a task show to its worker, read-only: its task, plan and checklist. This is
/// the one rule of it. `scratchcrew delegate` shows them to the worker, and a review of the work
/// shows the same to its reviewer through `read_for_reader`.
pub fn shown_by_task(files: &[&Path], home: &Path) -> Vec<PathBuf> {
    files.iter().map(|file| readable_for(file, home)).collect()
}

/// The value of `READ` for a worker that reads the work of another, such as a reviewer: `before`,
/// the value of its caller, and what the files of the task of that work show. No more, so the
/// reviewer sees no folder that the worker of the task did not see.
pub fn read_for_reader(before: Option<&str>, task_files: &[&Path], home: &Path) -> String {
    let before = before.filter(|b| !b.is_empty()).map(str::to_string);
    let shown = shown_by_task(task_files, home).into_iter().map(|p| p.display().to_string());
    before.into_iter().chain(shown).collect::<Vec<_>>().join(":")
}

/// What a worker can read of one file of its task: the folder of the file, because the file names
/// its neighbours. Where that folder would show far more (`/`, a folder that holds the home folder,
/// a shared folder, the top of a checkout), only the file.
fn readable_for(file: &Path, home: &Path) -> PathBuf {
    let file = real(file);
    let home = real(home);
    match file.parent() {
        Some(folder)
            if folder != Path::new("/")
                && !home.starts_with(folder)
                && !SHARED.iter().any(|s| folder == Path::new(s))
                && folder.parent() != Some(Path::new("/run/user"))
                && !folder.join(".git").exists() =>
        {
            folder.to_path_buf()
        }
        _ => file,
    }
}

/// The files and folders that a text names and that are in the checkout `repo` but not in the work
/// tree `work`, because they are not committed. A link that leads out of the checkout and a file
/// that git ignores do not count.
pub fn missing_in_work(text: &str, home: &Path, repo: &Path, work: &Path) -> Vec<PathBuf> {
    let (repo, work) = (real(repo), real(work));
    let mut relative: Vec<String> = Vec::new();
    for span in scratchcrew_base::code_marks::spans(text) {
        let span = span.trim_start_matches("./");
        if !span.is_empty() && !span.starts_with(['-', '/', '~']) && !span.contains("://") && !span.contains(char::is_whitespace) {
            relative.push(span.to_string());
        }
    }
    for path in named_paths(text, home) {
        if let Ok(rest) = real(&path).strip_prefix(&repo) {
            relative.push(rest.to_string_lossy().into_owned());
        }
    }
    let mut found = Vec::new();
    for rel in relative {
        let rel = Path::new(&rel);
        if rel.as_os_str().is_empty() || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            continue;
        }
        // A link can lead out of the checkout, and an ignored file can hold secrets.
        // The target counts too: a committed link can point to an ignored file.
        let there = real(&repo.join(rel));
        let ignored = |path: &Path| scratchcrew_base::git::ignored(&repo, path);
        if !there.starts_with(&repo) || !there.exists() || work.join(rel).exists() || ignored(rel) || there.strip_prefix(&repo).is_ok_and(ignored) || found.contains(&there) {
            continue;
        }
        found.push(there);
    }
    found
}

/// The paths that a text names, that exist, and that the sandbox hides, except those in `skip`: the
/// work tree has the files of the checkout, and `missing_in_work` handles the rest.
pub fn hidden_named(view: &View, text: &str, home: &Path, skip: Option<&Path>) -> Vec<PathBuf> {
    let skip = skip.map(real);
    let mut out = Vec::new();
    for path in named_paths(text, home) {
        if !path.exists() {
            continue;
        }
        let path = real(&path);
        if skip.as_ref().is_some_and(|s| path.starts_with(s)) || view.visible(&path) || out.contains(&path) {
            continue;
        }
        out.push(path);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("scratchcrew-sandbox-{name}-{}", std::process::id()));
        #[expect(clippy::let_underscore_must_use, reason = "the folder is only there after a test that broke")]
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn the_folders_that_settings_let_commands_write_come_from_the_file_and_the_variable() {
        let home = Path::new("/h");
        let mut inputs = inputs(home);
        inputs.settings_file.write = vec!["~/sharedw".into(), "-~/.cargo".into(), "/c/k=~/.kotlin".into()];
        inputs.write = "/x:relative:".into();
        assert_eq!(inputs.written(), [PathBuf::from("/h/sharedw"), "/c/k".into(), "/x".into()]);
        let extra = RoleSandbox { read: vec!["~/libs/mine".into()], write: vec!["/y".into()], hide_home: Some(false), ..RoleSandbox::default() };
        inputs.settings_file.hide_home = Some(true);
        inputs.add(&extra);
        assert!(inputs.written().contains(&PathBuf::from("/y")));
        assert!(inputs.settings_file.read.contains(&"~/libs/mine".to_string()) && inputs.settings_file.hide_home == Some(true));
        assert!(View::new(&inputs).readable.contains(&PathBuf::from("/h/libs/mine")), "a worker reads what read names");
    }

    fn inputs(home: &Path) -> Inputs {
        Inputs {
            home: home.to_path_buf(),
            cache: home.join(".cache/scratchcrew"),
            settings: home.join(".config/scratchcrew"),
            path: format!("{}/.local/bin:/usr/bin", home.display()),
            ..Inputs::default()
        }
    }

    #[test]
    fn the_view_hides_home_and_shows_the_toolchains_and_settings() {
        let home = scratch("view");
        for folder in [".sdkman", ".local/bin", ".ssh", ".config/scratchcrew", ".cargo", "work", "other", "gone"] {
            fs::create_dir_all(home.join(folder)).unwrap();
        }
        fs::write(home.join(".config/scratchcrew/scratchcrew.toml"), "").unwrap();
        let mut given = inputs(&home);
        given.own = format!("{}/work", home.display());
        given.settings_file =
            RoleSandbox { read: vec!["~/other".into(), "-~/.local/bin".into()], containers: true, hide: vec!["/does/not/exist".into()], ..RoleSandbox::default() };
        given.writable = format!("{0}/.cache/scratchcrew/workers:{0}/k={0}/.local/share/kotlin", home.display());
        let reader = View::new(&given);
        assert!(reader.writable.is_empty(), "{:?}", reader.writable);
        assert!(!reader.visible(&home.join(".cache/scratchcrew/cargo/registry/cache/c.crate")), "a reader sees the shared Cargo cache");
        given.tmp = Some(home.join("room/tmp"));
        let view = View::new(&given);
        assert_eq!(view.hidden, vec![home.clone()]);
        for shown in [".sdkman", "work", "other", ".config/scratchcrew/scratchcrew.toml"] {
            assert!(view.readable.contains(&home.join(shown)), "{shown} not in {:?}", view.readable);
        }
        assert!(!view.readable.contains(&home.join(".local/bin")), "a removed default stays");
        assert!(view.containers);
        assert_eq!(view.memory_mb, None);
        given.settings_file.memory_mb = Some(4096);
        let limited = View::new(&given);
        assert_eq!(limited.memory_mb, Some(4096));
        assert!(limited.lines().contains("containers\t1\nmemory\t4096\n"), "{}", limited.lines());
        assert!(view.writable.contains(&Writable { folder: home.join(".cache/scratchcrew/cargo/registry"), place: Some(home.join(".cargo/registry")) }));
        assert!(view.writable.contains(&Writable { folder: home.join("k"), place: Some(home.join(".local/share/kotlin")) }));
        assert!(view.visible(&home.join("work/src/a.kt")) && view.visible(&home.join("other/notes")) && view.visible(Path::new("/usr/bin/env")));
        assert!(!view.visible(&home.join(".ssh/id")) && !view.visible(&home.join("gone")));
        std::os::unix::fs::symlink(home.join(".ssh"), home.join("work/link")).unwrap();
        assert!(!view.visible(&home.join("work/link/id")), "a link to a hidden folder is visible");
        // A link to a hidden file that does not exist yet, which a write would create, and a
        // chain of links that ends in the hidden folder.
        std::os::unix::fs::symlink(home.join(".ssh/authorized_keys"), home.join("work/dangling")).unwrap();
        std::os::unix::fs::symlink(home.join("work/dangling"), home.join("work/chain")).unwrap();
        assert!(!view.visible(&home.join("work/dangling")), "a dangling link into a hidden folder is visible");
        assert!(!view.visible(&home.join("work/chain")), "a chain of links into a hidden folder is visible");
        assert!(view.visible(&home.join("work/new-file.txt")), "a new file of the work tree is hidden");
        // A .. after a link goes up from the target of the link, as the kernel goes.
        std::os::unix::fs::symlink(home.join(".ssh"), home.join("work/l")).unwrap();
        assert!(!view.visible(&home.join("work/l/../.ssh/id")), "a .. after a link into the hidden folder is visible");
        assert!(!view.visible(&home.join("work/l/../id")), "a .. after a link stays in the hidden folder");
        assert!(view.visible(&home.join("work/sub/../a.kt")), "a .. without a link is the folder above");
        let mut target = home.join(".ssh/id");
        for n in 0..=MOST_LINKS {
            let link = home.join(format!("work/chain{n}"));
            std::os::unix::fs::symlink(&target, &link).unwrap();
            target = link;
        }
        assert!(!view.visible(&target), "a chain of too many links is visible");
        let lines = reader.lines();
        assert!(lines.starts_with(&format!("hide\t{}\n", home.display())) && lines.ends_with("containers\t1\n"), "{lines}");
        assert_eq!(reader.var_tmp, None, "a worker without a /tmp of its own has no /var/tmp of its own");
        fs::create_dir_all(home.join(".cache/scratchcrew/lib/lib-a")).unwrap();
        let copies = View::new(&Inputs { copies: vec![home.join(".cache/scratchcrew/lib/lib-a")], ..inputs(&home) });
        assert!(copies.visible(&home.join(".cache/scratchcrew/lib/lib-a/src/value.rs")), "the copies of the index of its repository");
        assert!(!copies.visible(&home.join(".cache/scratchcrew/lib/lib-b/src/value.rs")) && !view.visible(&home.join(".cache/scratchcrew/lib/lib-a/x")));
        assert_eq!(copies.copy_folders, vec![home.join(".cache/scratchcrew/lib"), home.join(".cache/scratchcrew/src")], "the folders that hold every copy");
        assert_eq!(copies.copy_project(&home.join(".cache/scratchcrew/lib/lib-b/src/value.rs")).as_deref(), Some("lib-b"));
        assert_eq!(copies.copy_project(&home.join(".cache/scratchcrew/src/src-github.com-o-r-v2/action.yaml")).as_deref(), Some("src-github.com-o-r-v2"));
        assert_eq!(copies.copy_project(&home.join(".cache/scratchcrew/lib")), None, "the folder itself is no project");
        assert_eq!(copies.copy_project(&home.join(".ssh/id")), None);
        given.tmp = Some(home.join("room/tmp"));
        let roomy = View::new(&given);
        assert_eq!(roomy.var_tmp, Some(home.join("room/var-tmp")), "beside the /tmp of the room, not in it");
        assert!(roomy.lines().ends_with(&format!("vartmp\t{}\n", home.join("room/var-tmp").display())), "{}", roomy.lines());
        given.tmp = Some(home.join("room/other"));
        assert_eq!(View::new(&given).var_tmp, None, "a /tmp that is no folder tmp of a room has no room");

        given.hide_home = Some("0".into());
        given.containers = Some("0".into());
        let open = View::new(&given);
        assert!(open.hidden.is_empty() && !open.containers && open.visible(&home.join(".ssh/id")));
        assert_eq!(open.writable.len(), 2, "SCRATCHCREW_WRITABLE stays without the hidden home");
    }

    fn git(repo: &Path, args: &[&str]) {
        assert!(std::process::Command::new("git").arg("-C").arg(repo).args(args).output().unwrap().status.success(), "{args:?}");
    }

    #[test]
    fn a_worker_sees_the_main_checkout_read_only_without_its_ignored_files() {
        let home = scratch("main-checkout");
        let main = home.join("work/repo");
        for folder in ["src", "build"] {
            fs::create_dir_all(main.join(folder)).unwrap();
        }
        git(&main, &["init", "-q"]);
        fs::write(main.join(".gitignore"), ".env\nbuild/\n*.key\n").unwrap();
        for (file, text) in [("SPEC.md", "spec"), ("src/a.kt", "code"), (".env", "SECRET=1"), ("build/out.jar", "jar"), ("src/b.key", "key")] {
            fs::write(main.join(file), text).unwrap();
        }
        git(&main, &["add", "-A"]);
        git(&main, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "base"]);
        fs::create_dir_all(home.join(".ssh")).unwrap();
        std::os::unix::fs::symlink(home.join(".ssh"), main.join("src/keys")).unwrap();
        let mut given = inputs(&home);
        given.own = format!("{0}/.cache/scratchcrew-worktrees/coder-1:{1}/.git", home.display(), main.display());
        let view = View::new(&given);
        assert!(view.readable.contains(&main), "{:?}", view.readable);
        for shown in ["SPEC.md", "src/a.kt", ".git/HEAD"] {
            assert!(view.visible(&main.join(shown)), "{shown}");
        }
        for masked in [".env", "build/out.jar", "src/b.key", "src/keys/id"] {
            assert!(!view.visible(&main.join(masked)), "{masked}");
        }
        assert!(view.masks.contains(&Mask { path: main.join("build"), folder: true }) && view.masks.contains(&Mask { path: main.join(".env"), folder: false }), "{:?}", view.masks);
        // A worker whose work folder is the main checkout gets it from its harness.
        given.own = format!("{0}:{0}/.git", main.display());
        assert!(View::new(&given).masks.is_empty());
        given.own = format!("{}/.cache/scratchcrew-worktrees/coder-1:{}/.git", home.display(), home.join("gone").display());
        assert!(!View::new(&given).readable.contains(&home.join("gone")));
    }

    #[test]
    fn no_mask_lies_inside_a_folder_that_another_mask_hides() {
        let home = scratch("nested-masks");
        let main = home.join("repo");
        fs::create_dir_all(main.join("src")).unwrap();
        git(&main, &["init", "-q"]);
        fs::write(main.join(".gitignore"), "build/\n.tool-cache-notes\n").unwrap();
        fs::write(main.join("src/a.kt"), "code").unwrap();
        git(&main, &["add", "-A"]);
        git(&main, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "base"]);
        // Folders that ignore themselves with a .gitignore of their own, as caches of tools do: at the top,
        // in a tracked folder, in an untracked folder that holds nothing else, and with files deeper down.
        for (folder, files) in [(".tool-cache", &["TAG", "v1/data"][..]), ("src/gen", &["out.kt"]), ("docs/cache", &[]), ("deep", &["a/b/c"])] {
            fs::create_dir_all(main.join(folder)).unwrap();
            fs::write(main.join(folder).join(".gitignore"), "*\n").unwrap();
            for file in files {
                let path = main.join(folder).join(file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, "secret").unwrap();
            }
        }
        fs::create_dir_all(main.join("build/classes")).unwrap();
        fs::write(main.join(".tool-cache-notes"), "notes").unwrap();
        let mut given = inputs(&home);
        given.own = format!("{0}/.cache/scratchcrew-worktrees/coder-1:{1}/.git", home.display(), main.display());
        let view = View::new(&given);
        let mut masks: Vec<String> = view.masks.iter().map(|m| format!("{}{}", m.path.strip_prefix(&main).unwrap().display(), if m.folder { "/" } else { "" })).collect();
        masks.sort();
        assert_eq!(masks, [".tool-cache-notes", ".tool-cache/", "build/", "deep/", "docs/", "src/gen/"]);
        for hidden in [".tool-cache/.gitignore", ".tool-cache/v1/data", "src/gen/out.kt", "docs/cache/.gitignore", "deep/a/b/c"] {
            assert!(!view.visible(&main.join(hidden)), "{hidden}");
        }
        assert!(view.visible(&main.join("src/a.kt")));
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_mask_inside_a_masked_folder_goes_and_its_neighbors_stay() {
        let mask = |path: &str| Mask { path: PathBuf::from(path.trim_end_matches('/')), folder: path.ends_with('/') };
        let cases: [(&[&str], &[&str]); 5] = [
            (&["/r/c/", "/r/c/.gitignore", "/r/c/v1/", "/r/c/v1/data"], &["/r/c/"]),
            (&["/r/c/v1/data", "/r/c/"], &["/r/c/"]),
            (&["/r/c/", "/r/c-notes", "/r/c2/", "/r/c2/x"], &["/r/c/", "/r/c-notes", "/r/c2/"]),
            (&["/r/.env", "/r/src/b.key"], &["/r/.env", "/r/src/b.key"]),
            (&["/r/c/", "/r/c/"], &["/r/c/", "/r/c/"]),
        ];
        for (given, kept) in cases {
            assert_eq!(outermost(given.iter().map(|p| mask(p)).collect()), kept.iter().map(|p| mask(p)).collect::<Vec<_>>(), "{given:?}");
        }
    }

    #[test]
    fn the_fence_shows_the_tmp_of_the_room_where_the_file_tools_reach_it() {
        let home = scratch("room-tmp");
        let room = home.join(".cache/scratchcrew/rooms/w-1");
        for folder in ["tmp", "var-tmp"] {
            fs::create_dir_all(room.join(folder)).unwrap();
        }
        fs::create_dir_all(home.join(".ssh")).unwrap();
        let mut given = inputs(&home);
        given.writable = format!("{}/.cache/scratchcrew/workers", home.display());
        given.tmp = Some(room.join("tmp"));
        let view = View::new(&given);
        for kept in ["tmp/crewhand-out/out-0001.txt", "tmp/spec-mid.txt", "var-tmp/image.tar"] {
            assert!(view.visible(&room.join(kept)), "{kept}");
        }
        assert!(!view.visible(&home.join(".cache/scratchcrew/rooms/w-2/tmp/x")), "the room of another worker");
        std::os::unix::fs::symlink(home.join(".ssh"), room.join("tmp/keys")).unwrap();
        assert!(!view.visible(&room.join("tmp/keys/id")), "a link from the room into a hidden folder");
        // The runner binds the room itself: the folders that it shows do not change.
        assert!(!view.readable.iter().chain(view.writable.iter().map(|w| &w.folder)).any(|f| f.starts_with(&room)));
        given.tmp = None;
        assert!(!View::new(&given).visible(&room.join("tmp/x")), "a worker without a room");
    }

    #[test]
    fn only_a_setting_or_the_variable_1_shares_the_network_of_the_computer() {
        let home = scratch("network");
        let cases = [
            (false, None, Network::Own),
            (true, None, Network::Host),
            (false, Some("1"), Network::Host),
            (true, Some("0"), Network::Own),
            (true, Some("yes"), Network::Own),
            (false, Some("true"), Network::Own),
        ];
        for (setting, variable, network) in cases {
            let mut given = inputs(&home);
            given.settings_file.host_network = setting;
            given.host_network = variable.map(String::from);
            assert_eq!(View::new(&given).network, network, "setting {setting}, variable {variable:?}");
        }
        let mut given = inputs(&home);
        given.settings_file.host_ports = vec![5432];
        given.hide_home = Some("0".into());
        let view = View::new(&given);
        assert_eq!((view.network, view.host_ports), (Network::Own, vec![5432]), "the own network does not depend on the hidden home");
    }

    #[test]
    fn files_of_the_checkout_that_the_work_tree_lacks_are_named() {
        let home = scratch("missing");
        for folder in ["repo/.run", "repo/src", "work/src"] {
            fs::create_dir_all(home.join(folder)).unwrap();
        }
        for file in ["repo/.run/plan.md", "repo/src/A.kt", "work/src/A.kt", "repo/SPEC.md"] {
            fs::write(home.join(file), "x").unwrap();
        }
        let text = format!("Read `.run/plan.md`, `./SPEC.md`, `src/A.kt`, `{0}/repo/.run`, `../x`, `--flag`, `https://h/a.md` and {0}/repo/.run/plan.md.", home.display());
        let found = missing_in_work(&text, &home, &home.join("repo"), &home.join("work"));
        assert_eq!(found, vec![home.join("repo/.run/plan.md"), home.join("repo/SPEC.md"), home.join("repo/.run")]);
    }

    #[test]
    fn links_out_of_the_checkout_and_ignored_files_are_not_named() {
        let home = scratch("missing-links");
        for folder in ["repo/docs", "work/docs", "secret", "repo/inside"] {
            fs::create_dir_all(home.join(folder)).unwrap();
        }
        fs::write(home.join("secret/key"), "x").unwrap();
        fs::write(home.join("repo/inside/notes.md"), "x").unwrap();
        fs::write(home.join("repo/.env"), "TOKEN=x").unwrap();
        fs::write(home.join("repo/.gitignore"), ".env\nprivate/\n").unwrap();
        fs::create_dir_all(home.join("repo/private")).unwrap();
        fs::write(home.join("repo/private/k"), "x").unwrap();
        std::os::unix::fs::symlink(".env", home.join("repo/cfg")).unwrap();
        std::os::unix::fs::symlink("private", home.join("repo/notes")).unwrap();
        std::os::unix::fs::symlink("../secret", home.join("repo/out")).unwrap();
        std::os::unix::fs::symlink(home.join("secret"), home.join("repo/abs")).unwrap();
        std::os::unix::fs::symlink("inside", home.join("repo/near")).unwrap();
        let status = std::process::Command::new("git").arg("-C").arg(home.join("repo")).args(["init", "-q"]).status().unwrap();
        assert!(status.success());
        let text = "Read `out/key`, `abs/key`, `near/notes.md`, `.env`, `cfg` and `notes/k`.";
        let found = missing_in_work(text, &home, &home.join("repo"), &home.join("work"));
        assert_eq!(found, vec![home.join("repo/inside/notes.md")], "only the link inside the checkout counts");
    }

    #[test]
    fn a_task_file_shows_its_folder_but_never_the_home_folder() {
        let home = scratch("readable");
        fs::create_dir_all(home.join("run")).unwrap();
        assert_eq!(readable_for(&home.join("run/plan.md"), &home), home.join("run"));
        assert_eq!(readable_for(&home.join("plan.md"), &home), home.join("plan.md"), "the folder is the home folder");
        assert_eq!(readable_for(Path::new("/plan.md"), &home), PathBuf::from("/plan.md"), "the folder is /");
        assert_eq!(readable_for(&home.join("plan.md"), &home.join("sub")), home.join("plan.md"), "the folder holds the home folder");
        for shared in ["/tmp/task.md", "/var/tmp/plan.md", "/dev/shm/plan.md", "/run/user/1000/plan.md"] {
            assert_eq!(readable_for(Path::new(shared), &home), PathBuf::from(shared), "a shared folder: {shared}");
        }
        fs::create_dir_all(home.join("repo/.git")).unwrap();
        assert_eq!(readable_for(&home.join("repo/plan.md"), &home), home.join("repo/plan.md"), "the top of a checkout");
        fs::create_dir_all(home.join("repo/run")).unwrap();
        assert_eq!(readable_for(&home.join("repo/run/plan.md"), &home), home.join("repo/run"), "a folder inside it");
    }

    #[test]
    fn a_reader_of_the_work_of_a_task_reads_what_the_files_of_the_task_show() {
        let home = Path::new("/r");
        assert_eq!(read_for_reader(None, &[Path::new("/r/run/plan.md")], home), "/r/run");
        assert_eq!(read_for_reader(Some("/ref"), &[Path::new("/r/run/plan.md")], home), "/ref:/r/run");
        assert_eq!(read_for_reader(None, &[Path::new("/r/plan.md")], home), "/r/plan.md", "never the home folder");
        assert_eq!(read_for_reader(Some(""), &[Path::new("/plan.md")], home), "/plan.md");
        assert_eq!(read_for_reader(None, &[Path::new("/r/run/task.md"), Path::new("/var/tmp/list.md")], home), "/r/run:/var/tmp/list.md");
        assert_eq!(read_for_reader(Some("/ref"), &[], home), "/ref");
    }

    #[test]
    fn a_task_names_hidden_paths() {
        let home = scratch("named");
        for folder in ["ref", "repo/src", "work", ".ssh"] {
            fs::create_dir_all(home.join(folder)).unwrap();
        }
        let mut given = inputs(&home);
        given.own = format!("{}/work", home.display());
        let view = View::new(&given);
        let text = format!("Read `{0}/ref`, then ~/.ssh. See {0}/repo/src/a.kt and {0}/work, not {0}/missing or https://host/x.\n/etc/hostname", home.display());
        assert_eq!(hidden_named(&view, &text, &home, Some(&home.join("repo"))), vec![home.join(".ssh"), home.join("ref")]);
        // A link in a folder that the worker sees counts by its hidden target. A file to be written
        // does not exist yet, so it is never hidden.
        fs::create_dir_all(home.join("work/run")).unwrap();
        fs::write(home.join(".ssh/id"), "key").unwrap();
        std::os::unix::fs::symlink(home.join(".ssh/id"), home.join("work/run/key")).unwrap();
        let text = format!("Read {0}/work/run/key and write {0}/ref/new.md.", home.display());
        assert_eq!(hidden_named(&view, &text, &home, Some(&home.join("repo"))), vec![home.join(".ssh/id")]);
        let named = named_paths("(/a/b), \"/c\" x/d ~/e. ~", &home);
        assert_eq!(named, vec![PathBuf::from("/a/b"), PathBuf::from("/c"), home.join("e")]);
    }
}
