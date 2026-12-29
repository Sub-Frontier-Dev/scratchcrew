//! A work tree without a build of its own gets the libraries of the last build of the repository. If its build files
//! are others, the list says so for each library, with the version that the build files name if that is known. The same
//! holds for a tree whose own installation or lock file is older than its build files.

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
    assert_eq!(word(&call(&home, "dotnet", &["list"], &other.0, None), "Left"), json!({"named": "2.0", "is_own": true}), "an old restore of its own");
    other.file("App/App.csproj", &project("1.0"));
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

/// A project of one package manager with one library: how its build file asks for a version, and what the tool wrote.
struct Kind {
    provider: &'static str,
    library: &'static str,
    /// The build file, with RANGE for what it asks for.
    manifest: (&'static str, &'static str),
    /// The lock file, with VERSION for the version in it.
    lock: (&'static str, &'static str),
    /// What an installation of 1.2.0 left.
    installed: &'static [(&'static str, &'static str)],
    /// Ranges that allow 1.2.0, and ranges that do not.
    ranges: [&'static [&'static str]; 2],
}

const KINDS: [Kind; 6] = [
    Kind {
        provider: "node",
        library: "left",
        manifest: ("package.json", r#"{"name":"p","dependencies":{"left":"RANGE"}}"#),
        lock: ("package-lock.json", r#"{"packages":{"":{"name":"p"},"node_modules/left":{"version":"VERSION"}}}"#),
        installed: &[
            ("node_modules/left/package.json", r#"{"name":"left","version":"1.2.0"}"#),
            ("node_modules/.package-lock.json", r#"{"packages":{"node_modules/left":{"version":"1.2.0"}}}"#),
        ],
        ranges: [&["1.2.0", "^1.0.0", "1.x", "<=1.2", "github:owner/left", "workspace:*"], &["2.0.0", "^2.0.0", "~1.3", ">1.2"]],
    },
    Kind {
        provider: "python",
        library: "left",
        manifest: ("pyproject.toml", "[project]\nname = 'p'\ndependencies = ['leftRANGE']\n"),
        lock: ("uv.lock", "[[package]]\nname = 'left'\nversion = 'VERSION'\nsource = { registry = 'https://pypi.org/simple' }\n"),
        installed: &[
            (".venv/pyvenv.cfg", "version = 3.12.0\n"),
            (".venv/lib/python3.12/site-packages/left.py", ""),
            (".venv/lib/python3.12/site-packages/left-1.2.0.dist-info/METADATA", "Name: left\nVersion: 1.2.0\n"),
            (".venv/lib/python3.12/site-packages/left-1.2.0.dist-info/RECORD", "left.py,,\n"),
        ],
        ranges: [
            &["==1.2.0", "[extra]>=1.0,<2", "", ">=2; sys_platform == \"win32\"", "==9.0; python_version < \"3.8\"", " @ https://example.org/left.whl"],
            &["==2.0.0", ">=1.3", "~=1.3.0"],
        ],
    },
    Kind {
        provider: "php",
        library: "own/left",
        manifest: ("composer.json", r#"{"require":{"own/left":"RANGE"}}"#),
        lock: ("composer.lock", r#"{"packages":[{"name":"own/left","version":"VERSION"}]}"#),
        installed: &[],
        ranges: [&["1.2.0", "^1.0 || ^2.0", "dev-main as 3.0.0", "~1.2", "^2.0@dev"], &["2.0.0", "^2.0", "1.3.*"]],
    },
    Kind {
        provider: "ruby",
        library: "left",
        manifest: ("Gemfile", "source 'https://rubygems.org'\ngem 'left', 'RANGE', require: false\n# gem 'left', '9.0'\n"),
        lock: ("Gemfile.lock", "GEM\n  remote: https://rubygems.org/\n  specs:\n    left (VERSION)\n\nDEPENDENCIES\n  left\n"),
        installed: &[],
        ranges: [&["1.2.0", "~> 1.0", ">= 1', '< 2"], &["2.0.0", "~> 1.3", ">= 1', '< 1.1"]],
    },
    Kind {
        provider: "rust",
        library: "left",
        manifest: ("Cargo.toml", "[package]\nname = 'p'\n[dependencies]\nleft = 'RANGE'\n"),
        lock: (
            "Cargo.lock",
            "[[package]]\nname = 'p'\nversion = '0.1.0'\n[[package]]\nname = 'left'\nversion = 'VERSION'\nsource = 'registry+https://github.com/rust-lang/crates.io-index'\n",
        ),
        installed: &[],
        ranges: [&["1.0", "=1.2.0", ">=1, <2", "<=1.2"], &["=2.0.0", "2.0", "1.3", ">1.2"]],
    },
    Kind {
        provider: "dotnet",
        library: "Left",
        manifest: ("App.csproj", r#"<Project><ItemGroup><PackageReference Include="Left" Version="RANGE" /></ItemGroup></Project>"#),
        lock: ("packages.lock.json", r#"{"dependencies":{"net8.0":{"Left":{"type":"Direct","resolved":"VERSION"}}}}"#),
        installed: &[(
            "obj/project.assets.json",
            r#"{"packageFolders":{"PACKAGES":{}},"targets":{"net8.0":{"Left/1.2.0":{"type":"package"}}},"libraries":{"Left/1.2.0":{"path":"left/1.2.0"}},"projectFileDependencyGroups":{"net8.0":["Left >= 1.1.0"]},
            "project":{"frameworks":{"net8.0":{"dependencies":{"Left":{"version":"[1.1.0, )"}}}}}}"#,
        )],
        ranges: [&["1.2.0", "1.1", "[1.0,2.0)", "1.*", "$(Unknown)", "9.0.$(Unknown)"], &["2.0.0", "1.0.5", "[1.3,2.0)"]],
    },
];

/// Nobody installed the libraries again after the change of a build file, or nobody brought the lock file up to date.
#[test]
fn a_tree_with_an_installation_or_a_lock_file_older_than_its_build_files_says_so() {
    for Kind { provider, library, manifest, lock, installed, ranges: [fitting, refused] } in KINDS {
        let (home, tree) = (Folder::new("scratchcrew-last"), Folder::new("scratchcrew-last"));
        std::fs::create_dir_all(home.join("packages/left/1.2.0")).unwrap();
        let packages = home.join("packages").display().to_string();
        installed.iter().for_each(|(file, text)| drop(tree.file(file, &text.replace("PACKAGES", &packages))));
        let said = |range: &str, locked: &str| {
            tree.file(manifest.0, &manifest.1.replace("RANGE", range));
            tree.file(lock.0, &lock.1.replace("VERSION", locked));
            word(&call(&home, provider, &["list"], &tree.0, None), library)
        };
        for range in fitting {
            assert_eq!(said(range, "1.2.0"), Value::Null, "{provider}: {range} allows the version");
        }
        for range in refused {
            assert_eq!(said(range, "1.2.0")["is_own"], true, "{provider}: {range} does not allow the version");
        }
        assert_eq!(said(refused[0], "1.2.0")["named"], "2.0.0", "{provider}: the version of the build file");
        if !installed.is_empty() {
            assert_eq!(said(fitting[0], "1.3.0"), json!({"named": "1.3.0", "is_own": true}), "{provider}: only the lock file changed");
        }
    }
}

/// The versions for a whole solution.
const CENTRAL: (&str, &str) = ("Directory.Packages.props", r#"<Project><ItemGroup><PackageVersion Include="Left" Version="9.0.0" /></ItemGroup></Project>"#);

/// Other manifests of a repository tell nothing about the installation, and a setting can replace a version.
#[test]
fn a_manifest_that_the_installation_does_not_come_from_refuses_nothing() {
    for (provider, library, more) in [
        ("node", "left", &[("examples/one/package.json", r#"{"name":"one","dependencies":{"left":"^9.0.0"}}"#)][..]),
        ("node", "left", &[("package.json", r#"{"name":"p","dependencies":{"left":"^9.0.0"},"overrides":{"left":"1.2.0"}}"#)]),
        ("node", "left", &[("package.json", r#"{"name":"p","peerDependencies":{"left":"^9.0.0"}}"#)]),
        ("python", "left", &[("docs/requirements.txt", "left==9.0\n")]),
        ("python", "left", &[("requirements-old.txt", "left==9.0\n"), ("requirements.txt", "left==1.2.0 --hash=sha256:00\n")]),
        ("python", "left", &[("pyproject.toml", "[project]\nname = 'p'\ndependencies = ['left>=1.0']\n"), ("requirements-min.txt", "left==1.0\n")]),
        ("python", "left", &[("pyproject.toml", "[project]\nname = 'p'\n[dependency-groups]\ndocs = ['left>=1.0']\n"), ("requirements-docs.txt", "left==1.0\n")]),
        ("python", "left", &[("pyproject.toml", "[project]\nname = 'p'\n"), ("requirements-docs.txt", "left==9.0\n")]),
        ("rust", "left", &[("fixtures/one/Cargo.toml", "[package]\nname = 'one'\n[dependencies]\nleft = '9.0'\n")]),
        ("rust", "left", &[("Cargo.toml", "[package]\nname = 'p'\n[workspace.dependencies]\nleft = '9.0'\n")]),
        ("ruby", "left", &[("Gemfile", "if ENV['OLD']\n  gem 'left', '9.0'\nelse\n  gem 'left', '1.2.0'\nend\n")]),
        ("ruby", "left", &[("Gemfile", "if ENV['OLD']\n  gem 'left', '9.0'\nend\n")]),
        ("ruby", "left", &[("Gemfile", "gem 'left', '9.0' if ENV['OLD']\n")]),
        ("ruby", "left", &[("p.gemspec", "Gem::Specification.new do |s|\n  s.add_dependency 'left', '~> 9.0'\nend\n")]),
        ("dotnet", "Left", &[("App.csproj", "<Project/>"), CENTRAL]),
        ("dotnet", "Left", &[("App.csproj", r#"<Project><ItemGroup><PackageReference Include="Left" VersionOverride="1.2.0" /></ItemGroup></Project>"#), CENTRAL]),
        (
            "dotnet",
            "Left",
            &[("App.csproj", r#"<Project><ItemGroup><PackageReference Include="Left"><VersionOverride>1.2.0</VersionOverride></PackageReference></ItemGroup></Project>"#), CENTRAL],
        ),
        (
            "dotnet",
            "Left",
            &[("App.csproj", r#"<Project><ItemGroup><PackageReference Include="Left" Version="9.0.0" /><PackageReference Update="Left" Version="1.2.0" /></ItemGroup></Project>"#)],
        ),
        ("dotnet", "Left", &[("App.csproj", r#"<Project><ItemGroup Condition="'$(Old)' == 'true'"><PackageReference Include="Left" Version="9.0.0" /></ItemGroup></Project>"#)]),
    ] {
        let kind = KINDS.iter().find(|kind| kind.provider == provider).unwrap();
        let (home, tree) = (Folder::new("scratchcrew-last"), Folder::new("scratchcrew-last"));
        std::fs::create_dir_all(home.join("packages/left/1.2.0")).unwrap();
        let packages = home.join("packages").display().to_string();
        kind.installed.iter().for_each(|(file, text)| drop(tree.file(file, &text.replace("PACKAGES", &packages))));
        tree.file(kind.manifest.0, &kind.manifest.1.replace("RANGE", kind.ranges[0][0]));
        tree.file(kind.lock.0, &kind.lock.1.replace("VERSION", "1.2.0"));
        more.iter().for_each(|(file, text)| drop(tree.file(file, text)));
        assert_eq!(word(&call(&home, provider, &["list"], &tree.0, None), library), Value::Null, "{provider}: {more:?}");
    }
}
