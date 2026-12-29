//! The version that the provider `dotnet` gives a package of NuGet. The index keeps one copy of a
//! version for all repositories, and a feed in a folder can hold a build of one work tree under the
//! name and the version of another package.

use std::path::Path;
use std::process::{Command, Output};

use scratchcrew_testing::Folder;
use serde_json::{Value, json};

const NUGET: &str = "https://api.nuget.org/v3/index.json";

struct Bed {
    packages: Folder,
    state: Folder,
    tools: Folder,
}

impl Bed {
    fn new() -> Bed {
        let bed = Bed { packages: folder(), state: folder(), tools: folder() };
        bed.tools.program("ilspycmd", "#!/bin/sh\nexit 0\n");
        bed
    }

    /// The arguments are the call and what it needs, such as `list TREE`.
    fn output(&self, call: &[&str], build: Option<&Folder>) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
        command.args(["provider", "dotnet"]).args(call);
        command.env("SCRATCHCREW_STATE", &self.state.0).env("SCRATCHCREW_CACHE", &self.state.0).env("NUGET_PACKAGES", &self.packages.0);
        command.env("SCRATCHCREW_ILSPY", self.tools.0.join("ilspycmd")).env("SCRATCHCREW_DOTNET", self.tools.0.join("dotnet")).env_remove("NUGET_FALLBACK_PACKAGES");
        command.env("SCRATCHCREW_NUGET_URL", "file:///no/such/registry");
        match build {
            Some(build) => command.env("SCRATCHCREW_BUILD_IN", &build.0),
            None => command.env_remove("SCRATCHCREW_BUILD_IN"),
        };
        command.output().unwrap()
    }

    fn call(&self, tree: &Folder, call: &[&str], build: Option<&Folder>) -> Vec<Value> {
        let output = self.output(&[&call[..1], &[tree.0.to_str().unwrap()], &call[1..]].concat(), build);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        scratchcrew_testing::answer_of_registry(&String::from_utf8(output.stdout).unwrap())
    }

    /// The package `Lib` 1.0.0 as NuGet installs it from a source.
    fn install(&self, source: &str, content: &str) {
        self.packages.file("lib/1.0.0/lib/net8.0/Lib.dll", content);
        self.packages.file("lib/1.0.0/.nupkg.metadata", &json!({"version": 2, "contentHash": content, "source": source}).to_string());
    }

    /// A work tree that uses `Lib`, and that a restore ran in.
    fn restored(&self) -> Folder {
        let tree = project();
        tree.file("App/obj/project.assets.json", &assets(&self.packages.0));
        tree
    }
}

fn folder() -> Folder {
    Folder::new("scratchcrew-dotnet")
}

fn project() -> Folder {
    let tree = folder();
    tree.file(
        "App/App.csproj",
        "<Project><PropertyGroup><TargetFramework>net8.0</TargetFramework></PropertyGroup><ItemGroup><PackageReference Include=\"Lib\" Version=\"1.0.0\" /></ItemGroup></Project>",
    );
    tree
}

fn assets(packages: &Path) -> String {
    json!({
        "packageFolders": {packages.to_str().unwrap(): {}},
        "targets": {"net8.0": {"Lib/1.0.0": {"type": "package", "compile": {"lib/net8.0/Lib.dll": {}}}}},
        "libraries": {"Lib/1.0.0": {"path": "lib/1.0.0"}},
        "projectFileDependencyGroups": {"net8.0": ["Lib >= 1.0.0"]}
    })
    .to_string()
}

/// The version of `Lib` in an answer, and whether it is one of its work tree.
fn lib(lines: &[Value]) -> (String, bool) {
    let library = lines.iter().find(|l| l["name"] == "Lib").unwrap();
    (library["version"].as_str().unwrap().into(), library["of_tree"] == true)
}

#[test]
fn only_a_package_of_a_public_site_or_of_the_lock_file_is_one_for_all_work_trees() {
    let bed = Bed::new();
    let tree = bed.restored();
    let mut versions = Vec::new();
    for (source, content, is_release, of_tree) in [
        (NUGET, "one", true, false),
        ("https://www.nuget.org/api/v2/", "one", true, false),
        ("https://feed.example.org/index.json", "one", false, false),
        ("https://feed.example.org/index.json", "two", false, false),
        ("/work/feed", "three", false, true),
        ("/work/feed", "four", false, true),
        ("http://localhost:5000/index.json", "five", false, true),
        ("/usr/share/dotnet/sdk/9.0.321/FSharp/library-packs", "six", false, false),
        ("/usr/share/dotnet-feed", "seven", false, true),
        ("", "", false, true),
    ] {
        bed.install(source, content);
        let listed = lib(&bed.call(&tree, &["list"], None));
        assert_eq!((listed.0 == "1.0.0", listed.0.starts_with("1.0.0"), listed.1), (is_release, true, of_tree), "{source} {content}: {listed:?}");
        for asked in ["Lib", "Lib@1.0.0", &format!("Lib@{}", listed.0)] {
            assert_eq!(lib(&bed.call(&tree, &["resolve", asked], None)), listed, "{source} {content}: {asked}");
        }
        versions.push(listed.0);
    }
    versions.sort();
    versions.dedup();
    assert_eq!(versions.len(), 9, "each content has a version of its own: {versions:?}");
    // Another work tree reads the checksum in the lock file, so it knows this content.
    bed.install("/work/feed", "three");
    tree.file("App/packages.lock.json", &json!({"version": 1, "dependencies": {"net8.0": {"Lib": {"type": "Direct", "resolved": "1.0.0", "contentHash": "three"}}}}).to_string());
    assert!(!lib(&bed.call(&tree, &["list"], None)).1);
    // A package without the file of its origin can be from any place.
    std::fs::remove_file(bed.packages.0.join("lib/1.0.0/.nupkg.metadata")).unwrap();
    assert!(lib(&bed.call(&tree, &["list"], None)).1);
}

/// The index stores such a text and shows it to models.
#[test]
fn a_text_that_was_cut_has_no_part_of_a_login() {
    let password = "Z".repeat(60);
    for before in (0..420).step_by(20) {
        let bed = Bed::new();
        let fails = format!("#!/bin/sh\necho 'error {} https://somebody:{password}@feed.example/index.json' >&2\nexit 1\n", "a".repeat(before));
        bed.tools.program("dotnet", &fails);
        bed.tools.program("ilspycmd", &fails);
        let (tree, build, target) = (project(), project(), folder());
        let [tree, target] = [&tree, &target].map(|folder| folder.0.to_str().unwrap());
        for output in [bed.output(&["list", tree], Some(&build)), bed.output(&["fetch", r#"["/a/Lib.dll"]"#, target], None)] {
            let text = [output.stdout, output.stderr].map(|part| String::from_utf8(part).unwrap()).concat();
            assert!(text.contains(": error "), "the answer has the output of the tool: {text}");
            assert!(!text.contains("ZZ") && !text.contains("somebody"), "{before}: {text}");
        }
    }
}

#[test]
fn a_local_package_of_the_last_restore_does_not_reach_another_work_tree() {
    for (source, reaches) in
        [("/work/feed", false), ("/usr/lib/dotnet/library-packs", true), ("http://10.0.0.7/index.json", false), ("https://feed.example.org/index.json", true), (NUGET, true)]
    {
        let bed = Bed::new();
        bed.install(source, "one");
        let answer = bed.tools.file("assets.json", &assets(&bed.packages.0));
        bed.tools.program("dotnet", &format!("#!/bin/sh\nmkdir -p obj && cp '{}' obj/project.assets.json\n", answer.display()));
        let (one, two, build) = (project(), project(), project());
        let missing = |lines: Vec<Value>| lines.iter().find(|l| l["name"] == "Lib").unwrap()["missing"].is_string();
        assert!(!missing(bed.call(&one, &["list"], Some(&build))), "{source}: the work tree of the restore");
        assert!(!missing(bed.call(&one, &["list"], None)), "{source}: the same work tree without a restore");
        assert_eq!(missing(bed.call(&two, &["list"], None)), !reaches, "{source}: another work tree");
    }
}
