//! The documentation of a repository through the commands of `scratchcrew`: from the answer of a
//! provider to a search, and to the clean-up. DevDocs is a folder here and context7 a server of the test, so no test needs the network.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

use scratchcrew_testing::Folder;

struct Setup {
    repo: Folder,
    cache: Folder,
    settings: Folder,
    devdocs: Folder,
    graph: Folder,
}

const ORDERS: &str = "<h1>Orders</h1><p>An order holds the goods of one customer until they leave the shop.</p>";

impl Setup {
    /// A repository that uses the library `shop` in the version `version`.
    fn new(version: &str) -> Setup {
        let folder = || Folder::new("scratchcrew-docs-test");
        let setup = Setup { repo: folder(), cache: folder(), settings: folder(), devdocs: folder(), graph: folder() };
        scratchcrew_testing::git(&setup.repo.0, &["init", "-q"]).unwrap();
        setup.settings.file("scratchcrew.toml", "");
        setup.graph.program("graph", include_str!("data/graph.py"));
        setup.use_version(version);
        let entry =
            |version: &str, release: &str| format!(r#"{{"slug":"shop~{version}","version":"{version}","release":"{release}","links":{{"code":"https://github.com/shop/shop"}}}}"#);
        let bakery = r#"{"slug":"bakery_tools","release":"3.0"}"#;
        setup.devdocs.file("docs.json", &format!("[{},{},{bakery}]", entry("2", "2.4.1"), entry("1", "1.9.0")));
        setup.page("bakery_tools", "Ovens", "An oven needs ten minutes until it is hot.");
        setup.page("shop~1", "Refunds", "A refund goes back to the card in three days.");
        setup.page("shop~2", "Refunds", "A refund becomes a voucher unless the customer says no.");
        setup
    }

    fn page(&self, slug: &str, name: &str, text: &str) {
        self.devdocs.file(&format!("{slug}/index.json"), &format!(r#"{{"entries":[{{"name":"{name}","path":"refunds"}},{{"name":"Orders","path":"orders"}}]}}"#));
        let pages = serde_json::json!({"refunds": format!("<h1>{name}</h1><p>{text}</p>"), "orders": ORDERS});
        self.devdocs.file(&format!("{slug}/db.json"), &pages.to_string());
    }

    fn use_version(&self, version: &str) {
        let library = format!(r#"{{"ecosystem":"npm","name":"shop","version":"{version}","direct":true,"missing":"a test"}}"#);
        let origin = format!(r#"{{"ecosystem":"npm","name":"shop","version":"{version}","repository":"https://github.com/shop/shop"}}"#);
        self.settings.program("providers/fake", &format!("#!/bin/sh\ncase \"$1\" in list) echo '{library}' ;; origins) echo '{origin}' ;; esac\n"));
    }

    /// Run a command without documentation in the background, as that job would run at the same time as
    /// the one of the test.
    fn run(&self, arguments: &[&str]) -> String {
        let most = if arguments.contains(&"--docs") { "9" } else { "0" };
        self.run_with(most, arguments)
    }

    fn run_with(&self, most_docs: &str, arguments: &[&str]) -> String {
        self.run_on(most_docs, arguments, &[])
    }

    fn command(&self, most_docs: &str, arguments: &[&str], variables: &[(&str, &str)]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
        command.args(arguments).current_dir(&self.repo.0);
        command.env("SCRATCHCREW_CONFIG_DIR", &self.settings.0).env("SCRATCHCREW_CACHE_DIR", &self.cache.0).env("SCRATCHCREW_GRAPH_BIN", self.graph.0.join("graph"));
        command.env("SCRATCHCREW_DEVDOCS_URL", format!("file://{}", self.devdocs.0.display())).env("SCRATCHCREW_INDEX_MEMORY_MB", "0").env("SCRATCHCREW_INDEX_RELATED", "0");
        // No limit of a tool call holds here, so an answer waits for its job however slow the computer is.
        command.env("SCRATCHCREW_DOCS_WAIT", "3600");
        command.env("SCRATCHCREW_INDEX_DOCS", most_docs).envs(variables.iter().copied());
        command
    }

    fn run_on(&self, most_docs: &str, arguments: &[&str], variables: &[(&str, &str)]) -> String {
        let output = self.command(most_docs, arguments, variables).output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(output.status.success(), "{arguments:?}: {text}{}", String::from_utf8_lossy(&output.stderr));
        text
    }

    /// All that a command says, also if it fails.
    fn told(&self, arguments: &[&str]) -> String {
        let output = self.command("9", arguments, &[]).output().unwrap();
        format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
    }
}

#[test]
fn a_library_gets_the_documentation_of_its_version_and_a_search_finds_it() {
    let setup = Setup::new("1.9.3");
    assert!(setup.run(&["docs", "refund"]).contains("No documentation is indexed"));
    setup.run(&["index"]);
    let told = setup.run(&["index", "--docs"]);
    assert!(told.contains("shop 1.9.0 (2 sections)"), "{told}");
    let answer = setup.run(&["docs", "how long does a refund take"]);
    assert!(answer.contains("## Refunds\nFrom shop 1.9.0, https://devdocs.io/shop~1/refunds") && answer.contains("three days"), "{answer}");
    assert!(!answer.contains("voucher") && !answer.contains("Note:"), "{answer}");
    assert!(setup.run(&["docs", "refund", "--library", "bakery"]).contains("no documentation of bakery"));
    assert!(setup.run(&["docs", "refund", "--library", "shop 2"]).contains("no documentation of shop 2"));
}

#[test]
fn a_question_waits_for_the_documentation_of_its_library_only_as_long_as_the_limit_says() {
    let setup = Setup::new("1.9.3");
    let ask = |wait: &str, library: &str| setup.run_on("9", &["docs", "how long until it is hot", "--library", library], &[("SCRATCHCREW_DOCS_WAIT", wait)]);
    // With no time to wait, the answer says so and names no documentation. The job goes on.
    for library in ["Bakery Tools", "no-such-library"] {
        let early = ask("0", library);
        assert!(early.contains(&format!("The documentation of {library} is being downloaded now, and this takes longer than usual. Ask again in a minute.")), "{early}");
    }
    // With time, the same question gets the documentation, or the reason why there is none.
    let answer = ask("3600", "Bakery Tools");
    assert!(answer.contains("From bakery_tools 3.0") && answer.contains("ten minutes"), "{answer}");
    assert!(ask("3600", "no-such-library").contains("There is no documentation of no-such-library here."));
    // A value that is no number keeps the usual limit, which is far more than this job needs here.
    assert!(ask("soon", "Bakery Tools").contains("ten minutes"));
}

#[test]
fn a_question_about_another_library_fetches_its_documentation_first() {
    let setup = Setup::new("1.9.3");
    let ask = |library: &str| setup.run_with("9", &["docs", "how long until it is hot", "--library", library]);
    // The repository has no index yet, as when a plan comes first.
    let answer = ask("Bakery Tools");
    assert!(answer.contains("From bakery_tools 3.0") && answer.contains("ten minutes"), "{answer}");
    // Later questions need no name, and the clean-up keeps what was asked for.
    setup.run(&["index"]);
    assert!(setup.run(&["docs", "oven minutes"]).contains("ten minutes"));
    setup.run(&["clean", "--unused"]);
    assert!(setup.run(&["docs", "oven minutes", "--library", "bakery tools"]).contains("ten minutes"));
    let unknown = ask("no-such-library");
    assert!(unknown.contains("There is no documentation of no-such-library here. Reason: no package registry has a library no-such-library. Use the name"), "{unknown}");
    // Without a job in the background, nothing is fetched.
    assert!(setup.run(&["docs", "refund", "--library", "shop 2"]).contains("no documentation of shop 2"));
}

#[test]
fn an_upgrade_adds_the_new_version_and_the_clean_up_keeps_what_both_share() {
    let setup = Setup::new("1.9.3");
    setup.run(&["index"]);
    setup.run(&["index", "--docs"]);
    setup.use_version("2.4.0");
    setup.run(&["index"]);
    setup.run(&["index", "--docs"]);
    let answer = setup.run(&["docs", "refund"]);
    assert!(answer.contains("voucher") && !answer.contains("three days"), "{answer}");
    let listed = setup.run(&["clean"]);
    assert!(listed.contains("devdocs-shop-1.9.0") && listed.contains("devdocs-shop-2.4.1"), "{listed}");
    let cleaned = setup.run(&["clean", "--unused"]);
    assert!(cleaned.contains("removed the documentation devdocs-shop-1.9.0"), "{cleaned}");
    assert!(!setup.run(&["clean"]).contains("devdocs-shop-1.9.0"));
    // The page that both versions had is still there for the one that stays.
    assert!(setup.run(&["docs", "goods of a customer"]).contains("From shop 2.4.1, https://devdocs.io/shop~2/orders"));
}

/// A server on this computer that stands for a website and for context7, with the requests that it got.
struct Service {
    address: String,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Service {
    fn start(answer: impl Fn(&str, &str) -> (u16, String) + Send + 'static) -> Service {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let (log, home) = (asked.clone(), format!("http://{address}"));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let head: Vec<String> = BufReader::new(&stream).lines().map_while(Result::ok).take_while(|l| !l.is_empty()).collect();
                let path = head.first().and_then(|l| l.split(' ').nth(1)).unwrap_or_default().to_string();
                let key = head.iter().find_map(|l| l.to_lowercase().strip_prefix("authorization: bearer ").map(String::from)).unwrap_or_default();
                log.lock().unwrap().push(format!("{path} {key}").trim().to_string());
                let (status, body) = answer(&path, &home);
                let kind = if path.ends_with(".html") { "text/html" } else { "text/plain" };
                #[expect(clippy::let_underscore_must_use, reason = "a client can leave before the end")]
                let _ = write!(stream, "HTTP/1.1 {status} X\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            }
        });
        Service { address, asked }
    }

    fn asked(&self, part: &str) -> usize {
        self.asked.lock().unwrap().iter().filter(|a| a.contains(part)).count()
    }
}

/// What context7 says about the library `kiosk`, whose documentation lies on the same server.
fn kiosk(path: &str, home: &str) -> (u16, String) {
    let page = |title: &str, text: &str| (200, format!("<html><body><h1>{title}</h1><p>{text} The library com.kiosk.kiosk does this.</p></body></html>"));
    match path.split('?').next().unwrap_or_default() {
        "/api/v2/libs/search" => (200, r#"{"results":[{"id":"/websites/kiosk","title":"Kiosk","versions":[]},{"id":"/websites/other","title":"Other"}]}"#.into()),
        "/api/v2/context" => (200, format!("### Open\n\nSource: {home}/docs/open.html\n\nThe shutter goes up with kiosk.open().\n")),
        "/docs/" => (200, "[Open](open.html) [Close](close.html) [Clean](clean.html)".into()),
        "/docs/open.html" => page("Open", "The shutter goes up at eight."),
        "/docs/close.html" => page("Close", "The shutter goes down at noon."),
        "/docs/clean.html" => page("Clean", "The counter is wiped each evening."),
        _ => (404, String::new()),
    }
}

impl Setup {
    /// A repository that uses the library `com.kiosk.kiosk`, which names no repository.
    fn of_kiosk(service: &Service, context7: &str, is_public: bool) -> Setup {
        let setup = Setup::new("1.9.3");
        setup.settings.file("scratchcrew.toml", &format!("allow_hosts = [\"{}\"]\n[docs]\ncontext7 = \"{context7}\"\ncontext7_key_env = \"KIOSK_KEY\"\n", service.address));
        setup.use_kiosk("3.1.0", is_public);
        setup.run(&["index"]);
        setup
    }

    fn use_kiosk(&self, version: &str, is_public: bool) {
        self.use_kiosk_with(version, is_public, "");
    }

    /// `more` are further fields of the origin of the library.
    fn use_kiosk_with(&self, version: &str, is_public: bool, more: &str) {
        let library = format!(r#"{{"ecosystem":"maven","name":"com.kiosk.kiosk","version":"{version}","direct":true,"public":{is_public},"missing":"a test"}}"#);
        let origin = format!(r#"{{"ecosystem":"maven","name":"com.kiosk.kiosk","version":"{version}"{more}}}"#);
        // Another library is one of the public registry, which learns the name of each library that it is asked for.
        let other = origin.replace("com.kiosk.kiosk", "com.other.other");
        let log = self.settings.0.join("asked");
        let script = format!(
            "#!/bin/sh\ncase \"$1 $3\" in list*) echo '{library}' ;; public*) echo \"$3\" >> {} && echo true ;; *com.other.other*) echo '{other}' ;; origin*) echo '{origin}' ;; esac\n",
            log.display()
        );
        self.settings.program("providers/fake", &script);
    }

    /// The names of the libraries for which the provider asked its public registry.
    fn asked_registry(&self) -> String {
        std::fs::read_to_string(self.settings.0.join("asked")).unwrap_or_default()
    }

    fn online(&self, service: &Service, arguments: &[&str]) -> String {
        self.run_on("9", arguments, &[("SCRATCHCREW_CONTEXT7_URL", &format!("http://{}", service.address)), ("KIOSK_KEY", "open-sesame")])
    }
}

/// The names and the texts of all files below a folder.
fn all_files(folder: &Path) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap().flatten() {
        let path = entry.path();
        let text = if path.is_file() { String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned() } else { String::new() };
        found.push((path.display().to_string(), text));
        if path.is_dir() {
            found.extend(all_files(&path));
        }
    }
    found
}

#[test]
fn an_address_with_a_login_is_refused_before_a_name_or_a_text_holds_it() {
    let service = Service::start(kiosk);
    let address = |login: &str| format!("http://{login}{}/docs/", service.address);
    let own = |key: &str, address: String| (format!("[[docs]]\nfor = [\"maven:com.kiosk.kiosk\"]\n{key} = \"{address}\"\n"), String::new());
    let package = |key: &str, address: String| (String::new(), format!(r#","{key}":"{address}""#));
    for (case, (entry, of_package), refused) in [
        ("an own website with a password", own("website", address("reader:pass-word@")), true),
        ("an own website with a user alone", own("website", address("pass-word@")), true),
        ("an own repository", own("repository", "https://reader:pass-word@git.example/shop/kiosk".into()), true),
        ("a website of a package", package("pages", address("reader:pass-word@")), true),
        ("a repository of a package", package("repository", "https://reader:pass-word@git.example/shop/kiosk".into()), true),
        ("an own website without a login", own("website", address("")), false),
        ("a website of a package without a login", package("pages", address("")), false),
    ] {
        let setup = Setup::of_kiosk(&service, "off", true);
        setup.use_kiosk_with("3.1.0", true, &of_package);
        if !entry.is_empty() {
            setup.settings.file("docs.toml", &entry);
        }
        let told = setup.told(&["index", "--docs"]);
        assert!(!told.contains("pass-word"), "{case}: {told}");
        assert_eq!(told.contains("a user or a password in its address"), refused, "{case}: {told}");
        assert_eq!(told.contains("/docs (website)"), !refused, "{case}: {told}");
        assert!(!refused || told.contains("maven:com.kiosk.kiosk"), "{case} does not name its source: {told}");
        for (name, text) in all_files(&setup.cache.0) {
            assert!(!name.contains("pass-word") && !text.contains("pass-word"), "{case}: {name}");
        }
    }
}

#[test]
fn context7_learns_nothing_unless_the_settings_and_the_registry_allow_it() {
    for (setting, is_public) in [("off", true), ("full", false)] {
        let service = Service::start(kiosk);
        let setup = Setup::of_kiosk(&service, setting, is_public);
        let told = setup.online(&service, &["index", "--docs"]);
        assert!(told.contains("No documentation: com.kiosk.kiosk 3.1.0 (its package names no repository and no website)"), "{told}");
        let answer = setup.online(&service, &["docs", "shutter", "--library", "com.kiosk.kiosk"]);
        assert!(answer.contains("There is no documentation of com.kiosk.kiosk"), "{answer}");
        assert_eq!(service.asked(""), 0, "{setting} {is_public}");
        assert_eq!(setup.asked_registry(), "", "the registry learned nothing: {setting} {is_public}");
    }
}

/// The registry would learn the name of an internal library from the question.
#[test]
fn a_registry_is_only_asked_about_a_library_that_the_project_does_not_have() {
    for is_public in [true, false] {
        let service = Service::start(kiosk);
        let setup = Setup::of_kiosk(&service, "full", is_public);
        setup.online(&service, &["index", "--docs"]);
        setup.online(&service, &["docs", "shutter", "--library", "com.kiosk.kiosk"]);
        assert_eq!((setup.asked_registry().as_str(), service.asked("") > 0), ("", is_public), "the list says it");
        setup.online(&service, &["docs", "shutter", "--library", "com.other.other"]);
        assert!(setup.asked_registry().lines().all(|name| name == "com.other.other") && !setup.asked_registry().is_empty(), "{}", setup.asked_registry());
    }
}

#[test]
fn context7_names_a_website_that_scratchcrew_then_reads_itself() {
    let service = Service::start(kiosk);
    let setup = Setup::of_kiosk(&service, "sites", true);
    let told = setup.online(&service, &["index", "--docs"]);
    assert!(told.contains("/docs (website) (4 sections)"), "{told}");
    let answer = setup.online(&service, &["docs", "when does the shutter go down", "--library", "com.kiosk.kiosk"]);
    assert!(answer.contains("## Close\n") && answer.contains("/docs/close.html. Note: this website does not say whether it describes com.kiosk.kiosk 3.1.0"), "{answer}");
    // A new version of the library does not read the same website again.
    let reads = service.asked("/docs/close.html");
    setup.use_kiosk("3.2.0", true);
    setup.run(&["index"]);
    assert!(setup.online(&service, &["index", "--docs"]).contains("(4 sections)"));
    assert_eq!((reads, service.asked("/docs/close.html")), (1, 1));
    // The question stays on this computer, and the key goes with each request.
    assert_eq!(
        (service.asked("shutter"), service.asked("/api/v2/context"), service.asked("/api/v2/context?libraryId=%2Fwebsites%2Fkiosk&query=getting+started&type=txt open-sesame")),
        (0, 1, 1)
    );
}

#[test]
fn context7_answers_itself_only_if_the_index_has_nothing_and_each_question_once() {
    // The website is away, so only the service has the text.
    let service = Service::start(|path, home| if path.starts_with("/docs") { (404, String::new()) } else { kiosk(path, home) });
    let setup = Setup::of_kiosk(&service, "full", true);
    for _ in 0..2 {
        let answer = setup.online(&service, &["docs", "open the shutter", "--library", "com.kiosk.kiosk"]);
        assert!(
            answer.contains("There is no documentation") && answer.contains("come from context7 (https://context7.com/websites/kiosk)") && answer.contains("kiosk.open()"),
            "{answer}"
        );
    }
    assert_eq!((service.asked("libs/search"), service.asked("query=open+the+shutter")), (1, 1));
}

#[test]
fn a_refusal_of_context7_stops_further_requests() {
    let service = Service::start(|_, _| (429, String::new()));
    let setup = Setup::of_kiosk(&service, "full", true);
    for _ in 0..2 {
        let answer = setup.online(&service, &["docs", "open the shutter", "--library", "com.kiosk.kiosk"]);
        assert!(answer.contains("context7 allows no more requests for 1 hour."), "{answer}");
    }
    assert_eq!(service.asked(""), 1);
}

#[test]
fn a_website_is_read_again_after_a_while_and_its_old_text_goes() {
    let readings = std::sync::atomic::AtomicUsize::new(0);
    let service = Service::start(move |path, home| {
        let (status, body) = kiosk(path, home);
        let is_new = path == "/docs/close.html" && readings.fetch_add(1, std::sync::atomic::Ordering::Relaxed) > 0;
        (status, if is_new { body.replace("at noon", "at midnight") } else { body })
    });
    let setup = Setup::of_kiosk(&service, "sites", true);
    setup.online(&service, &["index", "--docs"]);
    assert!(setup.run(&["docs", "noon"]).contains("goes down at noon"));
    let about = std::fs::read_dir(setup.cache.0.join("docs")).unwrap().flatten().map(|e| e.path()).find(|p| p.to_string_lossy().ends_with("docs-newest.json")).unwrap();
    let mut read: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&about).unwrap()).unwrap();
    read["at"] = 1.into();
    std::fs::write(&about, read.to_string()).unwrap();
    setup.online(&service, &["index", "--docs"]);
    assert!(setup.run(&["docs", "midnight"]).contains("goes down at midnight"));
    assert!(setup.run(&["docs", "noon"]).contains("No section has a word"));
}
