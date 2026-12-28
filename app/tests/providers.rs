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
    for name in ["rust", "node", "python", "go", "jvm", "dotnet"] {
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
    let shared = Folder::new("scratchcrew-providers");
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
        "packageFolders": {packages.0.to_str().unwrap(): {}, shared.0.to_str().unwrap(): {}},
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
    // The key holds the file below a packages folder, and the folders of the restore.
    let key = package["fetch"].as_str().unwrap();
    let mut folders = [packages.0.clone(), shared.0.clone()];
    folders.sort();
    assert_eq!(serde_json::from_str::<Value>(key).unwrap(), serde_json::json!({"folders": folders, "files": ["json.lib/13.0.1/lib/net6.0/Json.Lib.dll"]}));
    let fetch = |key: &str| {
        let out = Folder::new("scratchcrew-providers");
        let done = Command::new(env!("CARGO_BIN_EXE_scratchcrew")).args(["provider", "dotnet", "fetch", key]).arg(&out.0).env("SCRATCHCREW_ILSPY", &ilspy).output().unwrap();
        let args = std::fs::read_to_string(tools.0.join("args")).unwrap_or_default();
        (done.status.success(), out, args.lines().last().unwrap_or_default().to_string(), String::from_utf8_lossy(&done.stderr).into_owned())
    };
    let (worked, out, args, _) = fetch(key);
    // The namespace folders lie at the top of the copy, as the packages of Java do.
    assert!(worked && out.0.join("Json/Lib/FromDll.cs").is_file());
    assert!(args.contains("--nested-directories") && args.ends_with(dll.to_str().unwrap()), "{args}");
    // An older scratchcrew wrote the key as a list of paths.
    let (worked, _, args, _) = fetch(&serde_json::json!([dll]).to_string());
    assert!(worked && args.ends_with(dll.to_str().unwrap()), "{args}");
    // The package moves to the folder that the workers share when its worker ends. The same key
    // and the same file of the restore find it there.
    let moved = shared.0.join("json.lib/13.0.1");
    std::fs::create_dir_all(moved.parent().unwrap()).unwrap();
    std::fs::rename(packages.0.join("json.lib/13.0.1"), &moved).unwrap();
    let (worked, _, args, _) = fetch(key);
    assert!(worked && args.ends_with(moved.join("lib/net6.0/Json.Lib.dll").to_str().unwrap()), "{args}");
    assert_eq!(one(&provider("dotnet", &project, &environment), "Json.Lib")["fetch"], key);
    // A package that is nowhere fails with a reason, and starts no decompiler.
    std::fs::remove_dir_all(&moved).unwrap();
    let (worked, _, after, said) = fetch(key);
    assert!(!worked && after == args && said.contains("the compiled files of the library are gone"), "{said}");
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
    let maven = home.program("mvn", "#!/bin/sh\nexit 0\n");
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
