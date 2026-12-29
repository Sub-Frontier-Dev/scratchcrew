//! The provider `ruby` with projects, gem folders and a made-up Ruby in folders, so that these tests
//! need no Ruby and no network. The made-up graph program needs python3.

use std::path::Path;
use std::process::Command;

use scratchcrew_index::index::Indexer;
use scratchcrew_index::index::provider::Providers;
use scratchcrew_index::index::takeover::Origin;
use scratchcrew_testing::Folder;
use serde_json::Value;

/// What a call prints for a project, with the state and the cache in its folder.
fn provider_call(call: &str, project: &Folder, environment: &[(&str, &Path)]) -> Vec<Value> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
    command.args(["provider", "ruby", call]).arg(&project.0).env("SCRATCHCREW_STATE", project.0.join(".state")).env("SCRATCHCREW_CACHE", project.0.join(".cache"));
    let output = command.env_remove("SCRATCHCREW_BUILD_IN").envs(environment.iter().copied()).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    scratchcrew_testing::answer_of_registry(&String::from_utf8_lossy(&output.stdout))
}

fn provider(project: &Folder, environment: &[(&str, &Path)]) -> Vec<Value> {
    provider_call("list", project, environment)
}

fn one<'a>(lines: &'a [Value], name: &str) -> &'a Value {
    lines.iter().find(|l| l["name"] == name).unwrap_or_else(|| panic!("no {name} in {lines:?}"))
}

/// A home folder with a Ruby of this version. Its program answers the question of the provider.
fn ruby_with(home: &Folder, version: &str) -> std::path::PathBuf {
    let at = |path: &str| home.0.join(path).display().to_string();
    let answer = serde_json::json!({"version": version, "engine": "ruby", "engine_version": version, "library": at("lib"), "compiled": at("lib/x86_64-linux"), "gems": [at("user"), at("gems")], "own_gems": [at("gems")], "default_gems": at("gems/specifications/default")});
    home.file("answer.json", &answer.to_string());
    home.program("ruby", &format!("#!/bin/sh\n[ -z \"$RUBYOPT$RUBYLIB\" ] && [ \"$PWD\" = / ] && cat '{}'\n", at("answer.json")))
}

/// A gem as RubyGems installs it: its files, and the gemspec that comes last.
fn installed_gem(home: &Folder, gems: &str, full: &str, files: &[&str], gemspec: &str) {
    for file in files {
        home.file(&format!("{gems}/gems/{full}/{file}"), "");
    }
    home.file(&format!("{gems}/specifications/{full}.gemspec"), gemspec);
}

/// The folder of the downloads from rubygems.org, whose name ends with the hash of its address.
const RUBYGEMS: &str = ".cache/servers/rubygems-d55535665b61";

/// The answer that a gem server gave in an earlier call about this version, with the checksum of a file with `content`.
fn told_by_server(project: &Folder, name: &str, version: &str, content: &str) {
    use ring::digest::{SHA256, digest};
    let sha: String = digest(&SHA256, content.as_bytes()).as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
    project.file(
        &format!("{RUBYGEMS}/{name}@{version}.json"),
        &serde_json::json!({"version": version, "platform": "ruby", "sha": sha, "source_code_uri": format!("https://github.com/{name}/{name}")}).to_string(),
    );
}

const GEMFILE_LOCK: &str = "GIT\n  remote: https://github.com/shop/pay.git\n  revision: 0123456789abcdef0123456789abcdef01234567\n  specs:\n    pay (1.2.0)\n\nPATH\n  remote: .\n  specs:\n    shop (0.1.0)\n      rack\n\nGEM\n  remote: https://rubygems.org/\n  specs:\n    active-tool (2.0.0)\n    gone (1.0.0)\n    native (1.16.0-x86_64-linux-gnu)\n      active-tool (~> 2.0)\n    optparse (0.6.0)\n    rack (3.1.8)\n    stringio (3.1.2)\n\nDEPENDENCIES\n  gone\n  native\n  optparse\n  pay!\n  shop!\n  stringio\n";

#[test]
fn ruby_uses_the_lock_file_and_the_gem_folders() {
    let (project, home) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    let ruby = ruby_with(&home, "3.4.1");
    project.file("Gemfile", "raise 'a provider never runs this file'\n");
    project.file("Gemfile.lock", GEMFILE_LOCK);
    installed_gem(
        &home,
        "gems",
        "rack-3.1.8",
        &["lib/rack.rb", "test/spec.rb", "ext/extconf.rb", "README.md"],
        "  s.metadata = { \"source_code_uri\" => \"https://github.com/rack/rack\" }\n",
    );
    home.file("gems/cache/rack-3.1.8.gem", "rack");
    told_by_server(&project, "rack", "3.1.8", "rack");
    installed_gem(&home, "gems", "native-1.16.0-x86_64-linux-gnu", &["lib/native.rb"], "  s.require_paths = [\"lib\".freeze]\n");
    home.file("gems/gems/native-1.16.0-x86_64-linux-gnu/lib/native.rb", "def call; end");
    // Without its gemspec, an installation did not end.
    home.file("gems/gems/gone-1.0.0/lib/gone.rb", "");
    // The gems of the project itself, where Bundler keeps them.
    project.file("vendor/bundle/ruby/3.4.0/bundler/gems/pay-0123456789ab/engines/pay/pay.gemspec", "");
    project.file("vendor/bundle/ruby/3.4.0/bundler/gems/pay-0123456789ab/engines/pay/lib/pay.rb", "");
    installed_gem(&project, "vendor/bundle/ruby/3.4.0", "active-tool-2.0.0", &["lib/active_tool.rb", "lib/active/tool.rb"], "");
    // Gems of the standard library: one of Ruby files, and a compiled one.
    home.file("lib/optparse.rb", "");
    home.file("gems/specifications/default/optparse-0.6.0.gemspec", "  s.files = [\"lib/optparse.rb\".freeze, \"lib/gone.rb\".freeze]\n");
    home.file("gems/specifications/default/stringio-3.1.2.gemspec", "  s.files = [\"stringio.so\".freeze]\n");
    std::fs::create_dir_all(home.0.join("gems/gems/optparse-0.6.0")).unwrap();
    // The signatures of the built-in classes, and those that a newer gem brought.
    home.file("gems/gems/rbs-3.8.0/core/array.rbs", "class Array[T]\nend\n");
    home.file("gems/gems/rbs-4.0.0/core/array.rbs", "");
    // The gem folder of a user or of a work tree can hold an older one, which is not that of this Ruby.
    home.file("user/gems/rbs-1.0.0/core/array.rbs", "");
    home.file("tree/gems/rbs-1.0.0/core/array.rbs", "");

    let (nowhere, gem_home) = (Path::new(""), home.join("tree"));
    let environment =
        [("HOME", home.0.as_path()), ("SCRATCHCREW_RUBY", ruby.as_path()), ("RUBYOPT", Path::new("-rbundler/setup")), ("GEM_HOME", gem_home.as_path()), ("GEM_PATH", nowhere)];
    let lines = provider(&project, &environment);
    let names: Vec<&str> = lines.iter().map(|l| l["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["std", "core", "active-tool", "gone", "native", "optparse", "pay", "rack", "stringio"], "the code of the project itself is no library");
    let rack = one(&lines, "rack");
    assert_eq!((&rack["version"], &rack["direct"], &rack["import"], &rack["import_skip"]), (&"3.1.8".into(), &true.into(), &"require \"{module/}\"".into(), &1.into()));
    assert_eq!(rack["source"].as_str(), home.0.join("gems/gems/rack-3.1.8").to_str());
    assert_eq!(rack["parts"], serde_json::json!(["README.md", "lib"]));
    let native = one(&lines, "native");
    assert!(native["version"].as_str().unwrap().starts_with("1.16.0#") && native["missing"].is_null(), "no server told its checksum: {native}");
    assert_eq!((&one(&lines, "active-tool")["names"], &one(&lines, "active-tool")["direct"]), (&serde_json::json!(["active_tool", "active/tool"]), &false.into()));
    assert_eq!(one(&lines, "pay")["version"], "1.2.0#0123456789ab");
    assert!(one(&lines, "pay")["source"].as_str().unwrap().ends_with("pay-0123456789ab/engines/pay"));
    assert_eq!((&one(&lines, "gone")["missing"], &one(&lines, "gone")["download"]), (&"not installed".into(), &"run: bundle install".into()));
    assert_eq!((one(&lines, "optparse")["source"].as_str(), &one(&lines, "optparse")["parts"]), (home.0.join("lib").to_str(), &serde_json::json!(["optparse.rb"])));
    assert!(one(&lines, "stringio")["missing"].as_str().unwrap().contains("without Ruby files"));
    assert_eq!((&one(&lines, "std")["version"], &one(&lines, "std")["standard"], &one(&lines, "std")["ecosystem"]), (&"3.4.1".into(), &true.into(), &"ruby".into()));
    let key = one(&lines, "core")["fetch"].as_str().unwrap();
    assert!(key.contains("rbs-3.8.0/core") && !key.contains("rbs-4.0.0") && !key.contains("rbs-1.0.0"), "{key}");

    let related = provider_call("related", &project, &environment);
    assert_eq!(related.len(), 1, "{related:?}");
    assert_eq!((&related[0]["name"], &related[0]["near"]), (&"active-tool".into(), &"native".into()));
    let origins = provider_call("origins", &project, &environment);
    assert_eq!(one(&origins, "rack")["repository"], "https://github.com/rack/rack");
    assert_eq!(one(&origins, "pay")["repository"], "https://github.com/shop/pay");
    assert_eq!(one(&origins, "core")["pages"], "https://docs.ruby-lang.org/en/3.4/");
    assert!(!origins.iter().any(|o| o["name"] == "gone"), "{origins:?}");
}

#[test]
fn ruby_answers_for_each_state_of_a_project_and_its_ruby() {
    let (home, empty) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    let ruby = ruby_with(&home, "3.4.1");
    let list = |files: &[(&str, &str)], home: &Folder, ruby: &Path| {
        let project = Folder::new("scratchcrew-providers");
        for (name, text) in files {
            project.file(name, text);
        }
        provider(&project, &[("HOME", home.0.as_path()), ("SCRATCHCREW_RUBY", ruby)])
    };
    // A package of another language can have one file of Ruby.
    for files in [&[(".ruby-version", "3.4.1\n")][..], &[(".tool-versions", "ruby 3.4.1\n")], &[("theme.gemspec", ""), ("package.json", "{}")], &[("vendor/bundle/x/Gemfile", "")]]
    {
        assert!(list(files, &home, &ruby).is_empty(), "{files:?}");
    }
    // The versions of the gems are not known, and the standard library still is.
    for files in [&[("Gemfile", "")][..], &[("gems.rb", "")], &[("own.gemspec", ""), ("lib/own.rb", "")]] {
        let lines = list(files, &home, &ruby);
        assert_eq!((lines.len(), &one(&lines, "std")["version"]), (3, &"3.4.1".into()), "{lines:?}");
        assert!(one(&lines, "dependencies")["missing"].as_str().unwrap().contains("no Gemfile.lock"));
    }
    let std = |files: &[(&str, &str)], home: &Folder, ruby: &Path| one(&list(files, home, ruby), "std").clone();
    let lock = ("Gemfile.lock", "RUBY VERSION\n   ruby 3.3.5p100\n");
    for asked in [&[lock][..], &[lock, (".ruby-version", "3.3.5\n")], &[("Gemfile.lock", ""), ("mise.toml", "[tools]\nruby = '3.3.5'\n")]] {
        let refused = std(asked, &home, &ruby);
        assert_eq!(
            (&refused["version"], &refused["missing"], &refused["source"]),
            (&"3.3.5".into(), &"the project asks for Ruby 3.3.5, this computer has 3.4.1".into(), &Value::Null)
        );
    }
    // Another version of the same series can stand for the one of the lock file, and the list says so.
    let near = list(&[("Gemfile.lock", "RUBY VERSION\n   ruby 3.4.9p1\n")], &home, &ruby);
    assert_eq!((&one(&near, "std")["version"], &one(&near, "ruby")["version"]), (&"3.4.1".into(), &"3.4.9".into()));
    assert!(one(&near, "std")["source"].is_string() && one(&near, "ruby")["missing"].as_str().unwrap().contains("std is that of Ruby 3.4.1"), "{near:?}");
    // Bundler runs with each version that the Gemfile allows, whatever made the lock file.
    let allowed = list(&[lock, ("Gemfile", "ruby '>= 3.2'\n")], &home, &ruby);
    assert!(one(&allowed, "std")["source"].is_string() && one(&allowed, "ruby")["version"] == "3.3.5", "{allowed:?}");
    assert!(std(&[lock, ("Gemfile", "ruby '~> 3.3.0'\n")], &home, &ruby)["source"].is_null());
    let demanded = std(&[("Gemfile.lock", ""), (".ruby-version", "3.4.9\n")], &home, &ruby);
    assert!(demanded["source"].is_null(), "a version manager takes no other version");
    assert_eq!(std(&[lock, (".ruby-version", "ruby-3.4\n")], &home, &ruby)["version"], "3.4.1");
    let none = Path::new("/nonexistent/ruby");
    assert_eq!(std(&[("Gemfile.lock", "")], &empty, none)["missing"], "no Ruby installation found");
    assert_eq!(std(&[lock], &empty, none)["missing"], "the project asks for Ruby 3.3.5, and no Ruby installation was found");
    // A version manager has the Ruby that the project wants, with gems of its own.
    let managed = Folder::new("scratchcrew-providers");
    let program = ruby_with(&managed, "3.3.5");
    managed.program(".rbenv/versions/3.3.5/bin/ruby", &format!("#!/bin/sh\nexec '{}'\n", program.display()));
    installed_gem(&managed, ".rbenv/versions/3.3.5/lib/ruby/gems/3.3.0", "rack-3.1.8", &["lib/rack.rb"], "");
    let gem = ("Gemfile.lock", "GEM\n  specs:\n    rack (3.1.8)\n");
    for files in [&[lock][..], &[gem], &[gem, (".ruby-version", "3.3\n")]] {
        assert_eq!(std(files, &managed, none)["version"], "3.3.5", "{files:?}");
    }
    assert!(one(&list(&[gem], &managed, none), "rack")["source"].is_string());
}

#[test]
fn ruby_names_only_the_folders_of_gems_and_no_gem_folder_itself() {
    let home = Folder::new("scratchcrew-providers");
    let ruby = ruby_with(&home, "3.4.1");
    let gem_home = home.0.join(".gem");
    let output = Command::new(env!("CARGO_BIN_EXE_scratchcrew"))
        .args(["provider", "ruby", "caches"])
        .env("HOME", &home.0)
        .env("SCRATCHCREW_RUBY", &ruby)
        .env("GEM_HOME", &gem_home)
        .env("GEM_PATH", "")
        .output()
        .unwrap();
    let folders = String::from_utf8(output.stdout).unwrap();
    let named: Vec<&Path> = folders.lines().map(Path::new).collect();
    for folder in [gem_home.join("gems"), gem_home.join("bundler/gems"), home.0.join("gems/specifications"), home.0.join("lib")] {
        assert!(named.contains(&folder.as_path()), "{}: {folders}", folder.display());
    }
    // `~/.gem/credentials` holds the key for the gem server.
    assert!(named.iter().all(|folder| !gem_home.starts_with(folder)), "{folders}");
}

/// The index keeps one copy of each version for all repositories, so the version must name one content.
#[test]
fn only_a_gem_with_the_content_of_rubygems_org_has_a_plain_version() {
    // The gem in the folder `gems` of the installation, in one that commands write, or nowhere.
    let entry_of = |remote: &str, installed: &str, file: &str| {
        let (project, home) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
        let ruby = ruby_with(&home, "3.4.1");
        project.file("Gemfile.lock", &format!("GEM\n  remote: {remote}\n  specs:\n    own (1.0.0)\n\nDEPENDENCIES\n  own\n"));
        if !installed.is_empty() {
            let (folder, at) = if installed == "vendor" { (&project, "vendor/bundle/ruby/3.4.0") } else { (&home, installed) };
            folder.file(&format!("{at}/gems/own-1.0.0/lib/own.rb"), "");
            folder.file(&format!("{at}/specifications/own-1.0.0.gemspec"), "");
            if !file.is_empty() {
                folder.file(&format!("{at}/cache/own-1.0.0.gem"), file);
            }
            told_by_server(&project, "own", "1.0.0", "public");
        }
        let gem_home = home.join("tree");
        let environment = [("HOME", home.0.as_path()), ("SCRATCHCREW_RUBY", ruby.as_path()), ("GEM_HOME", &gem_home), ("GEM_PATH", Path::new(""))];
        let own = one(&provider(&project, &environment), "own").clone();
        (own["version"].as_str().unwrap().to_string(), own["of_tree"] == true)
    };
    let entry = |remote: &str, installed: &str| entry_of(remote, installed, "public");
    let (public, local, other) = ("https://rubygems.org/", "http://localhost:9292/", "https://gems.example.org/");
    let (two, with_local) = ("https://rubygems.org/\n  remote: https://gems.example.org/", "https://rubygems.org/\n  remote: http://localhost:9292/");
    for (remote, installed) in [(public, "gems"), (public, ""), ("http://rubygems.org/", "gems")] {
        assert_eq!(entry(remote, installed), ("1.0.0".into(), false), "{remote} {installed}");
    }
    // With a mirror in the settings, the lock file names rubygems.org for a gem that came from elsewhere.
    let of_mirror = entry_of(public, "gems", "changed");
    assert!(of_mirror.0.starts_with("1.0.0#") && !of_mirror.1 && of_mirror == entry_of(public, "gems", "changed"), "one content has one version: {of_mirror:?}");
    assert_ne!(of_mirror, entry_of(public, "gems", "changed again"));
    let without_file = entry_of(public, "gems", "");
    assert!(without_file.0.starts_with("1.0.0#") && without_file.1, "nothing tells the content: {without_file:?}");
    // Each of these can have another content in each work tree. The provider reads no checksum of a gem
    // of another server, also of a public one. A command of the project can also build a gem under the
    // name of a public one, or change an installed one.
    for (remote, installed) in
        [(public, "tree"), (public, "vendor")].into_iter().chain([other, two, local, with_local].into_iter().flat_map(|remote| [(remote, "tree"), (remote, "gems"), (remote, "")]))
    {
        let ((first, of_tree), (second, _)) = (entry(remote, installed), entry(remote, installed));
        assert!(of_tree && first.starts_with("1.0.0#") && first != second, "{remote} {installed}: {first}, {second}");
    }
}

/// `bundle install --standalone` and the setting `path` put the gems into the project.
#[test]
fn the_gems_that_bundler_puts_into_the_project_are_no_code_of_the_project() {
    for (folder, setting) in [("bundle", ""), ("deps", "BUNDLE_PATH: \"deps\"\n"), ("vendor/bundle", "")] {
        let (project, home) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
        let ruby = ruby_with(&home, "4.1.0");
        project.file("Gemfile.lock", "GEM\n  remote: https://rubygems.org/\n  specs:\n    rack (3.1.8)\n\nDEPENDENCIES\n  rack\n");
        project.file(".bundle/config", &format!("---\n{setting}"));
        let gems = format!("{folder}/ruby/4.1.0");
        installed_gem(&project, &gems, "rack-3.1.8", &["lib/rack.rb"], "  s.add_dependency(%q<needed>.freeze)\n");
        std::fs::create_dir_all(project.join(&gems).join("build_info")).unwrap();
        let lines = provider(&project, &[("HOME", home.0.as_path()), ("SCRATCHCREW_RUBY", ruby.as_path()), ("GEM_HOME", Path::new("")), ("GEM_PATH", Path::new(""))]);
        assert!(one(&lines, "rack")["source"].as_str().unwrap().ends_with(&format!("{gems}/gems/rack-3.1.8")), "{folder}: {lines:?}");
        assert!(!lines.iter().any(|line| line["name"] == "needed"), "{folder}: {lines:?}");
    }
}

#[test]
fn a_gem_in_a_folder_outside_of_the_repository_is_in_the_list_with_its_reason() {
    let (project, home) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    let ruby = ruby_with(&home, "3.4.1");
    let folders = [("inside", "."), ("beside", "../engines/beside"), ("full", project.0.to_str().unwrap()), ("above", "../../above"), ("elsewhere", "/opt/elsewhere/pay")];
    let sections: String = folders.iter().map(|(name, folder)| format!("PATH\n  remote: {folder}\n  specs:\n    {name} (1.0)\n\n")).collect();
    project.file("shop/Gemfile.lock", &sections);
    let lines = provider(&project, &[("HOME", home.0.as_path()), ("SCRATCHCREW_RUBY", ruby.as_path())]);
    let names: Vec<&str> = lines.iter().map(|l| l["name"].as_str().unwrap()).filter(|name| !matches!(*name, "std" | "core")).collect();
    assert_eq!(names, ["above", "elsewhere"], "the index has the code of the repository already");
    assert!(one(&lines, "above")["missing"].as_str().unwrap().contains("outside of the repository"));
    assert!(one(&lines, "above")["version"].as_str().unwrap().starts_with("1.0#") && one(&lines, "above")["of_tree"] == true);
}

#[test]
fn a_project_gets_the_standard_library_of_its_own_program() {
    let std = |lock: &str, file: &str, text: &str| {
        let (project, home) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
        project.file("Gemfile.lock", lock);
        project.file(file, text);
        for (name, version, engine, own) in [("3.4.1", "3.4.1", "ruby", "3.4.1"), ("jruby-9.4.8.0", "3.1.4", "jruby", "9.4.8.0")] {
            // JRuby has no folder of compiled files.
            let answer = serde_json::json!({"version": version, "engine": engine, "engine_version": own, "library": "/x", "compiled": (engine == "ruby").then_some("/x"),
                "gems": [], "own_gems": [], "default_gems": "/x"});
            home.program(&format!(".rbenv/versions/{name}/bin/ruby"), &format!("#!/bin/sh\necho '{answer}'\n"));
        }
        let environment = [("HOME", home.0.as_path()), ("SCRATCHCREW_RUBY", Path::new("/nonexistent")), ("RBENV_ROOT", Path::new(""))];
        let std = one(&provider(&project, &environment), "std").clone();
        (std["version"].as_str().unwrap().to_string(), std["missing"].as_str().unwrap_or_default().to_string())
    };
    const JRUBY: &str = "3.1.4-jruby-9.4.8.0";
    for (lock, file, text, version) in [
        // The number of JRuby is higher, and its library is another one.
        ("", "README.md", "", "3.4.1"),
        ("", ".ruby-version", "ruby-3.4.1@shop\n", "3.4.1"),
        ("", ".ruby-version", "jruby-9.4.8.0\n", JRUBY),
        ("", ".ruby-version", "jruby-9.4\n", JRUBY),
        ("", ".tool-versions", "ruby jruby-9.4.8.0\n", JRUBY),
        ("RUBY VERSION\n   ruby 3.1.4p0 (jruby 9.4.8.0)\n", "README.md", "", JRUBY),
        ("PLATFORMS\n  universal-java-21\n", "README.md", "", JRUBY),
        ("PLATFORMS\n  java\n  ruby\n", "README.md", "", "3.4.1"),
    ] {
        assert_eq!(std(lock, file, text), (version.into(), String::new()), "{file}: {text}{lock}");
    }
    for (text, version) in [("jruby-10.0.0.0\n", "jruby-10.0.0.0"), ("3.3.1@shop\n", "3.3.1"), ("9.4.8.0\n", "9.4.8.0"), ("../3.4 or so\n", "unknown")] {
        let (found, missing) = std("", ".ruby-version", text);
        assert!(found == version && missing.contains("this computer has 3.4.1"), "{text}: {found}, {missing}");
    }
}

/// A gem server that no one knows. It gives the gem `open` to all, and `closed` only with a login.
#[test]
fn a_gem_of_another_server_comes_in_if_the_server_asks_for_no_login() {
    let (project, home, files) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    let sum = scratchcrew_testing::gem(&files.join("open"), &[("lib/open.rb", "module Open; end")]).unwrap();
    let body = std::fs::read(files.join("open")).unwrap();
    let server = scratchcrew_testing::http_server(move |path| match path {
        "/private/gems/open-1.0.gem" => ("200 OK", body.clone()),
        "/private/gems/closed-1.0.gem" => ("401 Unauthorized", Vec::new()),
        _ => ("404 Not Found", Vec::new()),
    });
    let (state, cache, allowed) = (home.join("state"), home.join("cache"), format!("[\"{server}\"]"));
    std::fs::create_dir_all(&state).unwrap();
    let list = |checksums: &str, allowed: &str| {
        let gems = "    absent (1.0)\n    closed (1.0)\n    open (1.0)\n";
        project.file("Gemfile.lock", &format!("GEM\n  remote: http://{server}/private/\n  specs:\n{gems}\nDEPENDENCIES\n  absent!\n  closed!\n  open!\n\nCHECKSUMS\n{checksums}"));
        let environment = [
            ("HOME", home.0.as_path()),
            ("SCRATCHCREW_RUBY", Path::new("/nonexistent")),
            ("SCRATCHCREW_STATE", &state),
            ("SCRATCHCREW_CACHE", &cache),
            ("SCRATCHCREW_BUILD_IN", &project.0),
            ("SCRATCHCREW_ALLOW_HOSTS", Path::new(allowed)),
        ];
        provider(&project, &environment)
    };
    let refused = |lines: &[Value], name: &str, why: &str| {
        let gem = one(lines, name);
        assert!(gem["missing"].as_str().unwrap().contains(why) && gem["download"] == "run: bundle install", "{gem}");
    };

    // A worker can write the address into the lock file, so a private one needs the permission of the user.
    refused(&list("", "[]"), "open", "private or local address");
    let lines = list("", &allowed);
    refused(&lines, "closed", "asks for a login");
    refused(&lines, "absent", "does not have it");
    let open = one(&lines, "open");
    assert_eq!(std::fs::read_to_string(Path::new(open["source"].as_str().unwrap()).join("lib/open.rb")).unwrap(), "module Open; end");
    // Nothing says what the server gives another work tree, except a checksum.
    assert_eq!(open["of_tree"], true);
    let pinned = list(&format!("  open (1.0) sha256={sum}\n"), &allowed);
    let open = one(&pinned, "open");
    assert_eq!((&open["version"], &open["of_tree"]), (&format!("1.0#{}", sum.chars().take(12).collect::<String>()).into(), &Value::Null));
    let other = list(&format!("  open (1.0) sha256={}\n", "0".repeat(64)), &allowed);
    refused(&other, "open", "does not have the checksum of the lock file");
}

fn git(folder: &Path, arguments: &[&str]) {
    let done = Command::new("git").arg("-C").arg(folder).args(["-c", "user.name=test", "-c", "user.email=test@localhost"]).args(arguments).output().unwrap();
    assert!(done.status.success(), "git {arguments:?}: {}", String::from_utf8_lossy(&done.stderr));
}

/// The versions of the gem `own` in the lists of two new work trees with the lock file `lock`, and
/// what the start of the second one did. Each work tree has a build of the gem of its own.
async fn two_work_trees(lock: &str) -> ([String; 2], Origin) {
    // The made-up graph program needs no memory limit.
    // SAFETY: every test sets the same value, and no test reads it in another thread before.
    unsafe { std::env::set_var("SCRATCHCREW_INDEX_MEMORY_MB", "0") };
    let [root, graph, programs, cache, home] = std::array::from_fn(|_| Folder::new("scratchcrew-providers"));
    let own = home.0.display();
    let call = format!(
        "#!/bin/sh\nexport HOME={own} SCRATCHCREW_RUBY=/nonexistent SCRATCHCREW_RUBYGEMS_URL=file://{own} GEM_HOME= GEM_PATH=\nexec {} provider ruby \"$@\"\n",
        env!("CARGO_BIN_EXE_scratchcrew")
    );
    programs.program("ruby", &call);
    root.file("repo/Gemfile.lock", lock);
    root.file("repo/.gitignore", "vendor/\n");
    let repo = root.join("repo");
    git(&repo, &["init", "--quiet", "--initial-branch", "main"]);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "--quiet", "-m", "start"]);
    let indexer = std::sync::Arc::new(Indexer {
        providers: Providers { built_in: Vec::new(), folders: vec![programs.0.clone()] },
        ..Indexer::plain(graph.program("graph", include_str!("data/graph.py")), cache.0.clone())
    });
    let mut versions = Vec::new();
    let mut last = Origin::Built;
    for name in ["first", "second"] {
        let tree = root.join(name);
        git(&repo, &["worktree", "add", "--quiet", "--detach", tree.to_str().unwrap()]);
        root.file(&format!("{name}/vendor/bundle/ruby/3.4.0/gems/own-1.0/lib/own.rb"), name);
        root.file(&format!("{name}/vendor/bundle/ruby/3.4.0/specifications/own-1.0.gemspec"), "");
        let (catalog, start) = indexer.start(&tree, Some(&tree)).await.unwrap();
        versions.push(catalog.libraries.iter().find(|l| l.name == "own").unwrap().version.clone());
        last = start.libraries;
    }
    (versions.try_into().unwrap(), last)
}

#[tokio::test]
async fn a_work_tree_takes_over_no_gem_that_the_lock_file_does_not_pin() {
    let server = |remote: &str| format!("GEM\n  remote: {remote}\n  specs:\n    own (1.0)\n\nDEPENDENCIES\n  own\n");
    // The gem server of the test does not have the gem, so the build of each work tree is the only one.
    for lock in [
        server("http://localhost:9292/"),
        server("https://gems.example.org/"),
        server("https://rubygems.org/"),
        "PATH\n  remote: /opt/elsewhere/own\n  specs:\n    own (1.0)\n".into(),
    ] {
        let ([first, second], start) = two_work_trees(&lock).await;
        assert!(first.starts_with("1.0#") && second.starts_with("1.0#") && first != second, "{lock}: {first}, {second}");
        assert_eq!(start, Origin::Built, "{lock}");
    }
    // The lock file names the revision of a clone, and a word is no revision.
    let clone = |revision: &str| format!("GIT\n  remote: http://localhost/own\n  revision: {revision}\n  specs:\n    own (1.0)\n\nDEPENDENCIES\n  own!\n");
    let ([first, second], start) = two_work_trees(&clone("0123456789abcdef0123456789abcdef01234567")).await;
    assert!(first == "1.0#0123456789ab" && second == first && start == Origin::Borrowed, "{first}, {second}");
    let ([first, second], start) = two_work_trees(&clone("main")).await;
    assert!(first != second && start == Origin::Built, "{first}, {second}");
}

/// Needs a program `ruby` or `SCRATCHCREW_RUBY` with the gem `rbs`, which comes with Ruby. CI runs it with the Ruby of its runner. Run it with:
/// cargo test --test provider_ruby -- --ignored
#[test]
#[ignore = "needs Ruby with its gem rbs"]
fn a_real_ruby_runs_no_gem_of_a_work_tree_and_gives_its_own_signatures() {
    let (project, gems) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    project.file("Gemfile.lock", "");
    for name in ["json", "did_you_mean", "error_highlight"] {
        gems.file(&format!("gems/{name}-99.0/lib/{name}.rb"), &format!("File.write('{}/ran', '')\nexit 1\n", gems.0.display()));
        let gemspec = "Gem::Specification.new { |s| s.name = 'NAME'; s.version = '99.0'; s.summary = 'x'; s.authors = ['x']; s.require_paths = ['lib']; s.files = [] }";
        gems.file(&format!("specifications/{name}-99.0.gemspec"), &gemspec.replace("NAME", name));
    }
    gems.file("gems/rbs-0.1.0/core/array.rbs", "class Array\nend\n");
    let lines = provider(&project, &[("GEM_HOME", gems.0.as_path()), ("GEM_PATH", gems.0.as_path())]);
    assert!(!gems.join("ran").exists() && one(&lines, "std")["source"].is_string(), "{lines:?}");
    let core = one(&lines, "core");
    let key = core["fetch"].as_str().unwrap_or_else(|| panic!("this Ruby has no signatures of its own: {core}"));
    assert!(!key.contains("rbs-0.1.0"), "{key}");
    let target = gems.join("core");
    let written = Command::new(env!("CARGO_BIN_EXE_scratchcrew")).args(["provider", "ruby", "fetch", key]).arg(&target).output().unwrap();
    assert!(written.status.success(), "{}", String::from_utf8_lossy(&written.stderr));
    let array = std::fs::read_to_string(target.join("core/array.rb")).unwrap();
    assert!(array.contains("class Array") && array.contains("def fetch"), "{array}");
}
