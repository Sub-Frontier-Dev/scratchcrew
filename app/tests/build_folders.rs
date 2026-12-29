//! Each provider that comes with scratchcrew has one list of the folders that it does not read. The same list
//! decides which build files count, so a changed file of a listed project always asks for a new list.

use std::process::Command;

use scratchcrew_index::index::build_files::build_files;
use scratchcrew_index::index::provider::BuildFiles;
use scratchcrew_testing::Folder;

/// True if the provider finds a project in the tree. Without one, it lists nothing.
fn finds_a_project(provider: &str, tree: &Folder) -> bool {
    let state = Folder::new("scratchcrew-state");
    let output = Command::new(env!("CARGO_BIN_EXE_scratchcrew"))
        .args(["provider", provider, "list"])
        .arg(&tree.0)
        .env("SCRATCHCREW_STATE", &state.0)
        .env("SCRATCHCREW_CACHE", state.0.join("cache"))
        .env_remove("SCRATCHCREW_BUILD_IN")
        .output()
        .unwrap();
    assert!(output.status.success(), "{provider}: {}", String::from_utf8_lossy(&output.stderr));
    !scratchcrew_testing::answers(&String::from_utf8_lossy(&output.stdout)).is_empty()
}

/// Projects of a provider as their files, with a dependency each.
type Project = (&'static str, &'static [(&'static str, &'static str)]);

const COMPOSER: &str = r#"{"packages": [{"name": "acme/left", "version": "1.0.0"}]}"#;
const NPM: &str = r#"{"lockfileVersion": 3, "packages": {"": {"dependencies": {"left": "1.0.0"}}, "node_modules/left": {"version": "1.0.0"}}}"#;
const CARGO: &str = "version = 4\n\n[[package]]\nname = \"left\"\nversion = \"1.0.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n";
const NUGET: &str = r#"<Project><ItemGroup><PackageReference Include="left" Version="1.0.0" /></ItemGroup></Project>"#;
const BUNDLER: &str = "GEM\n  remote: https://rubygems.org/\n  specs:\n    left (1.0.0)\n\nDEPENDENCIES\n  left\n";
const PROJECTS: [Project; 7] = [
    ("php", &[("composer.json", r#"{"require": {"acme/left": "1.0.0"}}"#), ("composer.lock", COMPOSER)]),
    ("node", &[("package.json", r#"{"dependencies": {"left": "1.0.0"}}"#), ("package-lock.json", NPM)]),
    ("rust", &[("Cargo.toml", "[package]\nname = \"own\"\n[dependencies]\nleft = \"1\"\n"), ("Cargo.lock", CARGO)]),
    ("go", &[("go.mod", "module own\n\ngo 1.22\n\nrequire example.com/left v1.0.0\n")]),
    ("ruby", &[("Gemfile", "gem 'left'\n"), ("Gemfile.lock", BUNDLER)]),
    ("python", &[("requirements.txt", "left==1.0.0\n")]),
    ("dotnet", &[("own.csproj", NUGET)]),
];

/// Puts the project into `folder` of a tree with the files `more`, and gives whether the provider lists it. Its
/// build files must count exactly then.
fn is_listed((name, files): Project, folder: &str, more: &[&str]) -> bool {
    let tree = Folder::new("scratchcrew-folders");
    more.iter().for_each(|file| drop(tree.file(file, "x")));
    for (file, text) in files {
        tree.file(&format!("{folder}/{file}"), text);
    }
    let is_listed = finds_a_project(name, &tree);
    let built_in = scratchcrew_providers::built_in().into_iter().find(|provider| provider.name == name).unwrap();
    let patterns: Vec<BuildFiles> = built_in.patterns();
    let mut own: Vec<_> = files.iter().filter(|_| is_listed).map(|(file, _)| tree.0.join(folder).components().collect::<std::path::PathBuf>().join(file)).collect();
    own.sort();
    let counted: Vec<_> = build_files(&tree.0, &patterns).iter().map(|path| path.components().collect::<std::path::PathBuf>()).collect();
    assert_eq!(counted, own, "{name} in {folder} with {more:?}");
    is_listed
}

#[test]
fn a_provider_lists_a_project_only_where_its_build_files_count() {
    let folders = [
        ".",
        "app",
        "a/b/c/d",
        "a/b/c/d/e",
        "a/b/c/d/e/f/g/h",
        "a/b/c/d/e/f/g/h/i",
        ".hidden",
        "build",
        "build/x",
        "out/x",
        "dist/x",
        "bin/x",
        "obj/x",
        "target/x",
        "target/package/own-1.0.0",
        "node_modules/x",
        "vendor/x",
        "build/_deps/x-src",
        "tmp/x",
        "log/x",
        "testdata/x",
        "venv/x",
    ];
    for project in PROJECTS {
        let listed = folders.map(|folder| is_listed(project, folder, &[]));
        assert!(listed[0] && listed[1], "{}", project.0);
    }
}

/// The files that the build tools left in a folder with a free name.
#[test]
fn no_provider_reads_a_project_in_a_folder_that_a_build_made() {
    let made: [&[&str]; 15] = [
        &["CMakeCache.txt"],
        &["meson-private/coredata.dat"],
        &["config.status"],
        &["CACHEDIR.TAG"],
        &["pyvenv.cfg"],
        &["tmp/compileJava/previous-compilation-data.bin"],
        &["tmp/jar/MANIFEST.MF"],
        &["maven-status/x"],
        &["maven-archiver/pom.properties"],
        &["shop.deps.json"],
        &[".nupkg.metadata"],
        &[".signature.p7s"],
        &["cdk.out"],
        &[".bundlecache"],
        &["gems/shop-1.0/lib/shop.rb", "build_info/shop-1.0.info", "specifications/shop-1.0"],
    ];
    for project in PROJECTS {
        for mark in made {
            let made: Vec<String> = mark.iter().map(|file| format!("free-name/{file}")).collect();
            let made: Vec<&str> = made.iter().map(String::as_str).collect();
            assert!(!is_listed(project, "free-name/x", &made), "{}: {mark:?}", project.0);
            assert!(is_listed(project, "app", &[mark, &made].concat()), "{}: {mark:?} in the folder of the repository hides nothing", project.0);
        }
    }
    let inside = |name: &str, beside: &[&str]| is_listed(PROJECTS.into_iter().find(|project| project.0 == name).unwrap(), "app", beside);
    assert!(inside("node", &["app/CMakeCache.txt", "app/CMakeLists.txt"]) && inside("rust", &["app/config.status", "app/configure"]));
    assert!(inside("dotnet", &["app/own.deps.json"]));
    assert!(inside("node", &["app/specifications/x.md", "app/gems/x.md"]), "names that people use too");
    for project in PROJECTS {
        assert!(is_listed(project, "app", &["app/pyvenv.cfg", "app/CACHEDIR.TAG"]), "{}: an environment of Python in the folder of the project", project.0);
    }
}

/// A build copies the manifest of a project of JavaScript into its output, and no file there tells it. Git ignores
/// such a folder. Projects of other languages keep nothing of this kind there.
#[test]
fn a_package_of_javascript_in_a_folder_that_git_ignores_counts_only_in_a_workspace() {
    let project = PROJECTS.into_iter().find(|project| project.0 == "node").unwrap();
    let tree = Folder::new("scratchcrew-ignored");
    let git = |arguments: &[&str]| assert!(Command::new("git").arg("-C").arg(&tree.0).args(arguments).output().unwrap().status.success());
    git(&["init", "--quiet"]);
    tree.file(".gitignore", "release/\npackage-lock.json\n/tool/\nin-commit/\n");
    for folder in ["app", "release/x", "tool", "in-commit", "app/generated/release"] {
        for (file, text) in project.1 {
            tree.file(&format!("{folder}/{file}"), &text.replace("left", &format!("of-{}", folder.replace('/', "-"))));
        }
    }
    tree.file("tool/.git/HEAD", "x");
    git(&["add", "--force", "in-commit/package.json"]);
    let state = Folder::new("scratchcrew-state");
    let read = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
        let command =
            command.args(["provider", "node", "list"]).arg(&tree.0).env("SCRATCHCREW_STATE", &state.0).env("SCRATCHCREW_CACHE", &state.0).env_remove("SCRATCHCREW_BUILD_IN");
        let told = String::from_utf8(command.output().unwrap().stdout).unwrap();
        // Also the entry without a library, which `scratchcrew_testing::answers` leaves out.
        let lines: Vec<serde_json::Value> = told.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        let names: Vec<String> = lines.iter().filter_map(|line| line["name"].as_str()).filter(|name| name.starts_with("of-")).map(String::from).collect();
        let reads: Vec<serde_json::Value> = lines.iter().filter_map(|line| line["reads"].as_array().cloned()).flatten().collect();
        let built_in = scratchcrew_providers::built_in().into_iter().find(|provider| provider.name == "node").unwrap();
        let counted: Vec<String> = build_files(&tree.0, &built_in.patterns()).iter().map(|file| file.strip_prefix(&tree.0).unwrap().display().to_string()).collect();
        (names, reads, counted)
    };
    let own = ["app/package-lock.json", "app/package.json", "in-commit/package-lock.json", "in-commit/package.json", "tool/package-lock.json", "tool/package.json"];
    let (names, reads, counted) = read();
    assert_eq!((names, reads.len()), (["of-app", "of-in-commit", "of-tool"].map(String::from).to_vec(), 0));
    assert_eq!(counted, own);
    tree.file("app/package.json", r#"{"dependencies": {"of-app": "1.0.0"}, "workspaces": ["generated/*"]}"#);
    let (names, reads, counted) = read();
    assert_eq!(names, ["of-app", "of-app-generated-release", "of-in-commit", "of-tool"].map(String::from));
    assert_eq!((reads, counted), (vec![serde_json::json!("app/generated/release/package.json")], own.map(String::from).to_vec()));
}
