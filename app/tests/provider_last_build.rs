//! A work tree without a build of its own gets the libraries of the last build of the repository. If its build files
//! are others, the list says so for each library, with the version that the build files name if that is known.

use std::path::Path;
use std::process::Command;

use scratchcrew_testing::Folder;
use serde_json::{Value, json};

/// The answers of a provider for a work tree. All calls of one test have the state of one repository.
fn call(home: &Folder, provider: &str, call: &[&str], tree: &Path, build_in: Option<&Path>) -> Vec<Value> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
    command.args(["provider", provider, call[0]]).arg(tree).args(&call[1..]).env_clear();
    command.env("PATH", "/usr/bin:/bin").env("HOME", home.join("home")).env("SCRATCHCREW_STATE", home.join("state")).env("SCRATCHCREW_CACHE", home.join("cache"));
    command.env("NUGET_PACKAGES", home.join("packages")).env("SCRATCHCREW_DOTNET", home.join("dotnet")).env("SCRATCHCREW_MAVEN_REPOSITORIES", "");
    if let Some(folder) = build_in {
        command.env("SCRATCHCREW_BUILD_IN", folder);
    }
    let output = command.output().unwrap();
    assert!(output.status.success(), "{provider}: {}", String::from_utf8_lossy(&output.stderr));
    scratchcrew_testing::answers(&String::from_utf8_lossy(&output.stdout))
}

/// What the list says of the library `name` about another build.
fn word(lines: &[Value], name: &str) -> Value {
    lines.iter().find(|line| line["name"] == name).unwrap_or_else(|| panic!("no {name}: {lines:?}"))["other_build"].clone()
}

fn project(left: &str) -> String {
    format!(
        r#"<Project><PropertyGroup><TargetFramework>net8.0</TargetFramework></PropertyGroup><ItemGroup>
        <PackageReference Include="Left" Version="{left}" /><PackageReference Include="Right" Version="$(Right)" /></ItemGroup></Project>"#
    )
}

#[test]
fn a_tree_of_dotnet_with_other_project_files_says_which_version_they_name() {
    let (home, main, same, other) = (Folder::new("scratchcrew-last"), Folder::new("scratchcrew-last"), Folder::new("scratchcrew-last"), Folder::new("scratchcrew-last"));
    std::fs::create_dir_all(home.join("state")).unwrap();
    for (tree, left) in [(&main, "1.0"), (&same, "1.0"), (&other, "2.0")] {
        tree.file("App/App.csproj", &project(left));
    }
    let package =
        |name: &str| (format!("{name}/1.0.0"), json!({"type": "package", "compile": {format!("lib/{name}.dll"): {}}}), json!({"path": format!("{}/1.0.0", name.to_lowercase())}));
    let (mut targets, mut libraries) = (serde_json::Map::new(), serde_json::Map::new());
    for (key, target, library) in ["Left", "Right", "Below"].map(package) {
        home.file(&format!("packages/{}/lib/{}.dll", library["path"].as_str().unwrap(), key.split('/').next().unwrap()), "dll");
        targets.insert(key.clone(), target);
        libraries.insert(key, library);
    }
    let folder = home.join("packages");
    let assets = json!({
        "packageFolders": {folder.to_str().unwrap(): {}}, "targets": {"net8.0": targets}, "libraries": libraries,
        "projectFileDependencyGroups": {"net8.0": ["Left >= 1.0.0", "Right >= 1.0.0"]}
    });
    let written = home.file("assets.json", &assets.to_string());
    home.program("dotnet", &format!("#!/bin/sh\n[ \"$1\" = restore ] || exit 0\nfor file in $(find . -name '*.csproj'); do mkdir -p \"$(dirname \"$file\")/obj\"; cp '{}' \"$(dirname \"$file\")/obj/project.assets.json\"; done\n", written.display()));

    let copy = Folder::new("scratchcrew-last");
    copy.file("App/App.csproj", &project("1.0"));
    let built = call(&home, "dotnet", &["list"], &main.0, Some(&copy.0));
    assert_eq!(word(&built, "Left"), Value::Null, "the tree of the build");
    assert_eq!(word(&call(&home, "dotnet", &["list"], &same.0, None), "Left"), Value::Null, "the same project files");
    let found = call(&home, "dotnet", &["list"], &other.0, None);
    assert_eq!(["Left", "Right", "Below"].map(|name| word(&found, name)), [json!({"named": "2.0.0"}), json!({}), json!({})]);
    assert!(found.iter().filter(|line| line["standard"] == true || line["name"] == "").all(|line| line["other_build"].is_null()), "{found:?}");
    std::fs::create_dir_all(other.join("App/obj")).unwrap();
    std::fs::copy(&written, other.join("App/obj/project.assets.json")).unwrap();
    assert_eq!(word(&call(&home, "dotnet", &["list"], &other.0, None), "Left"), Value::Null, "a restore of its own");
}

#[test]
fn a_tree_of_gradle_or_python_with_other_build_files_says_so() {
    let (home, tree) = (Folder::new("scratchcrew-last"), Folder::new("scratchcrew-last"));
    let sources = home.file("lib-sources.jar", "");
    let library = json!({"group": "io.demo", "artifact": "lib", "version": "1.0", "direct": true, "sources": sources});
    home.file("state/resolved.json", &json!({"tree": tree.0, "stamp": "of other files", "libraries": [library]}).to_string());
    tree.file("build.gradle", "dependencies { implementation \"io.demo:lib:$version\" }\n");
    assert_eq!(word(&call(&home, "jvm", &["list"], &tree.0, None), "io.demo.lib"), json!({}));

    let package = |name: &str| {
        home.file(&format!("site/{name}/__init__.py"), "");
        let info = home.file(&format!("site/{name}-1.0.dist-info/METADATA"), &format!("Name: {name}\nVersion: 1.0\n"));
        json!({"name": name, "version": "1.0", "info": info.parent().unwrap(), "exact": {"version": "1.0", "of_tree": false, "public": true},
            "own": false, "about": {"name": name, "version": "1.0"}, "parts": [name]})
    };
    home.file(
        "state/python-packages.json",
        &json!({"tree": tree.0, "build_files": "of other files", "packages": [package("left"), package("right"), package("below")], "failed": null}).to_string(),
    );
    tree.file("requirements.txt", "left==2.0\nright==1.0\n");
    let found = call(&home, "python", &["list"], &tree.0, None);
    assert_eq!(["left", "right", "below"].map(|name| word(&found, name)), [json!({"named": "2.0"}), Value::Null, json!({})]);
}
