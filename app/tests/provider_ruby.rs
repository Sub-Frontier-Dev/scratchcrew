//! The provider `ruby` with projects, gem folders and a made-up Ruby in folders, so that these tests
//! need no Ruby and no network.

use std::path::Path;
use std::process::Command;

use scratchcrew_testing::Folder;
use serde_json::Value;

/// What a call prints for a project, with the state and the cache in its folder.
fn provider_call(call: &str, project: &Folder, environment: &[(&str, &Path)]) -> Vec<Value> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
    command.args(["provider", "ruby", call]).arg(&project.0).env("SCRATCHCREW_STATE", project.0.join(".state")).env("SCRATCHCREW_CACHE", project.0.join(".cache"));
    let output = command.env_remove("SCRATCHCREW_BUILD_IN").envs(environment.iter().copied()).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect()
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
    let answer = serde_json::json!({"version": version, "engine": "ruby", "library": at("lib"), "compiled": at("lib/x86_64-linux"), "gems": [at("gems")], "default_gems": at("gems/specifications/default")});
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
    installed_gem(&home, "gems", "native-1.16.0-x86_64-linux-gnu", &["lib/native.rb"], "  s.require_paths = [\"lib\".freeze]\n");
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

    let nowhere = Path::new("");
    let environment = [("HOME", home.0.as_path()), ("SCRATCHCREW_RUBY", ruby.as_path()), ("RUBYOPT", Path::new("-rbundler/setup")), ("GEM_HOME", nowhere), ("GEM_PATH", nowhere)];
    let lines = provider(&project, &environment);
    let names: Vec<&str> = lines.iter().map(|l| l["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["std", "core", "active-tool", "gone", "native", "optparse", "pay", "rack", "stringio"], "the code of the project itself is no library");
    let rack = one(&lines, "rack");
    assert_eq!((&rack["version"], &rack["direct"], &rack["import"], &rack["import_skip"]), (&"3.1.8".into(), &true.into(), &"require \"{module/}\"".into(), &1.into()));
    assert_eq!(rack["source"].as_str(), home.0.join("gems/gems/rack-3.1.8").to_str());
    assert_eq!(rack["parts"], serde_json::json!(["README.md", "lib"]));
    assert_eq!((&one(&lines, "native")["version"], &one(&lines, "native")["missing"]), (&"1.16.0".into(), &Value::Null));
    assert_eq!((&one(&lines, "active-tool")["names"], &one(&lines, "active-tool")["direct"]), (&serde_json::json!(["active_tool", "active/tool"]), &false.into()));
    assert_eq!(one(&lines, "pay")["version"], "1.2.0-git-0123456");
    assert!(one(&lines, "pay")["source"].as_str().unwrap().ends_with("pay-0123456789ab/engines/pay"));
    assert_eq!((&one(&lines, "gone")["missing"], &one(&lines, "gone")["download"]), (&"not installed".into(), &"run: bundle install".into()));
    assert_eq!((one(&lines, "optparse")["source"].as_str(), &one(&lines, "optparse")["parts"]), (home.0.join("lib").to_str(), &serde_json::json!(["optparse.rb"])));
    assert!(one(&lines, "stringio")["missing"].as_str().unwrap().contains("without Ruby files"));
    assert_eq!((&one(&lines, "std")["version"], &one(&lines, "std")["standard"], &one(&lines, "std")["ecosystem"]), (&"3.4.1".into(), &true.into(), &"ruby".into()));
    let key = one(&lines, "core")["fetch"].as_str().unwrap();
    assert!(key.contains("rbs-3.8.0/core") && !key.contains("rbs-4.0.0"), "{key}");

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
        assert_eq!((lines.len(), &one(&lines, "std")["version"]), (2, &"3.4.1".into()), "{lines:?}");
        assert!(one(&lines, "dependencies")["missing"].as_str().unwrap().contains("no Gemfile.lock"));
    }
    let std = |files: &[(&str, &str)], home: &Folder, ruby: &Path| one(&list(files, home, ruby), "std").clone();
    let lock = ("Gemfile.lock", "RUBY VERSION\n   ruby 3.3.5p100\n");
    // The lock file only says which Ruby made it. The file of a version manager is a demand.
    assert_eq!(std(&[lock], &home, &ruby)["version"], "3.4.1");
    let refused = std(&[lock, (".ruby-version", "3.3.5\n")], &home, &ruby);
    assert_eq!((&refused["version"], &refused["missing"], &refused["source"]), (&"3.3.5".into(), &"the project asks for Ruby 3.3.5, this computer has 3.4.1".into(), &Value::Null));
    assert_eq!(std(&[lock, (".ruby-version", "ruby-3.4\n")], &home, &ruby)["version"], "3.4.1");
    let none = Path::new("/nonexistent/ruby");
    assert_eq!(std(&[lock], &empty, none)["missing"], "no Ruby installation found");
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
fn a_gem_of_another_source_than_rubygems_org_names_its_content() {
    let version = |remote: &str, code: Option<&str>| {
        let (project, home) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
        let ruby = ruby_with(&home, "3.4.1");
        project.file("Gemfile.lock", &format!("GEM\n  remote: {remote}\n  specs:\n    own (1.0.0)\n\nDEPENDENCIES\n  own\n"));
        if let Some(code) = code {
            installed_gem(&home, "gems", "own-1.0.0", &[], "");
            home.file("gems/gems/own-1.0.0/lib/own.rb", code);
        }
        let nowhere = Path::new("");
        let environment = [("HOME", home.0.as_path()), ("SCRATCHCREW_RUBY", ruby.as_path()), ("GEM_HOME", nowhere), ("GEM_PATH", nowhere)];
        one(&provider(&project, &environment), "own")["version"].as_str().unwrap().to_string()
    };
    for public in ["https://rubygems.org/", "http://rubygems.org/"] {
        assert_eq!([version(public, Some("first")), version(public, None)], ["1.0.0", "1.0.0"], "{public}");
    }
    for remote in ["http://localhost:9292/", "https://gems.example.org/", "https://rubygems.org/\n  remote: https://gems.example.org/"] {
        let first = version(remote, Some("first"));
        assert!(first.starts_with("1.0.0-private-") && first != version(remote, Some("second")), "{remote}: {first}");
        assert_eq!(first, version(remote, Some("first")), "one content has one copy");
        assert_eq!(version(remote, None), "1.0.0-private");
    }
}
