//! Start and stop the containers, and pick the graphics card.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::config::{Config, GpuChoice};
use crate::paths::random_hex;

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
    let tmp = crate::paths::cache_dir()?.join("build-tmp");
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
    let graph = crate::index::Indexer::of(config)?;
    let found = crate::index::program::check(&graph.tool);
    match (crate::index::program::problem(&graph.tool, &found), found) {
        (None, crate::index::program::Found::Ready(version)) => println!("code graph   up    {} {version}", graph.tool.display()),
        (problem, _) => println!("code graph   {}  {}", word(false), problem.unwrap_or_default()),
    }
    for line in review_lines(config) {
        println!("{line}");
    }
    Ok(())
}

/// The lines of `scratchcrew status` that the settings of `config` decide alone.
pub(crate) fn review_lines(config: &Config) -> [String; 5] {
    [
        format!("plan review  {}", plan_review(&config.plan)),
        format!("tests  {}", tests(config.plan.tests)),
        format!("iteration review  {}", iteration_review_line(&config.review)),
        format!("task reviews  {}", task_reviews(&config.review)),
        format!("final review  {}", final_review(&config.review)),
    ]
}

pub fn tests(tests: crate::config::Tests) -> &'static str {
    match tests {
        crate::config::Tests::Full => "full: the planner and the reviewers ask for the tests that the specification needs",
        crate::config::Tests::Lean => "lean: the tests of the changed behavior, as the project writes its tests, and no new test tooling unless the specification demands it",
    }
}

pub fn task_reviews(review: &crate::config::ReviewSettings) -> &'static str {
    if review.task_reviews {
        "on: scratchcrew run has a task-reviewer review the change of each task after its check"
    } else {
        "off: a task is done when its check passes, and the review of the iteration is the first review of its change"
    }
}

pub fn final_review(review: &crate::config::ReviewSettings) -> &'static str {
    if review.final_review {
        "on: start one final-reviewer after the last iteration"
    } else {
        "off: the run ends after the review of its last iteration, and no final-reviewer starts"
    }
}

/// What the review of an iteration does, for the line of `scratchcrew status` and the last line of `scratchcrew
/// run`. `scratchcrew delegate` tells the reviewer itself.
pub fn iteration_review(review: &crate::config::ReviewSettings) -> &'static str {
    match (review.iteration_runs_product, review.final_review) {
        (true, _) => "runs the product too: the acceptance tests, the commands of the checklist and scenarios of its own",
        (false, true) => "reads the merged change against the plan and the specification and runs nothing. The final review runs the product",
        (false, false) => "reads the merged change against the plan and the specification and runs nothing. The final review is off, so no review runs the product",
    }
}

/// When the review of an iteration runs and what it does, for the line of `scratchcrew status`.
pub fn iteration_review_line(review: &crate::config::ReviewSettings) -> String {
    use crate::config::IterationReview;
    let does = iteration_review(review);
    let small = crate::skeleton::SMALL_PLAN_TASKS;
    match (review.iteration_review, review.final_review) {
        (IterationReview::Never, true) => "off: no reviewer reads the merged change of an iteration, and the final review is the review of the whole change".to_string(),
        (IterationReview::Never, false) => {
            "off: no reviewer reads the merged change of an iteration. The final review is off too, so only the task reviews read a change".to_string()
        }
        (IterationReview::Auto, true) => format!("left out for a plan of at most {small} tasks, which goes to the final review. For a larger plan it {does}"),
        (IterationReview::Always, _) | (IterationReview::Auto, false) => does.to_string(),
    }
}

/// The step after the tasks of a plan of this many tasks are merged, for the last line of `scratchcrew run`.
pub fn after_tasks(review: &crate::config::ReviewSettings, tasks: usize) -> String {
    if review.reviews_iteration(tasks) {
        return format!("Next: the review of the iteration, with the plan and the staged change. It {}.", iteration_review(review));
    }
    let left_out = format!("The review of the iteration is left out for this plan of {tasks} tasks (setting iteration_review of [review])");
    if review.final_review {
        format!("Next: the final review, unless it already ran on this work. {left_out}.")
    } else {
        format!("Next: your report. {left_out}, and the final review is off.")
    }
}

fn plan_review(plan: &crate::config::PlanSettings) -> String {
    let alternative = crate::roles::SECOND_REVIEWER;
    let who = match (plan.second_reviewer, plan.second_reviewer_every_round) {
        (true, true) => format!("plan-reviewer and {alternative} at the same time in every round"),
        (true, false) => format!("plan-reviewer and {alternative} at the same time in the first round, then the plan-reviewer alone"),
        (false, true) => "plan-reviewer only, as second_reviewer_every_round needs second_reviewer".to_string(),
        (false, false) => "plan-reviewer only".to_string(),
    };
    format!("{who}, at most {} rounds of review and revision of one plan", plan.review_rounds)
}

/// True if the search server runs. Workers call it before they start, because a stopped search
/// server makes every web search of a run fail. A real search asks other search engines and can
/// take several seconds on a server that works, so the health page of the server comes first.
pub async fn search_answers(config: &Config) -> bool {
    let base = config.searxng_url.trim_end_matches('/');
    let client = |seconds| reqwest::Client::builder().no_proxy().timeout(std::time::Duration::from_secs(seconds)).build();
    let Ok(quick) = client(5) else { return false };
    match quick.get(format!("{base}/healthz")).send().await {
        Ok(answer) if answer.status().is_success() => true,
        // A server without a health page answers 404, so one search decides.
        Ok(answer) if answer.status() == reqwest::StatusCode::NOT_FOUND => json_search_works(config).await,
        _ => false,
    }
}

/// True if the search server answers a search in JSON, as web_search asks for it. A server can
/// answer its health page and still refuse JSON, by its settings or its limiter. `scratchcrew serve`
/// checks it once at its start, because a search can take several seconds.
pub async fn json_search_works(config: &Config) -> bool {
    let base = config.searxng_url.trim_end_matches('/');
    let Ok(client) = reqwest::Client::builder().no_proxy().timeout(std::time::Duration::from_secs(15)).build() else { return false };
    let answer = client.get(format!("{base}/search?q=test&format=json")).send().await;
    match answer {
        Ok(answer) if answer.status().is_success() => answer.json::<serde_json::Value>().await.is_ok(),
        _ => false,
    }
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

    #[test]
    fn the_status_names_the_reviewers_of_a_plan_and_its_rounds() {
        let mut plan = crate::config::PlanSettings::default();
        assert_eq!(plan_review(&plan), "plan-reviewer only, at most 5 rounds of review and revision of one plan");
        plan.second_reviewer_every_round = true;
        assert!(plan_review(&plan).starts_with("plan-reviewer only, as second_reviewer_every_round needs second_reviewer"));
        (plan.second_reviewer, plan.second_reviewer_every_round, plan.review_rounds) = (true, false, 2);
        assert_eq!(
            plan_review(&plan),
            "plan-reviewer and reviewer-alternative at the same time in the first round, then the plan-reviewer alone, at most 2 rounds of review and revision of one plan"
        );
        plan.second_reviewer_every_round = true;
        assert!(plan_review(&plan).starts_with("plan-reviewer and reviewer-alternative at the same time in every round,"));
        let config: crate::config::Config = toml::from_str("[plan]\nsecond_reviewer = true\nsecond_reviewer_every_round = true\n").unwrap();
        assert!(config.plan.second_reviewer_every_round, "the table of scratchcrew.toml sets it");
        assert!(!crate::config::PlanSettings::default().second_reviewer_every_round, "off by default");
    }

    #[test]
    fn the_status_says_which_reviews_are_on() {
        let mut review = crate::config::ReviewSettings::default();
        assert!(task_reviews(&review).starts_with("on:") && final_review(&review).starts_with("on:"), "on by default");
        (review.task_reviews, review.final_review) = (false, false);
        assert!(task_reviews(&review).starts_with("off:") && final_review(&review).starts_with("off:"));
        let config: crate::config::Config = toml::from_str("[review]\ntask_reviews = false\nfinal_review = false\n").unwrap();
        assert!(!config.review.task_reviews && !config.review.final_review, "the table of scratchcrew.toml sets them");
    }

    #[test]
    fn the_tests_are_full_unless_the_setting_asks_for_lean_ones() {
        let config = crate::config::Config::default();
        assert_eq!(config.plan.tests, crate::config::Tests::Full);
        assert!(tests(config.plan.tests).starts_with("full:"));
        let config: crate::config::Config = toml::from_str("[plan]\ntests = \"lean\"\n").unwrap();
        assert!(tests(config.plan.tests).starts_with("lean:"), "the table of scratchcrew.toml sets it");
        assert!(toml::from_str::<crate::config::Config>("[plan]\ntests = \"none\"\n").is_err(), "an unknown word is an error");
    }

    #[test]
    fn a_small_plan_goes_to_the_final_review_without_a_review_of_its_iteration() {
        use crate::config::{IterationReview, ReviewSettings};
        let small = crate::skeleton::SMALL_PLAN_TASKS;
        let review = ReviewSettings::default();
        let cases = [(1, false), (small, false), (small + 1, true), (40, true)];
        for (tasks, expected) in cases {
            assert_eq!(review.reviews_iteration(tasks), expected, "auto, {tasks} tasks");
        }
        assert!(
            after_tasks(&review, 4).starts_with("Next: the final review, unless it already ran on this work. The review of the iteration is left out for this plan of 4 tasks")
        );
        assert!(after_tasks(&review, small + 1).starts_with("Next: the review of the iteration"));
        assert!(iteration_review_line(&review).starts_with(&format!("left out for a plan of at most {small} tasks")), "{}", iteration_review_line(&review));

        let no_final = ReviewSettings { final_review: false, ..ReviewSettings::default() };
        assert!(no_final.reviews_iteration(1), "without a final review, a reviewer still reads the whole change");
        assert!(iteration_review_line(&no_final).starts_with("reads the merged change"));

        let always = ReviewSettings { iteration_review: IterationReview::Always, ..ReviewSettings::default() };
        assert!(always.reviews_iteration(1) && iteration_review_line(&always).starts_with("reads the merged change"));

        let never = ReviewSettings { iteration_review: IterationReview::Never, ..ReviewSettings::default() };
        assert!(!never.reviews_iteration(40) && iteration_review_line(&never).starts_with("off:"));
        let alone = ReviewSettings { final_review: false, ..never };
        assert!(after_tasks(&alone, 40).starts_with("Next: your report."), "{}", after_tasks(&alone, 40));

        let config: crate::config::Config = toml::from_str("[review]\niteration_review = \"always\"\n").unwrap();
        assert_eq!(config.review.iteration_review, IterationReview::Always, "the table of scratchcrew.toml sets it");
        assert!(toml::from_str::<crate::config::Config>("[review]\niteration_review = \"sometimes\"\n").is_err(), "an unknown word is an error");
    }

    #[test]
    fn the_review_of_an_iteration_runs_the_product_only_when_the_setting_asks() {
        let mut review = crate::config::ReviewSettings::default();
        assert!(iteration_review(&review).contains("runs nothing"), "off by default");
        review.iteration_runs_product = true;
        assert!(iteration_review(&review).starts_with("runs the product"));
        review.final_review = false;
        assert!(iteration_review(&review).starts_with("runs the product"));
        review.iteration_runs_product = false;
        assert!(iteration_review(&review).contains("no review runs the product"), "{}", iteration_review(&review));
        let config: crate::config::Config = toml::from_str("[review]\niteration_runs_product = true\n").unwrap();
        assert!(config.review.iteration_runs_product, "the table of scratchcrew.toml sets it");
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

    #[tokio::test]
    async fn a_running_search_server_counts_also_when_its_search_is_slow() {
        use axum::routing::get;
        let healthy = server(axum::Router::new().route("/healthz", get(|| async { "OK" }))).await;
        let old = server(axum::Router::new().route("/search", get(|| async { "{}" }))).await;
        let config = |url: String| Config { searxng_url: url, ..Config::default() };
        assert!(search_answers(&config(healthy)).await);
        assert!(search_answers(&config(old)).await, "a server without a health page that searches");
        assert!(!search_answers(&config("http://127.0.0.1:1".into())).await);
        let refuses =
            server(axum::Router::new().route("/healthz", get(|| async { "OK" })).route("/search", get(|| async { (axum::http::StatusCode::FORBIDDEN, "format not allowed") })))
                .await;
        assert!(search_answers(&config(refuses.clone())).await, "the quick probe sees only the health page");
        assert!(!json_search_works(&config(refuses)).await, "the check of scratchcrew serve sees the refused JSON");
        assert!(json_search_works(&config(server(axum::Router::new().route("/search", get(|| async { "{}" }))).await)).await);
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
