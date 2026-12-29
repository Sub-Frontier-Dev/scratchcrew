//! Small projects for each provider, with the files that the tools of its language write. Each has a library
//! with a mark, and the other kinds that this provider tells apart: a release, one that is not there, and one that
//! only another library needs. If only the settings of the user can name the registry, `release` has a proof that
//! it is public, and `deep` has none. If the provider says which library has no code of its own, `bundle` is one.

use std::path::PathBuf;
use std::process::Command;

use scratchcrew_testing::Folder;
use serde_json::{Value, json};

const CRATES: &str = "registry+https://github.com/rust-lang/crates.io-index";
const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
const SUM: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// The addresses of the registries. A test asks none on the web.
pub(crate) const REGISTRIES: [&str; 8] = [
    "SCRATCHCREW_NPM_REGISTRY",
    "SCRATCHCREW_PYPI_URL",
    "SCRATCHCREW_CRATES_INDEX",
    "SCRATCHCREW_NUGET_URL",
    "SCRATCHCREW_MAVEN_REPOSITORIES",
    "SCRATCHCREW_PACKAGIST_URL",
    "SCRATCHCREW_LUAROCKS_URL",
    "SCRATCHCREW_RUBYGEMS_URL",
];

pub(crate) struct Bed {
    pub(crate) tree: Folder,
    pub(crate) home: Folder,
    environment: Vec<(&'static str, PathBuf)>,
    /// The library with a mark.
    pub(crate) name: &'static str,
    /// The form in which the package system of this provider writes a name with a version.
    pub(crate) with_version: fn(&str) -> String,
}

impl Bed {
    pub(crate) fn new(name: &'static str, with_version: fn(&str) -> String) -> Bed {
        let (tree, home) = (Folder::new("scratchcrew-marks"), Folder::new("scratchcrew-marks"));
        let mut environment = vec![("HOME", home.0.clone()), ("SCRATCHCREW_STATE", home.join("state")), ("SCRATCHCREW_CACHE", home.join("cache"))];
        for (_, folder) in &environment {
            std::fs::create_dir_all(folder).unwrap();
        }
        environment.extend(REGISTRIES.map(|variable| (variable, "file:///no/such/registry".into())));
        Bed { tree, home, environment, name, with_version }
    }

    pub(crate) fn with(mut self, variable: &'static str, value: impl Into<PathBuf>) -> Bed {
        self.environment.push((variable, value.into()));
        self
    }

    pub(crate) fn scratchcrew(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
        command.env_clear().env("PATH", "/nonexistent").envs(self.environment.iter().cloned());
        command
    }

    /// What the index says about a library that somebody names in the project.
    pub(crate) fn ask_index(&self, name: &str) -> String {
        let mut command = self.scratchcrew();
        command.env("SCRATCHCREW_GRAPH_BIN", self.home.program("graph", include_str!("../data/graph.py")));
        command.env("SCRATCHCREW_INDEX_MEMORY_MB", "0");
        // Git, and Python for the graph program of the tests. No other tool of this computer counts.
        let tools = self.home.join("tools");
        if !tools.exists() {
            std::fs::create_dir(&tools).unwrap();
            let path = std::env::var_os("PATH").unwrap();
            for name in ["git", "python3"] {
                let program = std::env::split_paths(&path).map(|folder| folder.join(name)).find(|path| path.is_file()).unwrap();
                std::os::unix::fs::symlink(program, tools.join(name)).unwrap();
            }
            scratchcrew_testing::git(&self.tree.0, &["init", "-q"]).unwrap();
        }
        command.env("PATH", &tools).env("SCRATCHCREW_INDEX_RELATED", "0").env("SCRATCHCREW_INDEX_DOCS", "0");
        let output = command.args(["index", "--library", name]).current_dir(&self.tree.0).output().unwrap();
        String::from_utf8([output.stdout, output.stderr].concat()).unwrap()
    }

    pub(crate) fn call(&self, provider: &str, call: &[&str]) -> Result<Vec<Value>, String> {
        let output = self.scratchcrew().args(["provider", provider, call[0]]).arg(&self.tree.0).args(&call[1..]).output().unwrap();
        match output.status.success() {
            true => Ok(String::from_utf8(output.stdout).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect()),
            false => Err(String::from_utf8(output.stderr).unwrap()),
        }
    }
}

fn node() -> Bed {
    let bed = Bed::new("lib", |version| format!("lib@{version}"));
    let packages = json!({"packages": {"node_modules/lib": {"version": "1.0.0", "resolved": "file:dist/lib.tgz", "integrity": "sha512-Zm9v"},
        "node_modules/release": {"version": "2.0.0", "resolved": "https://registry.npmjs.org/release/-/release-2.0.0.tgz", "dependencies": {"deep": "3"}},
        "node_modules/alias": {"name": "release", "version": "2.0.0", "resolved": "https://registry.npmjs.org/release/-/release-2.0.0.tgz"},
        "node_modules/deep": {"version": "3.0.0", "resolved": "https://registry.npmjs.org/deep/-/deep-3.0.0.tgz"}}})
    .to_string();
    bed.tree.file("package.json", r#"{"dependencies": {"lib": "file:dist/lib.tgz", "release": "2", "absent": "1", "alias": "npm:release@2"}}"#);
    bed.tree.file("package-lock.json", &packages);
    bed.tree.file("node_modules/.package-lock.json", &packages);
    bed.tree.file("node_modules/lib/package.json", r#"{"name": "lib", "version": "1.0.0"}"#);
    bed.tree.file("node_modules/release/package.json", r#"{"name": "release", "version": "2.0.0", "dependencies": {"deep": "3"}}"#);
    // It gives out the names of the package that it uses.
    bed.tree.file("node_modules/release/index.js", "module.exports = require('deep');\n");
    bed.tree.file("node_modules/deep/package.json", r#"{"name": "deep", "version": "3.0.0"}"#);
    bed
}

/// pnpm names no registry in its files, but it keeps what each registry said.
fn node_with_pnpm() -> Bed {
    let bed = Bed::new("lib", |version| format!("lib@{version}"));
    let lock = "lockfileVersion: '9.0'\n\npackages:\n\n  lib@file:lib.tgz:\n    resolution: {integrity: sha512-bGli, tarball: file:lib.tgz}\n    version: 1.0.0\n\n  release@2.0.0:\n    resolution: {integrity: sha512-cmVs}\n\n  deep@3.0.0:\n    resolution: {integrity: sha512-ZGVl}\n";
    bed.tree.file("package.json", r#"{"dependencies": {"lib": "file:lib.tgz", "release": "2", "deep": "3"}}"#);
    bed.tree.file("pnpm-lock.yaml", lock);
    bed.tree.file("node_modules/.pnpm/lock.yaml", lock);
    bed.tree.file("node_modules/.modules.yaml", "layoutVersion: 5\n");
    for (name, version) in [("lib", "1.0.0"), ("release", "2.0.0"), ("deep", "3.0.0")] {
        bed.tree.file(&format!("node_modules/{name}/package.json"), &json!({"name": name, "version": version}).to_string());
    }
    let said = json!({"name": "release", "versions": {"2.0.0": {"dist": {"integrity": "sha512-cmVs"}}}});
    bed.home.file(".cache/pnpm/v12/metadata/https%3A+registry.npmjs.org/release.jsonl", &said.to_string());
    bed
}

fn python() -> Bed {
    let bed = Bed::new("lib", |version| format!("lib=={version}"));
    bed.tree.file("requirements.txt", "lib\nrelease\nabsent\nbundle\n");
    bed.tree.file(".venv/pyvenv.cfg", "version = 3.12.1\n");
    let site = ".venv/lib/python3.12/site-packages";
    bed.tree.file(&format!("{site}/lib.py"), "");
    let direct = json!({"url": "file:///w/lib", "dir_info": {}}).to_string();
    for (file, text) in [("RECORD", "lib.py,,\n"), ("METADATA", "Name: lib\nVersion: 1.0.0\n"), ("direct_url.json", &direct)] {
        bed.tree.file(&format!("{site}/lib-1.0.0.dist-info/{file}"), text);
    }
    let record = |name: &str| format!("{name}.py,sha256=47DEQpj8HBSa-_TImW-5JCeuQeRkm5NMpJWZG3hSuFU,0\n");
    for (name, requires) in [("release", "Requires-Dist: deep\n"), ("deep", "")] {
        bed.tree.file(&format!("{site}/{name}.py"), "");
        bed.tree.file(&format!("{site}/{name}-2.0.0.dist-info/RECORD"), &record(name));
        bed.tree.file(&format!("{site}/{name}-2.0.0.dist-info/METADATA"), &format!("Name: {name}\nVersion: 2.0.0\n{requires}"));
    }
    bed.home.file(".cache/uv/wheels-v5/pypi/release/2.0.0-py3-none-any/release-2.0.0.dist-info/RECORD", &record("release"));
    bed.tree.file(&format!("{site}/bundle-4.0.0.dist-info/RECORD"), "bundle-4.0.0.dist-info/METADATA,,\n");
    bed.tree.file(&format!("{site}/bundle-4.0.0.dist-info/METADATA"), "Name: bundle\nVersion: 4.0.0\nRequires-Dist: deep\n");
    bed
}

fn rust() -> Bed {
    let bed = Bed::new("lib", |version| format!("lib@{version}"));
    bed.tree.file("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\nlib = \"1\"\nrelease = \"2\"\n");
    bed.tree.file("Cargo.lock", &format!(
        "[[package]]\nname = \"lib\"\nversion = \"1.0.0\"\nsource = \"git+https://z.example/lib?branch=main#{COMMIT}\"\n\n[[package]]\nname = \"release\"\nversion = \"2.0.0\"\nsource = \"{CRATES}\"\nchecksum = \"{SUM}\"\ndependencies = [\"deep\"]\n\n[[package]]\nname = \"deep\"\nversion = \"3.0.0\"\nsource = \"{CRATES}\"\nchecksum = \"{SUM}\"\n"
    ));
    bed.home.file("cargo/registry/index/index.crates.io-1/.cache/re/le/release", SUM);
    bed.home.file("cargo/registry/src/index.crates.io-1/release-2.0.0/Cargo.toml", "[package]\nname = \"release\"\n[dependencies]\ndeep = \"3\"\n");
    // It gives out the names of the crate that it uses.
    bed.home.file("cargo/registry/src/index.crates.io-1/release-2.0.0/src/lib.rs", "pub use deep::*;\n");
    bed.home.file("cargo/git/checkouts/lib-1/0123456/Cargo.toml", "[package]\nname = \"lib\"\n");
    let cargo = bed.home.join("cargo");
    bed.with("CARGO_HOME", cargo)
}

fn dotnet() -> Bed {
    let bed = Bed::new("Lib", |version| format!("Lib/{version}"));
    bed.tree.file(
        "App.csproj",
        "<Project><PropertyGroup><TargetFramework>net8.0</TargetFramework></PropertyGroup><ItemGroup><PackageReference Include=\"Lib\" Version=\"1.0.0\" /><PackageReference Include=\"Release\" Version=\"2.0.0\" /><PackageReference Include=\"Bundle\" Version=\"4.0.0\" /></ItemGroup></Project>",
    );
    let packages = bed.home.join("nuget");
    let assets = json!({
        "packageFolders": {packages.to_str().unwrap(): {}},
        "targets": {"net8.0": {
            "Lib/1.0.0": {"type": "package", "compile": {"lib/net8.0/Lib.dll": {}}},
            "Release/2.0.0": {"type": "package", "dependencies": {"Deep": "3.0.0"}, "compile": {"lib/net8.0/Release.dll": {}}},
            "Deep/3.0.0": {"type": "package", "compile": {"lib/net8.0/Deep.dll": {}}},
            "Bundle/4.0.0": {"type": "package", "dependencies": {"Deep": "3.0.0"}}
        }},
        "libraries": {"Lib/1.0.0": {"path": "lib/1.0.0"}, "Release/2.0.0": {"path": "release/2.0.0"}, "Deep/3.0.0": {"path": "deep/3.0.0"}, "Bundle/4.0.0": {"path": "bundle/4.0.0"}},
        "projectFileDependencyGroups": {"net8.0": ["Lib >= 1.0.0", "Release >= 2.0.0", "Bundle >= 4.0.0"]}
    });
    bed.tree.file("obj/project.assets.json", &assets.to_string());
    bed.home.file("nuget/lib/1.0.0/lib/net8.0/Lib.dll", "");
    bed.home.file("nuget/lib/1.0.0/.nupkg.metadata", &json!({"version": 2, "contentHash": "x", "source": "/work/feed"}).to_string());
    for (path, name) in [("release/2.0.0", "Release"), ("deep/3.0.0", "Deep")] {
        bed.home.file(&format!("nuget/{path}/lib/net8.0/{name}.dll"), "");
        bed.home.file(&format!("nuget/{path}/.nupkg.metadata"), &json!({"version": 2, "contentHash": "x", "source": "https://api.nuget.org/v3/index.json"}).to_string());
    }
    bed.home.file("nuget/bundle/4.0.0/.nupkg.metadata", &json!({"version": 2, "contentHash": "x", "source": "https://api.nuget.org/v3/index.json"}).to_string());
    let ilspy = bed.home.program("ilspycmd", "#!/bin/sh\nexit 0\n");
    bed.with("NUGET_PACKAGES", packages).with("SCRATCHCREW_ILSPY", ilspy)
}

fn jvm() -> Bed {
    let bed = Bed::new("io.demo.lib", |version| format!("io.demo:lib:{version}"));
    bed.tree.file("settings.gradle", "");
    let sources = bed.home.file("feed/io/demo/lib/1.0.0/lib-1.0.0-sources.jar", "sources");
    let library = json!({"group": "io.demo", "artifact": "lib", "version": "1.0.0", "direct": true, "sources": sources, "binary": sources});
    let cached = bed.home.file("gradle/caches/modules-2/files-2.1/io.demo/release/2.0.0/ab/release-2.0.0-sources.jar", "sources");
    let release = json!({"group": "io.demo", "artifact": "release", "version": "2.0.0", "direct": true, "public": true, "sources": cached, "binary": cached});
    let deep = json!({"group": "io.demo", "artifact": "deep", "version": "3.0.0", "direct": false});
    let bundle = json!({"group": "io.demo", "artifact": "bundle", "version": "4.0.0", "direct": true});
    // It publishes no sources, so its signatures come from its classes.
    let binary = bed.home.file("feed/io/demo/compiled/5.0.0/compiled-5.0.0.jar", "classes");
    let compiled = json!({"group": "io.demo", "artifact": "compiled", "version": "5.0.0", "direct": true, "binary": binary});
    let about = "<project><dependencies><dependency><groupId>io.demo</groupId><artifactId>deep</artifactId></dependency></dependencies></project>";
    bed.home.file(".gradle/caches/modules-2/files-2.1/io.demo/bundle/4.0.0/ab/bundle-4.0.0.pom", about);
    bed.home.file("state/resolved.json", &json!({"tree": bed.tree.0, "libraries": [library, release, deep, bundle, compiled]}).to_string());
    std::fs::create_dir(bed.home.join("bin")).unwrap();
    bed.home.program("bin/javap", "#!/bin/sh\nexit 0\n");
    let home = bed.home.0.clone();
    bed.with("JAVA_HOME", home.clone()).with("SDKMAN_DIR", home)
}

fn php() -> Bed {
    let bed = Bed::new("fork/lib", |version| format!("fork/lib@{version}"));
    let dist = json!({"type": "zip", "url": "https://git.example.org/lib.zip", "reference": COMMIT});
    let package = json!({"name": "fork/lib", "version": "v1.0.0", "dist": dist, "install-path": "../fork/lib"});
    let of_packagist = |name: &str| {
        json!({"name": format!("shop/{name}"), "version": "2.0.0", "notification-url": "https://packagist.org/downloads/",
        "dist": {"type": "zip", "url": format!("https://api.github.com/repos/shop/{name}/zipball/{COMMIT}"), "reference": COMMIT}, "install-path": format!("../shop/{name}")})
    };
    let (release, absent) = (of_packagist("release"), of_packagist("absent"));
    bed.tree.file("composer.json", r#"{"name": "a/shop", "require": {"fork/lib": "1.0.0", "shop/release": "2.0.0", "shop/absent": "1.0.0", "shop/bundle": "4.0.0"}}"#);
    let deep = of_packagist("deep");
    let bundle =
        json!({"name": "shop/bundle", "version": "4.0.0", "type": "metapackage", "require": {"shop/deep": "2.0.0"}, "notification-url": "https://packagist.org/downloads/"});
    bed.tree.file("composer.lock", &json!({"packages": [package, release, absent, deep, bundle], "packages-dev": []}).to_string());
    bed.tree.file("vendor/composer/installed.json", &json!({"packages": [package, release, deep, bundle]}).to_string());
    bed.tree.file("vendor/shop/deep/Deep.php", "<?php");
    bed.tree.file("vendor/shop/release/Release.php", "<?php");
    bed.tree.file("vendor/fork/lib/Lib.php", "<?php");
    bed
}

fn lua() -> Bed {
    let bed = Bed::new("tool", |version| format!("tool@{version}"));
    bed.tree.file("shop-dev-1.rockspec", "package = 'Shop'\nversion = 'dev-1'\ndependencies = { 'lua >= 5.1', 'tool', 'absent', 'bundle' }\n");
    bed.tree.file("lua_modules/lib/luarocks/rocks-5.4/tool/1.0.0-1/rock_manifest", "rock_manifest = {\n  lua = { [\"tool.lua\"] = \"0\" }\n}");
    bed.tree.file("lua_modules/share/lua/5.4/tool.lua", "return {}");
    let rocks = "lua_modules/lib/luarocks/rocks-5.4";
    bed.tree.file(&format!("{rocks}/deep/3.0.0-1/rock_manifest"), "rock_manifest = {\n  lua = { [\"deep.lua\"] = \"0\" }\n}");
    bed.tree.file("lua_modules/share/lua/5.4/deep.lua", "return {}");
    bed.tree.file(&format!("{rocks}/manifest"), "dependencies = {\n  bundle = { [\"4.0.0-1\"] = { { name = \"deep\" } } }\n}");
    bed.tree.file(&format!("{rocks}/bundle/4.0.0-1/rock_manifest"), "rock_manifest = {\n}");
    bed.tree.file(&format!("{rocks}/bundle/4.0.0-1/bundle-4.0.0-1.rockspec"), "package = 'bundle'\nversion = '4.0.0-1'\ndependencies = { 'deep' }\nbuild = { type = 'none' }\n");
    bed
}

fn ruby() -> Bed {
    let bed = Bed::new("pay", |version| format!("pay@{version}"));
    bed.tree.file("Gemfile.lock", "GEM\n  remote: https://gems.example.org/\n  specs:\n    pay (1.0.0)\n\nGEM\n  remote: https://rubygems.org/\n  specs:\n    release (2.0.0)\n      deep (>= 3)\n    deep (3.0.0)\n\nDEPENDENCIES\n  pay!\n  release\n");
    bed.home.file("gems/gems/pay-1.0.0/lib/pay.rb", "");
    bed.home.file("gems/specifications/pay-1.0.0.gemspec", "");
    for gem in ["release-2.0.0", "deep-3.0.0"] {
        bed.home.file(&format!("gems/gems/{gem}/lib/code.rb"), "");
        bed.home.file(&format!("gems/specifications/{gem}.gemspec"), "");
    }
    bed.home.file("cache/rubygems/names", "---\nrelease\n");
    let gems = bed.home.join("gems");
    bed.with("GEM_HOME", gems).with("GEM_PATH", "").with("SCRATCHCREW_RUBY", "/nonexistent/ruby")
}

const GO: &str = "module a.org/shop\ngo 1.23\nrequire (\n\ta.org/lib v1.0.0\n\ta.org/release v2.0.0\n\ta.org/folder v1.0.0\n\ta.org/own v1.0.0\n\ta.org/deep v3.0.0 // indirect\n\ta.org/replaced v1.0.0\n)\nreplace (\n\ta.org/replaced => b.org/secret v1.2.3\n\ta.org/lib => b.org/fork v2.0.0\n\ta.org/folder => ../absent-folder\n\ta.org/own => ./own\n)\n";

fn go() -> Bed {
    let bed = Bed::new("a.org/lib", |version| format!("a.org/lib@{version}"));
    bed.tree.file("go.mod", GO);
    bed.tree.file("own/go.mod", "module a.org/own\n");
    bed.home.file("modules/b.org/fork@v2.0.0/lib.go", "package lib\n");
    bed.home.file("modules/a.org/release@v2.0.0/go.mod", "module a.org/release\nrequire a.org/deep v3.0.0\n");
    bed.home.file("modules/cache/download/sumdb/sum.golang.org/lookup/a.org/release@v2.0.0", "");
    bed.home.file("modules/cache/download/sumdb/sum.golang.org/lookup/a.org/replaced@v1.0.0", "");
    let modules = bed.home.join("modules");
    bed.with("GOMODCACHE", modules).with("GOPROXY", "file:///no/such/proxy").with("SCRATCHCREW_GO", "/nonexistent/go")
}

/// The same project with a vendor folder.
fn go_with_copies() -> Bed {
    let bed = go();
    bed.tree.file("vendor/modules.txt", "# a.org/lib v1.0.0 => b.org/fork v2.0.0\n# a.org/release v2.0.0\n# a.org/deep v3.0.0\n");
    for module in ["lib", "release", "deep"] {
        bed.tree.file(&format!("vendor/a.org/{module}/{module}.go"), &format!("package {module}\n"));
    }
    bed
}

/// Gives a project a compiler and `zlib` as a library of the system.
fn with_system(bed: Bed) -> Bed {
    let at = bed.home.0.display().to_string();
    let compiler = format!("#!/bin/sh\necho 'Target: x-linux-gnu\ngcc version 14.2.0 (Test)\n#include <...> search starts here:\n {at}/usr/include\nEnd of search list.' >&2\n");
    bed.home.program("bin/g++", &compiler);
    bed.home.file("usr/include/zlib.h", "int inflate();\n");
    bed.home.file("usr/lib/pkgconfig/zlib.pc", &format!("prefix={at}/usr\nincludedir=${{prefix}}/include\nURL: https://zlib.net\nVersion: 1.3.1\nCflags: -I${{includedir}}\n"));
    let (libraries, programs) = (bed.home.join("usr/lib/pkgconfig"), bed.home.join("bin"));
    bed.with("PKG_CONFIG_LIBDIR", libraries).with("PATH", programs)
}

/// A build folder of CMake with a downloaded library, and a library of the system.
fn c() -> Bed {
    let bed = with_system(Bed::new("shop/release", |version| format!("shop/release@{version}")));
    bed.tree.file("CMakeLists.txt", "FetchContent_Declare(release)\n");
    bed.tree.file("src/main.cpp", "#include <release.h>\n#include <zlib.h>\n");
    bed.tree.file("fixes/a.patch", "");
    bed.tree.file("build/_deps/release-src/release.h", "int release();\n");
    bed.tree.file("build/CMakeCache.txt", "FETCHCONTENT_SOURCE_DIR_RELEASE:PATH=\n");
    bed.tree.file("build/CMakeFiles/fc-stamp/release/release-urlinfo.txt", "url(s)=https://github.com/shop/release/archive/v2.0.0.tar.gz\n");
    bed.tree.file("build/CMakeFiles/fc-stamp/release/release-patch", "");
    let entry = json!([{"directory": bed.tree.join("build"), "file": bed.tree.join("src/main.cpp"), "command": "g++ -I_deps/release-src -c ../src/main.cpp"}]);
    bed.tree.file("build/compile_commands.json", &entry.to_string());
    bed
}

/// A project that xmake builds, with an installed package and one of Conan, whose name only xmake knows.
fn c_of_xmake() -> Bed {
    let bed = with_system(Bed::new("release", |version| format!("release@{version}")));
    bed.tree.file("xmake.lua", "add_requires(\"release\", \"conan::other/1.0\")\n");
    bed.tree.file("src/main.cpp", "#include <release.h>\n#include <zlib.h>\n");
    for (name, text) in
        [("r/release/v2.0.0/a1/manifest.txt", ""), ("r/release/v2.0.0/a1/include/release.h", "int release();\n"), ("other/conaninfo.txt", ""), ("other/include/other.h", "")]
    {
        bed.home.file(&format!("packages/{name}"), text);
    }
    let includes = ["r/release/v2.0.0/a1", "other"].map(|folder| format!("-I{}/include", bed.home.join("packages").join(folder).display())).join(" ");
    let entry = json!([{"directory": bed.tree.0, "file": "src/main.cpp", "command": format!("g++ {includes} -c src/main.cpp")}]);
    bed.tree.file("compile_commands.json", &entry.to_string());
    bed
}

/// The projects by their provider.
pub(crate) fn beds() -> Vec<(&'static str, Bed)> {
    vec![
        ("node", node()),
        ("node", node_with_pnpm()),
        ("python", python()),
        ("rust", rust()),
        ("dotnet", dotnet()),
        ("jvm", jvm()),
        ("php", php()),
        ("lua", lua()),
        ("ruby", ruby()),
        ("go", go()),
        ("go", go_with_copies()),
        ("c", c()),
        ("c", c_of_xmake()),
    ]
}
