//! The documentation of a repository through the commands of `scratchcrew`: from the answer of a
//! provider to a search, and to the clean-up. DevDocs is a folder here, so no test needs the network.

use std::process::Command;

use scratchcrew::testing::Folder;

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
        std::fs::create_dir(setup.repo.0.join(".git")).unwrap();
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
        let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
        command.args(arguments).current_dir(&self.repo.0);
        command.env("SCRATCHCREW_CONFIG_DIR", &self.settings.0).env("SCRATCHCREW_CACHE_DIR", &self.cache.0).env("SCRATCHCREW_GRAPH_BIN", self.graph.0.join("graph"));
        command.env("SCRATCHCREW_DEVDOCS_URL", format!("file://{}", self.devdocs.0.display())).env("SCRATCHCREW_INDEX_MEMORY_MB", "0").env("SCRATCHCREW_INDEX_RELATED", "0");
        command.env("SCRATCHCREW_INDEX_DOCS", most_docs);
        let output = command.output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(output.status.success(), "{arguments:?}: {text}{}", String::from_utf8_lossy(&output.stderr));
        text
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
