//! The call "list" of each provider, and the other calls that read a project: what each one
//! names from the files of a project, without a package registry.

use std::path::Path;
use std::process::Command;

use scratchcrew_testing::Folder;
use serde_json::Value;

fn provider(name: &str, project: &Folder, environment: &[(&str, &Path)]) -> Vec<Value> {
    provider_call(name, "list", project, environment)
}

fn provider_call(name: &str, call: &str, project: &Folder, environment: &[(&str, &Path)]) -> Vec<Value> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
    command
        .args(["provider", name])
        .arg(call)
        .arg(&project.0)
        .env("SCRATCHCREW_STATE", project.0.join(".state"))
        .env("SCRATCHCREW_CACHE", project.0.join(".cache"))
        .env_remove("SCRATCHCREW_BUILD_IN")
        .env_remove("JAVA_HOME");
    std::fs::create_dir_all(project.0.join(".state")).unwrap();
    for (key, value) in environment {
        command.env(key, value);
    }
    let output = command.output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    scratchcrew_testing::answers(&String::from_utf8(output.stdout).unwrap())
}

fn one<'a>(lines: &'a [Value], name: &str) -> &'a Value {
    lines.iter().find(|l| l["name"] == name).unwrap_or_else(|| panic!("no {name} in {lines:?}"))
}

#[test]
fn every_provider_is_silent_about_other_languages() {
    let project = Folder::new("scratchcrew-providers");
    project.file("README.md", "nothing here");
    for name in ["rust", "node", "python", "go", "jvm", "dotnet", "php", "lua", "ruby", "c"] {
        assert!(provider(name, &project, &[]).is_empty(), "{name}");
    }
}

#[test]
fn rust_uses_the_lock_file_and_the_pinned_toolchain() {
    let (project, cargo, rustup) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    project.file("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\nalias = { package = \"real\", version = \"1\" }\ngone = \"2\"\n");
    project.file(
        "Cargo.lock",
        "[[package]]\nname = \"app\"\nversion = \"0.1.0\"\n[[package]]\nname = \"real\"\nversion = \"1.2.3\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\ndependencies = [\"deep 0.4.0\", \"gone\"]\n[[package]]\nname = \"deep\"\nversion = \"0.4.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n[[package]]\nname = \"gone\"\nversion = \"2.0.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n",
    );
    cargo.file("registry/src/index.crates.io-1/real-1.2.3/src/lib.rs", "");
    cargo.file("registry/src/index.crates.io-1/deep-0.4.0/src/lib.rs", "");
    project.file("rust-toolchain.toml", "[toolchain]\nchannel = \"1.9.0\"\n");
    let homes = [("CARGO_HOME", cargo.0.as_path()), ("RUSTUP_HOME", rustup.0.as_path())];
    let lines = provider("rust", &project, &homes);
    assert!(one(&lines, "std")["download"].as_str().unwrap().contains("rustup toolchain install 1.9.0"), "the step that needs the web is apart from the reason");
    assert_eq!(one(&lines, "real")["direct"], true);
    assert_eq!(one(&lines, "deep")["direct"], false);
    assert!(one(&lines, "gone")["missing"].is_string());
    assert_eq!(one(&lines, "real")["import"], "use real::{module::}::{name};");
    // The crates that a direct crate uses are related to it. A direct crate is not.
    let related = provider_call("rust", "related", &project, &homes);
    assert_eq!(related.len(), 1, "{related:?}");
    assert_eq!((&related[0]["name"], &related[0]["near"], &related[0]["direct"]), (&"deep".into(), &"real".into(), &false.into()));
    // A newer toolchain with a longer number is another one.
    rustup.file("toolchains/1.90.0-x86_64-unknown-linux-gnu/lib/rustlib/src/rust/library/core.rs", "");
    assert!(one(&provider("rust", &project, &homes), "std")["missing"].is_string());
    rustup.file("toolchains/1.9.0-x86_64-unknown-linux-gnu/lib/rustlib/src/rust/library/core.rs", "");
    let lines = provider("rust", &project, &homes);
    assert!(one(&lines, "std")["source"].as_str().unwrap().contains("1.9.0-x86_64"));
}

#[test]
fn node_uses_the_installed_packages() {
    let project = Folder::new("scratchcrew-providers");
    project.file("package.json", r#"{"dependencies":{"typed":"^1","plain":"1","absent":"1"},"devDependencies":{"typescript":"5"}}"#);
    project.file("node_modules/typed/package.json", r#"{"name":"typed","version":"1.4.0","types":"dist/index.d.ts"}"#);
    project.file("node_modules/typed/dist/index.d.ts", "");
    project.file("node_modules/plain/package.json", r#"{"name":"plain","version":"1.0.1"}"#);
    project.file("node_modules/plain/index.js", "");
    project.file("node_modules/typescript/package.json", r#"{"name":"typescript","version":"5.4.2"}"#);
    project.file("node_modules/typescript/lib/lib.es5.d.ts", "");
    project.file("node_modules/typescript/lib/tsc.js", "");
    let release = |name: &str| serde_json::json!({"resolved": format!("https://registry.npmjs.org/{name}/-/{name}.tgz")});
    let packages = serde_json::json!({"node_modules/typed": release("typed"), "node_modules/plain": release("plain"), "node_modules/typescript": release("typescript")});
    project.file("node_modules/.package-lock.json", &serde_json::json!({"packages": packages}).to_string());
    let lines = provider("node", &project, &[]);
    assert_eq!(one(&lines, "typed")["version"], "1.4.0");
    assert!(!one(&lines, "typed")["include"].as_array().unwrap().contains(&Value::from(".js")));
    assert!(one(&lines, "plain")["include"].as_array().unwrap().contains(&Value::from(".js")));
    assert!(one(&lines, "absent")["missing"].is_string());
    let standard = one(&lines, "std");
    assert_eq!(standard["version"], "5.4.2");
    assert_eq!(standard["parts"], serde_json::json!(["lib/lib.es5.d.ts"]));
    assert_eq!(one(&lines, "typed")["import"], "import { {name} } from 'typed';");
    // The packages that a direct package uses, and the other packages of its scope.
    project.file("package.json", r#"{"dependencies":{"typed":"^1","@team/client":"1"}}"#);
    project.file("node_modules/typed/package.json", r#"{"name":"typed","version":"1.4.0","dependencies":{"helper":"2"}}"#);
    project.file("node_modules/typed/node_modules/helper/package.json", r#"{"name":"helper","version":"2.0.0"}"#);
    project.file("node_modules/@team/client/package.json", r#"{"name":"@team/client","version":"1.0.0"}"#);
    project.file("node_modules/@team/core/package.json", r#"{"name":"@team/core","version":"1.0.0"}"#);
    let related = provider_call("node", "related", &project, &[]);
    let names: Vec<(&str, &str)> = related.iter().map(|l| (l["name"].as_str().unwrap(), l["near"].as_str().unwrap())).collect();
    assert_eq!(names, [("@team/core", "@team/client"), ("helper", "typed")]);
    assert!(one(&related, "helper")["source"].as_str().unwrap().ends_with("typed/node_modules/helper"));
}

#[test]
fn python_uses_the_virtual_environment() {
    let (project, base) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    project.file("pyproject.toml", "[project]\nname = \"app\"\ndependencies = [\"Some_Lib[x]>=2\"]\n");
    base.file("lib/python3.12/os.py", "");
    project.file(".venv/pyvenv.cfg", &format!("home = {}/bin\nversion = 3.12.7\n", base.0.display()));
    let site = ".venv/lib/python3.12/site-packages";
    project.file(&format!("{site}/some_lib/__init__.py"), "");
    project.file(&format!("{site}/Some_Lib-2.1.dist-info/RECORD"), "some_lib/__init__.py,x,1\n../../bin/tool,x,1\n");
    project.file(&format!("{site}/other-1.0.dist-info/RECORD"), "other.py,x,1\n");
    project.file(&format!("{site}/other.py"), "");
    let lines = provider("python", &project, &[]);
    assert_eq!(one(&lines, "std")["version"], "3.12.7");
    assert!(one(&lines, "std")["source"].as_str().unwrap().ends_with("lib/python3.12"));
    // Fedora keeps the standard library in lib64, and some installations have none.
    std::fs::rename(base.0.join("lib"), base.0.join("lib64")).unwrap();
    assert!(one(&provider("python", &project, &[]), "std")["source"].as_str().unwrap().ends_with("lib64/python3.12"));
    std::fs::remove_dir_all(base.0.join("lib64")).unwrap();
    assert!(one(&provider("python", &project, &[]), "std")["missing"].is_string());
    assert_eq!(one(&lines, "some-lib")["parts"], serde_json::json!(["some_lib"]));
    assert_eq!(one(&lines, "some-lib")["direct"], true);
    assert_eq!(one(&lines, "other")["direct"], false);
    assert_eq!(one(&lines, "other")["import"], "from {module} import {name}");
    // What a direct package requires, without its extras.
    project.file(&format!("{site}/Some_Lib-2.1.dist-info/METADATA"), "Name: Some_Lib\nRequires-Dist: other>=1\nRequires-Dist: absent\nRequires-Dist: extra-only; extra == \"x\"\n");
    let related = provider_call("python", "related", &project, &[]);
    assert_eq!(related.len(), 1, "{related:?}");
    assert_eq!((&related[0]["name"], &related[0]["near"]), (&"other".into(), &"some-lib".into()));
}

#[test]
fn go_uses_go_mod_and_the_module_cache() {
    let (project, root, modules) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    project.file(
        "go.mod",
        "module example.org/app\n\ngo 1.22\n\nrequire (\n\tgithub.com/Some/lib v1.2.0\n\tgolang.org/x/deep v0.1.0 // indirect\n)\n\nrequire example.org/gone v1.0.0\n",
    );
    root.file("VERSION", "go1.23.4\n");
    root.file("src/fmt/print.go", "");
    modules.file("github.com/!some/lib@v1.2.0/lib.go", "");
    modules.file("golang.org/x/deep@v0.1.0/deep.go", "");
    let environment = [("GOROOT", root.0.as_path()), ("GOMODCACHE", modules.0.as_path())];
    let lines = provider("go", &project, &environment);
    assert_eq!(one(&lines, "std")["version"], "1.23.4");
    assert_eq!(one(&lines, "github.com/Some/lib")["direct"], true);
    assert!(one(&lines, "github.com/Some/lib")["source"].is_string());
    assert_eq!(one(&lines, "golang.org/x/deep")["direct"], false);
    assert!(one(&lines, "example.org/gone")["missing"].is_string());
    assert_eq!(one(&lines, "std")["import"], "import \"{folder/}\"");
    assert_eq!(one(&lines, "github.com/Some/lib")["import"], "import \"github.com/Some/lib/{folder/}\"");
    // The modules that a direct module requires, if this project lists them.
    modules.file("github.com/!some/lib@v1.2.0/go.mod", "module github.com/Some/lib\n\nrequire golang.org/x/deep v0.0.9\n");
    let related = provider_call("go", "related", &project, &environment);
    assert_eq!(related.len(), 1, "{related:?}");
    assert_eq!((&related[0]["name"], &related[0]["version"], &related[0]["near"]), (&"golang.org/x/deep".into(), &"v0.1.0".into(), &"github.com/Some/lib".into()));
    // A project that asks for a newer Go gets no older standard library without a word.
    project.file("go.mod", "module a\n\ngo 1.99\n");
    assert!(one(&provider("go", &project, &environment), "std")["missing"].as_str().unwrap().contains("1.99"));
}

#[test]
fn dotnet_uses_the_restored_packages_and_the_target_framework() {
    let (project, packages, kit, tools) =
        (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    project.file("App/App.csproj", "<Project><PropertyGroup><TargetFramework>net8.0</TargetFramework></PropertyGroup><ItemGroup><PackageReference Include=\"Json.Lib\" Version=\"13.0.1\" /></ItemGroup></Project>");
    // A decompiler that writes the namespace Json.Lib in nested folders, as --nested-directories asks.
    let ilspy = tools.program(
        "ilspycmd",
        "#!/bin/sh\necho \"$*\" >> \"$(dirname \"$0\")/args\"\nwhile [ $# -gt 0 ]; do [ \"$1\" = -o ] && o=$2; shift; done\nmkdir -p \"$o/Json/Lib\" && echo \"class FromDll {}\" > \"$o/Json/Lib/FromDll.cs\"\n",
    );
    kit.file("packs/Microsoft.NETCore.App.Ref/8.0.3/ref/net8.0/System.Runtime.dll", "dll");
    kit.file("packs/Microsoft.NETCore.App.Ref/9.0.0/ref/net9.0/System.Runtime.dll", "dll");
    let environment = [("DOTNET_ROOT", kit.0.as_path()), ("SCRATCHCREW_ILSPY", ilspy.as_path())];
    let lines = provider("dotnet", &project, &environment);
    assert_eq!(one(&lines, "std")["version"], "8.0.3");
    assert!(one(&lines, "dependencies")["download"].as_str().unwrap().contains("scratchcrew index --build"));
    let dll = packages.file("json.lib/13.0.1/lib/net6.0/Json.Lib.dll", "dll");
    for (folder, file) in [("dep.lib/2.0.0", "Dep.Lib.dll"), ("assert.lib/2.9.0", "Assert.Lib.dll")] {
        packages.file(&format!("{folder}/lib/net6.0/{file}"), "dll");
    }
    packages.file("meta.pack/2.9.0/meta.pack.nuspec", "<package/>");
    // Json.Lib uses Dep.Lib. Meta.Pack has no code of its own, only the package Assert.Lib.
    let assets = serde_json::json!({
        "packageFolders": {packages.0.to_str().unwrap(): {}},
        "targets": {"net8.0": {
            "Json.Lib/13.0.1": {"type": "package", "compile": {"lib/net6.0/Json.Lib.dll": {}}, "dependencies": {"Dep.Lib": "2.0.0"}},
            "Dep.Lib/2.0.0": {"type": "package", "compile": {"lib/net6.0/Dep.Lib.dll": {}}},
            "Meta.Pack/2.9.0": {"type": "package", "compile": {"lib/netstandard1.0/_._": {}}, "dependencies": {"Assert.Lib": "2.9.0"}},
            "Assert.Lib/2.9.0": {"type": "package", "compile": {"lib/net6.0/Assert.Lib.dll": {}}}
        }},
        "libraries": {"Json.Lib/13.0.1": {"path": "json.lib/13.0.1"}, "Dep.Lib/2.0.0": {"path": "dep.lib/2.0.0"}, "Assert.Lib/2.9.0": {"path": "assert.lib/2.9.0"}},
        "projectFileDependencyGroups": {"net8.0": ["Json.Lib >= 13.0.1", "Meta.Pack >= 2.9.0"]}
    });
    project.file("App/obj/project.assets.json", &assets.to_string());
    let lines = provider("dotnet", &project, &environment);
    let package = one(&lines, "Json.Lib");
    assert_eq!(package["direct"], true);
    assert_eq!(package["import"], "using {folder};", "a C# file imports the namespace of its folder");
    assert_eq!((&one(&lines, "Meta.Pack")["without_code"], &one(&lines, "Assert.Lib")["direct"]), (&true.into(), &false.into()));
    assert_eq!(one(&lines, "Dep.Lib")["direct"], false);
    let related = provider_call("dotnet", "related", &project, &environment);
    assert_eq!((&one(&related, "Dep.Lib")["near"], &one(&related, "Dep.Lib")["direct"]), (&"Json.Lib".into(), &false.into()));
    assert!(related.iter().all(|l| l["name"] != "Json.Lib"), "only libraries next to the direct ones: {related:?}");
    let key = package["fetch"].as_str().unwrap();
    assert!(key.contains(dll.to_str().unwrap()), "{key}");
    let out = Folder::new("scratchcrew-providers");
    assert!(Command::new(env!("CARGO_BIN_EXE_scratchcrew")).args(["provider", "dotnet", "fetch", key]).arg(&out.0).env("SCRATCHCREW_ILSPY", &ilspy).status().unwrap().success());
    // The namespace folders lie at the top of the copy, as the packages of Java do.
    assert!(out.0.join("Json/Lib/FromDll.cs").is_file());
    assert!(std::fs::read_to_string(tools.0.join("args")).unwrap().contains("--nested-directories"));
}

/// In the sandbox of a worker, NuGet writes the packages folder of the work tree and reads the
/// folder that all workers share. The provider gives a downloaded package its place in the shared
/// folder and names that place, which is the same for each work tree. A package of a folder
/// stays in the folder of its work tree.
#[test]
fn dotnet_names_the_shared_place_of_a_downloaded_package_and_the_own_place_of_a_local_one() {
    let (project, cache, tools) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    project.file("App/App.csproj", "<Project><PropertyGroup><TargetFramework>net8.0</TargetFramework></PropertyGroup><ItemGroup><PackageReference Include=\"Site.Lib\" Version=\"1.0.0\" /></ItemGroup></Project>");
    let ilspy = tools.program("ilspycmd", "#!/bin/sh\nexit 0\n");
    let (own, shared) = (cache.0.join("workers/nuget-trees/tree.f00d/packages"), cache.0.join("workers/nuget-shared"));
    std::fs::create_dir_all(&shared).unwrap();
    let package = |name: &str, source: &str| {
        cache.file(&format!("workers/nuget-trees/tree.f00d/packages/{name}/1.0.0/lib/net8.0/{name}.dll"), "dll");
        cache.file(
            &format!("workers/nuget-trees/tree.f00d/packages/{name}/1.0.0/.nupkg.metadata"),
            &format!(r#"{{"version": 2, "contentHash": "hash of {name}", "source": "{source}"}}"#),
        );
    };
    package("site.lib", "https://api.nuget.org/v3/index.json");
    package("local.lib", &project.0.join("feed").display().to_string());
    // A package of a folder whose name and version another work tree got from a site: the build
    // of this work tree uses its own one.
    package("clash.lib", &project.0.join("feed").display().to_string());
    cache.file("workers/nuget-shared/clash.lib/1.0.0/lib/net8.0/clash.lib.dll", "the one of the site");
    cache.file("workers/nuget-shared/clash.lib/1.0.0/.nupkg.metadata", r#"{"version": 2, "contentHash": "hash of clash.lib", "source": "https://api.nuget.org/v3/index.json"}"#);
    // A package of a site whose name and version another work tree got from another site, with
    // other content: this work tree uses its own one too.
    package("twice.lib", "https://feed.example.org/index.json");
    cache.file("workers/nuget-shared/twice.lib/1.0.0/lib/net8.0/twice.lib.dll", "the one of the other site");
    cache.file("workers/nuget-shared/twice.lib/1.0.0/.nupkg.metadata", r#"{"version": 2, "contentHash": "another hash", "source": "https://api.nuget.org/v3/index.json"}"#);
    let assets = serde_json::json!({
        "packageFolders": {own.to_str().unwrap(): {}, shared.to_str().unwrap(): {}},
        "targets": {"net8.0": {
            "Site.Lib/1.0.0": {"type": "package", "compile": {"lib/net8.0/site.lib.dll": {}}},
            "Local.Lib/1.0.0": {"type": "package", "compile": {"lib/net8.0/local.lib.dll": {}}},
            "Clash.Lib/1.0.0": {"type": "package", "compile": {"lib/net8.0/clash.lib.dll": {}}},
            "Twice.Lib/1.0.0": {"type": "package", "compile": {"lib/net8.0/twice.lib.dll": {}}}
        }},
        "libraries": {
            "Site.Lib/1.0.0": {"path": "site.lib/1.0.0"},
            "Local.Lib/1.0.0": {"path": "local.lib/1.0.0"},
            "Clash.Lib/1.0.0": {"path": "clash.lib/1.0.0"},
            "Twice.Lib/1.0.0": {"path": "twice.lib/1.0.0"}
        },
        "projectFileDependencyGroups": {"net8.0": ["Site.Lib >= 1.0.0", "Local.Lib >= 1.0.0", "Clash.Lib >= 1.0.0", "Twice.Lib >= 1.0.0"]}
    });
    project.file("App/obj/project.assets.json", &assets.to_string());
    let environment = [("SCRATCHCREW_ILSPY", ilspy.as_path()), ("NUGET_PACKAGES", own.as_path()), ("NUGET_FALLBACK_PACKAGES", shared.as_path())];
    let lines = provider("dotnet", &project, &environment);
    // The key is a list of full paths, which the lookup of a type reads.
    let key = |name: &str| serde_json::from_str::<Vec<std::path::PathBuf>>(one(&lines, name)["fetch"].as_str().unwrap()).unwrap();
    assert_eq!(key("Site.Lib"), [shared.join("site.lib/1.0.0/lib/net8.0/site.lib.dll")]);
    assert_eq!(key("Local.Lib"), [own.join("local.lib/1.0.0/lib/net8.0/local.lib.dll")]);
    assert_eq!(key("Clash.Lib"), [own.join("clash.lib/1.0.0/lib/net8.0/clash.lib.dll")]);
    assert_eq!(key("Twice.Lib"), [own.join("twice.lib/1.0.0/lib/net8.0/twice.lib.dll")]);
    // The provider names both folders as the places of its packages.
    let caches = Command::new(env!("CARGO_BIN_EXE_scratchcrew"))
        .args(["provider", "dotnet", "caches"])
        .env("NUGET_PACKAGES", &own)
        .env("NUGET_FALLBACK_PACKAGES", &shared)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&caches.stdout).lines().take(2).collect::<Vec<_>>(), [own.to_str().unwrap(), shared.to_str().unwrap()]);
    // The saved list of the last build can name the folder of a work tree that is gone. A
    // package that is nowhere is not in the list then.
    std::fs::remove_file(project.0.join("App/obj/project.assets.json")).unwrap();
    let dead = cache.0.join("workers/nuget-trees/gone.0000/packages/dead.lib/1.0.0/lib/net8.0/dead.lib.dll");
    // A package in a folder that this call cannot see, such as the one of the user, stays in the list.
    let saved = serde_json::json!([
        {"name": "Dead.Lib", "version": "1.0.0", "direct": true, "dlls": [dead]},
        {"name": "Hidden.Lib", "version": "1.0.0", "direct": true, "dlls": ["/no/such/home/.nuget/packages/hidden.lib/1.0.0/lib/net8.0/hidden.lib.dll"]},
        {"name": "Site.Lib", "version": "1.0.0", "direct": true, "dlls": [shared.join("site.lib/1.0.0/lib/net8.0/site.lib.dll")]}
    ]);
    project.file(".state/packages.json", &saved.to_string());
    let from_saved = provider("dotnet", &project, &environment);
    let listed = |name: &str| from_saved.iter().any(|l| l["name"] == name);
    assert!(listed("Site.Lib") && listed("Hidden.Lib") && !listed("Dead.Lib"), "{from_saved:?}");
    // A restore of the provider itself: the package that it downloads has its shared place in
    // the list that the provider saves at once.
    let built = Folder::new("scratchcrew-providers");
    built.file("App/App.csproj", "<Project><PropertyGroup><TargetFramework>net8.0</TargetFramework></PropertyGroup><ItemGroup><PackageReference Include=\"New.Lib\" Version=\"1.0.0\" /></ItemGroup></Project>");
    let assets = serde_json::json!({
        "packageFolders": {own.to_str().unwrap(): {}, shared.to_str().unwrap(): {}},
        "targets": {"net8.0": {"New.Lib/1.0.0": {"type": "package", "compile": {"lib/net8.0/new.lib.dll": {}}}}},
        "libraries": {"New.Lib/1.0.0": {"path": "new.lib/1.0.0"}},
        "projectFileDependencyGroups": {"net8.0": ["New.Lib >= 1.0.0"]}
    });
    let written = tools.file("assets.json", &assets.to_string());
    let dotnet = tools.program(
        "dotnet",
        &format!(
            "#!/bin/sh\n[ \"$1\" = restore ] || exit 0\nmkdir -p '{own}/new.lib/1.0.0/lib/net8.0' obj && : > '{own}/new.lib/1.0.0/lib/net8.0/new.lib.dll'\n\
             echo '{{\"version\": 2, \"contentHash\": \"new\", \"source\": \"https://api.nuget.org/v3/index.json\"}}' > '{own}/new.lib/1.0.0/.nupkg.metadata'\ncp '{written}' obj/project.assets.json\n",
            own = own.display(),
            written = written.display()
        ),
    );
    let with_build = [environment[0], environment[1], environment[2], ("SCRATCHCREW_DOTNET", dotnet.as_path()), ("SCRATCHCREW_BUILD_IN", built.0.as_path())];
    let lines = provider("dotnet", &built, &with_build);
    let place = shared.join("new.lib/1.0.0/lib/net8.0/new.lib.dll");
    assert_eq!(serde_json::from_str::<Vec<std::path::PathBuf>>(one(&lines, "New.Lib")["fetch"].as_str().unwrap()).unwrap(), std::slice::from_ref(&place));
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(built.0.join(".state/packages.json")).unwrap()).unwrap();
    assert_eq!(saved["packages"][0]["dlls"], serde_json::json!([place]));
    assert!(own.join("site.lib/1.0.0/lib/net8.0/site.lib.dll").is_file() && !shared.join("local.lib").exists(), "the work tree keeps its copy, and the local package stays there");
    // The packages folder of a user is no folder of a work tree: nothing is copied from it.
    let user = Folder::new("scratchcrew-providers");
    user.file("site.lib/1.0.0/lib/net8.0/site.lib.dll", "dll");
    user.file("site.lib/1.0.0/.nupkg.metadata", r#"{"version": 2, "source": "https://api.nuget.org/v3/index.json"}"#);
    let fallback = Folder::new("scratchcrew-providers");
    let assets = serde_json::json!({
        "packageFolders": {user.0.to_str().unwrap(): {}, fallback.0.to_str().unwrap(): {}},
        "targets": {"net8.0": {"Site.Lib/1.0.0": {"type": "package", "compile": {"lib/net8.0/site.lib.dll": {}}}}},
        "libraries": {"Site.Lib/1.0.0": {"path": "site.lib/1.0.0"}},
        "projectFileDependencyGroups": {"net8.0": ["Site.Lib >= 1.0.0"]}
    });
    project.file("App/obj/project.assets.json", &assets.to_string());
    let lines = provider("dotnet", &project, &[environment[0], ("NUGET_PACKAGES", user.0.as_path()), ("NUGET_FALLBACK_PACKAGES", fallback.0.as_path())]);
    let key: Vec<std::path::PathBuf> = serde_json::from_str(one(&lines, "Site.Lib")["fetch"].as_str().unwrap()).unwrap();
    assert_eq!(key, [user.0.join("site.lib/1.0.0/lib/net8.0/site.lib.dll")]);
    assert_eq!(std::fs::read_dir(&fallback.0).unwrap().count(), 0);
}

/// The rules of the dotnet provider for the shapes of real projects: a failed restore, a
/// project deep in the tree, several target frameworks, and an older framework than the SDK.
#[test]
fn dotnet_keeps_the_standard_library_and_one_framework_in_each_shape_of_a_project() {
    let (project, kit, tools) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    let ilspy = tools.program("ilspycmd", "#!/bin/sh\nexit 0\n");
    let dotnet = tools.program("dotnet", "#!/bin/sh\necho 'error NU1101: Unable to find package No.Such.Package.' >&2\nexit 1\n");
    kit.file("packs/Microsoft.NETCore.App.Ref/9.0.0/ref/net9.0/System.Runtime.dll", "dll");
    // Another installation on the computer, with a newer version of the same framework.
    let home = Folder::new("scratchcrew-providers");
    home.file(".dotnet/packs/Microsoft.NETCore.App.Ref/9.0.23/ref/net9.0/System.Runtime.dll", "dll");
    // Six folders deep, as a solution with src/Company/Product/... has it.
    project.file("src/a/b/c/d/App/App.csproj", "<Project><PropertyGroup><TargetFramework>net9.0</TargetFramework></PropertyGroup><ItemGroup><PackageReference Include=\"No.Such.Package\" Version=\"1.0.0\" /></ItemGroup></Project>");
    let build = project.0.clone();
    let environment = [
        ("DOTNET_ROOT", kit.0.as_path()),
        ("SCRATCHCREW_ILSPY", ilspy.as_path()),
        ("SCRATCHCREW_DOTNET", dotnet.as_path()),
        ("SCRATCHCREW_BUILD_IN", build.as_path()),
        ("HOME", home.0.as_path()),
    ];
    let lines = provider("dotnet", &project, &environment);
    assert_eq!(one(&lines, "std")["version"], "9.0.0", "the standard library of a deep project, also when the restore fails");
    assert!(one(&lines, "dependencies")["missing"].as_str().unwrap().contains("NU1101"), "{lines:?}");
    // Two target frameworks: the packages come for the newest one, as the standard library does.
    let packages = Folder::new("scratchcrew-providers");
    for framework in ["net8.0", "net9.0"] {
        packages.file(&format!("multi.lib/1.0.0/lib/{framework}/Multi.Lib.dll"), "dll");
    }
    project.file("src/a/b/c/d/App/App.csproj", "<Project><PropertyGroup><TargetFrameworks>net8.0;net9.0</TargetFrameworks></PropertyGroup></Project>");
    let target = |framework: &str| serde_json::json!({"Multi.Lib/1.0.0": {"type": "package", "compile": {format!("lib/{framework}/Multi.Lib.dll"): {}}}});
    let assets = serde_json::json!({
        "packageFolders": {packages.0.to_str().unwrap(): {}},
        "targets": {"net8.0": target("net8.0"), "net9.0": target("net9.0")},
        "libraries": {"Multi.Lib/1.0.0": {"path": "multi.lib/1.0.0"}},
        "projectFileDependencyGroups": {"net8.0": ["Multi.Lib >= 1.0.0"], "net9.0": ["Multi.Lib >= 1.0.0"]}
    });
    project.file("src/a/b/c/d/App/obj/project.assets.json", &assets.to_string());
    let lines = provider("dotnet", &project, &environment[..3]);
    let fetch = one(&lines, "Multi.Lib")["fetch"].as_str().unwrap().to_string();
    assert!(fetch.contains("lib/net9.0/") && !fetch.contains("lib/net8.0/"), "{fetch}");
}

#[test]
fn lua_finds_the_rocks_of_the_user_that_the_project_names() {
    let (project, home) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    project.file("app-1.0-1.rockspec", "package = \"app\"\ndependencies = { \"lua == 5.3\", \"zz-named\" }\n");
    for (name, lua) in [("zz-named", "5.3"), ("zz-other", "5.3"), ("zz-named", "5.1")] {
        home.file(&format!(".luarocks/lib/luarocks/rocks-{lua}/{name}/{lua}-1/rock_manifest"), &format!("rock_manifest = {{ lua = {{ [\"{name}.lua\"] = \"0\" }} }}"));
        home.file(&format!(".luarocks/share/lua/{lua}/{name}.lua"), "return {}");
    }
    let lines = provider("lua", &project, &[("HOME", &home.0)]);
    assert_eq!(
        lines.iter().map(|l| l["name"].as_str().unwrap()).collect::<Vec<_>>(),
        ["std", "zz-named"],
        "a rock of the user that the project does not name can belong to anything"
    );
    let named = one(&lines, "zz-named");
    assert_eq!((named["version"].as_str().unwrap().split_once('#').unwrap().0, &named["parts"]), ("5.3-1", &serde_json::json!(["zz-named.lua"])));
    assert!(named["source"].as_str().unwrap().ends_with(".luarocks/share/lua/5.3"));
}

#[test]
fn java_reports_the_pinned_version_and_asks_for_one_build() {
    let (project, home) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    home.file("jdk/release", "JAVA_VERSION=\"21.0.2\"\n");
    home.file("jdk/lib/src.zip", "zip");
    project.file("pom.xml", "<project><properties><maven.compiler.release>21</maven.compiler.release></properties></project>");
    let jdk = home.0.join("jdk");
    // The SDKMAN of the computer that runs the test must not count.
    let sdkman = home.0.join("sdkman");
    let environment = [("JAVA_HOME", jdk.as_path()), ("HOME", home.0.as_path()), ("SDKMAN_DIR", sdkman.as_path())];
    let lines = provider("jvm", &project, &environment);
    assert_eq!(one(&lines, "std")["version"], "21.0.2");
    assert!(one(&lines, "dependencies")["download"].as_str().unwrap().contains("scratchcrew index --build"));
    project.file("pom.xml", "<project><properties><java.version>3</java.version></properties></project>");
    assert!(one(&provider("jvm", &project, &environment), "std")["missing"].as_str().unwrap().contains("Java 3"));
}

#[test]
fn java_names_the_platforms_of_maven_parents_and_gradle_catalogs() {
    let (project, home, store) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    let sdkman = home.0.join("sdkman");
    // The parent of the project inherits its platform from its own parent.
    project.file("pom.xml", "<project><parent><groupId>io.demo</groupId><artifactId>demo-parent</artifactId><version>1</version></parent></project>");
    store.file(
        "io/demo/demo-parent/1/demo-parent-1.pom",
        "<project xmlns=\"http://maven.apache.org/POM/4.0.0\"><parent><groupId>io.demo</groupId><artifactId>demo-dependencies</artifactId><version>1</version></parent></project>",
    );
    store.file(
        "io/demo/demo-dependencies/1/demo-dependencies-1.pom",
        "<project><properties><core.version>2.5</core.version></properties><dependencyManagement><dependencies><dependency><groupId>io.demo</groupId><artifactId>demo-core</artifactId><version>${core.version}</version></dependency></dependencies></dependencyManagement></project>",
    );
    let maven = maven_with(&home, &store.0, r#"{"groupId":"io.demo","artifactId":"app","version":"1","type":"jar"}"#, &[]);
    let environment = [
        ("HOME", home.0.as_path()),
        ("SDKMAN_DIR", sdkman.as_path()),
        ("SCRATCHCREW_MVN", maven.as_path()),
        ("SCRATCHCREW_M2", store.0.as_path()),
        ("SCRATCHCREW_BUILD_IN", project.0.as_path()),
    ];
    assert_eq!(one(&provider("jvm", &project, &environment), "platforms")["manages"], serde_json::json!(["io.demo:demo-core:2.5"]));
    // The room of a worker names the store of Maven in MAVEN_ARGS, which Maven reads, and so does the provider.
    // The room adds its store after the one of the user, and Maven takes the last.
    let flag = std::ffi::OsString::from(format!("-B -Dmaven.repo.local=/elsewhere -Dmaven.repo.local={} -q", store.0.display()));
    let in_room = [environment[0], environment[1], environment[2], ("MAVEN_ARGS", Path::new(&flag)), environment[4]];
    std::fs::remove_dir_all(project.0.join(".state")).unwrap();
    assert_eq!(one(&provider("jvm", &project, &in_room), "platforms")["manages"], serde_json::json!(["io.demo:demo-core:2.5"]));
    // The version catalog of a Gradle build counts before any build.
    let gradle = Folder::new("scratchcrew-providers");
    gradle.file("settings.gradle.kts", "");
    gradle.file("gradle/libs.versions.toml", "[versions]\nk = { strictly = \"2.0\" }\n[libraries]\na = \"io.demo:a:1.0\"\nb = { group = \"io.demo\", name = \"b\", version.ref = \"k\" }\nc = { module = \"io.demo:c\" }\n[plugins]\np = \"io.demo.p:3.0\"\n");
    let lines = provider("jvm", &gradle, &environment[..3]);
    assert_eq!(one(&lines, "platforms")["manages"], serde_json::json!(["io.demo.p:io.demo.p.gradle.plugin:3.0", "io.demo:a:1.0", "io.demo:b:2.0"]));
}

/// A stand-in for Maven. For the goal `tree` it appends `tree` to the file that the call names,
/// and writes no file for an empty `tree`. For the goal `resolve` it puts `archives` into `store`,
/// and then fails like a Maven that misses a module of the project.
fn maven_with(home: &Folder, store: &Path, tree: &str, archives: &[&str]) -> std::path::PathBuf {
    let trees = home.file("trees.json", tree);
    let puts: String = archives.iter().map(|a| format!("mkdir -p \"$(dirname '{0}/{a}')\" && : > '{0}/{a}'\n", store.display())).collect();
    // Maven names all missing archives of a module in one line, with the reason of the first.
    let said = "[ERROR] Failed to execute goal on project app: The following artifacts could not be resolved: io.demo:lib:jar:1, org.two:failureaccess:jar:1: Could not find artifact io.demo:lib:jar:1";
    let script = format!(
        "#!/bin/sh\necho \"mvn $*\" >> '{calls}'\nfor a in \"$@\"; do case \"$a\" in -DoutputFile=*) [ ! -s '{trees}' ] || cat '{trees}' >> \"${{a#-DoutputFile=}}\";; esac; done\n\
         case \"$*\" in *:resolve*) {puts}echo '{said}'; exit 1;; esac\nexit 0\n",
        calls = home.0.join("calls").display(),
        trees = trees.display(),
    );
    home.program("mvn-with-trees", &script)
}

/// A node of a tree of Maven for `group:artifact:version`, with its children.
fn maven_node(at: &str, children: &str) -> String {
    let fields: Vec<&str> = at.split(':').collect();
    format!(r#"{{"groupId":"{}","artifactId":"{}","version":"{}","type":"jar","scope":"compile","classifier":"","children":[{children}]}}"#, fields[0], fields[1], fields[2])
}

#[test]
fn maven_lists_a_project_with_modules_from_its_trees_and_names_an_archive_that_did_not_come() {
    let node = maven_node;
    let lib = node("io.demo:lib:1", &node("org.one:core:3", ""));
    let app = node("io.demo:app:1", &format!("{lib},{}", node("org.two:guava:33", &node("org.two:failureaccess:1", ""))));
    // A module with the short name of a library of the build.
    let tree = [node("io.demo:parent:1", ""), lib, app, node("io.demo:core:1", "")].join("\n");
    let all = ["org/one/core/3/core-3-sources.jar", "org/one/core/3/core-3.jar", "org/two/guava/33/guava-33.jar", "org/two/failureaccess/1/failureaccess-1.jar"];
    let run = |tree: &str, archives: &[&str]| {
        let (project, home, store) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
        // The platform of the project manages one of its modules.
        project.file("pom.xml", "<project><parent><groupId>io.demo</groupId><artifactId>bom</artifactId><version>1</version></parent></project>");
        let managed = "<dependency><groupId>io.demo</groupId><artifactId>lib</artifactId><version>1</version></dependency>";
        store.file("io/demo/bom/1/bom-1.pom", &format!("<project><dependencyManagement><dependencies>{managed}</dependencies></dependencyManagement></project>"));
        // A tree of an earlier build, which this build must not read.
        project.file(".state/tree.json", "{\"groupId\":\"old\",\"artifactId\":\"old\",\"version\":\"1\",\"children\":[");
        let maven = maven_with(&home, &store.0, tree, archives);
        let sdkman = home.0.join("sdkman");
        let environment = [
            ("HOME", home.0.as_path()),
            ("SDKMAN_DIR", sdkman.as_path()),
            ("SCRATCHCREW_MVN", maven.as_path()),
            ("SCRATCHCREW_M2", store.0.as_path()),
            ("SCRATCHCREW_BUILD_IN", project.0.as_path()),
        ];
        let lines = provider("jvm", &project, &environment);
        let again = provider("jvm", &project, &environment);
        (lines, again, calls(&home), project, home, store)
    };

    let (lines, again, called, project, home, store) = run(&tree, &all);
    let named: Vec<&str> =
        lines.iter().filter(|l| l["ecosystem"] == "maven").filter_map(|l| l["name"].as_str()).filter(|n| n.starts_with("org.") || n.starts_with("io.")).collect();
    assert_eq!(named, ["org.one.core", "org.two.failureaccess", "org.two.guava"], "a module of the project is no library");
    assert_eq!(one(&lines, "org.one.core")["source"], store.0.join(all[0]).to_str().unwrap());
    assert_eq!((one(&lines, "org.one.core")["direct"].clone(), one(&lines, "org.two.guava")["direct"].clone()), (true.into(), true.into()));
    assert_ne!(one(&lines, "org.two.failureaccess")["direct"], true, "{lines:?}");
    // The compiled archive of a library without sources is known: only then it can get signatures.
    let guava = one(&lines, "org.two.guava");
    assert!(guava["missing"].is_null() || guava["missing"] == "no sources archive", "{guava}");
    // Four calls, each with the repository that the provider reads. The status of the last two does not count.
    let common = format!("mvn -B -q -T 1 -Dmaven.repo.local={} org.apache.maven.plugins:maven-dependency-plugin:3.8.1", store.0.display());
    let expected = [
        format!("{common}:tree -DoutputType=json -DappendOutput=true -DoutputFile={}", project.0.join(".state/tree.json").display()),
        format!("{common}:collect -Dclassifier=sources"),
        format!("{}:resolve", common.replace(" -T 1 ", " -T 1 --fail-never ")),
        format!("{}:list-repositories", common.replace(" -q -T 1 ", " -T 1 --fail-never ")),
    ];
    assert_eq!(called.lines().collect::<Vec<_>>(), expected, "the second list comes from the saved build");
    assert_eq!(again.len(), lines.len());
    // The name of a module goes to no repository, also with its own version, and also when a
    // platform manages the module. Another version asks for a published library, which only a repository of the
    // project itself can have.
    let resolve = |name: &str| {
        let asked = Command::new(env!("CARGO_BIN_EXE_scratchcrew"))
            .args(["provider", "jvm", "resolve"])
            .arg(&project.0)
            .arg(name)
            .env("SCRATCHCREW_STATE", project.0.join(".state"))
            .env("SCRATCHCREW_CACHE", project.0.join(".cache"))
            .env("SCRATCHCREW_M2", &store.0)
            .env("SCRATCHCREW_MAVEN_REPOSITORIES", "http://127.0.0.1:9/unused")
            .env("HOME", &home.0)
            .output()
            .unwrap();
        (asked.status.success(), String::from_utf8_lossy(&asked.stderr).into_owned())
    };
    for (name, short) in [("io.demo:lib", "io.demo:lib"), ("lib", "lib"), ("io.demo.lib", "io.demo.lib"), ("io.demo:lib:1", "io.demo:lib"), ("io.demo:core", "io.demo:core")] {
        let (worked, said) = resolve(name);
        assert!(!worked && said.contains(&format!("{short} is a module of this project")) && !said.contains("127.0.0.1:9"), "{name}: {said}");
    }
    let (worked, said) = resolve("io.demo:lib:0.9");
    assert!(!worked && !said.contains("is a module of this project") && said.contains("no public repository was asked"), "{said}");
    assert!(!said.contains("127.0.0.1:9"), "{said}");
    // The short name of a module that a library of the build has too means the library.
    let (_, said) = resolve("core");
    assert!(!said.contains("is a module of this project"), "{said}");

    // The sources archive is enough: a compiled archive that did not come fails no build.
    let (lines, _, _, _, _, store) = run(&tree, &[all[0], all[2], all[3]]);
    assert_eq!(one(&lines, "org.one.core")["source"], store.0.join(all[0]).to_str().unwrap());
    // A library without any archive takes nothing from the others, and its reason is in the list.
    let (lines, again, called, _, _, store) = run(&tree, &all[..2]);
    assert_eq!(one(&lines, "org.one.core")["source"], store.0.join(all[0]).to_str().unwrap());
    let missing = one(&lines, "org.two.failureaccess")["missing"].as_str().unwrap().to_string();
    assert!(missing.starts_with("the build did not get it"), "{missing}");
    assert_eq!(called.lines().count(), 4, "a build that did not get a library a moment ago does not run again: {called}");
    assert_eq!(one(&again, "org.two.failureaccess")["missing"], missing.as_str());
    // A Maven that ends well and writes no tree did not do its work.
    let (lines, _, called, ..) = run("", &all);
    let missing = one(&lines, "dependencies")["missing"].as_str().unwrap().to_string();
    assert!(missing.contains("Maven wrote no file with the trees of its modules") && called.lines().count() == 1, "{missing}\n{called}");
}

#[test]
fn a_maven_build_that_ran_offline_runs_again_with_downloads_once_the_way_is_open() {
    let (project, home) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    project.file("pom.xml", "<project></project>");
    // Without a named repository, Maven gets the one of the home folder.
    let store = home.0.join(".m2/repository");
    let tree = maven_node("io.demo:app:1", &maven_node("org.one:core:3", ""));
    let maven = maven_with(&home, &store, &tree, &["org/one/core/3/core-3.jar"]);
    let sdkman = home.0.join("sdkman");
    let open = [("HOME", home.0.as_path()), ("SDKMAN_DIR", sdkman.as_path()), ("SCRATCHCREW_MVN", maven.as_path()), ("SCRATCHCREW_BUILD_IN", project.0.as_path())];
    let closed = [open[0], open[1], open[2], open[3], ("SCRATCHCREW_WEB_CLOSED", Path::new(CLOSED))];
    let store_of = format!("-Dmaven.repo.local={} ", store.display());
    assert_eq!(one(&provider("jvm", &project, &closed), "org.one.core")["direct"], true);
    let offline = calls(&home);
    assert!(offline.lines().count() == 4 && offline.lines().all(|call| call.starts_with("mvn -o -B ") && call.contains(&store_of)), "{offline}");
    provider("jvm", &project, &closed);
    assert_eq!(calls(&home), offline, "the build stays the current one while the way is closed");
    provider("jvm", &project, &open);
    let with_downloads = calls(&home).strip_prefix(&offline).unwrap().to_string();
    assert!(with_downloads.lines().count() == 4 && !with_downloads.contains(" -o "), "a build with downloads can tell more: {with_downloads}");
    provider("jvm", &project, &open);
    assert_eq!(calls(&home), format!("{offline}{with_downloads}"), "the build with downloads is the current one");
}

#[test]
fn java_takes_sdkman_first_and_keeps_gradle_when_the_build_fails() {
    let (project, home) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    home.file("jdk/release", "JAVA_VERSION=\"21.0.2\"\n");
    home.file("jdk/lib/src.zip", "zip");
    home.file("sdkman/bin/sdkman-init.sh", "sdk() { return 1; }\n");
    home.file("sdkman/candidates/java/21.0.9-tem/release", "JAVA_VERSION=\"21.0.9\"\n");
    home.file("sdkman/candidates/java/21.0.9-tem/lib/src.zip", "zip");
    home.file("sdkman/candidates/gradle/9.1.0/lib/gradle-core-api-9.1.0.jar", "jar");
    project.file("build.gradle.kts", "java { toolchain { languageVersion = JavaLanguageVersion.of(21) } }\nbroken(");
    project.file("gradle/wrapper/gradle-wrapper.properties", "distributionUrl=https\\://services.gradle.org/distributions/gradle-9.1.0-bin.zip\n");
    let failing = home.program("failing-gradle", "#!/bin/sh\necho \"Unresolved reference: broken in file://$PWD/build.gradle.kts\" >&2\nexit 1\n");
    let (jdk, sdkman) = (home.0.join("jdk"), home.0.join("sdkman"));
    let environment = [
        ("JAVA_HOME", jdk.as_path()),
        ("HOME", home.0.as_path()),
        ("SDKMAN_DIR", sdkman.as_path()),
        ("SCRATCHCREW_GRADLE", failing.as_path()),
        ("SCRATCHCREW_BUILD_IN", project.0.as_path()),
    ];
    let lines = provider("jvm", &project, &environment);
    assert_eq!(one(&lines, "std")["version"], "21.0.9");
    let api = one(&lines, "gradle-api");
    assert_eq!(api["version"], "9.1.0-signatures");
    let key: Vec<std::path::PathBuf> = serde_json::from_str(api["fetch"].as_str().unwrap()).unwrap();
    assert!(key[0].ends_with("candidates/gradle/9.1.0/lib"), "{key:?}");
    let missing = one(&lines, "dependencies")["missing"].as_str().unwrap().to_string();
    assert!(missing.contains("Unresolved reference: broken"), "{missing}");
    assert!(!missing.contains(project.0.to_str().unwrap()), "{missing}");
}

#[test]
fn java_installs_a_missing_jdk_with_sdkman_only_during_a_build() {
    let (project, home) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    home.file(
        "sdkman/bin/sdkman-init.sh",
        "sdk() {\n  case \"$1\" in\n    list) echo ' Temurin | | 99.0.5.1+2 | 99.0.5.1+2-tem'; echo ' | | 99 | 99-tem' ;;\n    install) d=\"$SDKMAN_DIR/candidates/java/$3\"; mkdir -p \"$d/lib\"; echo \"JAVA_VERSION=\\\"99.0.5\\\"\" >\"$d/release\"; echo zip >\"$d/lib/src.zip\" ;;\n  esac\n}\n",
    );
    project.file("pom.xml", "<project><properties><maven.compiler.release>99</maven.compiler.release></properties></project>");
    let sdkman = home.0.join("sdkman");
    let maven = home.program("failing-mvn", "#!/bin/sh\nexit 1\n");
    let environment = [("HOME", home.0.as_path()), ("SDKMAN_DIR", sdkman.as_path()), ("SCRATCHCREW_MVN", maven.as_path())];
    provider("jvm", &project, &environment);
    assert!(!sdkman.join("candidates/java").exists());
    let build = [environment[0], environment[1], environment[2], ("SCRATCHCREW_BUILD_IN", project.0.as_path())];
    let lines = provider("jvm", &project, &build);
    assert_eq!(one(&lines, "std")["version"], "99.0.5");
    assert!(sdkman.join("candidates/java/99.0.5.1+2-tem").is_dir());
}

/// A SDKMAN that installs a JDK, and a Gradle that lists a library only with that JDK, as the computer can have another.
fn sdkman_with_java(home: &Folder) -> std::path::PathBuf {
    home.file(
        "sdkman/bin/sdkman-init.sh",
        r#"sdk() {
  case "$1 $2" in
    "list java") echo ' | | 99.0.5 | tem | | 99.0.5-tem' ;;
    "install java") mkdir -p "$SDKMAN_DIR/candidates/java/$3/lib"; echo 'JAVA_VERSION="99.0.5"' >"$SDKMAN_DIR/candidates/java/$3/release"; echo zip >"$SDKMAN_DIR/candidates/java/$3/lib/src.zip" ;;
    "install gradle") mkdir -p "$SDKMAN_DIR/candidates/gradle/current/bin"; ln -s "$SDKMAN_DIR/../gradle-of-test" "$SDKMAN_DIR/candidates/gradle/current/bin/gradle" ;;
  esac
}
"#,
    );
    home.program(
        "gradle-of-test",
        "#!/bin/sh\nread -r version 2>/dev/null <\"$JAVA_HOME/release\"\n[ \"$version\" = 'JAVA_VERSION=\"99.0.5\"' ] || { echo 'Cannot find a Java installation' >&2; exit 1; }\nprintf 'SCRATCHCREW-LIB\\tio.demo\\tcore\\t1.0\\tdirect\\t\\t\\n'\n",
    )
}

/// A folder for `PATH` with only the programs that a test needs, as the computer can have a Java and a Gradle.
fn few_programs(home: &Folder) -> std::path::PathBuf {
    let bin = home.0.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for name in ["bash", "sh", "mkdir", "ln"] {
        let real = std::env::split_paths(&std::env::var_os("PATH").unwrap()).map(|folder| folder.join(name)).find(|path| path.is_file()).unwrap();
        std::os::unix::fs::symlink(real, bin.join(name)).unwrap();
    }
    bin
}

#[test]
fn the_first_jvm_build_has_the_jdk_and_the_build_tool_that_sdkman_installs() {
    for has_gradle in [true, false] {
        let (project, home) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
        project.file("build.gradle.kts", "java { toolchain { languageVersion = JavaLanguageVersion.of(99) } }");
        let gradle = sdkman_with_java(&home);
        let (sdkman, bin) = (home.0.join("sdkman"), few_programs(&home));
        let mut environment = vec![("HOME", home.0.as_path()), ("SDKMAN_DIR", sdkman.as_path()), ("PATH", bin.as_path()), ("SCRATCHCREW_BUILD_IN", project.0.as_path())];
        environment.extend(has_gradle.then_some(("SCRATCHCREW_GRADLE", gradle.as_path())));
        let lines = provider("jvm", &project, &environment);
        assert_eq!(one(&lines, "io.demo.core")["version"], "1.0", "a Gradle in the settings: {has_gradle}");
    }
}

#[test]
fn a_failed_jvm_build_runs_again_once_the_computer_has_another_jdk() {
    let (project, home) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    project.file("build.gradle.kts", "plugins { java }");
    let gradle = sdkman_with_java(&home);
    let (sdkman, bin) = (home.0.join("sdkman"), few_programs(&home));
    let environment = [
        ("HOME", home.0.as_path()),
        ("SDKMAN_DIR", sdkman.as_path()),
        ("PATH", bin.as_path()),
        ("SCRATCHCREW_GRADLE", gradle.as_path()),
        ("SCRATCHCREW_BUILD_IN", project.0.as_path()),
    ];
    let lines = provider("jvm", &project, &environment);
    assert!(one(&lines, "dependencies")["missing"].as_str().unwrap().contains("Cannot find a Java installation"));
    home.file("sdkman/candidates/java/99.0.5-tem/release", "JAVA_VERSION=\"99.0.5\"\n");
    let lines = provider("jvm", &project, &environment);
    assert_eq!(one(&lines, "io.demo.core")["version"], "1.0");
}

/// The value of the variable that a provider gets while the way to the web is closed.
const CLOSED: &str = r#"{"cause":{"kind":"refused"},"calls":3,"keys":3}"#;

/// A program of a test that writes each of its calls into the file `calls` beside it, and fails.
fn logged(folder: &Folder, name: &str) -> std::path::PathBuf {
    folder.program(name, &format!("#!/bin/sh\necho \"{name} $*\" >> \"{}\"\nexit 1\n", folder.0.join("calls").display()))
}

fn calls(folder: &Folder) -> String {
    std::fs::read_to_string(folder.0.join("calls")).unwrap_or_default()
}

#[test]
fn a_closed_web_stops_the_wrapper_and_the_installs_of_the_jvm_provider_and_an_open_one_does_not() {
    let (project, home) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    project.file("pom.xml", "<project><properties><maven.compiler.release>99</maven.compiler.release></properties></project>");
    project.file(".mvn/wrapper/maven-wrapper.properties", "distributionUrl=http://127.0.0.1:9/maven2/org/apache/maven/apache-maven/3.9.6/apache-maven-3.9.6-bin.zip\n");
    logged(&project, "mvnw");
    let log = project.0.join("calls");
    home.file("sdkman/bin/sdkman-init.sh", &format!("sdk() {{ echo \"sdk $*\" >> \"{}\"; }}\n", log.display()));
    let sdkman = home.0.join("sdkman");
    let open = [("HOME", home.0.as_path()), ("SDKMAN_DIR", sdkman.as_path()), ("SCRATCHCREW_BUILD_IN", project.0.as_path())];
    let closed = [open[0], open[1], open[2], ("SCRATCHCREW_WEB_CLOSED", Path::new(CLOSED))];
    let lines = provider("jvm", &project, &closed);
    assert_eq!(calls(&project), "", "no download of the wrapper, of a JDK or of Maven");
    let why = one(&lines, "dependencies")["missing"].as_str().unwrap().to_string();
    assert!(why.contains("downloads maven 3.9.6 first") && why.contains("closed"), "{why}");
    assert!(one(&lines, "maven-api")["missing"].is_string());
    provider("jvm", &project, &open);
    let tried = calls(&project);
    assert!(tried.contains("mvnw ") && !tried.contains("mvnw -o"), "{tried}");
    assert!(tried.contains("sdk list java") && tried.contains("sdk install maven 3.9.6"), "{tried}");
}

#[test]
fn a_closed_web_runs_the_jvm_build_offline_once_and_the_open_web_runs_it_again() {
    let (project, home) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    project.file("pom.xml", "<project></project>");
    let maven = logged(&home, "mvn");
    let sdkman = home.0.join("sdkman");
    let open = [("HOME", home.0.as_path()), ("SDKMAN_DIR", sdkman.as_path()), ("SCRATCHCREW_MVN", maven.as_path()), ("SCRATCHCREW_BUILD_IN", project.0.as_path())];
    let closed = [open[0], open[1], open[2], open[3], ("SCRATCHCREW_WEB_CLOSED", Path::new(CLOSED))];
    provider("jvm", &project, &closed);
    assert!(calls(&home).starts_with("mvn -o "), "{}", calls(&home));
    let once = calls(&home);
    provider("jvm", &project, &closed);
    assert_eq!(calls(&home), once, "an offline build that failed fails again while the way stays closed");
    provider("jvm", &project, &open);
    let after = calls(&home).strip_prefix(&once).unwrap().to_string();
    assert!(after.starts_with("mvn ") && !after.contains(" -o "), "the build with downloads runs once the way is open: {after}");
    // A Gradle wrapper that has its build tool runs offline too.
    let gradle = Folder::new("scratchcrew-providers");
    gradle.file("settings.gradle.kts", "");
    gradle.file("gradle/wrapper/gradle-wrapper.properties", "distributionUrl=https\\://services.gradle.org/distributions/gradle-9.1.0-bin.zip\n");
    home.file(".gradle/wrapper/dists/gradle-9.1.0-bin/abc/gradle-9.1.0/lib/gradle-core-api-9.1.0.jar", "jar");
    logged(&gradle, "gradlew");
    let closed = [open[0], open[1], ("SCRATCHCREW_BUILD_IN", gradle.0.as_path()), ("SCRATCHCREW_WEB_CLOSED", Path::new(CLOSED))];
    provider("jvm", &gradle, &closed);
    assert!(calls(&gradle).contains("--offline"), "{}", calls(&gradle));
}

#[test]
fn a_failed_download_of_one_go_module_does_not_stop_the_downloads_of_the_others() {
    let (project, modules, tools) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    for module in ["a", "b", "c"] {
        project.file(&format!("{module}/go.mod"), "module example.org/app\n\ngo 1.22\n");
    }
    // It says nothing about its failure, which is a failure all the same.
    let go = logged(&tools, "go");
    let list = Command::new(env!("CARGO_BIN_EXE_scratchcrew"))
        .args(["provider", "go", "list"])
        .arg(&project.0)
        .envs([("GOMODCACHE", modules.0.as_path()), ("SCRATCHCREW_GO", go.as_path()), ("SCRATCHCREW_BUILD_IN", project.0.as_path())])
        .env("SCRATCHCREW_STATE", project.0.join(".state"))
        .env("SCRATCHCREW_CACHE", project.0.join(".cache"))
        .output()
        .unwrap();
    assert!(!list.status.success());
    assert_eq!(calls(&tools).matches("go mod download").count(), 3);
}

#[test]
fn a_closed_web_skips_the_downloads_of_go_and_dotnet_and_keeps_what_the_computer_has() {
    let (project, modules, tools) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    project.file("go.mod", "module example.org/app\n\ngo 1.22\n\nrequire github.com/some/lib v1.2.0\n");
    project.file("App/App.csproj", "<Project><PropertyGroup><TargetFramework>net8.0</TargetFramework></PropertyGroup></Project>");
    modules.file("github.com/some/lib@v1.2.0/lib.go", "");
    let (go, dotnet, ilspy) = (logged(&tools, "go"), logged(&tools, "dotnet"), tools.program("ilspycmd", "#!/bin/sh\nexit 0\n"));
    // The reference pack is here, so no call asks nuget.org.
    tools.file("kit/packs/Microsoft.NETCore.App.Ref/8.0.3/ref/net8.0/System.Runtime.dll", "dll");
    let kit = tools.0.join("kit");
    let open = [
        ("GOMODCACHE", modules.0.as_path()),
        ("SCRATCHCREW_GO", go.as_path()),
        ("SCRATCHCREW_DOTNET", dotnet.as_path()),
        ("SCRATCHCREW_BUILD_IN", project.0.as_path()),
        ("DOTNET_ROOT", kit.as_path()),
        ("SCRATCHCREW_ILSPY", ilspy.as_path()),
    ];
    let closed = [open[0], open[1], open[2], open[3], open[4], open[5], ("SCRATCHCREW_WEB_CLOSED", Path::new(CLOSED))];
    let lines = provider("go", &project, &closed);
    assert!(one(&lines, "github.com/some/lib")["source"].is_string(), "a module of the cache comes in");
    provider("dotnet", &project, &closed);
    assert!(!calls(&tools).contains("mod download") && !calls(&tools).contains("restore"), "{}", calls(&tools));
    let command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"))
        .args(["provider", "go", "list"])
        .arg(&project.0)
        .envs(open)
        .env("SCRATCHCREW_STATE", project.0.join(".state"))
        .env("SCRATCHCREW_CACHE", project.0.join(".cache"))
        .output();
    assert!(!command.unwrap().status.success(), "the failed download of an open web is still a failure of the provider");
    provider("dotnet", &project, &open);
    assert!(calls(&tools).contains("go mod download") && calls(&tools).contains("dotnet restore"), "{}", calls(&tools));
}

#[test]
fn a_provider_gives_its_reason_apart_from_its_log_and_the_log_has_no_color_codes_in_a_pipe() {
    // Nothing listens at this address, and the library for the web logs its try.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    for (name, setting) in [("node", "SCRATCHCREW_NPM_REGISTRY"), ("rust", "SCRATCHCREW_CRATES_INDEX"), ("python", "SCRATCHCREW_PYPI_URL")] {
        let project = Folder::new("scratchcrew-provider");
        std::fs::create_dir(project.0.join("state")).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_scratchcrew"))
            .args(["provider", name, "resolve"])
            .args([project.0.as_os_str(), "left".as_ref(), "1.0.0".as_ref()])
            .env("SCRATCHCREW_STATE", project.0.join("state"))
            .env("SCRATCHCREW_CACHE", project.0.join("cache"))
            .env(setting, format!("http://127.0.0.1:{port}"))
            .env("RUST_LOG", "debug")
            .env_remove("NO_COLOR")
            .output()
            .unwrap();
        let (told, errors) = (String::from_utf8(output.stdout).unwrap(), String::from_utf8(output.stderr).unwrap());
        assert!(!output.status.success(), "{name}: {told}");
        assert!(errors.contains("DEBUG") && !errors.contains('\u{1b}'), "{name}: {errors}");
        let last: Value = serde_json::from_str(told.lines().last().unwrap_or_default()).unwrap();
        let reason = last["failed"].as_str().unwrap();
        assert!(reason.contains(&format!("127.0.0.1:{port}")) && !reason.contains("DEBUG"), "{name}: {reason}");
    }
}
