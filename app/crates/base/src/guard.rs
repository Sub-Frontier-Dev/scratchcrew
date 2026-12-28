//! Address rules: agents may open public web addresses only.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;

use url::{Host, Url};

/// The variable that a provider of the code index gets: the hosts of the setting `allow_hosts`, as a JSON list.
pub const ALLOWED_VAR: &str = "SCRATCHCREW_ALLOW_HOSTS";

#[derive(Debug, Default)]
pub struct Guard {
    allow: Vec<String>,
}

impl Guard {
    pub fn new(allow_hosts: &[String]) -> Guard {
        Guard { allow: allow_hosts.iter().map(|h| h.trim().to_ascii_lowercase()).collect() }
    }

    /// The guard of a program that scratchcrew started with [`ALLOWED_VAR`]. A value that is missing or no
    /// list allows no private host.
    pub fn of_caller() -> Guard {
        let hosts: Option<Vec<String>> = std::env::var(ALLOWED_VAR).ok().and_then(|value| serde_json::from_str(&value).ok());
        Guard::new(&hosts.unwrap_or_default())
    }

    fn allowed(&self, host: &str, port: u16) -> bool {
        let with_port = format!("{host}:{port}");
        self.allow.iter().any(|a| a == host || *a == with_port)
    }

    fn allowed_name(&self, host: &str) -> bool {
        self.allow.iter().any(|a| a == host || a.rsplit_once(':').is_some_and(|(h, _)| h == host))
    }

    pub async fn check(&self, raw: &str) -> Result<Url, Unchecked> {
        let url = Url::parse(raw.trim()).map_err(|e| Unchecked::Refused(format!("not a valid address: {e}")))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(Unchecked::Refused(format!("refused: only http and https are allowed, not {}", url.scheme())));
        }
        let port = url.port_or_known_default().unwrap_or(80);
        let refused = |what: &str| Err(Unchecked::Refused(format!("refused: {what} is a private or local address")));
        match url.host() {
            None => Err(Unchecked::Refused("refused: the address has no host".into())),
            Some(Host::Ipv4(ip)) => {
                if is_public(ip.into()) || self.allowed(&ip.to_string(), port) {
                    Ok(url)
                } else {
                    refused(&ip.to_string())
                }
            }
            Some(Host::Ipv6(ip)) => {
                if is_public(ip.into()) || self.allowed(&format!("[{ip}]"), port) {
                    Ok(url)
                } else {
                    refused(&ip.to_string())
                }
            }
            Some(Host::Domain(name)) => {
                let name = name.trim_end_matches('.').to_ascii_lowercase();
                if self.allowed(&name, port) {
                    return Ok(url);
                }
                let addresses = tokio::net::lookup_host((name.as_str(), port)).await.map_err(|e| Unchecked::NoName(format!("cannot find {name}: {e}")))?;
                for address in addresses {
                    if !is_public(address.ip()) {
                        return refused(&name);
                    }
                }
                Ok(url)
            }
        }
    }
}

pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6(ip),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        || a == 0
        || a >= 240
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (b == 18 || b == 19)))
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    let embedded = |hi: u16, lo: u16| Ipv4Addr::from((u32::from(hi) << 16) | u32::from(lo));
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_v4(v4);
    }
    // NAT64 and 6to4 addresses carry an IPv4 address inside.
    if s[0] == 0x64 && s[1] == 0xff9b {
        return s[2..6] == [0, 0, 0, 0] && is_public_v4(embedded(s[6], s[7]));
    }
    if s[0] == 0x2002 {
        return is_public_v4(embedded(s[1], s[2]));
    }
    // Only global unicast (2000::/3) is public. The documentation range is not.
    (s[0] & 0xe000) == 0x2000 && !(s[0] == 0x2001 && s[1] == 0x0db8)
}

/// Why the guard refuses an address before a request. Each text is for the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unchecked {
    /// An address rule refuses it.
    Refused(String),
    /// Its host name does not resolve.
    NoName(String),
}

impl std::fmt::Display for Unchecked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unchecked::Refused(text) | Unchecked::NoName(text) => f.write_str(text),
        }
    }
}

impl From<Unchecked> for String {
    fn from(unchecked: Unchecked) -> String {
        unchecked.to_string()
    }
}

/// Why the resolver of the guard gives no address. A caller finds it among the sources of the error
/// of a request (`NoAddress::of`).
#[derive(Debug)]
pub enum NoAddress {
    /// The name does not resolve.
    Lookup(std::io::Error),
    /// The name has only private addresses, which the guard refuses.
    Private(String),
}

impl std::fmt::Display for NoAddress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NoAddress::Lookup(error) => write!(f, "the name does not resolve: {error}"),
            NoAddress::Private(host) => write!(f, "refused: {host} has no public address"),
        }
    }
}

impl std::error::Error for NoAddress {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            NoAddress::Lookup(error) => Some(error),
            NoAddress::Private(_) => None,
        }
    }
}

impl NoAddress {
    /// The failure of the resolver among the sources of `error`, if the resolver failed.
    pub fn of<'a>(error: &'a (dyn std::error::Error + 'static)) -> Option<&'a NoAddress> {
        let mut source = Some(error);
        while let Some(inner) = source {
            if let Some(found) = inner.downcast_ref::<NoAddress>() {
                return Some(found);
            }
            source = inner.source();
        }
        None
    }
}

/// DNS lookup that drops private results, so a name cannot change between check and use.
pub struct PublicResolver(pub Arc<Guard>);

impl reqwest::dns::Resolve for PublicResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let guard = self.0.clone();
        Box::pin(async move {
            let host = name.as_str().trim_end_matches('.').to_ascii_lowercase();
            let all: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await.map_err(NoAddress::Lookup)?.collect();
            let keep: Vec<SocketAddr> = if guard.allowed_name(&host) { all } else { all.into_iter().filter(|a| is_public(a.ip())).collect() };
            if keep.is_empty() {
                return Err(NoAddress::Private(host).into());
            }
            Ok(Box::new(keep.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_ranges_are_not_public() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.10",
            "169.254.1.2",
            "100.100.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "255.255.255.255",
            "198.18.0.1",
            "::1",
            "::",
            "fe80::1",
            "fd00::1",
            "::ffff:192.168.1.1",
            "64:ff9b::c0a8:101",
            "2002:c0a8:101::1",
            "::7f00:1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip} must be refused");
        }
        for ip in ["1.1.1.1", "93.184.216.34", "2606:4700:4700::1111", "::ffff:8.8.8.8"] {
            assert!(is_public(ip.parse().unwrap()), "{ip} must pass");
        }
    }

    #[tokio::test]
    async fn local_addresses_are_refused() {
        let guard = Guard::new(&[]);
        for url in [
            "http://127.0.0.1:8890/",
            "http://localhost/",
            "http://[::1]/",
            "http://2130706433/",
            "http://0x7f.1/",
            "http://192.168.1.10:8000/v1",
            "file:///etc/passwd",
            "chrome://gpu",
            "data:text/html,x",
            "ftp://example.com/",
        ] {
            assert!(guard.check(url).await.is_err(), "{url} must be refused");
        }
        assert!(guard.check("https://1.1.1.1/").await.is_ok());
    }

    #[tokio::test]
    async fn allow_list_opens_one_port() {
        let guard = Guard::new(&["127.0.0.1:3000".into(), "host.containers.internal".into()]);
        assert!(guard.check("http://127.0.0.1:3000/x").await.is_ok());
        assert!(guard.check("http://127.0.0.1:3001/").await.is_err());
        assert!(guard.check("http://host.containers.internal:5173/").await.is_ok());
    }
}
