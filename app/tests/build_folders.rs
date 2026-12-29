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
    let made = [
        "CMakeCache.txt",
        "meson-private/coredata.dat",
        "config.status",
        "CACHEDIR.TAG",
        "pyvenv.cfg",
        "tmp/compileJava/previous-compilation-data.bin",
        "tmp/jar/MANIFEST.MF",
        "maven-status/x",
        "maven-archiver/pom.properties",
        "shop.deps.json",
    ];
    for project in PROJECTS {
        for mark in made {
            let made = format!("free-name/{mark}");
            assert!(!is_listed(project, "free-name/x", &[&made]), "{}: {mark}", project.0);
            assert!(is_listed(project, "app", &[mark, &made]), "{}: {mark} in the folder of the repository hides nothing", project.0);
        }
    }
    let inside = |name: &str, beside: &[&str]| is_listed(PROJECTS.into_iter().find(|project| project.0 == name).unwrap(), "app", beside);
    assert!(inside("node", &["app/CMakeCache.txt", "app/CMakeLists.txt"]) && inside("rust", &["app/config.status", "app/configure"]));
    assert!(inside("python", &["app/pyvenv.cfg"]) && inside("dotnet", &["app/own.deps.json"]));
}
