//! A caller can ask each provider for a version with the mark of its content, as the list of libraries
//! shows it. It then gets this content or an error, and never another content.

use std::path::PathBuf;
use std::process::Command;

use scratchcrew_testing::Folder;
use serde_json::{Value, json};

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

/// The addresses of the registries. A test asks none on the web.
const REGISTRIES: [&str; 8] = [
    "SCRATCHCREW_NPM_REGISTRY",
    "SCRATCHCREW_PYPI_URL",
    "SCRATCHCREW_CRATES_INDEX",
    "SCRATCHCREW_NUGET_URL",
    "SCRATCHCREW_MAVEN_REPOSITORIES",
    "SCRATCHCREW_PACKAGIST_URL",
    "SCRATCHCREW_LUAROCKS_URL",
    "SCRATCHCREW_RUBYGEMS_URL",
];

/// A project with one library of a version that has a mark.
struct Bed {
    tree: Folder,
    home: Folder,
    environment: Vec<(&'static str, PathBuf)>,
    name: &'static str,
    /// The form in which the package system of this provider writes a name with a version.
    with_version: fn(&str) -> String,
}

impl Bed {
    fn new(name: &'static str, with_version: fn(&str) -> String) -> Bed {
        let (tree, home) = (Folder::new("scratchcrew-marks"), Folder::new("scratchcrew-marks"));
        let mut environment = vec![("HOME", home.0.clone()), ("SCRATCHCREW_STATE", home.join("state")), ("SCRATCHCREW_CACHE", home.join("cache"))];
        for (_, folder) in &environment {
            std::fs::create_dir_all(folder).unwrap();
        }
        environment.extend(REGISTRIES.map(|variable| (variable, "file:///no/such/registry".into())));
        Bed { tree, home, environment, name, with_version }
    }

    fn with(mut self, variable: &'static str, value: impl Into<PathBuf>) -> Bed {
        self.environment.push((variable, value.into()));
        self
    }

    fn call(&self, provider: &str, call: &[&str]) -> Result<Vec<Value>, String> {
        let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
        command.args(["provider", provider, call[0]]).arg(&self.tree.0).args(&call[1..]).env_remove("SCRATCHCREW_BUILD_IN").envs(self.environment.iter().cloned());
        let output = command.output().unwrap();
        match output.status.success() {
            true => Ok(String::from_utf8(output.stdout).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect()),
            false => Err(String::from_utf8(output.stderr).unwrap()),
        }
    }
}

fn node() -> Bed {
    let bed = Bed::new("lib", |version| format!("lib@{version}"));
    let packages = json!({"packages": {"node_modules/lib": {"version": "1.0.0", "resolved": "file:dist/lib.tgz", "integrity": "sha512-Zm9v"}}}).to_string();
    bed.tree.file("package.json", r#"{"dependencies": {"lib": "file:dist/lib.tgz"}}"#);
    bed.tree.file("package-lock.json", &packages);
    bed.tree.file("node_modules/.package-lock.json", &packages);
    bed.tree.file("node_modules/lib/package.json", r#"{"name": "lib", "version": "1.0.0"}"#);
    bed
}

fn python() -> Bed {
    let bed = Bed::new("lib", |version| format!("lib=={version}"));
    bed.tree.file("requirements.txt", "lib\n");
    bed.tree.file(".venv/pyvenv.cfg", "version = 3.12.1\n");
    let site = ".venv/lib/python3.12/site-packages";
    bed.tree.file(&format!("{site}/lib.py"), "");
    let direct = json!({"url": "file:///w/lib", "dir_info": {}}).to_string();
    for (file, text) in [("RECORD", "lib.py,,\n"), ("METADATA", "Name: lib\nVersion: 1.0.0\n"), ("direct_url.json", &direct)] {
        bed.tree.file(&format!("{site}/lib-1.0.0.dist-info/{file}"), text);
    }
    bed
}

fn rust() -> Bed {
    let bed = Bed::new("lib", |version| format!("lib@{version}"));
    bed.tree.file("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\nlib = \"1\"\n");
    bed.tree.file("Cargo.lock", &format!("[[package]]\nname = \"lib\"\nversion = \"1.0.0\"\nsource = \"git+https://z.example/lib?branch=main#{COMMIT}\"\n"));
    bed.home.file("cargo/git/checkouts/lib-1/0123456/Cargo.toml", "[package]\nname = \"lib\"\n");
    let cargo = bed.home.join("cargo");
    bed.with("CARGO_HOME", cargo)
}

fn dotnet() -> Bed {
    let bed = Bed::new("Lib", |version| format!("Lib/{version}"));
    bed.tree.file(
        "App.csproj",
        "<Project><PropertyGroup><TargetFramework>net8.0</TargetFramework></PropertyGroup><ItemGroup><PackageReference Include=\"Lib\" Version=\"1.0.0\" /></ItemGroup></Project>",
    );
    let packages = bed.home.join("nuget");
    let assets = json!({
        "packageFolders": {packages.to_str().unwrap(): {}},
        "targets": {"net8.0": {"Lib/1.0.0": {"type": "package", "compile": {"lib/net8.0/Lib.dll": {}}}}},
        "libraries": {"Lib/1.0.0": {"path": "lib/1.0.0"}},
        "projectFileDependencyGroups": {"net8.0": ["Lib >= 1.0.0"]}
    });
    bed.tree.file("obj/project.assets.json", &assets.to_string());
    bed.home.file("nuget/lib/1.0.0/lib/net8.0/Lib.dll", "");
    bed.home.file("nuget/lib/1.0.0/.nupkg.metadata", &json!({"version": 2, "contentHash": "x", "source": "/work/feed"}).to_string());
    let ilspy = bed.home.program("ilspycmd", "#!/bin/sh\nexit 0\n");
    bed.with("NUGET_PACKAGES", packages).with("SCRATCHCREW_ILSPY", ilspy)
}

fn jvm() -> Bed {
    let bed = Bed::new("io.demo.lib", |version| format!("io.demo:lib:{version}"));
    bed.tree.file("settings.gradle", "");
    let sources = bed.home.file("feed/io/demo/lib/1.0.0/lib-1.0.0-sources.jar", "sources");
    let library = json!({"group": "io.demo", "artifact": "lib", "version": "1.0.0", "direct": true, "sources": sources});
    bed.home.file("state/resolved.json", &json!({"libraries": [library]}).to_string());
    let home = bed.home.0.clone();
    bed.with("JAVA_HOME", home.clone()).with("SDKMAN_DIR", home)
}

fn php() -> Bed {
    let bed = Bed::new("fork/lib", |version| format!("fork/lib@{version}"));
    let dist = json!({"type": "zip", "url": "https://git.example.org/lib.zip", "reference": COMMIT});
    let package = json!({"name": "fork/lib", "version": "v1.0.0", "dist": dist, "install-path": "../fork/lib"});
    bed.tree.file("composer.json", r#"{"name": "a/shop", "require": {"fork/lib": "1.0.0"}}"#);
    bed.tree.file("composer.lock", &json!({"packages": [package], "packages-dev": []}).to_string());
    bed.tree.file("vendor/composer/installed.json", &json!({"packages": [package]}).to_string());
    bed.tree.file("vendor/fork/lib/Lib.php", "<?php");
    bed
}

fn lua() -> Bed {
    let bed = Bed::new("tool", |version| format!("tool@{version}"));
    bed.tree.file("shop-dev-1.rockspec", "package = 'Shop'\nversion = 'dev-1'\ndependencies = { 'lua >= 5.1', 'tool' }\n");
    bed.tree.file("lua_modules/lib/luarocks/rocks-5.4/tool/1.0.0-1/rock_manifest", "rock_manifest = {\n  lua = { [\"tool.lua\"] = \"0\" }\n}");
    bed.tree.file("lua_modules/share/lua/5.4/tool.lua", "return {}");
    bed
}

fn ruby() -> Bed {
    let bed = Bed::new("pay", |version| format!("pay@{version}"));
    bed.tree.file("Gemfile.lock", "GEM\n  remote: https://gems.example.org/\n  specs:\n    pay (1.0.0)\n\nDEPENDENCIES\n  pay!\n");
    bed.home.file("gems/gems/pay-1.0.0/lib/pay.rb", "");
    bed.home.file("gems/specifications/pay-1.0.0.gemspec", "");
    let gems = bed.home.join("gems");
    bed.with("GEM_HOME", gems).with("GEM_PATH", "").with("SCRATCHCREW_RUBY", "/nonexistent/ruby")
}

fn go() -> Bed {
    let bed = Bed::new("a.org/lib", |version| format!("a.org/lib@{version}"));
    bed.tree.file("go.mod", "module a.org/shop\ngo 1.23\nrequire a.org/lib v1.0.0\nreplace a.org/lib => b.org/fork v2.0.0\n");
    bed.home.file("modules/b.org/fork@v2.0.0/lib.go", "package lib\n");
    let modules = bed.home.join("modules");
    bed.with("GOMODCACHE", modules).with("GOPROXY", "file:///no/such/proxy").with("SCRATCHCREW_GO", "/nonexistent/go")
}

/// The providers whose libraries can have a mark, and that get one library by its name.
fn beds() -> Vec<(&'static str, Bed)> {
    vec![("node", node()), ("python", python()), ("rust", rust()), ("dotnet", dotnet()), ("jvm", jvm()), ("php", php()), ("lua", lua()), ("ruby", ruby()), ("go", go())]
}

#[test]
fn a_version_with_a_mark_gives_its_content_or_an_error() {
    for (provider, bed) in beds() {
        let list = bed.call(provider, &["list"]).unwrap();
        let library = list.iter().find(|library| library["name"] == bed.name).unwrap_or_else(|| panic!("{provider}: {list:?}"));
        let version = library["version"].as_str().unwrap();
        let (release, mark) = version.split_once('#').unwrap_or_else(|| panic!("{provider}: {version} has no mark"));
        let other = format!("{release}#{}", if mark == "bbbbbbbbbbbb" { "cccccccccccc" } else { "bbbbbbbbbbbb" });
        for (asked, is_there) in [(release, true), (version, true), (&*other, false), (&format!("{release}#"), false)] {
            let (own_form, with_at) = ((bed.with_version)(asked), format!("{}@{asked}", bed.name));
            for call in ["resolve", "origin"] {
                for arguments in [vec![call, &own_form], vec![call, &with_at], vec![call, bed.name, asked]] {
                    let answer = bed.call(provider, &arguments);
                    if !is_there {
                        let error = answer.expect_err(&format!("{provider} {arguments:?}"));
                        assert!(error.contains(asked), "{provider} {arguments:?}: the error names what the caller asked for: {error}");
                        continue;
                    }
                    let found = answer.unwrap_or_else(|e| panic!("{provider} {arguments:?}: {e}"));
                    if call == "resolve" {
                        assert_eq!((found[0]["version"].as_str(), &found[0]["source"]), (Some(version), &library["source"]), "{provider} {arguments:?}");
                    }
                }
            }
        }
    }
}

/// A new provider needs a project above, unless it gives no library by its name.
#[test]
fn each_provider_has_a_project_with_a_mark() {
    let mut known: Vec<&str> = beds().iter().map(|(provider, _)| *provider).chain(["c"]).collect();
    let mut all: Vec<&str> = scratchcrew_providers::names().collect();
    known.sort_unstable();
    all.sort_unstable();
    assert_eq!(known, all);
    let bed = Bed::new("lib", |version| format!("lib@{version}"));
    bed.tree.file("CMakeLists.txt", "project(shop C)\n");
    bed.tree.file("main.c", "int main(void) { return 0; }\n");
    let error = bed.call("c", &["resolve", "lib@1.0#aaaaaaaaaaaa"]).unwrap_err();
    assert!(error.contains("no package registry"), "{error}");
}
