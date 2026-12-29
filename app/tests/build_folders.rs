//! Each provider that comes with scratchcrew has one list of the folders that it does not read. The same list
//! decides which build files count, so a changed file of a listed project always asks for a new list.

use std::process::Command;

use scratchcrew_index::index::provider::{BuildFiles, is_build_file};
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

#[test]
fn a_provider_lists_a_project_only_where_its_build_files_count() {
    let composer = r#"{"packages": [{"name": "acme/left", "version": "1.0.0"}]}"#;
    let npm = r#"{"lockfileVersion": 3, "packages": {"": {"dependencies": {"left": "1.0.0"}}, "node_modules/left": {"version": "1.0.0"}}}"#;
    let cargo = "version = 4\n\n[[package]]\nname = \"left\"\nversion = \"1.0.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n";
    let nuget = r#"<Project><ItemGroup><PackageReference Include="left" Version="1.0.0" /></ItemGroup></Project>"#;
    let projects: [(&str, &[(&str, &str)]); 7] = [
        ("php", &[("composer.json", r#"{"require": {"acme/left": "1.0.0"}}"#), ("composer.lock", composer)]),
        ("node", &[("package.json", r#"{"dependencies": {"left": "1.0.0"}}"#), ("package-lock.json", npm)]),
        ("rust", &[("Cargo.toml", "[package]\nname = \"own\"\n[dependencies]\nleft = \"1\"\n"), ("Cargo.lock", cargo)]),
        ("go", &[("go.mod", "module own\n\ngo 1.22\n\nrequire example.com/left v1.0.0\n")]),
        ("ruby", &[("Gemfile", "gem 'left'\n"), ("Gemfile.lock", "GEM\n  remote: https://rubygems.org/\n  specs:\n    left (1.0.0)\n\nDEPENDENCIES\n  left\n")]),
        ("python", &[("requirements.txt", "left==1.0.0\n")]),
        ("dotnet", &[("own.csproj", nuget)]),
    ];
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
    for (name, files) in projects {
        let built_in = scratchcrew_providers::built_in().into_iter().find(|provider| provider.name == name).unwrap();
        let not_in: Vec<String> = built_in.not_in.iter().map(|folder| folder.to_string()).collect();
        let patterns: Vec<BuildFiles> = built_in.build_files.iter().map(|file| BuildFiles { not_in: not_in.clone(), depth: built_in.depth, ..BuildFiles::named(*file) }).collect();
        for folder in folders {
            let tree = Folder::new("scratchcrew-folders");
            for (file, text) in files {
                tree.file(&format!("{folder}/{file}"), text);
            }
            let is_listed = finds_a_project(name, &tree);
            for (file, _) in files {
                let path = if folder == "." { file.to_string() } else { format!("{folder}/{file}") };
                assert_eq!(is_build_file(&patterns, &path), is_listed, "{name}: {path}");
            }
        }
    }
}
