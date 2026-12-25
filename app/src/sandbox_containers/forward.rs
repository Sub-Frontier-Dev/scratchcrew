//! A fixed port of a container in the network of its worker. The container socket of a room moves
//! each fixed TCP port of a new container or pod to a free port on the loopback of the computer
//! (policy.rs), and starts one forwarder for each such port in the network namespace of the room:
//! it listens on the fixed port there and passes each connection to the port that the service
//! picked, which the namespace reaches as an ephemeral port of the computer (sandbox_net.rs). So
//! each worker has its own port 8096, and `localhost:8096` works as a compose file says. It also
//! holds the answer to a start until the network of the room reaches the published ports.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use serde_json::Value;
use tokio::io::AsyncBufReadExt;
use tokio::net::{TcpListener, TcpStream};

use super::policy::{Fixed, Kind};
use super::{Socket, request};

/// How long a forwarder may take to listen, and how long a connection waits for the container to
/// publish its port and for the namespace to see that port.
const READY: Duration = Duration::from_secs(5);
const PUBLISHED: Duration = Duration::from_secs(20);

/// How long the answer to a start waits for the network of the room to reach the published ports.
/// pasta forwards a new port of the computer only after its next look at the ports, once a second
/// (sandbox_net.rs), and a busy computer takes longer.
pub const SEEN: Duration = Duration::from_secs(5);

const LISTENS: &str = "listens";

/// Starts the forwarders of the fixed ports of the new `kind` `id`, each in the network of the
/// room. Fails with the reason when one cannot listen, such as a port that a command of the worker
/// uses already.
pub async fn start(ctx: &Socket, kind: Kind, id: &str, fixed: &[Fixed]) -> Result<()> {
    let net = ctx.net.context("the room has no network of its own")?;
    for one in fixed {
        let mut child = tokio::process::Command::new("nsenter")
            .args(["--target", &net.to_string(), "--user", "--net", "--preserve-credentials", "--"])
            .arg(scratchcrew_base::procs::own_program()?)
            .args(["sandbox", "room", "forward"])
            .arg(&ctx.tmp)
            .args([kind.name(), id, &one.port.to_string(), &one.container.to_string()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(false)
            .spawn()
            .context("cannot start the forwarder of a port")?;
        let mut lines = tokio::io::BufReader::new(child.stdout.take().context("the forwarder has no output")?).lines();
        let first = tokio::time::timeout(READY, lines.next_line()).await.ok().and_then(|l| l.ok()).flatten().unwrap_or_default();
        if first != LISTENS {
            #[expect(clippy::let_underscore_must_use, reason = "the forwarder can have ended by itself, and the error below is the answer")]
            let _ = child.kill().await;
            let why = if first.is_empty() { "the forwarder did not start, see c.log of the room".to_string() } else { first };
            bail!("cannot publish port {} of the {}: {why}", one.port, kind.name());
        }
        // The forwarder ends with the room or with its container. Its end is waited for, so that no
        // process stays behind as a zombie.
        tokio::spawn(async move {
            #[expect(clippy::let_underscore_must_use, reason = "the wait only collects the exit, so that no zombie stays")]
            let _ = child.wait().await;
        });
    }
    Ok(())
}

/// Waits until the network of the room reaches each published TCP port of the container or pod
/// `id`, which just started, for at most `SEEN`. Docker has the port open when the start returns,
/// so clients such as Testcontainers connect at once. A port that is late only costs the wait.
pub async fn seen(ctx: &Socket, kind: Kind, id: &str) {
    let Some(net) = ctx.net else { return };
    let mut ports = match inspect(&ctx.upstream, kind, id).await {
        Ok(answer) => host_ports(&answer, None),
        Err(e) => return eprintln!("cannot read the ports of the {} {id}: {e:#}", kind.name()),
    };
    ports.sort_unstable();
    ports.dedup();
    if ports.is_empty() {
        return;
    }
    let program = match scratchcrew_base::procs::own_program() {
        Ok(program) => program,
        Err(e) => return eprintln!("cannot wait for the ports of the {} {id}: {e:#}", kind.name()),
    };
    let reach = tokio::process::Command::new("nsenter")
        .args(["--target", &net.to_string(), "--user", "--net", "--preserve-credentials", "--"])
        .arg(program)
        .args(["sandbox", "room", "reach"])
        .args(ports.iter().map(u16::to_string))
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(SEEN + Duration::from_secs(2), reach).await {
        Ok(Ok(out)) if out.status.success() => {}
        Ok(Ok(out)) => eprintln!("the network of the room did not reach the ports of the {} {id}: {}", kind.name(), String::from_utf8_lossy(&out.stderr).trim()),
        Ok(Err(e)) => eprintln!("cannot wait for the ports of the {} {id}: {e}", kind.name()),
        Err(_) => eprintln!("the wait for the ports of the {} {id} did not end", kind.name()),
    }
}

/// Waits until each of `ports` on the loopback accepts a connection in the network of this process,
/// for at most `within`. Err names the ports that it did not reach.
pub fn reach(ports: &[u16], within: Duration) -> Result<()> {
    let deadline = std::time::Instant::now() + within;
    let mut left: Vec<u16> = ports.to_vec();
    loop {
        left.retain(|port| !accepts(*port));
        if left.is_empty() {
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            bail!("ports {left:?} did not accept a connection within {} s", within.as_secs_f32());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// True if a program listens on `port` of the loopback. A connection that the kernel gave the same
/// port as its own end reached itself, not a listener: with nobody on the port, a connect can pick
/// it as its own port.
fn accepts(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(&(std::net::Ipv4Addr::LOCALHOST, port).into(), Duration::from_millis(200))
        .is_ok_and(|stream| stream.local_addr().is_ok_and(|own| own.port() != port))
}

/// The port of the computer where the service published `container` of the container or pod `id`,
/// once it runs. None while it has none, Err when the thing is gone.
async fn published(upstream: &Path, kind: Kind, id: &str, container: u16) -> Result<Option<u16>> {
    Ok(host_ports(&inspect(upstream, kind, id).await?, Some(container)).first().copied())
}

/// The answer of the service to the inspect of the container `id`, or of the infra container of
/// the pod `id`, which holds the ports of the pod. Err when the thing is gone.
async fn inspect(upstream: &Path, kind: Kind, id: &str) -> Result<Value> {
    let container_id = match kind {
        Kind::Pod => {
            let (status, body) = request(upstream, "GET", &format!("{}/pods/{id}/json", super::policy::LIBPOD)).await?;
            if status == 404 {
                bail!("the pod {id} is gone");
            }
            let pod: Value = serde_json::from_slice(&body).context("the pod is no JSON")?;
            pod.get("InfraContainerID").and_then(Value::as_str).context("the pod has no infra container")?.to_string()
        }
        Kind::Container | Kind::Volume | Kind::Network => id.to_string(),
    };
    let (status, body) = request(upstream, "GET", &format!("/containers/{container_id}/json")).await?;
    if status == 404 {
        bail!("the container {container_id} is gone");
    }
    serde_json::from_slice(&body).context("the container is no JSON")
}

/// The TCP ports of the computer where the service published the ports of a container, from its
/// `inspect` answer: those of port `container` alone, or of all its ports with None.
fn host_ports(answer: &Value, container: Option<u16>) -> Vec<u16> {
    let Some(ports) = answer.pointer("/NetworkSettings/Ports").and_then(Value::as_object) else { return Vec::new() };
    let wanted = container.map(|c| format!("{c}/tcp"));
    ports
        .iter()
        .filter(|(name, _)| wanted.as_ref().map_or(name.ends_with("/tcp"), |w| *name == w))
        .filter_map(|(_, bindings)| bindings.as_array())
        .flatten()
        .filter_map(|b| b.get("HostPort").and_then(Value::as_str))
        .filter_map(|p| p.parse::<u16>().ok().filter(|p| *p != 0))
        .collect()
}

/// Passes the connections of `listener` to the port that `target` gives, until `alive` says no.
/// A connection waits for a target, as a client may connect before the container runs.
pub async fn pass<T, A>(listener: TcpListener, target: impl Fn() -> T + Send + Sync + 'static, alive: impl Fn() -> A) -> Result<()>
where
    T: std::future::Future<Output = Option<u16>> + Send,
    A: std::future::Future<Output = bool>,
{
    let target = std::sync::Arc::new(target);
    let mut look = tokio::time::interval(Duration::from_secs(2));
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((mut client, _)) = accepted else { continue };
                let target = target.clone();
                tokio::spawn(async move {
                    let deadline = tokio::time::Instant::now() + PUBLISHED;
                    while tokio::time::Instant::now() < deadline {
                        if let Some(port) = target().await
                            && let Ok(mut service) = TcpStream::connect(("127.0.0.1", port)).await
                        {
                            #[expect(clippy::let_underscore_must_use, reason = "a side that closes the connection ends the copy, which is no error of the forwarder")]
                            let _ = tokio::io::copy_bidirectional(&mut client, &mut service).await;
                            return;
                        }
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                });
            }
            _ = look.tick() => if !alive().await {
                return Ok(());
            },
        }
    }
}

/// Serves `port` in the network of this process for `container` of the `kind` `id`, until the room
/// of `tmp` is gone or the thing is. Prints `listens` once it listens, or the reason why not.
pub fn run(tmp: &Path, kind: &str, id: &str, port: u16, container: u16) -> Result<()> {
    let kind = match kind {
        "pod" => Kind::Pod,
        "container" => Kind::Container,
        other => bail!("no kind with ports: {other}"),
    };
    let room = crate::room::Room::of(tmp).with_context(|| format!("{} is no folder tmp of a room", tmp.display()))?;
    let upstream = super::upstream().context("DOCKER_HOST names no socket of a container service")?;
    let served = async {
        let listener = match TcpListener::bind(("127.0.0.1", port)).await {
            Ok(listener) => listener,
            Err(e) => {
                println!("port {port} is in use in the network of this worker already ({e})");
                bail!("cannot listen on port {port}: {e}");
            }
        };
        println!("{LISTENS}");
        let (id, folder): (String, PathBuf) = (id.to_string(), room.folder().to_path_buf());
        let (target_up, alive_up, alive_id) = (upstream.clone(), upstream, id.clone());
        let target = move || {
            let (upstream, id) = (target_up.clone(), id.clone());
            async move { published(&upstream, kind, &id, container).await.ok().flatten() }
        };
        let alive = move || {
            let (upstream, id, folder) = (alive_up.clone(), alive_id.clone(), folder.clone());
            async move { folder.is_dir() && published(&upstream, kind, &id, container).await.is_ok() }
        };
        pass(listener, target, alive).await
    };
    super::block_on(served)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn the_host_ports_of_a_container_are_its_published_tcp_ports() {
        let answer = serde_json::json!({"NetworkSettings": {"Ports": {
            "5432/tcp": [{"HostIp": "0.0.0.0", "HostPort": "41875"}, {"HostIp": "::", "HostPort": "41875"}],
            "8080/tcp": [{"HostIp": "127.0.0.1", "HostPort": "40001"}],
            "9000/tcp": null,
            "53/udp": [{"HostIp": "0.0.0.0", "HostPort": "40002"}],
            "7000/tcp": [{"HostIp": "", "HostPort": "0"}]}}});
        assert_eq!(host_ports(&answer, Some(8080)), [40001]);
        assert_eq!(host_ports(&answer, Some(9000)), Vec::<u16>::new(), "a port that is not published yet");
        let mut all = host_ports(&answer, None);
        all.sort_unstable();
        assert_eq!(all, [40001, 41875, 41875], "every TCP binding, and no UDP one");
        assert!(host_ports(&serde_json::json!({"NetworkSettings": {"Ports": null}}), None).is_empty());
    }

    #[test]
    fn the_wait_for_ports_ends_when_each_accepts_or_names_those_that_did_not() {
        // The late port is held all the time, so no other listener can get it before it opens.
        let (held, late_port) = scratchcrew_testing::closed_port();
        let opener = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            let runtime = tokio::runtime::Builder::new_current_thread().enable_io().build().unwrap();
            let listener = runtime.block_on(async { held.listen(16) }).unwrap();
            (listener, runtime)
        });
        let open = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let open_port = open.local_addr().unwrap().port();
        let started = std::time::Instant::now();
        reach(&[open_port, late_port], Duration::from_secs(5)).expect("both ports open within the time");
        assert!(started.elapsed() >= Duration::from_millis(350), "it waited for the late port");
        let _late = opener.join().unwrap();
        // A port that nobody opens ends the wait at its limit, and the error names it. Port 1 lies
        // below the ports that the kernel gives a connection, and no test listens there.
        let closed_port = 1;
        let error = reach(&[open_port, closed_port], Duration::from_millis(300)).unwrap_err().to_string();
        assert!(error.contains(&closed_port.to_string()) && !error.contains(&open_port.to_string()), "{error}");
        assert!(reach(&[], Duration::ZERO).is_ok(), "no ports, no wait");
    }

    #[tokio::test]
    async fn a_connection_waits_for_the_published_port_and_then_passes_both_ways() {
        let service = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let service_port = service.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = service.accept().await {
                tokio::spawn(async move {
                    let mut buffer = [0u8; 64];
                    let n = stream.read(&mut buffer).await.unwrap();
                    stream.write_all(&buffer[..n].to_ascii_uppercase()).await.unwrap();
                });
            }
        });
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let fixed = listener.local_addr().unwrap().port();
        let looks = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = looks.clone();
        let target = move || {
            let n = seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move { (n > 0).then_some(service_port) }
        };
        let open = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let still = open.clone();
        let passing = tokio::spawn(pass(listener, target, move || {
            let still = still.clone();
            async move { still.load(std::sync::atomic::Ordering::SeqCst) }
        }));
        let mut client = TcpStream::connect(("127.0.0.1", fixed)).await.unwrap();
        client.write_all(b"ping").await.unwrap();
        let mut answer = [0u8; 4];
        client.read_exact(&mut answer).await.unwrap();
        assert_eq!(&answer, b"PING");
        assert!(looks.load(std::sync::atomic::Ordering::SeqCst) >= 2, "it looked again for the port");
        open.store(false, std::sync::atomic::Ordering::SeqCst);
        // `pass` owns the listener, so its end closes it. A bind to the same number would prove no
        // more, and it fails when another socket of this computer got the freed port meanwhile.
        tokio::time::timeout(Duration::from_secs(5), passing).await.expect("it ends").unwrap().unwrap();
    }
}
