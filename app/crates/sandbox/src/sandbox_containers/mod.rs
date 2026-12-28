//! The container socket of a worker: a socket in its room that passes the calls of its commands to
//! the container service, as `policy.rs` decides. All workers share one service of the user, which
//! shows and removes every container of the user, so without it a worker could stop the test
//! database of another.
//!
//! The server reads only the head of each call, and the body of a call that makes a thing. It asks
//! the service to close the connection after each answer, so the rest of a call and its answer,
//! also a stream of logs or of an exec, pass as bytes.

pub mod clean;
pub mod forward;
pub mod policy;
pub mod users;

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};

use policy::{Fixed, Kind, Made, Route};

use crate::room::Room;

/// The most bytes of the head of a call, and of the body of a call that makes a thing.
const MOST_HEAD: usize = 64 * 1024;
const MOST_BODY: usize = 16 * 1024 * 1024;

struct Head {
    method: String,
    target: String,
    version: String,
    headers: Vec<(String, String)>,
}

impl Head {
    fn parse(bytes: &[u8]) -> Result<Head> {
        let text = std::str::from_utf8(bytes).context("the head of the call is no text")?;
        let mut lines = text.split("\r\n");
        let mut first = lines.next().unwrap_or_default().split(' ');
        let (method, target, version) = (first.next(), first.next(), first.next());
        let (Some(method), Some(target), Some(version)) = (method, target, version) else { bail!("the call has no request line") };
        let headers = lines.filter(|l| !l.is_empty()).filter_map(|l| l.split_once(':')).map(|(n, v)| (n.trim().to_string(), v.trim().to_string())).collect();
        Ok(Head { method: method.into(), target: target.into(), version: version.into(), headers })
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    fn set(&mut self, name: &str, value: Option<String>) {
        self.headers.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
        if let Some(value) = value {
            self.headers.push((name.into(), value));
        }
    }

    fn render(&self) -> Vec<u8> {
        let mut out = format!("{} {} {}\r\n", self.method, self.target, self.version);
        for (name, value) in &self.headers {
            out.push_str(&format!("{name}: {value}\r\n"));
        }
        out.push_str("\r\n");
        out.into_bytes()
    }
}

async fn read_head(stream: &mut (impl AsyncRead + Unpin)) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        if let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = buffer.split_off(end + 4);
            buffer.truncate(end);
            return Ok(Some((buffer, rest)));
        }
        if buffer.len() > MOST_HEAD {
            bail!("the head of the call is longer than {MOST_HEAD} bytes");
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return if buffer.is_empty() { Ok(None) } else { bail!("the call ended inside its head") };
        }
        buffer.extend_from_slice(chunk.get(..n).unwrap_or_default());
    }
}

async fn read_body(stream: &mut (impl AsyncRead + Unpin), head: &Head, mut rest: Vec<u8>) -> Result<Vec<u8>> {
    let chunked = head.header("Transfer-Encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let length: usize = if chunked { 0 } else { head.header("Content-Length").map_or(Ok(0), str::parse).context("a wrong Content-Length")? };
    let mut chunk = [0u8; 8192];
    loop {
        let done = if chunked { dechunk(&rest)? } else { rest.get(..length).map(<[u8]>::to_vec) };
        if let Some(body) = done {
            return Ok(body);
        }
        if rest.len() > MOST_BODY {
            bail!("the body of the call is longer than {MOST_BODY} bytes");
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            bail!("the call ended inside its body");
        }
        rest.extend_from_slice(chunk.get(..n).unwrap_or_default());
    }
}

/// The body of a chunked call, or None while a chunk is not whole yet. The size of a chunk is a
/// number of the client, so it is held to the limit of a body before any place is computed from it.
fn dechunk(bytes: &[u8]) -> Result<Option<Vec<u8>>> {
    const LINE_END: &[u8] = b"\r\n";
    let (mut body, mut left) = (Vec::new(), bytes);
    loop {
        let Some(line_end) = left.windows(LINE_END.len()).position(|w| w == LINE_END) else { return Ok(None) };
        let (line, after) = left.split_at(line_end);
        let size = usize::from_str_radix(std::str::from_utf8(line)?.split(';').next().unwrap_or_default().trim(), 16).context("a wrong chunk size")?;
        anyhow::ensure!(size <= MOST_BODY, "a chunk of the call is longer than {MOST_BODY} bytes");
        if size == 0 {
            return Ok(Some(body));
        }
        let Some((chunk, next)) = after.get(LINE_END.len()..).and_then(|data| data.split_at_checked(size)) else { return Ok(None) };
        let Some(next) = next.get(LINE_END.len()..) else { return Ok(None) };
        body.extend_from_slice(chunk);
        left = next;
    }
}

pub(crate) async fn request(upstream: &Path, method: &str, path: &str) -> Result<(u16, Vec<u8>)> {
    let mut stream = UnixStream::connect(upstream).await.with_context(|| format!("cannot reach {}", upstream.display()))?;
    stream.write_all(format!("{method} {path} HTTP/1.1\r\nHost: d\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await?;
    let Some((head, rest)) = read_head(&mut stream).await? else { bail!("the service gave no answer") };
    let status = std::str::from_utf8(&head)?.split(' ').nth(1).unwrap_or_default().parse().context("the answer of the service has no status")?;
    let answer_head = Head::parse(&head)?;
    let body = match answer_head.header("Transfer-Encoding") {
        Some(_) => read_body(&mut stream, &answer_head, rest).await?,
        None => {
            let mut all = rest;
            stream.read_to_end(&mut all).await?;
            all
        }
    };
    Ok((status, body))
}

/// Whether the thing with `id` is the own of `owner`. A thing that the service does not know is,
/// as the service answers the call with its own error.
async fn owns(upstream: &Path, kind: Kind, id: &str, owner: &str) -> Result<bool> {
    let (path, place) = kind.inspect(id);
    let (status, body) = request(upstream, "GET", &path).await?;
    if status == 404 {
        return Ok(true);
    }
    if status != 200 {
        bail!("the service answered {status} for the {} {id}", kind.name());
    }
    let answer: Value = serde_json::from_slice(&body).context("the answer of the service is no JSON")?;
    Ok(policy::owner_in(&answer, place).as_deref() == Some(owner))
}

async fn refuse(client: &mut UnixStream, why: &str) -> Result<()> {
    answer(client, "403 Forbidden", why).await
}

async fn answer(client: &mut UnixStream, status: &str, why: &str) -> Result<()> {
    let body = serde_json::json!({"message": format!("scratchcrew: {why}")}).to_string();
    let head = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    client.write_all(head.as_bytes()).await?;
    client.write_all(body.as_bytes()).await?;
    Ok(client.shutdown().await?)
}

#[derive(Debug, Clone)]
pub struct Socket {
    pub upstream: PathBuf,
    pub owner: String,
    /// The folder of the room without links, because the label of its things names it.
    pub folder: PathBuf,
    pub tmp: PathBuf,
    pub own: PathBuf,
    pub net: Option<u32>,
    /// The service is a Podman without root, and the setting `containers_keep_user` is on.
    pub keep_user: bool,
}

impl Socket {
    /// The socket of a room that is there. Rooms can reach one cache folder over different links, and
    /// each has to find the others under the same folder.
    fn of(room: &Room, upstream: PathBuf, net: Option<u32>, keep_user: bool) -> Result<Socket> {
        let folder = room.folder().canonicalize().with_context(|| format!("cannot find the room {}", room.folder().display()))?;
        Ok(Socket { upstream, owner: room.owner(), folder, tmp: room.tmp.clone(), own: room.containers_socket(), net, keep_user })
    }

    fn made(&self) -> Made<'_> {
        Made { owner: &self.owner, room: clean::label(&self.folder), service: &self.upstream, own: &self.own, own_network: self.net.is_some() }
    }
}

fn succeeded(answer: &[u8]) -> bool {
    // The second word of the head of an answer is its status.
    answer.split(|b| *b == b' ').nth(1).is_some_and(|status| status.starts_with(b"2"))
}

fn made_id(answer: &[u8]) -> Option<String> {
    const HEAD_END: &[u8] = b"\r\n\r\n";
    let end = answer.windows(HEAD_END.len()).position(|w| w == HEAD_END)?;
    let (head, rest) = answer.split_at(end);
    let head = Head::parse(head).ok()?;
    if !succeeded(answer) {
        return None;
    }
    let rest = rest.get(HEAD_END.len()..)?;
    let body = if head.header("Transfer-Encoding").is_some() { dechunk(rest).ok()?? } else { rest.to_vec() };
    let value: Value = serde_json::from_slice(&body).ok()?;
    value.get("Id").or_else(|| value.get("id")).and_then(Value::as_str).map(String::from)
}

/// The start user of a container of `image`, if the service knows the image.
async fn start_user(image: &str, ctx: &Socket) -> Option<String> {
    if !users::plain_name(image) {
        return None;
    }
    let (status, answer) = request(&ctx.upstream, "GET", &format!("/images/{image}/json")).await.ok()?;
    (status == 200).then(|| serde_json::from_slice(&answer).ok()).flatten().map(|image| users::start_user(&image))
}

/// True if the socket of a room gave the pod `pod` the user namespace of `users.rs`.
async fn pod_kept(pod: &str, ctx: &Socket) -> bool {
    if !users::plain_name(pod) {
        return false;
    }
    let Ok((200, answer)) = request(&ctx.upstream, "GET", &Kind::Pod.inspect(pod).0).await else { return false };
    serde_json::from_slice(&answer).is_ok_and(|pod| users::pod_kept(&pod))
}

/// The body `given` of a call that makes a container or a pod, with the users of `users.rs` if the
/// body leaves them open. A body that is no JSON object, and an image that the service does not
/// know, stay as they are: the service then answers the call with its own error.
async fn with_kept_user(given: Vec<u8>, kind: Kind, libpod: bool, ctx: &Socket) -> Vec<u8> {
    let Ok(Value::Object(mut object)) = serde_json::from_slice(&given) else { return given };
    match (kind, users::asked(libpod, &object)) {
        (Kind::Pod, _) if libpod && users::keep_pod(&mut object) => {}
        (Kind::Container, users::Asked::User) => users::keep(libpod, &mut object),
        (Kind::Container, users::Asked::Neither { image }) => match start_user(&image, ctx).await {
            Some(start) => {
                users::keep(libpod, &mut object);
                users::start_as(libpod, &mut object, &start);
            }
            None => return given,
        },
        (Kind::Container, users::Asked::InPod { pod, image }) if pod_kept(&pod, ctx).await => match start_user(&image, ctx).await {
            Some(start) => users::start_as(libpod, &mut object, &start),
            None => return given,
        },
        (Kind::Container | Kind::Pod | Kind::Volume | Kind::Network, _) => return given,
    }
    serde_json::to_vec(&object).unwrap_or(given)
}

/// Passes a call that makes a container or a pod with fixed ports, and starts their forwarders.
/// If one cannot listen, the new thing goes again, and the caller learns why, as a port of Docker
/// that is taken fails the call.
async fn create_with_ports(mut client: UnixStream, head: Head, body: Vec<u8>, kind: Kind, fixed: Vec<Fixed>, ctx: &Socket) -> Result<()> {
    let reply = whole_answer(&head, &body, ctx).await?;
    if let Some(id) = made_id(&reply)
        && let Err(e) = forward::start(ctx, kind, &id, &fixed).await
    {
        let path = if kind == Kind::Pod { format!("{}/pods/{id}?force=true", policy::LIBPOD) } else { format!("/containers/{id}?force=1&v=1") };
        #[expect(clippy::let_underscore_must_use, reason = "the answer to the client is the error of the ports")]
        let _ = request(&ctx.upstream, "DELETE", &path).await;
        return answer(&mut client, "409 Conflict", &format!("{e:#}")).await;
    }
    client.write_all(&reply).await?;
    Ok(client.shutdown().await?)
}

/// Passes a call that starts a container or pod, and holds its answer until the network of the
/// room reaches its published ports (forward::seen).
async fn start_and_wait(mut client: UnixStream, head: Head, body: Vec<u8>, kind: Kind, id: &str, ctx: &Socket) -> Result<()> {
    let reply = whole_answer(&head, &body, ctx).await?;
    if succeeded(&reply) {
        forward::seen(ctx, kind, id).await;
    }
    client.write_all(&reply).await?;
    Ok(client.shutdown().await?)
}

/// Passes one call to the service and reads its whole answer. The call asks the service to close
/// the connection after it.
async fn whole_answer(head: &Head, body: &[u8], ctx: &Socket) -> Result<Vec<u8>> {
    let mut service = UnixStream::connect(&ctx.upstream).await.with_context(|| format!("cannot reach {}", ctx.upstream.display()))?;
    service.write_all(&head.render()).await?;
    service.write_all(body).await?;
    let mut reply = Vec::new();
    service.read_to_end(&mut reply).await?;
    Ok(reply)
}

async fn connection(mut client: UnixStream, ctx: Socket) -> Result<()> {
    let Some((head_bytes, rest)) = read_head(&mut client).await? else { return Ok(()) };
    let mut head = Head::parse(&head_bytes)?;
    let mut body = rest;
    let mut fixed = Vec::new();
    let mut made_kind = None;
    let mut started = None;
    let route = policy::route(&head.method, &head.target);
    let starts = matches!(route, Route::Start { .. });
    match route {
        Route::Pass => {}
        Route::Refuse(why) => return refuse(&mut client, why).await,
        Route::Owned { kind, id } | Route::Start { kind, id } => {
            if !owns(&ctx.upstream, kind, &id, &ctx.owner).await? {
                let why = format!("the {} {id} belongs to another worker. A worker sees all, but stops, changes and removes only what it made", kind.name());
                return refuse(&mut client, &why).await;
            }
            if starts {
                started = Some((kind, id));
            }
        }
        Route::Prune(_) => match policy::owned_prune(&head.target, &ctx.owner) {
            Ok(target) => head.target = target,
            Err(why) => return refuse(&mut client, &why).await,
        },
        Route::Create { kind, libpod } => {
            let given = read_body(&mut client, &head, body).await?;
            let given = if ctx.keep_user { with_kept_user(given, kind, libpod, &ctx).await } else { given };
            (body, fixed) = match policy::prepared(kind, libpod, &given, &ctx.made()) {
                Ok(prepared) => prepared,
                Err(why) => return refuse(&mut client, &why).await,
            };
            made_kind = Some(kind);
            head.set("Transfer-Encoding", None);
            head.set("Content-Length", Some(body.len().to_string()));
        }
    }
    // A call that upgrades its connection, such as an attach, keeps it open in both directions.
    if head.header("Upgrade").is_none() {
        head.set("Connection", Some("close".into()));
        head.set("Keep-Alive", None);
    }
    if let (Some(kind), false) = (made_kind, fixed.is_empty()) {
        return create_with_ports(client, head, body, kind, fixed, &ctx).await;
    }
    if let Some((kind, id)) = started {
        return start_and_wait(client, head, body, kind, &id, &ctx).await;
    }
    let mut service = UnixStream::connect(&ctx.upstream).await.with_context(|| format!("cannot reach {}", ctx.upstream.display()))?;
    service.write_all(&head.render()).await?;
    service.write_all(&body).await?;
    tokio::io::copy_bidirectional(&mut client, &mut service).await?;
    Ok(())
}

pub async fn serve(listener: UnixListener, ctx: Socket) {
    let mut look = tokio::time::interval(Duration::from_secs(2));
    loop {
        tokio::select! {
            accepted = listener.accept() => if let Ok((client, _)) = accepted {
                let ctx = ctx.clone();
                tokio::spawn(async move {
                    if let Err(e) = connection(client, ctx).await {
                        eprintln!("scratchcrew: the container socket: {e:#}");
                    }
                });
            },
            _ = look.tick() => if !ctx.folder.is_dir() {
                break;
            },
        }
    }
    if let Err(e) = clean::room(&ctx.upstream, &ctx.folder).await {
        eprintln!("scratchcrew: cannot remove the containers of the room {}: {e:#}", ctx.folder.display());
    }
}

/// The usual places of the socket of a container service of the system. The sandbox covers them
/// for each command, and shows only the socket of a room at the place of the service.
pub(crate) const SYSTEM_SOCKETS: [&str; 3] = ["/run/docker.sock", "/var/run/docker.sock", "/run/podman/podman.sock"];

/// The usual places of the socket of a service that runs as the user, in the runtime folder.
const USER_SOCKETS: [&str; 2] = ["docker.sock", "podman/podman.sock"];

/// The socket of the container service of this computer, by its real path, or None without one.
/// The sandbox puts the socket of a room at the place of this one, which it cannot do on a link,
/// so the path has no link.
pub fn upstream() -> Option<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|folder| !folder.is_empty()).map(PathBuf::from);
    real_service(std::env::var("DOCKER_HOST").ok().as_deref(), runtime.as_deref())
}

/// `upstream`, or the error of a step that cannot work without the service.
pub(crate) fn required() -> Result<PathBuf> {
    upstream().context("this user may use no socket of a container service: DOCKER_HOST names none, and none is at a usual place")
}

/// The socket of `service` on this computer, by its real path.
fn real_service(docker_host: Option<&str>, runtime: Option<&Path>) -> Option<PathBuf> {
    service(docker_host, runtime, may_connect)?.canonicalize().ok()
}

/// True if `path` is a socket that this user may connect to, which needs the right to write the
/// file. A socket of a service of the system can be there for the members of a group only.
fn may_connect(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    let socket = std::fs::metadata(path).is_ok_and(|meta| meta.file_type().is_socket());
    // No open of a socket file works. Its error says if the right to write is missing.
    socket && std::fs::OpenOptions::new().write(true).open(path).is_err_and(|error| error.kind() != std::io::ErrorKind::PermissionDenied)
}

/// True if the socket of the service is one of Podman, by its name. Podman keeps a folder beside it.
pub(crate) fn is_podman(socket: &Path) -> bool {
    socket.file_name().is_some_and(|name| name == "podman.sock")
}

/// The rule of `upstream`, which is the one answer to "which socket is the service". The socket
/// that DOCKER_HOST names, if it is there. Without the variable, the socket that a Docker client
/// takes without a context: that of Docker, then one of the user, then that of Podman. A
/// DOCKER_HOST of another kind names a service elsewhere. The socket of a room cannot stand in
/// front of it, so it gives none.
fn service(docker_host: Option<&str>, runtime: Option<&Path>, is_socket: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    match docker_host.filter(|host| !host.is_empty()) {
        Some(host) => host.strip_prefix("unix://").map(PathBuf::from).filter(|socket| socket.is_absolute() && is_socket(socket)),
        None => {
            let of_user = USER_SOCKETS.iter().filter_map(|name| runtime.map(|folder| folder.join(name)));
            let [docker, docker_link, podman] = SYSTEM_SOCKETS.map(PathBuf::from);
            [docker, docker_link].into_iter().chain(of_user).chain([podman]).find(|socket| is_socket(socket))
        }
    }
}

/// Starts the container socket of `room` in a process of its own, which ends with the room. Gives
/// false without a container service. Its errors go to the log of the room, and a socket that does
/// not start gives the end of that log as its error.
pub fn start(room: &Room) -> Result<bool> {
    use std::os::unix::process::CommandExt;
    if upstream().is_none() {
        return Ok(false);
    }
    let log = std::fs::File::create(room.containers_log()).context("cannot make the log of the container socket")?;
    let mut server = std::process::Command::new(scratchcrew_base::procs::own_program()?)
        .args(["sandbox", "room", "containers"])
        .arg(&room.tmp)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(log)
        .process_group(0)
        .spawn()
        .context("cannot start the container socket")?;
    let why = wait_for_socket(room, &mut server);
    let log = std::fs::read_to_string(room.containers_log()).unwrap_or_default();
    let last = log.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("its log is empty");
    match why {
        None => Ok(true),
        Some(why) => bail!("the container socket of {} {why}: {}", room.folder().display(), last.trim()),
    }
}

/// Waits for the socket of the room. None when it is there, else why it is not.
fn wait_for_socket(room: &Room, server: &mut std::process::Child) -> Option<&'static str> {
    for _ in 0..100 {
        if room.containers_socket().exists() {
            return None;
        }
        // A server that ended will make no socket, and its log says why.
        if let Ok(Some(_)) = server.try_wait() {
            return Some("ended before it served");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Some("did not start within 5 seconds")
}

/// Binds the socket of the room, removes what gone rooms left beside it, and serves the socket until
/// the room is gone. The room waits for its socket, and the removal can take long, so the socket
/// comes first.
async fn serve_room(ctx: Socket) -> Result<()> {
    let listener = UnixListener::bind(&ctx.own).with_context(|| format!("cannot serve {}", ctx.own.display()))?;
    if let Some(rooms) = ctx.folder.parent().map(Path::to_path_buf) {
        let upstream = ctx.upstream.clone();
        tokio::spawn(async move {
            if let Err(e) = clean::gone_rooms(&upstream, &rooms).await {
                eprintln!("scratchcrew: cannot remove the containers of rooms that are gone: {e:#}");
            }
        });
    }
    serve(listener, ctx).await;
    Ok(())
}

/// True if the service is a Podman without root. Another service, or one that does not answer, is none.
async fn without_root(upstream: &Path) -> bool {
    let Ok((200, answer)) = request(upstream, "GET", &format!("{}/info", policy::LIBPOD)).await else { return false };
    serde_json::from_slice(&answer).is_ok_and(|info| users::without_root(&info))
}

/// True if the socket of a room gives the containers of a worker the user namespace of `users`,
/// where a call names none of its own: the setting `containers_keep_user` is on, and the service
/// `upstream` is a Podman without root. The socket of a room asks this, and the start of a worker,
/// which tells the worker what follows from it.
pub async fn keeps_user(wanted: bool, upstream: &Path) -> bool {
    wanted && without_root(upstream).await
}

/// Runs `served` to its end. The command line of scratchcrew runs in a runtime already, so this joins it, and else it makes one.
pub(crate) fn block_on<T>(served: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => tokio::task::block_in_place(|| handle.block_on(served)),
        Err(_) => tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(served),
    }
}

/// Serves the container socket of the room whose folder tmp is `tmp`, until the room is gone. Beside
/// it, it removes what rooms left that are gone, as a socket that was killed could not.
pub fn run(tmp: &Path) -> Result<()> {
    let room = Room::of(tmp).with_context(|| format!("{} is no folder tmp of a room", tmp.display()))?;
    let upstream = required()?;
    let net = std::env::var("SCRATCHCREW_SANDBOX_NET").ok().and_then(|n| n.trim().parse().ok());
    let wanted = crate::sandbox::Inputs::settings_file(&scratchcrew_base::vars::Vars::default())?.containers_keep_user.unwrap_or(true);
    let keep_user = block_on(async { Ok(keeps_user(wanted, &upstream).await) })?;
    let served = serve_room(Socket::of(&room, upstream, net, keep_user)?);
    block_on(served)
}

#[cfg(test)]
mod tests;
