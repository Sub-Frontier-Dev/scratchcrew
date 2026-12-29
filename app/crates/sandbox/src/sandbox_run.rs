//! The start of one command of a worker in bwrap. This module owns the rule that turns the bwrap
//! profile of the harness and the view of `sandbox.rs` into the arguments of bwrap. It then starts
//! bwrap in the network of the worker (`sandbox_net`) and with its memory limit.
//!
//! Every profile fails closed: a profile without the `--tmpfs /tmp` of the harness gets the mounts
//! of a worker that only reads. No folder that bwrap mounts may lie in a folder that the commands
//! can write (`bound_where_commands_write`). bwrap follows links, so a command could swap such a
//! folder for a link to a hidden one, and the next command would get it.

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::room::{Folders, Room};
use crate::sandbox::{View, var};

/// The exit status when the command cannot start, as a shell gives for a program it cannot run.
pub const CANNOT_START: i32 = 126;

/// The start of each message of the runner when the command cannot start. The harness looks for it
/// in the output, so that the model hears that the sandbox failed, not its command.
pub const FAILURE: &str = "scratchcrew-sandbox: ";

/// The words of a runner that could not start a command: the output from the first line that
/// starts with `FAILURE` to the end.
pub fn failure_in(output: &str) -> Option<&str> {
    let mut offset = 0;
    for line in output.split_inclusive('\n') {
        if line.starts_with(FAILURE) {
            return output.get(offset..).map(str::trim);
        }
        offset += line.len();
    }
    None
}

/// The words of a command that could not start, from its exit status and its output. The status
/// alone is not enough, because a program of the project can end with `CANNOT_START` by itself, and
/// then it says something about the code.
pub fn start_failure(status: i32, output: &str) -> Option<&str> {
    failure_in(output).filter(|_| status == CANNOT_START)
}

/// The variable that the runner gives each command in the sandbox, and no process outside it, so
/// that scratchcrew knows it runs there.
pub const IN_SANDBOX: &str = "SCRATCHCREW_IN_SANDBOX";

const UNSET: [&str; 3] = ["SCRATCHCREW_TOKEN", "SSH_AUTH_SOCK", "SCRATCHCREW_SANDBOX_NET"];

#[derive(Debug, Default, Clone)]
pub struct Host {
    pub home: PathBuf,
    pub room: Option<Room>,
    /// The room of only the container socket of a worker that reads, from SCRATCHCREW_CONTAINER_ROOM.
    pub container_room: Option<Room>,
    pub container_host: Option<String>,
    pub runtime: Option<PathBuf>,
    /// The socket of the container service (`sandbox_containers::upstream`).
    pub service: Option<PathBuf>,
    /// The sockets of `sandbox_containers::SYSTEM_SOCKETS` that exist, each once, with links followed.
    pub sockets: Vec<PathBuf>,
    pub podman_socket: bool,
    pub own_containers: Option<PathBuf>,
    pub unset: Vec<String>,
}

impl Host {
    /// The host of the command. An SCRATCHCREW_TMP that is no folder `tmp` of a room is an error, as the
    /// runner would have no place for the folders of the worker that its commands cannot change.
    pub fn from_env(inputs: &crate::sandbox::Inputs) -> Result<Host> {
        let service = crate::sandbox_containers::upstream();
        let podman_socket = service.as_ref().is_some_and(|socket| crate::sandbox_containers::is_podman(socket));
        let mut sockets: Vec<PathBuf> = Vec::new();
        for path in crate::sandbox_containers::SYSTEM_SOCKETS.iter().map(Path::new).filter(|p| is_socket(p)) {
            let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            if !sockets.contains(&real) {
                sockets.push(real);
            }
        }
        let room = match inputs.tmp.as_deref().filter(|t| t.is_dir()) {
            Some(tmp) => match Room::of(tmp) {
                Some(room) => Some(room),
                None => bail!("SCRATCHCREW_TMP {} is no folder tmp of the room of a worker", tmp.display()),
            },
            None => None,
        };
        let container_room = match var("SCRATCHCREW_CONTAINER_ROOM") {
            Some(tmp) => Some(Room::of(Path::new(&tmp)).with_context(|| format!("SCRATCHCREW_CONTAINER_ROOM {tmp} is no folder tmp of a room"))?),
            None => None,
        };
        let own_containers = room.as_ref().or(container_room.as_ref()).map(Room::containers_socket).filter(|s| is_socket(s));
        Ok(Host {
            home: inputs.home.clone(),
            own_containers,
            room,
            container_room,
            container_host: var("CONTAINER_HOST"),
            runtime: var("XDG_RUNTIME_DIR").map(PathBuf::from),
            service,
            sockets,
            podman_socket,
            unset: var("SCRATCHCREW_SANDBOX_UNSET").map(|l| l.split(':').filter(|n| !n.is_empty()).map(String::from).collect()).unwrap_or_default(),
        })
    }
}

fn is_socket(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    std::fs::metadata(path).is_ok_and(|m| m.file_type().is_socket())
}

/// The arguments of bwrap, the folders to make before it starts, and the variables that it does not
/// get either: the command can read its environment in /proc/1/environ.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub args: Vec<String>,
    pub folders: Vec<PathBuf>,
    pub unset: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Read,
    Write,
}

impl Plan {
    fn push<S: AsRef<str>>(&mut self, items: &[S]) {
        self.args.extend(items.iter().map(|s| s.as_ref().to_string()));
    }

    fn path(&mut self, flag: &str, folder: &Path, place: &Path) {
        self.push(&[flag, &folder.display().to_string(), &place.display().to_string()]);
    }

    /// In a worker that writes, the home folder is the one of its room, so that a large download into a
    /// cache that is not shared does not fill the memory.
    fn hide(&mut self, view: &View, host: &Host, mode: Mode) {
        for folder in &view.hidden {
            match &host.room {
                Some(room) if *folder == host.home && mode == Mode::Write => {
                    self.folders.push(room.home.clone());
                    self.path("--bind", &room.home, &host.home);
                }
                _ => self.push(&["--tmpfs", &folder.display().to_string()]),
            }
        }
        // A place that the plan does not cover is in view already, and bwrap mounts on no link, such as a
        // certificate bundle of the system that links to its file.
        let var_tmp = mode == Mode::Write && view.var_tmp.is_some() && host.room.is_some();
        let covered = |f: &&PathBuf| view.hidden.iter().any(|h| f.starts_with(h)) || f.starts_with("/tmp") || (var_tmp && f.starts_with("/var/tmp"));
        // The same holds for a link in a folder that came back before, such as `lib64` of a Python environment.
        let is_link_in_view = |at: usize, path: &Path| path.is_symlink() && view.readable.iter().take(at).any(|before| before != path && path.starts_with(before));
        for (_, folder) in view.readable.iter().enumerate().filter(|(at, folder)| covered(folder) && !is_link_in_view(*at, folder)) {
            self.path("--ro-bind-try", folder, folder);
        }
        // After the folders that they lie in: an empty folder that no command can write, or an
        // empty file, in place of each place that the view hides there.
        for mask in &view.masks {
            let path = mask.path.display().to_string();
            match mask.folder {
                true => self.push(&["--tmpfs", &path, "--remount-ro", &path]),
                false => self.path("--ro-bind", Path::new("/dev/null"), &mask.path),
            }
        }
        if mode == Mode::Read {
            return;
        }
        for entry in view.writable.iter().filter(|w| !w.folder.as_os_str().is_empty()) {
            match &entry.place {
                Some(place) => {
                    self.folders.push(entry.folder.clone());
                    self.path("--bind", &entry.folder, place);
                }
                None => self.path("--bind-try", &entry.folder, &entry.folder),
            }
        }
    }

    /// The sockets of container services. A container can reach every file of the user, so the
    /// service comes in only on request, and only through the socket of the room of the command,
    /// which lets it change only its own containers. That socket stands at the place of the socket
    /// of the service. Each other socket is covered, because a read-only mount does not stop a
    /// connection to a socket. A command without the request, without a service on this computer
    /// or without the socket of a room gets none.
    fn containers(&mut self, view: &View, host: &Host, mode: Mode) {
        let service = host.service.as_deref().filter(|_| view.containers);
        let (Some(socket), Some(own)) = (service, &host.own_containers) else {
            self.push(&["--unsetenv", "DOCKER_HOST", "--unsetenv", "CONTAINER_HOST"]);
            // The service can have its socket at a place of its own, which the variable named.
            for socket in host.sockets.iter().chain(host.service.iter().filter(|service| !host.sockets.contains(service))) {
                self.path("--ro-bind", Path::new("/dev/null"), socket);
            }
            return;
        };
        for other in host.sockets.iter().filter(|s| s.as_path() != socket) {
            self.path("--ro-bind", Path::new("/dev/null"), other);
        }
        self.path("--bind", own, socket);
        // The place has no link in it, where the variable of the user can name one, and a client
        // finds a socket of the user only by this variable.
        let address = format!("unix://{}", socket.display());
        self.push(&["--setenv", "DOCKER_HOST", &address]);
        // Podman keeps a folder of its own, in the room of the socket that it uses.
        let room = host.room.as_ref().or(host.container_room.as_ref());
        if let (None, true, Some(room), Some(runtime)) = (&host.container_host, host.podman_socket, room, &host.runtime) {
            self.folders.push(room.libpod.clone());
            self.path("--bind", &room.libpod, &runtime.join("libpod"));
            self.push(&["--setenv", "CONTAINER_HOST", &address]);
            // The home of a worker that only reads is empty and cannot be written, and the
            // podman program gives up without a folder of settings: it gets one of its room.
            if mode == Mode::Read {
                self.folders.push(room.config.clone());
                self.path("--bind", &room.config, &room.config);
                self.push(&["--setenv", "XDG_CONFIG_HOME", &room.config.display().to_string()]);
            }
        }
    }

    /// A worker that only reads gets a new, empty /tmp for each command, which goes away when it ends.
    /// Test runners and compilers need a scratch file even when they only check.
    fn reads(&mut self, view: &View, host: &Host) {
        self.push(&["--tmpfs", "/tmp"]);
        if !view.hidden.is_empty() {
            self.hide(view, host, Mode::Read);
        }
        // The container sockets and the folder of podman lie in the runtime folder, which is
        // hidden: bwrap makes their places in it only while it can still be written.
        self.containers(view, host, Mode::Read);
        for folder in &view.hidden {
            self.push(&["--remount-ro", &folder.display().to_string()]);
        }
    }

    fn writes(&mut self, view: &View, host: &Host) {
        match &host.room {
            Some(room) => self.path("--bind", &room.tmp, Path::new("/tmp")),
            None => self.push(&["--tmpfs", "/tmp"]),
        }
        if let (Some(var_tmp), Some(_)) = (&view.var_tmp, &host.room) {
            self.folders.push(var_tmp.clone());
            self.path("--bind", var_tmp, Path::new("/var/tmp"));
        }
        self.hide(view, host, Mode::Write);
        // The same folder at its own place, where TMPDIR of the room points, so that a service outside the
        // sandbox, such as the container service, finds the path of a temporary file too.
        if let Some(room) = &host.room {
            self.path("--bind", &room.tmp, &room.tmp);
        }
        self.containers(view, host, Mode::Write);
    }
}

/// The plan for the arguments that the harness gives its runner: its bwrap profile, then `--` and
/// the command. A worker that writes gets a bind of its work folder in the profile and one that
/// only reads gets none. The mounts go at the place of `--tmpfs /tmp`, so that what the harness
/// binds after it stays in view.
pub fn plan(view: &View, host: &Host, given: &[String]) -> Plan {
    let mode = if given.iter().take_while(|a| *a != "--").any(|a| a == "--bind") { Mode::Write } else { Mode::Read };
    plan_with(view, host, given, mode)
}

fn plan_with(view: &View, host: &Host, given: &[String], mode: Mode) -> Plan {
    let end = given.iter().position(|a| a == "--").unwrap_or(given.len());
    let (profile, command) = given.split_at(end);
    let mut plan = Plan::default();
    let mut done = false;
    let mut left = profile;
    while let [first, rest @ ..] = left {
        if let ("--tmpfs", [place, after @ ..]) = (first.as_str(), rest)
            && place == "/tmp"
        {
            match mode {
                Mode::Read => plan.reads(view, host),
                Mode::Write => plan.writes(view, host),
            }
            done = true;
            left = after;
        } else {
            plan.args.push(first.clone());
            left = rest;
        }
    }
    if !done {
        plan.reads(view, host);
    }
    plan.unset = UNSET.iter().map(|n| n.to_string()).chain(host.unset.iter().cloned()).collect();
    for name in plan.unset.clone() {
        plan.push(&["--unsetenv", &name]);
    }
    plan.push(&["--setenv", IN_SANDBOX, "1"]);
    plan.args.extend(command.iter().cloned());
    plan
}

#[derive(Clone, Copy, PartialEq)]
enum Mount {
    Nothing,
    Read,
    Write,
}

/// The start of the bwrap arguments of each program that scratchcrew itself runs in the sandbox. Without
/// `--new-session`, the program keeps the terminal of the user and could type into it.
pub const PROFILE: [&str; 12] = ["--ro-bind", "/", "/", "--dev", "/dev", "--unshare-pid", "--proc", "/proc", "--die-with-parent", "--new-session", "--tmpfs", "/tmp"];

/// True if this computer lets scratchcrew start a program in bwrap.
pub fn bwrap_works() -> bool {
    Command::new("bwrap").args(["--ro-bind", "/", "/", "true"]).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
}

/// The options of bwrap that the runner lets through, with the number of their values and what
/// they mount. Each other option is refused, so that no mount gets past the checks.
const OPTIONS: [(&str, usize, Mount); 25] = [
    ("--unshare-all", 0, Mount::Nothing),
    ("--unshare-user", 0, Mount::Nothing),
    ("--unshare-ipc", 0, Mount::Nothing),
    ("--unshare-pid", 0, Mount::Nothing),
    ("--unshare-net", 0, Mount::Nothing),
    ("--unshare-uts", 0, Mount::Nothing),
    ("--unshare-cgroup", 0, Mount::Nothing),
    ("--die-with-parent", 0, Mount::Nothing),
    ("--new-session", 0, Mount::Nothing),
    ("--as-pid-1", 0, Mount::Nothing),
    ("--clearenv", 0, Mount::Nothing),
    ("--tmpfs", 1, Mount::Nothing),
    ("--proc", 1, Mount::Nothing),
    ("--dev", 1, Mount::Nothing),
    ("--dir", 1, Mount::Nothing),
    ("--remount-ro", 1, Mount::Nothing),
    ("--unsetenv", 1, Mount::Nothing),
    ("--chdir", 1, Mount::Nothing),
    ("--setenv", 2, Mount::Nothing),
    ("--bind", 2, Mount::Write),
    ("--bind-try", 2, Mount::Write),
    ("--dev-bind", 2, Mount::Write),
    ("--dev-bind-try", 2, Mount::Write),
    ("--ro-bind", 2, Mount::Read),
    ("--ro-bind-try", 2, Mount::Read),
];

type Given<'a> = (&'static str, &'a [String], Mount);

/// The options before `--`, each with its values, or the first argument that is no option of
/// OPTIONS or lacks its values.
fn options(args: &[String]) -> Result<Vec<Given<'_>>, String> {
    let end = args.iter().position(|a| a == "--").unwrap_or(args.len());
    let (mut left, _command) = args.split_at(end);
    let mut found = Vec::new();
    while let [first, rest @ ..] = left {
        let Some((flag, count, mount)) = OPTIONS.iter().find(|(flag, ..)| first == flag) else {
            return Err(format!("the profile holds {first}, which the runner does not know"));
        };
        let (values, after) = rest.split_at_checked(*count).ok_or_else(|| format!("{flag} lacks its values"))?;
        found.push((*flag, values, *mount));
        left = after;
    }
    Ok(found)
}

/// Why the runner must not start bwrap with these arguments: an option that it does not know, a
/// mounted folder in a folder that the commands can write (`bound_where_commands_write`), or a
/// place of a mount behind a link that a command made (`placed_through_link`).
pub fn refusal(args: &[String], real: impl Fn(&Path) -> PathBuf, is_link: impl Fn(&Path) -> bool) -> Option<String> {
    if let Err(why) = options(args) {
        return Some(why);
    }
    if let Some((folder, writable)) = bound_where_commands_write(args, real) {
        return Some(format!("{} would be mounted, but it lies in {}, which the commands can write", folder.display(), writable.display()));
    }
    let (place, link) = placed_through_link(args, is_link)?;
    Some(format!("{} would be mounted through the link {}, which a command made. Remove the link", place.display(), link.display()))
}

/// A place where the arguments mount a folder, and a link on its way, if a link lies there in a
/// folder that the commands can write. bwrap follows such a link, so a command could move where the
/// next command finds a folder of its view.
pub fn placed_through_link(args: &[String], is_link: impl Fn(&Path) -> bool) -> Option<(PathBuf, PathBuf)> {
    let mounts: Vec<(&[String], Mount)> = options(args).unwrap_or_default().into_iter().filter(|(_, _, m)| *m != Mount::Nothing).map(|(_, v, m)| (v, m)).collect();
    for (values, _) in &mounts {
        let [_, place, ..] = values else { continue };
        let place = Path::new(place);
        for (writable, _) in mounts.iter().filter(|(_, m)| *m == Mount::Write) {
            let [source, at, ..] = writable else { continue };
            let (source, at) = (Path::new(source), Path::new(at));
            let Ok(rest) = place.strip_prefix(at) else { continue };
            let mut way = source.to_path_buf();
            for part in rest.components() {
                way.push(part);
                if is_link(&way) {
                    return Some((place.to_path_buf(), way));
                }
            }
        }
    }
    None
}

/// A folder that the arguments mount, and the writable folder that holds it, if one does. Both are
/// compared as written and with their links resolved (`real`), so that a link cannot hide the
/// place. A folder may be a writable folder itself, as no command can swap it while it is mounted.
pub fn bound_where_commands_write(args: &[String], real: impl Fn(&Path) -> PathBuf) -> Option<(PathBuf, PathBuf)> {
    // Arguments that `options` refuses mount nothing here: `refusal` refuses them first.
    let mounts: Vec<(PathBuf, bool)> = options(args)
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, _, m)| *m != Mount::Nothing)
        .filter_map(|(_, v, m)| Some((PathBuf::from(v.first()?), m == Mount::Write)))
        .collect();
    let ways = |p: &Path| [crate::sandbox::absolute(p), real(p)];
    let writable: Vec<&PathBuf> = mounts.iter().filter(|(_, w)| *w).map(|(p, _)| p).collect();
    for (source, _) in &mounts {
        for folder in &writable {
            let inside = ways(source).iter().any(|s| ways(folder).iter().any(|f| s != f && s.starts_with(f)));
            if inside {
                return Some((source.clone(), (*folder).clone()));
            }
        }
    }
    None
}

/// The option of `systemd-run` that passes the arguments of the command on as they are. Without it, a
/// newer `systemd-run` expands `${NAME}` and turns `$$` into `$` before the command sees them, also
/// for a scope, so a command of a worker would run with other text than the worker wrote. The option
/// is older than that expansion: a version without it changes nothing, and refuses the option.
const KEEP_ARGUMENTS: &str = "--expand-environment=no";

/// Whether the `systemd-run` of this computer takes [`KEEP_ARGUMENTS`]. Asked once in a process, and
/// only for a command with a memory limit.
fn takes_keep_arguments() -> bool {
    static TAKES: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TAKES.get_or_init(|| {
        let mut probe = Command::new("systemd-run");
        probe.args(["--user", "--scope", "--quiet", "--collect", KEEP_ARGUMENTS, "--", "true"]);
        probe.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        probe.status().is_ok_and(|status| status.success())
    })
}

/// The command line of `plan`, in the memory scope and the network of the worker.
pub fn line(view: &View, plan: &Plan, net: Option<u32>) -> Vec<String> {
    line_with(view, plan, net, view.memory_mb.is_some() && takes_keep_arguments())
}

fn line_with(view: &View, plan: &Plan, net: Option<u32>, keep_arguments: bool) -> Vec<String> {
    let mut line: Vec<String> = Vec::new();
    if let Some(mb) = view.memory_mb {
        line.extend(["systemd-run", "--user", "--scope", "--quiet", "--collect"].map(String::from));
        if keep_arguments {
            line.push(KEEP_ARGUMENTS.into());
        }
        line.extend(["-p".into(), format!("MemoryMax={mb}M"), "-p".into(), format!("MemorySwapMax={mb}M"), "--".into()]);
    }
    if let Some(net) = net {
        line.extend(["nsenter", "--target", &net.to_string(), "--user", "--net", "--preserve-credentials", "--"].map(String::from));
    }
    line.push("bwrap".into());
    line.extend(plan.args.iter().cloned());
    line
}

/// Starts the command in bwrap in place of this process, so that it keeps the process id that the
/// network namespace waits for. It returns only with an error.
pub fn exec(view: &View, plan: &Plan, net: Option<u32>) -> anyhow::Error {
    match prepared(view, plan, net) {
        Ok(mut command) => {
            let error = command.exec();
            anyhow::anyhow!("cannot start {}: {error}", command.get_program().to_string_lossy())
        }
        Err(error) => error,
    }
}

/// A program that scratchcrew runs for the workers of a work tree outside their sandbox, such as a provider
/// of the code index: its command and the view of the sandbox. Its room goes when this is dropped.
pub struct ForWorkers {
    pub command: Command,
    pub view: View,
    room: Room,
    folders: Folders,
}

impl Drop for ForWorkers {
    fn drop(&mut self) {
        #[expect(clippy::let_underscore_must_use, reason = "a drop cannot give an error")]
        let _ = Room::remove(&self.folders, &self.room.tmp);
    }
}

/// What a program that scratchcrew runs for workers may reach besides the work tree.
pub struct Reach<'a> {
    /// Folders that it may write.
    pub writes: &'a [&'a Path],
    /// Folders of packages, read-only where they lie outside the writable folders.
    pub caches: &'a [PathBuf],
    /// It reads or writes the own caches of the build tools, so its room gets them.
    pub own_caches: bool,
    /// How the sandbox learns the copies of the code index that the work tree uses.
    pub copies: crate::sandbox::Copies,
}

/// `program` with `args` in the sandbox of a worker that writes in `tree`, in a room of its own, with
/// the folders of `reach`. The network is the one of the computer. Without bwrap, the program does
/// not run. A failure leaves no room.
pub fn for_workers(cache: &Path, tree: &Path, reach: &Reach, program: &Path, args: &[&std::ffi::OsStr]) -> Result<ForWorkers> {
    if !bwrap_works() {
        bail!("scratchcrew runs it for workers in bwrap, which does not work here. Install bubblewrap");
    }
    let (home, folders) = (scratchcrew_base::paths::home()?, Folders::new(cache));
    let room = Room::for_call(&folders, &home, tree, reach.own_caches)?;
    match in_room(cache, tree, reach, &room, (program, args)) {
        Ok((command, view)) => Ok(ForWorkers { command, view, room, folders }),
        Err(error) => {
            #[expect(clippy::let_underscore_must_use, reason = "the error of the setup is the answer")]
            let _ = Room::remove(&folders, &room.tmp);
            Err(error)
        }
    }
}

/// The folders of packages that the sandbox shows read-only from the computer. A provider names
/// its folders as its commands see them, so a folder below /tmp or /var/tmp is one of the room. A
/// folder of the computer with the same path is another folder and stays hidden.
fn shown_caches<'a>(caches: &'a [PathBuf], view: &View) -> Vec<&'a PathBuf> {
    let written = |c: &Path| view.writable.iter().any(|w| w.place.is_none() && c.starts_with(&w.folder));
    caches.iter().filter(|c| view.in_room(c).is_none() && c.exists() && !written(c)).collect()
}

fn in_room(cache: &Path, tree: &Path, reach: &Reach, room: &Room, (program, args): (&Path, &[&std::ffi::OsStr])) -> Result<(Command, View)> {
    let (home, folders, writes) = (scratchcrew_base::paths::home()?, Folders::new(cache), reach.writes);
    let variables = room.variables(&folders, &home, |name| std::env::var(name).ok());
    let writable = variables.iter().find(|(name, _)| name == "SCRATCHCREW_WRITABLE").map(|(_, v)| v.clone()).unwrap_or_default();
    let program_folder = program.parent().unwrap_or(Path::new("/"));
    // A build file can ask git for the branch or the last tag, and the git folder of a linked work
    // tree lies outside of it. A worker sees it read-only too.
    let git = scratchcrew_base::git::shared_folder_of(tree);
    let beside: Vec<&Path> = std::iter::once(program_folder).chain(git.as_deref()).collect();
    let inputs = crate::sandbox::Inputs::for_workers(cache, tree, &beside, &room.tmp, &writable, reach.copies)?;
    let mut view = View::new(&inputs);
    let shown = shown_caches(reach.caches, &view);
    view.writable.retain(|w| w.place.as_ref().is_none_or(|p| !shown.iter().any(|c| c.starts_with(p) || p.starts_with(c))));
    view.readable.extend(shown.into_iter().cloned());
    // The room of a worker gets its container socket when it is made, the room of a call only here.
    // Without the socket, the command of a room gets no container service, so it does not run.
    if view.containers {
        crate::sandbox_containers::start(room)?;
    }
    let host = Host::from_env(&inputs)?;
    let mut given: Vec<String> = PROFILE.map(String::from).to_vec();
    // The work tree and the program come back after the /tmp of the room, also from below /tmp. One
    // in a writable folder is in view through it, and a mount in it would be refused.
    for folder in std::iter::once(tree).chain(beside).filter(|f| !writes.iter().any(|w| f.starts_with(w))) {
        given.extend(["--ro-bind-try".to_string(), folder.display().to_string(), folder.display().to_string()]);
    }
    for folder in writes {
        given.extend(["--bind".to_string(), folder.display().to_string(), folder.display().to_string()]);
    }
    given.push("--".into());
    given.push(program.display().to_string());
    given.extend(args.iter().map(|a| a.to_string_lossy().into_owned()));
    let plan = plan_with(&view, &host, &given, Mode::Write);
    let is_link = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink());
    if let Some(why) = refusal(&plan.args, crate::sandbox::real, is_link) {
        bail!("{why}");
    }
    let mut command = prepared(&view, &plan, None)?;
    command.envs(variables);
    Ok((command, view))
}

fn prepared(view: &View, plan: &Plan, net: Option<u32>) -> Result<Command> {
    for folder in &plan.folders {
        std::fs::create_dir_all(folder).with_context(|| format!("cannot make the folder {}", folder.display()))?;
    }
    let line = line(view, plan, net);
    let [program, args @ ..] = line.as_slice() else { bail!("the command line of the runner is empty") };
    let mut command = Command::new(program);
    command.args(args);
    for name in &plan.unset {
        command.env_remove(name);
    }
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room::Room;
    use crate::sandbox::{Mask, Writable};

    #[test]
    fn only_the_marker_with_the_status_of_a_command_that_cannot_start_is_a_start_failure() {
        let marker = format!("{FAILURE}no network, so the check does not run\n");
        let later = format!("out\n{marker}");
        let cases = [
            (CANNOT_START, marker.as_str(), Some(marker.trim())),
            (CANNOT_START, later.as_str(), Some(marker.trim())),
            (CANNOT_START, "make: ./x: Permission denied\n", None),
            (CANNOT_START, "", None),
            (1, marker.as_str(), None),
            (0, marker.as_str(), None),
        ];
        for (status, output, found) in cases {
            assert_eq!(start_failure(status, output), found, "{status} {output}");
        }
    }

    fn args(text: &str) -> Vec<String> {
        text.split(' ').map(String::from).collect()
    }

    fn view() -> View {
        View {
            hidden: vec!["/h".into(), "/run/user/1".into()],
            readable: vec!["/h/.cargo/bin".into()],
            writable: vec![Writable { folder: "/c/cargo/registry".into(), place: Some("/h/.cargo/registry".into()) }, Writable { folder: "/h/w".into(), place: None }],
            ..View::default()
        }
    }

    fn host() -> Host {
        Host { home: "/h".into(), room: Room::of(Path::new("/r/tmp")), sockets: vec!["/run/docker.sock".into()], ..Host::default() }
    }

    const UNSETS: &str = "--unsetenv SCRATCHCREW_TOKEN --unsetenv SSH_AUTH_SOCK --unsetenv SCRATCHCREW_SANDBOX_NET --setenv SCRATCHCREW_IN_SANDBOX 1";

    #[test]
    fn the_masks_cover_the_ignored_files_of_a_folder_that_the_view_shows() {
        let view = View {
            readable: vec!["/h/.cargo/bin".into(), "/h/repo".into()],
            masks: vec![Mask { path: "/h/repo/build".into(), folder: true }, Mask { path: "/h/repo/.env".into(), folder: false }],
            ..view()
        };
        for given in ["--ro-bind / / --tmpfs /tmp --bind /h/w /h/w -- ls", "--ro-bind / / --tmpfs /tmp -- ls"] {
            let text = plan(&view, &host(), &args(given)).args.join(" ");
            let shown = text.find("--ro-bind-try /h/repo /h/repo").unwrap_or_else(|| panic!("{text}"));
            let masked = text.find("--tmpfs /h/repo/build --remount-ro /h/repo/build --ro-bind /dev/null /h/repo/.env").unwrap_or_else(|| panic!("{text}"));
            assert!(shown < masked, "the masks come after the folder: {text}");
        }
    }

    #[test]
    fn a_worker_that_writes_keeps_its_tmp_and_home_and_gets_its_writable_folders() {
        let plan = plan(&view(), &host(), &args("--ro-bind / / --tmpfs /tmp --bind /h/w /h/w -- ls -l"));
        let expected = "--ro-bind / / --bind /r/tmp /tmp --bind /r/home /h --tmpfs /run/user/1 --ro-bind-try /h/.cargo/bin /h/.cargo/bin \
                        --bind /c/cargo/registry /h/.cargo/registry --bind-try /h/w /h/w --bind /r/tmp /r/tmp --unsetenv DOCKER_HOST --unsetenv CONTAINER_HOST \
                        --ro-bind /dev/null /run/docker.sock --bind /h/w /h/w";
        assert_eq!(plan.args.join(" "), format!("{expected} {UNSETS} -- ls -l"));
        assert_eq!(plan.folders, [PathBuf::from("/r/home"), "/c/cargo/registry".into()]);
    }

    #[test]
    fn a_worker_that_only_reads_gets_a_scratch_tmp_read_only_folders_and_no_writable_one() {
        let plan = plan(&view(), &host(), &args("--ro-bind / / --tmpfs /tmp --ro-bind /h/w /h/w -- ls"));
        let expected = "--ro-bind / / --tmpfs /tmp --tmpfs /h --tmpfs /run/user/1 --ro-bind-try /h/.cargo/bin /h/.cargo/bin \
                        --unsetenv DOCKER_HOST --unsetenv CONTAINER_HOST --ro-bind /dev/null /run/docker.sock \
                        --remount-ro /h --remount-ro /run/user/1 --ro-bind /h/w /h/w";
        assert_eq!(plan.args.join(" "), format!("{expected} {UNSETS} -- ls"));
        assert!(plan.folders.is_empty(), "a worker that reads makes no folder");
    }

    #[test]
    fn a_profile_without_the_tmp_of_the_harness_gets_the_mounts_of_a_worker_that_only_reads() {
        for given in ["--bind /h/w /h/w -- ls", "-- ls", "--tmpfs /var -- ls"] {
            let plan = plan(&view(), &host(), &args(given));
            let text = plan.args.join(" ");
            assert!(text.contains("--tmpfs /tmp --tmpfs /h") && text.contains("--remount-ro /h"), "{given}: {text}");
            assert!(!text.contains("/r/home") && !text.contains("/c/cargo/registry"), "{given}: {text}");
            assert!(text.ends_with(&format!("{UNSETS} -- ls")), "{given}: {text}");
        }
    }

    #[test]
    fn without_hidden_folders_a_worker_that_reads_gets_only_its_tmp_and_the_socket_rule() {
        let plan = plan(&View::default(), &Host { sockets: vec![], ..host() }, &args("--tmpfs /tmp -- ls"));
        assert_eq!(plan.args.join(" "), format!("--tmpfs /tmp --unsetenv DOCKER_HOST --unsetenv CONTAINER_HOST {UNSETS} -- ls"));
    }

    #[test]
    fn the_socket_of_a_container_service_comes_in_only_on_request_and_only_through_the_socket_of_a_room() {
        let service = Some(PathBuf::from("/run/user/1/podman/podman.sock"));
        let host = Host { service, podman_socket: true, runtime: Some("/run/user/1".into()), ..host() };
        let view = View { containers: true, ..View::default() };
        let none = "--unsetenv DOCKER_HOST --unsetenv CONTAINER_HOST --ro-bind /dev/null /run/docker.sock";
        // A worker that writes reaches the service only through the socket of its room, at the place
        // of the socket of the service. The other sockets of container services stay covered.
        let own = Host { own_containers: Some("/r/c.sock".into()), ..host.clone() };
        let writes = plan(&view, &own, &args("--tmpfs /tmp --bind /w /w -- ls")).args.join(" ");
        let through_room = "--ro-bind /dev/null /run/docker.sock --bind /r/c.sock /run/user/1/podman/podman.sock --setenv DOCKER_HOST unix:///run/user/1/podman/podman.sock";
        assert!(writes.contains(&format!("{through_room} --bind /r/libpod /run/user/1/libpod --setenv CONTAINER_HOST unix:///run/user/1/podman/podman.sock")), "{writes}");
        // Without the socket of a room, no command gets the service, also not one that only reads.
        let without = plan(&view, &host, &args("--tmpfs /tmp --bind /w /w -- ls")).args.join(" ");
        let covered = format!("{none} --ro-bind /dev/null /run/user/1/podman/podman.sock");
        assert!(without.contains(&covered) && !without.contains("--setenv DOCKER_HOST"), "{without}");
        let reads = plan(&view, &Host { room: None, ..host.clone() }, &args("--tmpfs /tmp -- ls")).args.join(" ");
        assert!(reads.contains(&covered) && !reads.contains("--setenv DOCKER_HOST") && !reads.contains("libpod"), "{reads}");
        // A worker that reads, with the room of its container socket, reaches the service only
        // through that socket too, and podman keeps its folder there.
        let reader = Host { room: None, container_room: Room::of(Path::new("/c/tmp")), own_containers: Some("/c/c.sock".into()), ..host.clone() };
        let reads = plan(&view, &reader, &args("--tmpfs /tmp -- ls")).args.join(" ");
        assert!(
            reads.contains("--ro-bind /dev/null /run/docker.sock --bind /c/c.sock /run/user/1/podman/podman.sock") && reads.contains("--bind /c/libpod /run/user/1/libpod"),
            "{reads}"
        );
        // The runtime folder is hidden, and so empty and read-only for a reader: the socket and the
        // folder of podman get their places in it before it becomes read-only, as bwrap makes no
        // place in a read-only folder.
        let hidden = View { containers: true, hidden: vec!["/run/user/1".into()], ..View::default() };
        let reads = plan(&hidden, &reader, &args("--tmpfs /tmp -- ls")).args;
        let at = |flag: &str, path: &str| reads.windows(2).position(|w| w[0] == flag && w[1] == path).unwrap_or_else(|| panic!("{flag} {path}: {reads:?}"));
        let read_only = reads.windows(2).position(|w| w[0] == "--remount-ro" && w[1] == "/run/user/1").expect("the hidden folder becomes read-only");
        assert!(at("--bind", "/c/c.sock") < read_only && at("--bind", "/c/libpod") < read_only, "{reads:?}");
        assert!(at("--bind", "/c/config") < read_only && at("--setenv", "XDG_CONFIG_HOME") > 0, "podman gets a folder of settings: {reads:?}");
        // A CONTAINER_HOST of the user wins, so podman needs no folder.
        let own = plan(&view, &Host { container_host: Some("ssh://x".into()), ..own.clone() }, &args("--tmpfs /tmp --bind /w /w -- ls")).args.join(" ");
        assert!(own.contains("--bind /r/c.sock") && !own.contains("libpod"), "{own}");
    }

    #[test]
    fn the_socket_of_a_room_stands_in_front_of_the_service_also_without_the_variable() {
        let view = View { containers: true, ..View::default() };
        let line = |host: &Host| plan(&view, host, &args("--tmpfs /tmp --bind /w /w -- ls")).args.join(" ");
        // The user set no DOCKER_HOST, and the service is the socket of Docker. The commands reach
        // it only through the socket of their room, and learn its place.
        let docker = Host { service: Some("/run/docker.sock".into()), own_containers: Some("/r/c.sock".into()), ..host() };
        let found = line(&docker);
        assert!(found.contains("--bind /r/c.sock /run/docker.sock --setenv DOCKER_HOST unix:///run/docker.sock"), "{found}");
        assert!(!found.contains("--ro-bind /dev/null /run/docker.sock") && !found.contains("--unsetenv DOCKER_HOST"), "{found}");
        // A service of the user in the runtime folder: the socket of Docker of the system stays covered.
        let podman = Host { service: Some("/run/user/1/podman/podman.sock".into()), podman_socket: true, runtime: Some("/run/user/1".into()), ..docker.clone() };
        let found = line(&podman);
        assert!(
            found.contains("--ro-bind /dev/null /run/docker.sock --bind /r/c.sock /run/user/1/podman/podman.sock --setenv DOCKER_HOST unix:///run/user/1/podman/podman.sock"),
            "{found}"
        );
        assert!(found.contains("--setenv CONTAINER_HOST unix:///run/user/1/podman/podman.sock"), "{found}");
        // No service on this computer, such as a DOCKER_HOST that names another computer: the role
        // gets none, as a role without the request.
        let elsewhere = Host { service: None, own_containers: None, ..host() };
        let found = line(&elsewhere);
        assert!(found.contains("--unsetenv DOCKER_HOST --unsetenv CONTAINER_HOST --ro-bind /dev/null /run/docker.sock"), "{found}");
        assert_eq!(found, plan(&View::default(), &elsewhere, &args("--tmpfs /tmp --bind /w /w -- ls")).args.join(" "));
        // A role without the request does not reach a service whose socket is at a place of its own.
        let own_place = Host { service: Some("/srv/docker.sock".into()), ..host() };
        let found = plan(&View::default(), &own_place, &args("--tmpfs /tmp --bind /w /w -- ls")).args.join(" ");
        assert!(found.contains("--ro-bind /dev/null /run/docker.sock --ro-bind /dev/null /srv/docker.sock"), "{found}");
    }

    #[test]
    fn the_variables_of_the_setting_are_removed_too() {
        let plan = plan(&View::default(), &Host { unset: vec!["API_KEY".into()], ..host() }, &args("--tmpfs /tmp --bind /w /w -- ls"));
        // bwrap does not get them either, as the command reads its environment in /proc/1/environ.
        assert_eq!(plan.unset, ["SCRATCHCREW_TOKEN", "SSH_AUTH_SOCK", "SCRATCHCREW_SANDBOX_NET", "API_KEY"]);
        let unsets = "--unsetenv SCRATCHCREW_TOKEN --unsetenv SSH_AUTH_SOCK --unsetenv SCRATCHCREW_SANDBOX_NET --unsetenv API_KEY";
        assert!(plan.args.join(" ").ends_with(&format!("{unsets} --setenv SCRATCHCREW_IN_SANDBOX 1 -- ls")), "{:?}", plan.args);
    }

    #[test]
    fn bwrap_starts_inside_the_memory_scope_and_the_network_of_the_worker() {
        let plan = Plan { args: args("--tmpfs /tmp -- ls"), ..Plan::default() };
        let limited = View { memory_mb: Some(512), ..View::default() };
        assert_eq!(line(&View::default(), &plan, None).join(" "), "bwrap --tmpfs /tmp -- ls");
        assert_eq!(line(&View::default(), &plan, Some(42)).join(" "), "nsenter --target 42 --user --net --preserve-credentials -- bwrap --tmpfs /tmp -- ls");
        assert_eq!(
            line_with(&limited, &plan, Some(42), false).join(" "),
            "systemd-run --user --scope --quiet --collect -p MemoryMax=512M -p MemorySwapMax=512M -- \
             nsenter --target 42 --user --net --preserve-credentials -- bwrap --tmpfs /tmp -- ls"
        );
        assert!(line_with(&limited, &plan, None, false).join(" ").starts_with("systemd-run --user --scope --quiet --collect -p MemoryMax=512M -p MemorySwapMax=512M -- bwrap "));
    }

    #[test]
    fn the_memory_scope_passes_the_command_on_as_the_worker_wrote_it() {
        let command = ["--", "bash", "-c", "echo ${HOME} $$ $x; price='5$'"].map(String::from).to_vec();
        let plan = Plan { args: command.clone(), ..Plan::default() };
        let limited = View { memory_mb: Some(512), ..View::default() };
        let scope = "systemd-run --user --scope --quiet --collect";
        let limits = "-p MemoryMax=512M -p MemorySwapMax=512M -- bwrap";
        let kept = line_with(&limited, &plan, None, true);
        assert_eq!(kept[..12].join(" "), format!("{scope} --expand-environment=no {limits}"));
        assert_eq!(kept[12..], command);
        // An older systemd-run refuses the option and changes nothing, so the line stays as it was.
        let older = line_with(&limited, &plan, None, false);
        assert_eq!(older[..11].join(" "), format!("{scope} {limits}"));
        assert_eq!(older[11..], command);
        // Without a memory limit no systemd-run starts, and the option has no place.
        assert_eq!(line_with(&View::default(), &plan, None, true)[1..], command);
        assert_eq!(line(&View::default(), &plan, None)[1..], command);
    }

    #[test]
    fn a_writable_folder_whose_name_holds_an_equals_sign_stays_one_folder() {
        let view = View { writable: vec![Writable { folder: "/p/a=b".into(), place: None }], ..View::default() };
        let text = plan(&view, &host(), &args("--tmpfs /tmp --bind /w /w -- ls")).args.join(" ");
        assert!(text.contains("--bind-try /p/a=b /p/a=b"), "{text}");
    }

    #[test]
    fn a_worker_that_writes_gets_its_var_tmp_only_with_its_own_tmp() {
        let view = View { var_tmp: Some("/r/var-tmp".into()), ..View::default() };
        let with = plan(&view, &host(), &args("--tmpfs /tmp --bind /w /w -- ls"));
        assert!(with.args.join(" ").starts_with("--bind /r/tmp /tmp --bind /r/var-tmp /var/tmp"));
        let without = plan(&view, &Host { room: None, ..host() }, &args("--tmpfs /tmp --bind /w /w -- ls"));
        assert!(without.args.join(" ").starts_with("--tmpfs /tmp --unsetenv DOCKER_HOST"), "{:?}", without.args);
        // The /tmp of the room is at its own place too, where TMPDIR points, so that a path in it is
        // one that a service outside the sandbox, such as the container service, finds.
        let text = with.args.join(" ");
        assert!(text.contains("--bind /r/tmp /r/tmp"), "{text}");
        assert!(bound_where_commands_write(&with.args, |p| p.to_path_buf()).is_none(), "{text}");
    }

    #[test]
    fn no_mounted_folder_may_lie_in_a_folder_that_the_commands_can_write() {
        let same = |p: &Path| p.to_path_buf();
        let ok = |text: &str| bound_where_commands_write(&args(text), same);
        assert_eq!(ok("--ro-bind / / --bind /r/tmp /tmp --bind /r/home /h --bind-try /c/workers /c/workers --bind /w /w -- ls"), None);
        for (text, source) in [
            ("--bind-try /c/workers /c/workers --bind /c/workers/tmp/a /tmp -- ls", "/c/workers/tmp/a"),
            ("--bind /r/tmp /tmp --bind /r/tmp/.home /h -- ls", "/r/tmp/.home"),
            ("--bind-try /c/workers /c/workers --bind /c/workers/cargo/registry /h/.cargo/registry -- ls", "/c/workers/cargo/registry"),
            ("--bind /w /w --ro-bind-try /w/secret /h/.ssh -- ls", "/w/secret"),
        ] {
            assert_eq!(ok(text).map(|(s, _)| s), Some(PathBuf::from(source)), "{text}");
        }
        // A link outside the writable folder that leads into it, and the arguments after -- count not.
        let linked = |p: &Path| if p == Path::new("/link/home") { PathBuf::from("/r/tmp/x") } else { p.to_path_buf() };
        assert!(bound_where_commands_write(&args("--bind /r/tmp /tmp --bind /link/home /h -- ls"), linked).is_some());
        assert_eq!(ok("--bind /w /w -- --bind /w/x /h"), None);
    }

    #[test]
    fn the_runner_refuses_an_option_that_it_does_not_know_and_reads_values_as_values() {
        let same = |p: &Path| p.to_path_buf();
        let why = |text: &str| refusal(&args(text), same, |_| false);
        for text in ["--bind-fd 3 /h/.ssh -- ls", "--overlay /a /b /c -- ls", "--bind /w -- ls", "--seccomp 4 -- ls"] {
            assert!(why(text).is_some(), "{text}");
        }
        // A writable --dev-bind counts as a writable folder.
        assert!(why("--dev-bind /c/workers /c/workers --ro-bind /c/workers/x /h/.ssh -- ls").is_some_and(|w| w.contains("/c/workers/x")));
        // A value that reads like a flag is a value, so it mounts nothing.
        assert_eq!(why("--bind /w /w --setenv X --bind --ro-bind / / -- ls"), None);
        assert_eq!(why("--tmpfs /tmp -- --bind-fd 3 /x"), None, "the command after -- is no option");
    }

    #[test]
    fn a_readable_place_outside_the_hidden_folders_is_not_mounted_again() {
        // A certificate bundle of the system is often a link, and bwrap mounts on no link.
        let readable = vec!["/h/.cargo/bin".into(), "/etc/ssl/cert.pem".into(), "/tmp/run/task.md".into(), "/var/tmp/x".into()];
        let view = View { readable, var_tmp: Some("/r/var-tmp".into()), ..view() };
        let plan = plan(&view, &host(), &args("--ro-bind / / --tmpfs /tmp --bind /h/w /h/w -- ls"));
        let text = plan.args.join(" ");
        assert!(!text.contains("cert.pem"), "{text}");
        for place in ["/h/.cargo/bin", "/tmp/run/task.md", "/var/tmp/x"] {
            assert!(text.contains(&format!("--ro-bind-try {place} {place}")), "{place}: {text}");
        }
    }

    #[test]
    fn a_link_in_a_folder_that_is_in_view_is_not_mounted_and_another_one_is() {
        let home = scratchcrew_testing::Folder::new("scratchcrew-links");
        for tool in ["tools/a", "env"] {
            home.file(&format!("{tool}/lib/x.py"), "");
            std::os::unix::fs::symlink("lib", home.join(tool).join("lib64")).unwrap();
        }
        let readable = ["tools", "tools/a/lib", "tools/a/lib64", "env/lib64"].map(|path| home.join(path)).to_vec();
        let view = View { hidden: vec![home.0.clone()], readable, ..View::default() };
        let args = plan(&view, &host(), &args("--ro-bind / / --tmpfs /tmp --bind /h/w /h/w -- ls")).args;
        let has = |path: &str| args.contains(&home.join(path).display().to_string());
        assert_eq!(["tools", "tools/a/lib", "tools/a/lib64", "env/lib64"].map(has), [true, true, false, true], "{args:?}");
    }

    #[test]
    fn a_place_of_a_mount_behind_a_link_in_a_writable_folder_is_refused() {
        let text = "--ro-bind / / --bind /r/home /h --ro-bind /tc /h/.cargo/bin --bind /r/tmp /tmp --ro-bind /o /tmp/crewhand-out -- ls";
        let with_link = |link: &'static str| refusal(&args(text), |p| p.to_path_buf(), move |p| p == Path::new(link));
        for link in ["/r/home/.cargo", "/r/home/.cargo/bin", "/r/tmp/crewhand-out"] {
            assert!(with_link(link).is_some_and(|why| why.contains(link)), "{link}");
        }
        // A link outside the writable folders, or in them but on no way of a mount, moves nothing.
        for link in ["/tc", "/h/.cargo", "/r/home/.config", "/r/home"] {
            assert_eq!(with_link(link), None, "{link}");
        }
    }

    #[test]
    fn the_plan_of_a_worker_with_a_room_mounts_nothing_in_a_writable_folder() {
        let view = View { var_tmp: Some("/r/var-tmp".into()), ..view() };
        let plan = plan(&view, &host(), &args("--ro-bind / / --tmpfs /tmp --bind /w /w -- ls"));
        assert_eq!(refusal(&plan.args, |p| p.to_path_buf(), |_| false), None, "{:?}", plan.args);
    }

    #[test]
    fn a_folder_of_packages_in_the_room_is_never_taken_from_the_computer() {
        // The computer has folders with the paths that a provider names for its room, because a
        // build tool ran there once outside a sandbox. /tmp is the temporary folder of the tests.
        let root = PathBuf::from(format!("/tmp/scratchcrew-shown-{}", scratchcrew_base::paths::random_hex(6)));
        let var = PathBuf::from(format!("/var/tmp/scratchcrew-shown-{}", scratchcrew_base::paths::random_hex(6)));
        let (in_tmp, tree, of_user) = (root.join("gradle-home/caches"), root.join("w/tree/libs"), root.join("m2"));
        for folder in [&in_tmp, &tree, &of_user] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let in_var = std::fs::create_dir_all(&var).is_ok().then(|| var.clone());
        let caches: Vec<PathBuf> = [in_tmp.clone(), tree.clone(), of_user.clone(), root.join("missing")].into_iter().chain(in_var.clone()).collect();
        // The view of a worker with a room, as `View::new` makes it: the room is its /tmp and /var/tmp.
        let room = Room::of(&root.join("rooms/r/tmp")).unwrap();
        let with_room = View { own_tmp: vec![room.tmp.clone(), room.var_tmp.clone()], readable: vec![root.join("w/tree")], ..View::default() };
        assert_eq!(shown_caches(&caches, &with_room), [&tree], "only the folder that the sandbox shows at its own place");
        // Without a room, each folder that exists is one of the computer.
        let shown = shown_caches(&caches, &View::default());
        assert!(shown.contains(&&in_tmp) && shown.contains(&&of_user) && !shown.contains(&&root.join("missing")), "{shown:?}");
        // A folder that the commands write is in view through that.
        let written = View { writable: vec![Writable { folder: root.join("m2"), place: None }], ..View::default() };
        assert!(!shown_caches(&caches, &written).contains(&&of_user));
        std::fs::remove_dir_all(root).unwrap();
        #[expect(clippy::let_underscore_must_use, reason = "a folder that stays behind does not change the result of the test")]
        let _ = std::fs::remove_dir_all(var);
    }
}
