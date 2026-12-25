//! Start and stop the containers, and pick the graphics card.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use scratchcrew_base::paths::random_hex;
use scratchcrew_config::config::{Config, GpuChoice};

#[derive(Debug, PartialEq)]
pub struct Gpu {
    pub node: PathBuf,
    pub vendor: &'static str,
}

fn vendor_name(id: &str) -> &'static str {
    match id.trim() {
        "0x1002" => "amd",
        "0x8086" => "intel",
        "0x10de" => "nvidia",
        _ => "unknown",
    }
}

/// The cards that have a render node in `dev`. In a container, sysfs shows every card of the computer,
/// also those whose node is not in the container.
pub fn render_nodes(sys: &Path, dev: &Path) -> Vec<Gpu> {
    let mut found: Vec<Gpu> = std::fs::read_dir(sys.join("class/drm"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if !name.starts_with("renderD") {
                return None;
            }
            let node = dev.join("dri").join(&name);
            if !node.exists() {
                return None;
            }
            let id = std::fs::read_to_string(entry.path().join("device/vendor")).ok()?;
            Some(Gpu { node, vendor: vendor_name(&id) })
        })
        .collect();
    found.sort_by(|a, b| a.node.cmp(&b.node));
    found
}

/// Pick the card for the browsers. The image has the drivers for AMD and Intel.
pub fn pick_gpu(choice: &GpuChoice, mut nodes: Vec<Gpu>) -> Result<Gpu> {
    let list = nodes.iter().map(|g| format!("{} ({})", g.node.display(), g.vendor)).collect::<Vec<_>>().join(", ");
    let first_of = |order: &[&str]| order.iter().find_map(|v| nodes.iter().position(|g| g.vendor == *v));
    let found = match choice {
        GpuChoice::Auto => first_of(&["amd", "intel"]),
        GpuChoice::Amd => first_of(&["amd"]),
        GpuChoice::Intel => first_of(&["intel"]),
        GpuChoice::Node(node) => {
            // A fixed path can be a stable name under /dev/dri/by-path.
            let real = std::fs::canonicalize(node).unwrap_or_else(|_| node.clone());
            nodes.iter().position(|g| g.node == real)
        }
    };
    match found {
        Some(i) if nodes.get(i).is_some_and(|node| matches!(node.vendor, "amd" | "intel")) => Ok(nodes.swap_remove(i)),
        _ => bail!(
            "no usable AMD or Intel card for gpu = \"{choice}\". Found: {}. If scratchcrew runs in a container, that one needs the option --device with the render node of the card (docs/container.md)",
            if list.is_empty() { "none" } else { &list }
        ),
    }
}

/// A browser that cannot open the node draws without the card and has no WebGL, and nothing says so.
fn check_access(node: &Path) -> Result<()> {
    std::fs::OpenOptions::new().read(true).write(true).open(node).map(drop).with_context(|| {
        format!(
            "cannot open {}. Your user needs the group that owns it. If scratchcrew runs in a container, that one needs the option --group-add keep-groups too (docs/container.md)",
            node.display()
        )
    })
}

fn timezone() -> String {
    std::fs::read_link("/etc/localtime").ok().and_then(|p| p.to_str().and_then(|s| s.split_once("zoneinfo/")).map(|(_, zone)| zone.to_string())).unwrap_or_else(|| "UTC".into())
}

fn write_env(config: &Config, gpu: Option<&Gpu>) -> Result<()> {
    let path = config.deploy_dir.join(".env");
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    let secret = old.lines().find_map(|l| l.strip_prefix("SEARXNG_SECRET=")).map_or_else(|| random_hex(32), str::to_string);
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&path).with_context(|| format!("cannot write {}", path.display()))?;
    write!(
        file,
        "SEARXNG_SECRET={secret}\nSCRATCHCREW_RENDER_NODE={}\nTZ={}\nSPOOF_WEBGL={}\nCHROMIUM_SANDBOX={}\nSITE_ISOLATION={}\n",
        // Without browsers, no card is needed. Compose still reads the device lines of the
        // browsers, so they get a harmless device that no container uses.
        gpu.map_or_else(|| "/dev/null".to_string(), |g| g.node.display().to_string()),
        timezone(),
        u8::from(config.spoof_webgl),
        u8::from(config.browser_sandbox),
        u8::from(config.site_isolation)
    )?;
    Ok(())
}

fn compose(config: &Config, args: &[&str]) -> Result<()> {
    // `podman compose` talks to the Podman service of this user.
    // Silent: a computer or container without a user systemd prints a bus error, and podman may not need the socket.
    #[expect(clippy::let_underscore_must_use, reason = "podman may not need the socket, and a computer without a user systemd has none")]
    let _ = Command::new("systemctl").args(["--user", "start", "podman.socket"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
    // A build mounts an overlay on its context in TMPDIR. The kernel refuses that on another overlay, as
    // /var/tmp is in a container.
    let tmp = scratchcrew_base::paths::cache_dir()?.join("build-tmp");
    std::fs::create_dir_all(&tmp).with_context(|| format!("cannot create {}", tmp.display()))?;
    let status = Command::new("podman").arg("compose").args(args).env("TMPDIR", &tmp).current_dir(&config.deploy_dir).status().context("cannot run podman")?;
    if !status.success() {
        bail!("podman compose {} failed", args.join(" "));
    }
    Ok(())
}

pub fn up(config: &Config) -> Result<()> {
    // With `browsers = []`, only the search container starts, and a computer without an AMD
    // or Intel card works too. The web tools then read pages without a real browser.
    if config.browsers.is_empty() {
        write_env(config, None)?;
        println!("no browsers in the settings, so only the search container starts");
        return compose(config, &["up", "--detach", "searxng"]);
    }
    let gpu = pick_gpu(&config.gpu, render_nodes(Path::new("/sys"), Path::new("/dev")))?;
    check_access(&gpu.node)?;
    println!("browsers use the {} card at {}", gpu.vendor, gpu.node.display());
    write_env(config, Some(&gpu))?;
    compose(config, &["up", "--detach", "--build"])
}

pub fn down(config: &Config) -> Result<()> {
    compose(config, &["down"])
}

/// True if a GET of `url` answers with a success status. An error status is no sign of life: a
/// proxy in front of a stopped server answers 502.
pub(crate) async fn answers(url: &str) -> bool {
    state_of(url).await.is_some_and(|s| s.is_success())
}

/// True if the server of a browser runs. It refuses a GET without a session as a bad request, and only
/// the server itself says so.
async fn browser_answers(url: &str) -> bool {
    state_of(url).await.is_some_and(|s| s.is_success() || s == reqwest::StatusCode::BAD_REQUEST)
}

async fn state_of(url: &str) -> Option<reqwest::StatusCode> {
    let client = reqwest::Client::builder().no_proxy().timeout(std::time::Duration::from_secs(5)).build().ok()?;
    client.get(url).send().await.ok().map(|r| r.status())
}

pub async fn status(config: &Config) -> Result<()> {
    let word = |up: bool| if up { "up" } else { "DOWN" };
    println!("scratchcrew server  {}  {}", word(answers(&format!("http://{}/health", config.listen)).await), config.listen);
    println!("SearXNG      {}  {}", word(answers(&config.searxng_url).await), config.searxng_url);
    for (i, slot) in config.browsers.iter().enumerate() {
        println!("browser {}    {}  screen: {}", i + 1, word(browser_answers(&slot.mcp).await), slot.viewer);
    }
    let graph = scratchcrew_setup::index(config)?;
    let found = scratchcrew_index::index::program::check(&graph.tool);
    match (scratchcrew_index::index::program::problem(&graph.tool, &found), found) {
        (None, scratchcrew_index::index::program::Found::Ready(version)) => println!("code graph   up    {} {version}", graph.tool.display()),
        (problem, _) => println!("code graph   {}  {}", word(false), problem.unwrap_or_default()),
    }
    for line in scratchcrew_run::review_words::lines(config) {
        println!("{line}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn server(router: axum::Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        format!("http://{address}")
    }

    #[tokio::test]
    async fn a_browser_server_that_refuses_a_plain_request_is_up() {
        use axum::{http::StatusCode, routing::get};
        let url =
            server(axum::Router::new().route("/mcp", get(|| async { (StatusCode::BAD_REQUEST, "Invalid request") })).route("/proxy", get(|| async { StatusCode::BAD_GATEWAY })))
                .await;
        assert!(browser_answers(&format!("{url}/mcp")).await);
        assert!(!browser_answers(&format!("{url}/proxy")).await, "a proxy in front of a stopped server");
        assert!(!browser_answers("http://127.0.0.1:1/mcp").await);
    }

    fn cards(list: &[(&str, &'static str)]) -> Vec<Gpu> {
        list.iter().map(|(n, v)| Gpu { node: PathBuf::from(n), vendor: v }).collect()
    }

    #[test]
    fn auto_works_with_amd_intel_or_both() {
        let both = [("/dev/dri/renderD128", "intel"), ("/dev/dri/renderD129", "amd")];
        assert_eq!(pick_gpu(&GpuChoice::Auto, cards(&both)).unwrap().vendor, "amd");
        assert_eq!(pick_gpu(&GpuChoice::Intel, cards(&both)).unwrap().vendor, "intel");
        assert_eq!(pick_gpu(&GpuChoice::Auto, cards(&both[..1])).unwrap().vendor, "intel");
        assert_eq!(pick_gpu(&GpuChoice::Node("/dev/dri/renderD128".into()), cards(&both)).unwrap().vendor, "intel");
    }

    #[test]
    fn missing_or_unsupported_cards_give_a_clear_error() {
        let nvidia = [("/dev/dri/renderD128", "nvidia")];
        let error = pick_gpu(&GpuChoice::Auto, cards(&nvidia)).unwrap_err().to_string();
        assert!(error.contains("nvidia"), "{error}");
        assert!(pick_gpu(&GpuChoice::Amd, cards(&[])).is_err());
        assert!(pick_gpu(&GpuChoice::Node("/dev/dri/renderD129".into()), cards(&nvidia)).is_err());
    }

    fn fake_computer(cards: &[(&str, &str)], nodes_in_dev: &[&str]) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("scratchcrew-sys-{}", random_hex(6)));
        let (sys, dev) = (root.join("sys"), root.join("dev"));
        for (name, id) in cards {
            let dir = sys.join("class/drm").join(name).join("device");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("vendor"), format!("{id}\n")).unwrap();
        }
        std::fs::create_dir_all(dev.join("dri")).unwrap();
        for name in nodes_in_dev {
            std::fs::write(dev.join("dri").join(name), "").unwrap();
        }
        (sys, dev)
    }

    #[test]
    fn render_nodes_come_from_sysfs() {
        let cards = [("renderD129", "0x1002"), ("renderD128", "0x8086"), ("card1", "0x8086")];
        let (sys, dev) = fake_computer(&cards, &["renderD128", "renderD129", "card1"]);
        let dri = dev.join("dri");
        let want = [(dri.join("renderD128"), "intel"), (dri.join("renderD129"), "amd")];
        assert_eq!(render_nodes(&sys, &dev), want.iter().map(|(n, v)| Gpu { node: n.clone(), vendor: v }).collect::<Vec<_>>());
        std::fs::remove_dir_all(sys.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_card_without_a_node_in_dev_is_not_offered() {
        // Sysfs lists all cards of the computer, also in a container that got one node.
        let cards = [("renderD129", "0x1002"), ("renderD128", "0x8086")];
        for (passed, expect) in [(&["renderD129"][..], 1), (&["renderD128", "renderD129"][..], 2), (&[][..], 0)] {
            let (sys, dev) = fake_computer(&cards, passed);
            let found = render_nodes(&sys, &dev);
            assert_eq!(found.len(), expect);
            assert!(found.iter().all(|g| g.node.exists()));
            assert_eq!(pick_gpu(&GpuChoice::Auto, found).is_ok(), expect > 0);
            std::fs::remove_dir_all(sys.parent().unwrap()).unwrap();
        }
    }

    #[test]
    fn a_node_that_cannot_be_opened_stops_up() {
        let (sys, dev) = fake_computer(&[], &["renderD128"]);
        assert!(check_access(&dev.join("dri/renderD128")).is_ok());
        let error = format!("{:#}", check_access(&dev.join("dri/renderD999")).unwrap_err());
        assert!(error.contains("keep-groups"), "{error}");
        std::fs::remove_dir_all(sys.parent().unwrap()).unwrap();
    }
}
