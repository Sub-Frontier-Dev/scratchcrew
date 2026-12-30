//! The own network of the commands of a worker: one network namespace for each worker, so that the
//! loopback, the daemons and the fixed ports of one worker never meet those of another. This module
//! owns the rule of what such a namespace reaches on the loopback of the computer: only the ports
//! that `Forwards` names. All other ports of the computer stay closed, and no port of the namespace
//! is open to the computer.
//!
//! A holder process (`unshare`) keeps the namespace until a given process ends, and `pasta`
//! connects it to the outside. Each command enters it with `nsenter`. The view of `sandbox.rs`
//! decides whether the commands get their own network at all.

use std::net::IpAddr;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use url::{Host, Url};

use crate::sandbox::{Network, View};
use scratchcrew_base::child_text::plain;
use scratchcrew_base::procs;

const DNS: u16 = 53;

const NAMESPACE_WAIT: Duration = Duration::from_secs(5);

const HOST_NETWORK: &str = "or give the role the network of the computer with host_network in [sandbox] of scratchcrew.toml (SCRATCHCREW_SANDBOX_HOST_NETWORK=1 for one call)";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Ports {
    first: u16,
    last: u16,
}

impl Ports {
    fn one(port: u16) -> Ports {
        Ports { first: port, last: port }
    }

    fn spec(&self) -> String {
        match self.first == self.last {
            true => self.first.to_string(),
            false => format!("{}-{}", self.first, self.last),
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Forwards {
    tcp: Vec<Ports>,
    udp: Vec<Ports>,
    containers: bool,
}

impl Forwards {
    /// The ports from the values of the proxy variables, the text of `/etc/resolv.conf`, the
    /// setting `host_ports`, and the ephemeral ports for a role with the container socket: the
    /// container service publishes the ports of containers there.
    fn new(proxies: &[String], resolv: &str, host_ports: &[u16], containers: Option<Ports>) -> Forwards {
        let mut tcp: Vec<Ports> = proxies.iter().filter_map(|proxy| loopback_port(proxy)).map(Ports::one).collect();
        let mut udp = Vec::new();
        if loopback_name_server(resolv) {
            tcp.push(Ports::one(DNS));
            udp.push(Ports::one(DNS));
        }
        tcp.extend(host_ports.iter().copied().map(Ports::one));
        let with_containers = containers.is_some();
        tcp.extend(containers);
        tcp.sort();
        tcp.dedup();
        Forwards { tcp, udp, containers: with_containers }
    }

    /// The arguments of pasta that connect the namespace of the process `holder`. `-4`: a forward
    /// of `::1` reaches a port that often listens on 127.0.0.1 only, and a client that tries
    /// `localhost` as `::1` first then fails, where it goes on to 127.0.0.1 without the forward.
    /// `--no-map-gw`: the gateway address would reach every port of the loopback of the computer.
    /// `auto` asks pasta to forward a port only while a program of the computer listens on it,
    /// which a published port of a container needs. Older versions of pasta refuse that form.
    fn pasta_args(&self, holder: u32, auto: bool) -> Vec<String> {
        let fixed = ["--config-net", "--quiet", "-4", "--no-map-gw", "--dns", "none", "-t", "none", "-u", "none"];
        let mut args: Vec<String> = fixed.iter().map(|a| a.to_string()).collect();
        args.extend(["-T".to_string(), spec(&self.tcp, auto), "-U".to_string(), spec(&self.udp, auto), holder.to_string()]);
        args
    }
}

fn spec(ports: &[Ports], auto: bool) -> String {
    let list = ports.iter().map(Ports::spec).collect::<Vec<_>>().join(",");
    match (ports.is_empty(), auto) {
        (true, _) => "none".to_string(),
        (false, true) => format!("auto,{list}"),
        (false, false) => list,
    }
}

fn refused_auto(stderr: &str) -> bool {
    stderr.contains("Invalid port specifier") && stderr.contains("auto")
}

/// The port of a proxy address on the IPv4 loopback of the computer. None for another host, an
/// IPv6 address, which the namespace does not have, or a value that does not parse.
fn loopback_port(proxy: &str) -> Option<u16> {
    let url = Url::parse(proxy.trim()).ok()?;
    let loopback = match url.host()? {
        Host::Domain(name) => name.eq_ignore_ascii_case("localhost"),
        Host::Ipv4(ip) => ip.is_loopback(),
        Host::Ipv6(_) => false,
    };
    if loopback { url.port_or_known_default() } else { None }
}

/// True if `/etc/resolv.conf` names a name server on the loopback, such as the stub of
/// systemd-resolved. Another name server is reached through the outside connection.
fn loopback_name_server(resolv: &str) -> bool {
    resolv.lines().any(|line| {
        let mut words = line.split_whitespace();
        words.next() == Some("nameserver") && words.next().and_then(|address| address.split('%').next()?.parse::<IpAddr>().ok()).is_some_and(|ip| ip.is_loopback())
    })
}

fn ephemeral(range: &str) -> Result<Ports> {
    let numbers: Vec<u16> = range.split_whitespace().map(str::parse).collect::<Result<_, _>>().with_context(|| format!("the port range {range:?} is not two numbers"))?;
    match numbers[..] {
        [first, last] if first <= last => Ok(Ports { first, last }),
        _ => bail!("the port range {range:?} is not two numbers, the first not above the last"),
    }
}

fn ready(own: Option<&PathBuf>, theirs: Option<&PathBuf>, uid_map: Option<&str>) -> bool {
    own.is_some_and(|own| theirs.is_some_and(|theirs| theirs != own)) && uid_map.is_some_and(|map| !map.trim().is_empty())
}

/// Give the commands a network of their own that lasts until the process `until` ends. Returns the
/// process that holds the namespace, or None if the view gives them the network of the computer.
pub fn open(view: &View, until: u32) -> Result<Option<u32>> {
    match view.network {
        Network::Host => return Ok(None),
        Network::Own => {}
    }
    let proxies: Vec<String> = scratchcrew_base::vars::PROXY.iter().filter_map(|name| std::env::var(name).ok()).collect();
    // Without the file, no name server on the loopback needs a forward, and the namespace stays closed.
    let resolv = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
    // The container service publishes the ports of containers there. Without a service, nothing does.
    let containers = match view.containers && crate::sandbox_containers::upstream().is_some() {
        true => Some(ephemeral(&procs::local_port_range().context("cannot read the ephemeral ports of the computer")?)?),
        false => None,
    };
    let forwards = Forwards::new(&proxies, &resolv, &view.host_ports, containers);
    let mut holder = Command::new("unshare")
        .args(["--user", "--map-current-user", "--net", "--", "tail", &format!("--pid={until}"), "-f", "/dev/null"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("cannot start unshare (package util-linux) for an own network of the commands. Install it, {HOST_NETWORK}"))?;
    match connect(&mut holder, &forwards) {
        Ok(()) => Ok(Some(holder.id())),
        Err(error) => {
            procs::signal(&[holder.id()], procs::Signal::Kill);
            #[expect(clippy::let_underscore_must_use, reason = "the holder is stopped already, and the error that counts is the one above")]
            let _ = holder.wait();
            Err(error)
        }
    }
}

fn connect(holder: &mut Child, forwards: &Forwards) -> Result<()> {
    let pid = holder.id();
    let own = procs::net_namespace(std::process::id());
    let start = Instant::now();
    while !ready(own.as_ref(), procs::net_namespace(pid).as_ref(), procs::uid_map(pid).as_deref()) {
        if let Some(status) = holder.try_wait().context("cannot check the holder of the namespace")? {
            let mut error = String::new();
            if let Some(mut stream) = holder.stderr.take() {
                #[expect(clippy::let_underscore_must_use, reason = "the error text only explains the failure, and without it the status still says it")]
                let _ = std::io::Read::read_to_string(&mut stream, &mut error);
            }
            bail!("unshare could not make a user and network namespace ({status}): {}. User namespaces must be allowed, {HOST_NETWORK}", error.trim());
        }
        if start.elapsed() > NAMESPACE_WAIT {
            bail!("the namespace of the network did not appear within {} seconds, {HOST_NETWORK}", NAMESPACE_WAIT.as_secs());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut out = pasta(&forwards.pasta_args(pid, true))?;
    let stderr = plain(&out.stderr);
    if !out.status.success() && refused_auto(&stderr) {
        // The published ports of containers come and go, so they need the form that this pasta
        // refuses. Fixed ports work with a plain list.
        if forwards.containers {
            bail!("this version of pasta cannot forward the published ports of containers (it refuses \"auto\"). Update the package passt, {HOST_NETWORK}");
        }
        out = pasta(&forwards.pasta_args(pid, false))?;
    }
    if !out.status.success() {
        bail!("pasta could not connect the namespace of the network ({}): {}, {HOST_NETWORK}", out.status, plain(&out.stderr).trim());
    }
    Ok(())
}

fn pasta(args: &[String]) -> Result<std::process::Output> {
    match Command::new("pasta").args(args).stdin(Stdio::null()).stdout(Stdio::null()).output() {
        Ok(out) => Ok(out),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            bail!("pasta is not installed, so the commands cannot get an own network. Install the package passt, {HOST_NETWORK}")
        }
        Err(error) => Err(error).context("cannot start pasta"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ports(list: &[(u16, u16)]) -> Vec<Ports> {
        list.iter().map(|&(first, last)| Ports { first, last }).collect()
    }

    #[test]
    fn only_loopback_proxies_get_a_forward() {
        let proxies: Vec<String> = [
            "http://127.0.0.1:8891",
            "http://w-1-2:x@127.0.0.1:8891",
            "http://localhost:3128/",
            "http://127.0.0.2",
            "http://192.0.2.5:3128",
            "http://proxy.example:8080",
            "http://[::1]:9000",
            "not a proxy",
            "",
        ]
        .map(String::from)
        .to_vec();
        let forwards = Forwards::new(&proxies, "", &[], None);
        assert_eq!(forwards.tcp, ports(&[(80, 80), (3128, 3128), (8891, 8891)]));
        assert!(forwards.udp.is_empty(), "a proxy needs no UDP");
    }

    #[test]
    fn a_name_server_on_the_loopback_gets_port_53() {
        let stub = "# generated\nsearch lan\nnameserver 127.0.0.53\noptions edns0 trust-ad\n";
        let forwards = Forwards::new(&[], stub, &[], None);
        assert_eq!((forwards.tcp, forwards.udp), (ports(&[(53, 53)]), ports(&[(53, 53)])));
        for other in ["nameserver 198.51.100.3\n", "nameserver fe80::1%eth0\n", "# nameserver 127.0.0.1\n", "nameserver\n", ""] {
            assert_eq!(Forwards::new(&[], other, &[], None), Forwards::default(), "{other:?}");
        }
        assert_eq!(Forwards::new(&[], "nameserver ::1\n", &[], None).udp, ports(&[(53, 53)]));
    }

    #[test]
    fn settings_and_containers_add_ports_once_and_in_order() {
        let proxies = vec!["http://127.0.0.1:8891".to_string(), "http://127.0.0.1:8891".to_string()];
        let range = Some(Ports { first: 32768, last: 60999 });
        let forwards = Forwards::new(&proxies, "nameserver 127.0.0.53", &[5432, 8891], range);
        assert_eq!(forwards.tcp, ports(&[(53, 53), (5432, 5432), (8891, 8891), (32768, 60999)]));
        assert_eq!(spec(&forwards.tcp, true), "auto,53,5432,8891,32768-60999");
        assert_eq!(spec(&forwards.tcp, false), "53,5432,8891,32768-60999");
        assert_eq!(spec(&[], true), "none");
        assert_eq!(spec(&[], false), "none");
    }

    #[test]
    fn pasta_forwards_nothing_into_the_namespace_and_only_the_named_ports_out() {
        let forwards = Forwards { tcp: ports(&[(53, 53), (8891, 8891)]), udp: ports(&[(53, 53)]), containers: false };
        let args = forwards.pasta_args(42, true).join(" ");
        assert_eq!(args, "--config-net --quiet -4 --no-map-gw --dns none -t none -u none -T auto,53,8891 -U auto,53 42");
        let closed = Forwards::default().pasta_args(7, true).join(" ");
        assert!(forwards.pasta_args(42, false).join(" ").contains("-T 53,8891 -U 53 42"), "the plain list for an older pasta");
        assert!(refused_auto("Invalid port specifier auto,53") && !refused_auto("Invalid port specifier 99999"));
        assert!(closed.ends_with("-t none -u none -T none -U none 7"), "{closed}");
    }

    #[test]
    fn the_ephemeral_range_must_be_two_numbers_in_order() {
        assert_eq!(ephemeral("32768\t60999\n").unwrap(), Ports { first: 32768, last: 60999 });
        for bad in ["", "32768", "60999 32768", "a b", "1 2 3", "1 70000"] {
            assert!(ephemeral(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_holder_is_ready_with_its_own_namespace_and_user_map() {
        let (own, other) = (PathBuf::from("net:[1]"), PathBuf::from("net:[2]"));
        assert!(ready(Some(&own), Some(&other), Some("1000 1000 1\n")));
        assert!(!ready(Some(&own), Some(&own), Some("1000 1000 1\n")), "still the namespace of the computer");
        assert!(!ready(Some(&own), Some(&other), Some("")), "no user map yet");
        assert!(!ready(Some(&own), None, Some("1000 1000 1\n")), "the namespace cannot be read");
        assert!(!ready(Some(&own), Some(&other), None));
        assert!(!ready(None, Some(&other), Some("1000 1000 1\n")), "the own namespace cannot be read, so no difference is shown");
    }
}
