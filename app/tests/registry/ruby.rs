//! Gems from a gem server.

use scratchcrew_testing::Folder;
use serde_json::Value;

use super::{Registry, call, resolve};

/// The variables for a computer without Ruby. The last one asks for a build of the index.
fn without_ruby<'a>(address: &'a str, home: &'a Folder, tree: &'a Folder) -> [(&'static str, &'a str); 6] {
    let (home, build_in) = (home.0.to_str().unwrap(), tree.0.to_str().unwrap());
    let ruby = ("SCRATCHCREW_RUBY", "/nonexistent/ruby");
    [("SCRATCHCREW_RUBYGEMS_URL", address), ("HOME", home), ruby, ("GEM_HOME", ""), ("GEM_PATH", ""), ("SCRATCHCREW_BUILD_IN", build_in)]
}

/// True if a server gave the files of version 1.0 of this gem.
fn has_download(cache: &Folder, name: &str) -> bool {
    let servers = std::fs::read_dir(cache.join("cache/servers")).unwrap();
    servers.into_iter().any(|server| server.unwrap().path().join(format!("{name}@1.0")).is_dir())
}

/// Puts a gem on the server and its name into the list of all gems, and gives what the server says about it.
fn gem(registry: &Folder, full: &str, version: &str, platform: &str, entries: &[(&str, &str)]) -> Value {
    let sha = scratchcrew_testing::gem(&registry.0.join(format!("gems/{full}.gem")), entries).unwrap();
    let (name, list) = (full.split_once(&format!("-{version}")).unwrap().0, registry.0.join("names"));
    let names = std::fs::read_to_string(&list).unwrap_or("---\n".into());
    std::fs::write(&list, format!("{names}{name}\n")).unwrap();
    serde_json::json!({"version": version, "platform": platform, "sha": sha, "gem_uri": "https://elsewhere.example/x.gem", "source_code_uri": "https://github.com/shop/demo/tree/v2", "homepage_uri": null})
}

#[test]
fn ruby_gets_a_gem_from_a_gem_server() {
    let (tree, cache, registry, home) =
        (Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"), Folder::new("scratchcrew-registry"));
    let (address, own) = (registry.url(), home.0.to_str().unwrap().to_string());
    let gems = format!("{own}/gems");
    let environment =
        [("SCRATCHCREW_RUBYGEMS_URL", address.as_str()), ("HOME", own.as_str()), ("SCRATCHCREW_RUBY", "/nonexistent/ruby"), ("GEM_HOME", gems.as_str()), ("GEM_PATH", "")];
    let files = [("lib/demo.rb", "module Demo; end"), ("test/demo_test.rb", "")];
    registry.file("api/v1/gems/demo.json", &gem(&registry, "demo-2.1.0", "2.1.0", "ruby", &files).to_string());
    registry.file("api/v2/rubygems/demo/versions/1.5.0.json", &gem(&registry, "demo-1.5.0-x86_64-linux-gnu", "1.5.0", "x86_64-linux-gnu", &files).to_string());
    let with = |key: &str, value: Value| {
        let mut about = gem(&registry, "bad-1.0", "1.0", "ruby", &files);
        about[key] = value;
        registry.file("api/v1/gems/bad.json", &about.to_string());
        resolve("ruby", &tree, &cache, &["bad"], &environment)
    };

    let answer = resolve("ruby", &tree, &cache, &["demo"], &environment);
    assert_eq!((&answer.one()["version"], &answer.one()["ecosystem"], &answer.one()["parts"]), (&"2.1.0".into(), &"rubygems".into(), &serde_json::json!(["lib"])));
    assert_eq!(answer.read("lib/demo.rb"), "module Demo; end");
    let source = std::path::PathBuf::from(answer.one()["source"].as_str().unwrap());
    let left: Vec<_> = std::fs::read_dir(source.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    assert!(left.contains(&"demo@2.1.0.json".to_string()) && !left.iter().any(|name| name.ends_with(".gem") || name.ends_with(".parts")), "a download stays: {left:?}");
    // The version of the lock file counts, and a gem for one platform has the same Ruby files.
    tree.file("Gemfile.lock", "GEM\n  remote: https://rubygems.org/\n  specs:\n    demo (1.5.0-x86_64-linux-gnu)\n");
    assert_eq!(resolve("ruby", &tree, &cache, &["demo"], &environment).one()["version"], "1.5.0");
    // A gem that keeps its files in a folder of its own gets no line that requires them.
    assert_eq!(answer.one()["import"], "require \"{module/}\"");
    registry.file("api/v1/gems/deeper.json", &gem(&registry, "deeper-1.0", "1.0", "ruby", &[("lib/deeper/deeper.rb", "")]).to_string());
    assert_eq!(resolve("ruby", &tree, &cache, &["deeper"], &environment).one()["import"], Value::Null);
    // What the call got once needs no server.
    std::fs::remove_dir_all(registry.0.join("api/v2")).unwrap();
    for asked in ["resolve", "origin"] {
        assert_eq!(call("ruby", asked, &tree, &cache, &["demo@1.5.0"], &environment).one()["version"], "1.5.0", "{asked}");
    }
    for (key, value, problem) in [
        ("sha", Value::from("0000"), "checksum does not match"),
        ("sha", Value::Null, "no checksum"),
        ("version", Value::from("../../x"), "no version"),
        ("platform", Value::from("../x"), "no version"),
    ] {
        let answer = with(key, value);
        assert!(!answer.ok && answer.errors.contains(problem), "{key}: {}", answer.errors);
    }
    let answer = resolve("ruby", &tree, &cache, &["absent"], &environment);
    assert!(!answer.ok && answer.errors.contains("has no gem absent"), "{}", answer.errors);
    // An installed gem that the server does not have can be from anywhere.
    home.file("gems/gems/deep-0.3.0/lib/deep.rb", "");
    home.file("gems/specifications/deep-0.3.0.gemspec", "");
    let answer = resolve("ruby", &tree, &cache, &["deep", "0.3.0"], &environment);
    assert_eq!(answer.one()["source"].as_str().unwrap(), format!("{gems}/gems/deep-0.3.0"));
    assert!(answer.one()["version"].as_str().unwrap().starts_with("0.3.0#"));
    for name in ["io.demo:core", "@scope/x", "../x", "example.org/lib"] {
        assert!(resolve("ruby", &tree, &cache, &[name], &environment).lines.is_empty(), "{name}");
    }
}

#[test]
fn ruby_gets_the_build_of_a_gem_for_java() {
    let [tree, cache, registry, home] = std::array::from_fn(|_| Folder::new("scratchcrew-registry"));
    let (address, own) = (registry.url(), home.0.to_str().unwrap().to_string());
    let environment = [("SCRATCHCREW_RUBYGEMS_URL", address.as_str()), ("HOME", own.as_str()), ("SCRATCHCREW_RUBY", "/nonexistent/ruby")];
    let files = [("lib/demo.rb", "module Demo; end")];
    // The build for Java is another version than the gem for all platforms, and a server that does not know
    // the platform gives the other one.
    registry.file("api/v2/rubygems/both/versions/1.0.json", &gem(&registry, "both-1.0-java", "1.0", "java", &files).to_string());
    let java = resolve("ruby", &tree, &cache, &["both@1.0-java"], &environment);
    assert_eq!((&java.one()["version"], java.read("lib/demo.rb")), (&"1.0-java".into(), "module Demo; end".into()));
    let other = resolve("ruby", &tree, &cache, &["both@1.0-jruby"], &environment);
    assert!(!other.ok && other.errors.contains("has no gem both 1.0-jruby"), "{}", other.errors);
}

/// The project uses the gems that such a gem names, and calls nothing of the gem itself.
#[test]
fn a_build_gets_the_gems_that_a_gem_of_the_index_uses() {
    let [tree, cache, registry, home] = std::array::from_fn(|_| Folder::new("scratchcrew-registry"));
    for name in ["frame", "parts", "records"] {
        let about = gem(&registry, &format!("{name}-1.0"), "1.0", "ruby", &[(&format!("lib/{name}.rb"), "")]);
        registry.file(&format!("api/v2/rubygems/{name}/versions/1.0.json"), &about.to_string());
    }
    tree.file(
        "Gemfile.lock",
        "GEM\n  remote: https://rubygems.org/\n  specs:\n    frame (1.0)\n      parts\n    parts (1.0)\n      records\n    records (1.0)\n      frame\n\nDEPENDENCIES\n  frame\n",
    );
    let address = registry.url();
    let environment = without_ruby(&address, &home, &tree);
    let owner = |name: &str| format!(r#"{{"ecosystem":"rubygems","name":"{name}","version":"1.0"}}"#);
    let gems = |asked: &str, owners: &[&str], environment: &[(&str, &str)]| {
        let answer = call("ruby", asked, &tree, &cache, owners, environment);
        assert!(answer.ok, "{}", answer.errors);
        let gems = answer.lines.iter().filter(|line| line["ecosystem"] == "rubygems");
        gems.map(|line| (line["name"].as_str().unwrap().to_string(), line["near"].as_str().map(String::from), line["source"].is_string())).collect::<Vec<_>>()
    };
    let one = |name: &str, near: &str, here: bool| vec![(name.to_string(), Some(near.to_string()), here)];
    let without_build = &environment[..5];
    assert_eq!(gems("list", &[], &environment).iter().map(|(_, _, here)| *here).collect::<Vec<_>>(), [true, false, false], "a build gets the direct ones");
    assert_eq!(gems("related", &[&owner("frame")], without_build), one("parts", "frame", false));
    assert_eq!(gems("related", &[&owner("frame")], &environment), one("parts", "frame", true));
    assert_eq!(gems("related", &[&owner("parts")], &environment), one("records", "parts", true));
    assert!(gems("related", &[&owner("records")], &environment).is_empty(), "the project names what this one uses");
    assert_eq!(gems("related", &[], without_build), one("parts", "frame", true));
}

#[test]
fn a_build_of_the_index_brings_the_public_gems_that_are_not_installed() {
    let [tree, cache, registry, home] = std::array::from_fn(|_| Folder::new("scratchcrew-registry"));
    for name in ["demo", "indirect", "private", "cloned"] {
        let about = gem(&registry, &format!("{name}-1.0"), "1.0", "ruby", &[(&format!("lib/{name}.rb"), "def call; end")]);
        registry.file(&format!("api/v2/rubygems/{name}/versions/1.0.json"), &about.to_string());
    }
    tree.file(
        "Gemfile.lock",
        "GIT\n  remote: https://example.org/cloned\n  revision: 0123456789abcdef\n  specs:\n    cloned (1.0)\n\n\
         GEM\n  remote: https://gems.example.org/\n  specs:\n    private (1.0)\n\n\
         GEM\n  remote: https://rubygems.org/\n  specs:\n    absent (1.0)\n    demo (1.0)\n      indirect\n    indirect (1.0)\n\n\
         DEPENDENCIES\n  absent\n  cloned!\n  demo\n  private!\n",
    );
    let address = registry.url();
    let environment = without_ruby(&address, &home, &tree);
    let with_sources = |environment: &[(&str, &str)]| {
        let answer = call("ruby", "list", &tree, &cache, &[], environment);
        assert!(answer.ok, "{}", answer.errors);
        let sources = answer.lines.iter().filter(|l| l["source"].is_string());
        sources.map(|l| format!("{} {}", l["name"].as_str().unwrap(), l["version"].as_str().unwrap())).collect::<Vec<_>>()
    };

    // A list without the build tool only reads files.
    assert!(with_sources(&environment[..5]).is_empty());
    // A gem that a command of the project put there can have other code than the public one.
    tree.file("vendor/bundle/ruby/3.4.0/gems/demo-1.0/lib/demo.rb", "def changed; end");
    tree.file("vendor/bundle/ruby/3.4.0/specifications/demo-1.0.gemspec", "");
    assert!(with_sources(&environment[..5]).iter().all(|demo| demo.starts_with("demo 1.0#")));
    // A gem of another source can be another one than the public gem of its name. An indirect gem
    // comes too if a command installed it, as each work tree would else have a copy of its own.
    assert_eq!(with_sources(&environment), ["demo 1.0"]);
    tree.file("vendor/bundle/ruby/3.4.0/gems/indirect-1.0/lib/indirect.rb", "");
    tree.file("vendor/bundle/ruby/3.4.0/specifications/indirect-1.0.gemspec", "");
    for environment in [&environment[..], &environment[..5]] {
        assert_eq!(with_sources(environment), ["demo 1.0", "indirect 1.0"]);
    }
    let other = resolve("ruby", &tree, &cache, &["demo@1.0#0123456789ab"], &environment);
    assert!(!other.ok && other.errors.contains("is not installed"), "the public gem is another content: {:?}", other.lines);
    let answer = resolve("ruby", &tree, &cache, &["demo"], &environment[..5]);
    assert_eq!(answer.read("lib/demo.rb"), "def call; end", "the copy of the server comes first");
    for version in ["1.0", "2.0"] {
        let answer = resolve("ruby", &tree, &cache, &["private", version], &environment);
        assert!(!answer.ok && answer.errors.contains("not get the gem private from rubygems.org"), "{}", answer.errors);
    }
}

/// The user can have a mirror of rubygems.org with a gem of its own under a public name. The lock file and the
/// folder of the gem do not show it.
#[test]
fn a_build_brings_the_public_gem_if_the_installed_one_has_another_content() {
    let [tree, cache, registry, home] = std::array::from_fn(|_| Folder::new("scratchcrew-registry"));
    let names = ["same", "changed", "without", "indirect"];
    for name in names {
        let about = gem(&registry, &format!("{name}-1.0"), "1.0", "ruby", &[(&format!("lib/{name}.rb"), "def public; end")]);
        registry.file(&format!("api/v2/rubygems/{name}/versions/1.0.json"), &about.to_string());
        home.file(&format!("shared/gems/{name}-1.0/lib/{name}.rb"), "def installed; end");
        home.file(&format!("shared/specifications/{name}-1.0.gemspec"), "");
    }
    std::fs::create_dir_all(home.join("shared/cache")).unwrap();
    std::fs::copy(registry.join("gems/same-1.0.gem"), home.join("shared/cache/same-1.0.gem")).unwrap();
    home.file("shared/cache/changed-1.0.gem", "another gem");
    let specs: String = names.iter().map(|name| format!("    {name} (1.0)\n")).collect();
    tree.file("Gemfile.lock", &format!("GEM\n  remote: https://rubygems.org/\n  specs:\n{specs}\nDEPENDENCIES\n  changed\n  same\n  without\n"));
    let (address, shared) = (registry.url(), home.join("shared"));
    let mut environment = without_ruby(&address, &home, &tree);
    environment[4].1 = shared.to_str().unwrap();
    let list = |environment: &[(&str, &str)]| {
        let answer = call("ruby", "list", &tree, &cache, &[], environment);
        assert!(answer.ok, "{}", answer.errors);
        let gems = answer.lines.iter().filter(|line| line["ecosystem"] == "rubygems");
        gems.map(|line| (line["name"].as_str().unwrap().to_string(), line["version"] == "1.0", line["source"].as_str().unwrap().starts_with(environment[4].1))).collect::<Vec<_>>()
    };
    let one = |name: &str, is_public: bool, is_installed: bool| (name.to_string(), is_public, is_installed);
    let sorted = ["changed", "indirect", "same", "without"];
    assert_eq!(list(&environment[..5]), sorted.map(|name| one(name, false, true)), "no server told a checksum yet");
    let known = [one("changed", true, false), one("indirect", false, true), one("same", true, true), one("without", true, false)];
    assert_eq!(list(&environment), known);
    assert_eq!(list(&environment[..5]), known, "the answers stay");
    assert_eq!((has_download(&cache, "same"), has_download(&cache, "changed")), (false, true), "the installed gem is the public one");
}

/// The server has another gem file, with another checksum, for each platform of one version.
#[test]
fn an_installed_gem_for_one_platform_is_compared_with_the_public_one_for_it() {
    let [tree, cache, registry, home] = std::array::from_fn(|_| Folder::new("scratchcrew-registry"));
    let platform = "x86_64-linux-gnu";
    let mut answers = std::collections::HashMap::new();
    for name in ["same", "changed"] {
        for (query, platform, full) in [("", "ruby", format!("{name}-1.0")), ("?platform=x86_64-linux-gnu", platform, format!("{name}-1.0-{platform}"))] {
            let about = gem(&registry, &full, "1.0", platform, &[(&format!("lib/{name}.rb"), &format!("# {platform}\ndef public; end"))]);
            answers.insert(format!("/api/v2/rubygems/{name}/versions/1.0.json{query}"), about.to_string().into_bytes());
        }
        home.file(&format!("shared/gems/{name}-1.0-{platform}/lib/{name}.rb"), "def installed; end");
        home.file(&format!("shared/specifications/{name}-1.0-{platform}.gemspec"), "");
    }
    std::fs::create_dir_all(home.join("shared/cache")).unwrap();
    std::fs::copy(registry.join(format!("gems/same-1.0-{platform}.gem")), home.join(format!("shared/cache/same-1.0-{platform}.gem"))).unwrap();
    home.file(&format!("shared/cache/changed-1.0-{platform}.gem"), "another gem");
    let files = registry.0.clone();
    let address = format!(
        "http://{}",
        scratchcrew_testing::http_server(move |path| match answers.get(path).cloned().or_else(|| std::fs::read(files.join(path.trim_start_matches('/'))).ok()) {
            Some(body) => ("200 OK", body),
            None => ("404 Not Found", Vec::new()),
        })
    );
    tree.file(
        "Gemfile.lock",
        &format!("GEM\n  remote: https://rubygems.org/\n  specs:\n    changed (1.0-{platform})\n    same (1.0-{platform})\n\nDEPENDENCIES\n  changed\n  same\n"),
    );
    let shared = home.join("shared");
    let mut environment = without_ruby(&address, &home, &tree);
    environment[4].1 = shared.to_str().unwrap();
    let answer = call("ruby", "list", &tree, &cache, &[], &environment);
    assert!(answer.ok, "{}", answer.errors);
    let is_installed = |name: &str| answer.lines.iter().find(|line| line["name"] == name).unwrap()["source"].as_str().unwrap().starts_with(environment[4].1);
    assert_eq!((is_installed("same"), is_installed("changed")), (true, false), "{:?}", answer.lines);
    assert_eq!((has_download(&cache, "same"), has_download(&cache, "changed")), (false, true), "the installed gem is the public one");
}

/// Some packages of Ruby come without the gem `rbs`, and a Ruby can be newer than this version of scratchcrew.
#[test]
fn a_ruby_without_signatures_gets_those_of_its_series_or_of_the_newest_known_one() {
    let registry = Folder::new("scratchcrew-registry");
    for version in ["3.8.0", "4.4.0"] {
        let about = gem(&registry, &format!("rbs-{version}"), version, "ruby", &[("core/array.rbs", "class Array\n  def fetch: () -> void\nend\n")]);
        registry.file(&format!("api/v2/rubygems/rbs/versions/{version}.json"), &about.to_string());
    }
    let address = registry.url();
    let list = |ruby: &str| {
        let [tree, cache, home] = std::array::from_fn(|_| Folder::new("scratchcrew-registry"));
        let answer = serde_json::json!({"version": ruby, "engine": "ruby", "engine_version": ruby, "library": home.0, "gems": [], "own_gems": [], "default_gems": home.0});
        home.program("ruby", &format!("#!/bin/sh\necho '{answer}'\n"));
        tree.file("Gemfile.lock", "");
        let (program, mut environment) = (home.join("ruby"), without_ruby(&address, &home, &tree));
        environment[2].1 = program.to_str().unwrap();
        let lines = call("ruby", "list", &tree, &cache, &[], &environment).lines;
        let text = |name: &str, field: &str| lines.iter().find(|line| line["name"] == name).and_then(|line| line[field].as_str()).unwrap_or_default().to_string();
        (text("core", "fetch"), text("core", "missing"), text("signatures", "missing"))
    };
    for (ruby, gem, other) in [("3.4.1", "3.8.0", ""), ("4.1.0", "4.4.0", ""), ("4.2.0", "4.4.0", "the signatures of Ruby 4.1"), ("10.0.1", "4.4.0", "the signatures of Ruby 4.1")]
    {
        let (key, missing, note) = list(ruby);
        assert!(key.contains(&format!("rbs@{gem}/core")) && missing.is_empty(), "{ruby}: {key} {missing}");
        assert!(note.contains(other) && note.is_empty() == other.is_empty(), "{ruby}: {note}");
    }
    assert!(list("2.7.8").1.contains("no signatures are known for Ruby 2.7.8"));
}

#[test]
fn a_gem_that_is_code_of_the_repository_never_comes_from_the_gem_server() {
    let [tree, cache, registry, home] = std::array::from_fn(|_| Folder::new("scratchcrew-registry"));
    let released = gem(&registry, "own-3.0", "3.0", "ruby", &[("lib/own.rb", "")]).to_string();
    registry.file("api/v1/gems/own.json", &released);
    registry.file("api/v2/rubygems/own/versions/3.0.json", &released);
    let (address, home) = (registry.url(), home.0.to_str().unwrap());
    let environment = [("SCRATCHCREW_RUBYGEMS_URL", address.as_str()), ("HOME", home), ("SCRATCHCREW_RUBY", "/nonexistent/ruby"), ("GEM_HOME", ""), ("GEM_PATH", "")];
    let ask = |arguments: &[&str]| resolve("ruby", &tree, &cache, arguments, &environment);

    for folder in [".", "engines/own"] {
        tree.file("Gemfile.lock", &format!("PATH\n  remote: {folder}\n  specs:\n    own (0.0.1)\n"));
        for arguments in [&["own"][..], &["own", "0.0.1"], &["own@3.0"]] {
            let answer = ask(arguments);
            assert!(!answer.ok && answer.lines.is_empty() && answer.errors.contains("code of the repository"), "{folder} {arguments:?}: {}", answer.errors);
        }
    }
    // Another project of the repository can use the release.
    tree.file("shop/Gemfile.lock", "GEM\n  remote: https://rubygems.org/\n  specs:\n    own (3.0)\n");
    assert_eq!((&ask(&["own"]).one()["version"], &ask(&["own", "3.0"]).one()["version"]), (&"3.0".into(), &"3.0".into()));
    assert!(!ask(&["own", "0.0.1"]).ok);
}

#[test]
fn a_build_of_the_index_fails_if_the_gem_server_fails_and_still_brings_the_other_gems() {
    let [tree, cache, registry, home] = std::array::from_fn(|_| Folder::new("scratchcrew-registry"));
    for name in ["a-sum", "b-none", "c-version", "d-good"] {
        let mut about = gem(&registry, &format!("{name}-1.0"), "1.0", "ruby", &[("lib/x.rb", "")]);
        match name {
            "a-sum" => about["sha"] = Value::from("0000"),
            "b-none" => about["sha"] = Value::Null,
            "c-version" => about["version"] = Value::from("../x"),
            _ => {}
        }
        registry.file(&format!("api/v2/rubygems/{name}/versions/1.0.json"), &about.to_string());
    }
    let names = ["a-sum", "b-none", "c-version", "d-good"];
    let lines = |indent: &str, end: &str| names.iter().map(|name| format!("{indent}{name}{end}\n")).collect::<String>();
    tree.file("Gemfile.lock", &format!("GEM\n  remote: https://rubygems.org/\n  specs:\n{}\nDEPENDENCIES\n{}", lines("    ", " (1.0)"), lines("  ", "")));
    let (address, own, build_in) = (registry.url(), home.0.to_str().unwrap(), tree.0.to_str().unwrap());
    let list = |server: &str, more: &[(&str, &str)]| {
        let environment = [("SCRATCHCREW_RUBYGEMS_URL", server), ("HOME", own), ("SCRATCHCREW_RUBY", "/nonexistent/ruby"), ("GEM_HOME", ""), ("GEM_PATH", "")];
        call("ruby", "list", &tree, &cache, &[], &[&environment[..], more].concat())
    };
    let build = ("SCRATCHCREW_BUILD_IN", build_in);

    // While the way to the web is closed, the list holds what the computer has.
    let answer = list("http://127.0.0.1:9", &[build, ("SCRATCHCREW_WEB_CLOSED", r#"{"cause":{"kind":"refused"},"calls":3,"keys":3}"#)]);
    assert!(answer.ok && answer.lines.iter().any(|l| l["name"] == "d-good"), "{}", answer.errors);
    // Nothing listens on this port. Each gem after the first one would fail the same way.
    let answer = list("http://127.0.0.1:9", &[build]);
    assert!(!answer.ok && answer.errors.contains("a-sum 1.0") && !answer.errors.contains("b-none"), "{}", answer.errors);
    let answer = list(&address, &[build]);
    assert!(!answer.ok && names[..3].iter().all(|name| answer.errors.contains(name)) && !answer.errors.contains("d-good"), "{}", answer.errors);
    let answer = list(&address, &[]);
    assert!(answer.ok && answer.lines.iter().any(|l| l["name"] == "d-good" && l["source"].is_string()), "{}", answer.errors);
}

/// Some installations of Ruby come without the gem `rbs`, and a build of the index brings it.
#[test]
fn the_signatures_of_another_server_are_no_public_ones() {
    let [tree, cache, registry, home] = std::array::from_fn(|_| Folder::new("scratchcrew-registry"));
    tree.file("Gemfile", "");
    let at = |path: &str| home.0.join(path).display().to_string();
    let answer = serde_json::json!({"version": "3.4.1", "engine": "ruby", "engine_version": "3.4.1", "library": at("lib"), "compiled": at("lib/x"), "gems": [], "own_gems": [], "default_gems": at("specifications")});
    home.file("answer.json", &answer.to_string());
    home.file("lib/set.rb", "");
    let ruby = home.program("ruby", &format!("#!/bin/sh\ncat '{}'\n", at("answer.json"))).display().to_string();
    let about = gem(&registry, "rbs-3.8.0", "3.8.0", "ruby", &[("core/array.rbs", "class Array[T]\nend\n")]);
    registry.file("api/v2/rubygems/rbs/versions/3.8.0.json", &about.to_string());
    let (address, own, build_in) = (registry.url(), home.0.display().to_string(), tree.0.display().to_string());
    for (are_public, is_marked) in [("no", true), ("1", false)] {
        let environment = [
            ("SCRATCHCREW_RUBYGEMS_URL", address.as_str()),
            ("SCRATCHCREW_REGISTRIES_ARE_PUBLIC", are_public),
            ("HOME", &own),
            ("SCRATCHCREW_RUBY", &ruby),
            ("SCRATCHCREW_BUILD_IN", &build_in),
        ];
        let answer = call("ruby", "list", &tree, &cache, &[], &environment);
        let core = answer.lines.iter().find(|line| line["name"] == "core").unwrap_or_else(|| panic!("{} {:?}", answer.errors, answer.lines));
        assert!(core["fetch"].is_string(), "{core} {}", answer.errors);
        assert_eq!(core["version"].as_str().unwrap().contains('#'), is_marked, "{core}");
    }
}
