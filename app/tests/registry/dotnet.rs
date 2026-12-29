//! Packages from NuGet.

use std::process::Command;

use scratchcrew_testing::Folder;
use serde_json::Value;

use super::{Registry, resolve};

#[test]
fn dotnet_gets_a_package_from_nuget() {
    let (tree, cache, feed, packages, tools) = (
        Folder::new("scratchcrew-registry"),
        Folder::new("scratchcrew-registry"),
        Folder::new("scratchcrew-registry"),
        Folder::new("scratchcrew-registry"),
        Folder::new("scratchcrew-registry"),
    );
    let ilspy = tools.program("ilspycmd", "#!/bin/sh\nexit 0\n");
    let (address, folder, decompiler) = (feed.url(), packages.0.to_str().unwrap().to_string(), ilspy.to_str().unwrap().to_string());
    let environment = [("SCRATCHCREW_NUGET_URL", address.as_str()), ("NUGET_PACKAGES", folder.as_str()), ("SCRATCHCREW_ILSPY", decompiler.as_str())];
    tree.file("App/App.csproj", "<Project><PropertyGroup><TargetFramework>net8.0</TargetFramework></PropertyGroup></Project>");
    feed.file("demo.lib/index.json", r#"{"versions": ["1.0.0", "2.0.0-beta"]}"#);
    feed.zip("demo.lib/1.0.0/demo.lib.1.0.0.nupkg", &[("lib/net9.0/Demo.Lib.dll", "new"), ("lib/net6.0/Demo.Lib.dll", "fits"), ("lib/netstandard2.0/Demo.Lib.dll", "old")]);
    feed.zip("source.only/1.0.0/source.only.1.0.0.nupkg", &[("contentFiles/cs/any/Helper.cs", "class Helper {}")]);

    // The newest stable version, and the libraries for the framework of the project.
    let answer = resolve("dotnet", &tree, &cache, &["Demo.Lib"], &environment);
    assert_eq!(answer.one()["version"], "1.0.0");
    let dlls: Vec<String> = serde_json::from_str(answer.one()["fetch"].as_str().unwrap()).unwrap();
    assert!(dlls.len() == 1 && dlls[0].ends_with("lib/net6.0/Demo.Lib.dll"), "{dlls:?}");
    // A source package gives its source files.
    let answer = resolve("dotnet", &tree, &cache, &["Source.Only/1.0.0"], &environment);
    assert_eq!(answer.read("contentFiles/cs/any/Helper.cs"), "class Helper {}");
    let answer = resolve("dotnet", &tree, &cache, &["Absent.Package"], &environment);
    assert!(!answer.ok && answer.errors.contains("nuget.org has no package Absent.Package"), "{}", answer.errors);

    // An installed package counts before nuget.org, also one in a fallback folder of NuGet.
    let shared = Folder::new("scratchcrew-registry");
    let dll = shared.file("inst.lib/3.0.0/lib/net8.0/Inst.Lib.dll", "dll");
    let fallback = format!("/no/such/folder;{}", shared.0.display());
    let answer = resolve("dotnet", &tree, &cache, &["Inst.Lib/3.0.0"], &[environment[0], environment[1], environment[2], ("NUGET_FALLBACK_PACKAGES", fallback.as_str())]);
    let dlls: Vec<std::path::PathBuf> = serde_json::from_str(answer.one()["fetch"].as_str().unwrap()).unwrap();
    assert_eq!(dlls, [dll]);
}

/// A project that targets an older .NET than the SDK has gets the reference pack of its framework
/// from nuget.org during a build, and keeps it for later lists.
#[test]
fn dotnet_gets_the_reference_pack_of_an_older_framework_during_a_build() {
    let (tree, cache, feed, kit, tools) = (
        Folder::new("scratchcrew-registry"),
        Folder::new("scratchcrew-registry"),
        Folder::new("scratchcrew-registry"),
        Folder::new("scratchcrew-registry"),
        Folder::new("scratchcrew-registry"),
    );
    let ilspy = tools.program("ilspycmd", "#!/bin/sh\nexit 0\n");
    let dotnet = tools.program("dotnet", "#!/bin/sh\nexit 0\n");
    kit.file("packs/Microsoft.NETCore.App.Ref/10.0.1/ref/net10.0/System.Runtime.dll", "dll");
    // A framework that never existed, so that no .NET of this computer has it.
    tree.file("App/App.csproj", "<Project><PropertyGroup><TargetFramework>net1.7</TargetFramework></PropertyGroup></Project>");
    feed.file("microsoft.netcore.app.ref/index.json", r#"{"versions": ["1.7.10", "1.7.11", "9.0.0"]}"#);
    feed.zip("microsoft.netcore.app.ref/1.7.11/microsoft.netcore.app.ref.1.7.11.nupkg", &[("ref/net1.7/System.Runtime.dll", "dll"), ("ref/net1.7/System.Net.Http.dll", "dll")]);
    let std = |build: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
        command
            .args(["provider", "dotnet"])
            .arg("list")
            .arg(&tree.0)
            .env("SCRATCHCREW_CACHE", cache.0.join("cache"))
            .env("SCRATCHCREW_STATE", cache.0.join("state"))
            .env_remove("SCRATCHCREW_BUILD_IN");
        command
            .env("DOTNET_ROOT", &kit.0)
            .env("SCRATCHCREW_ILSPY", &ilspy)
            .env("SCRATCHCREW_DOTNET", &dotnet)
            .env("SCRATCHCREW_NUGET_URL", feed.url())
            .env("SCRATCHCREW_REGISTRIES_ARE_PUBLIC", "1");
        if build {
            command.env("SCRATCHCREW_BUILD_IN", &tree.0);
        }
        std::fs::create_dir_all(cache.0.join("state")).unwrap();
        let output = command.output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let lines: Vec<Value> = String::from_utf8_lossy(&output.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        lines.into_iter().find(|l| l["name"] == "std").unwrap()
    };
    assert!(std(false)["download"].as_str().unwrap().contains("scratchcrew index --build"), "the provider names the way");
    let built = std(true);
    assert_eq!(built["version"], "1.7.11", "the newest pack of the framework: {built}");
    assert!(built["fetch"].as_str().unwrap().contains("System.Net.Http.dll"));
    assert_eq!(std(false)["version"], "1.7.11", "the pack stays for a list without a build");
}
