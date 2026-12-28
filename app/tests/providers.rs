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
        .env_remove("SCRATCHCREW_BUILD_IN");
    std::fs::create_dir_all(project.0.join(".state")).unwrap();
    for (key, value) in environment {
        command.env(key, value);
    }
    let output = command.output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn one<'a>(lines: &'a [Value], name: &str) -> &'a Value {
    lines.iter().find(|l| l["name"] == name).unwrap_or_else(|| panic!("no {name} in {lines:?}"))
}

#[test]
fn every_provider_is_silent_about_other_languages() {
    let project = Folder::new("scratchcrew-providers");
    project.file("README.md", "nothing here");
    for name in ["rust", "node", "python", "go", "jvm", "dotnet", "php", "lua", "ruby"] {
        assert!(provider(name, &project, &[]).is_empty(), "{name}");
    }
}

#[test]
fn rust_uses_the_lock_file_and_the_pinned_toolchain() {
    let (project, cargo, rustup) = (Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"), Folder::new("scratchcrew-providers"));
    project.file("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\nalias = { package = \"real\", version = \"1\" }\ngone = \"2\"\n");
    project.file(
        "Cargo.lock",
        "[[package]]\nname = \"app\"\nversion = \"0.1.0\"\n[[package]]\nname = \"real\"\nversion = \"1.2.3\"\nsource = \"registry+x\"\ndependencies = [\"deep 0.4.0\", \"gone\"]\n[[package]]\nname = \"deep\"\nversion = \"0.4.0\"\nsource = \"registry+x\"\n[[package]]\nname = \"gone\"\nversion = \"2.0.0\"\nsource = \"registry+x\"\n",
    );
    cargo.file("registry/src/index/real-1.2.3/src/lib.rs", "");
    cargo.file("registry/src/index/deep-0.4.0/src/lib.rs", "");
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
    project.file("node_modules/typed/package.json", r#"{"name":"typed","version":"1.4.0"}"#);
    project.file("node_modules/typed/dist/index.d.ts", "");
    project.file("node_modules/plain/package.json", r#"{"name":"plain","version":"1.0.1"}"#);
    project.file("node_modules/plain/index.js", "");
    project.file("node_modules/typescript/package.json", r#"{"name":"typescript","version":"5.4.2"}"#);
    project.file("node_modules/typescript/lib/lib.es5.d.ts", "");
    project.file("node_modules/typescript/lib/tsc.js", "");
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
    assert_eq!(one(&lines, "Assert.Lib")["direct"], true, "the package that a package without code brings in");
    assert_eq!(one(&lines, "Dep.Lib")["direct"], false);
    let related = provider_call("dotnet", "related", &project, &environment);
    assert_eq!((&one(&related, "Dep.Lib")["near"], &one(&related, "Dep.Lib")["direct"]), (&"Json.Lib".into(), &false.into()));
    assert!(related.iter().all(|l| l["name"] != "Json.Lib" && l["name"] != "Assert.Lib"), "only libraries next to the direct ones: {related:?}");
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
    assert_eq!(String::from_utf8_lossy(&caches.stdout).lines().collect::<Vec<_>>(), [own.to_str().unwrap(), shared.to_str().unwrap()]);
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
    assert_eq!(saved[0]["dlls"], serde_json::json!([place]));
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
fn maven_lists_a_project_with_modules_from_its_trees_and_fails_for_an_archive_that_did_not_come() {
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
    // Three calls, each with the repository that the provider reads. The status of the last one does not count.
    let common = format!("mvn -B -q -T 1 -Dmaven.repo.local={} org.apache.maven.plugins:maven-dependency-plugin:3.8.1", store.0.display());
    let expected = [
        format!("{common}:tree -DoutputType=json -DappendOutput=true -DoutputFile={}", project.0.join(".state/tree.json").display()),
        format!("{common}:collect -Dclassifier=sources"),
        format!("{}:resolve", common.replace(" -T 1 ", " -T 1 --fail-never ")),
    ];
    assert_eq!(called.lines().collect::<Vec<_>>(), expected, "the second list comes from the saved build");
    assert_eq!(again.len(), lines.len());
    // The name of a module goes to no repository, also with its own version, and also when a
    // platform manages the module. Another version asks for a published library.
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
    assert!(!worked && !said.contains("is a module of this project") && said.contains("127.0.0.1:9"), "{said}");
    // The short name of a module that a library of the build has too means the library.
    let (_, said) = resolve("core");
    assert!(!said.contains("is a module of this project"), "{said}");

    // The sources archive is enough: a compiled archive that did not come fails no build.
    let (lines, _, _, _, _, store) = run(&tree, &[all[0], all[2], all[3]]);
    assert_eq!(one(&lines, "org.one.core")["source"], store.0.join(all[0]).to_str().unwrap());
    // Without any archive of a library the build fails, and it is kept as failed.
    let (lines, again, called, _, _, store) = run(&tree, &all[..2]);
    let missing = one(&lines, "dependencies")["missing"].as_str().unwrap().to_string();
    assert!(missing.contains(&format!("got no archive of org.two:failureaccess:1 and of 1 more libraries into {}", store.0.display())), "{missing}");
    assert!(missing.contains("Maven said (a missing module of the project is no fault): [ERROR] Failed to execute goal on project app"), "{missing}");
    assert_eq!(called.lines().count(), 3, "a build that failed a moment ago does not run again: {called}");
    assert_eq!(one(&again, "dependencies")["missing"], missing.as_str());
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
    let start = format!("-B -q -T 1 -Dmaven.repo.local={} ", store.display());
    assert_eq!(one(&provider("jvm", &project, &closed), "org.one.core")["direct"], true);
    let offline = calls(&home);
    assert!(
        offline.lines().count() == 3
            && offline.lines().all(|call| call.starts_with(&format!("mvn -o {start}")) || call.starts_with(&format!("mvn -o {}", start.replace(" -T 1 ", " -T 1 --fail-never ")))),
        "{offline}"
    );
    provider("jvm", &project, &closed);
    assert_eq!(calls(&home), offline, "the build stays the current one while the way is closed");
    provider("jvm", &project, &open);
    let with_downloads = calls(&home).strip_prefix(&offline).unwrap().to_string();
    assert!(with_downloads.lines().count() == 3 && !with_downloads.contains(" -o "), "a build with downloads can tell more: {with_downloads}");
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
    assert!(api["fetch"].as_str().unwrap().ends_with("candidates/gradle/9.1.0/lib"));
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
    let lines = provider("ruby", &project, &environment);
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

    let related = provider_call("ruby", "related", &project, &environment);
    assert_eq!(related.len(), 1, "{related:?}");
    assert_eq!((&related[0]["name"], &related[0]["near"]), (&"active-tool".into(), &"native".into()));
    let origins = provider_call("ruby", "origins", &project, &environment);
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
        provider("ruby", &project, &[("HOME", home.0.as_path()), ("SCRATCHCREW_RUBY", ruby)])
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
        one(&provider("ruby", &project, &environment), "own")["version"].as_str().unwrap().to_string()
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
