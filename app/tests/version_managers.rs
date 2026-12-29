//! The version of a language that mise or asdf runs for a project counts for the libraries of the project, also where
//! no shell of the manager is active and `PATH` has another version. No test starts a manager or a real language.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

use scratchcrew_testing::Folder;
use serde_json::Value;

/// A computer with two versions of each language of a manager, and other ones on `PATH`.
struct Bed {
    home: Folder,
    project: Folder,
}

const HOST: &str = "x86_64-unknown-linux-gnu";

impl Bed {
    fn new(files: &[(&str, &str)]) -> Bed {
        let bed = Bed { home: Folder::new("scratchcrew-managers"), project: Folder::new("scratchcrew-managers") };
        for (name, text) in files {
            bed.project.file(name, text);
        }
        let home = &bed.home;
        for (folder, version) in [("mise/installs/go/1.25.5", "1.25.5"), ("asdf/installs/golang/1.24.1/go", "1.24.1"), ("usual/go", "1.26.0")] {
            home.file(&format!("{folder}/VERSION"), &format!("go{version}\n"));
            home.file(&format!("{folder}/src/fmt/print.go"), "package fmt\n");
            home.file(&format!("{folder}/bin/go"), "");
        }
        for toolchain in ["rustup/toolchains/1.85.0", "asdf/installs/rust/1.84.0/toolchains/1.84.0", "rustup/toolchains/1.90.0"] {
            home.file(&format!("{toolchain}-{HOST}/lib/rustlib/src/rust/library/core.rs"), "");
        }
        for toolchain in ["go1.27.0", "go1.27.10"] {
            home.file(&format!("own/go/pkg/mod/golang.org/toolchain@v0.0.1-{toolchain}.linux-amd64/src/fmt/print.go"), "package fmt\n");
        }
        home.file("asdf/installs/rust/1.84.0/bin/rustc", "");
        for (folder, version) in [("mise/installs/java/temurin-21.0.5+11.0.LTS", "21.0.5"), ("mise/installs/java/temurin-21.0.9+10.0.LTS", "21.0.9"), ("usual/java", "25.0.1")] {
            home.file(&format!("{folder}/release"), &format!("JAVA_VERSION=\"{version}\"\n"));
            home.file(&format!("{folder}/lib/src.zip"), "");
            home.file(&format!("{folder}/bin/javac"), "");
        }
        bed.program("go", &format!("[ \"$2\" = GOROOT ] && echo {}", home.join("usual/go").display()));
        let toolchain = home.join(format!("rustup/toolchains/1.90.0-{HOST}"));
        bed.program("rustc", &format!("echo {}", toolchain.display()));
        bed
    }

    fn program(&self, name: &str, script: &str) {
        self.home.file(&format!("bin/{name}"), &format!("#!/bin/sh\n{script}\n"));
        std::fs::set_permissions(self.home.join("bin").join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// The version of a library, and the folder of its code or why it has none.
    fn library(&self, provider: &str, name: &str) -> (String, String) {
        let home = |name: &str| self.home.join(name);
        let done = Command::new(env!("CARGO_BIN_EXE_scratchcrew"))
            .args(["provider", provider, "list"])
            .arg(&self.project.0)
            .env_clear()
            .envs([("HOME", home("own")), ("PATH", PathBuf::from(format!("{}:/usr/bin:/bin", home("bin").display()))), ("JAVA_HOME", home("usual/java"))])
            .envs([("MISE_DATA_DIR", home("mise")), ("ASDF_DATA_DIR", home("asdf")), ("RUSTUP_HOME", home("rustup"))])
            .envs([("SCRATCHCREW_STATE", home("state")), ("SCRATCHCREW_CACHE", home("cache"))])
            .output()
            .unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
        let lines: Vec<Value> = String::from_utf8(done.stdout).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        let found = lines.iter().find(|line| line["name"] == name).unwrap_or_else(|| panic!("no {name} in {lines:?}"));
        let text = |field: &str| found[field].as_str().map(|text| text.replace(&format!("{}/", self.home.0.display()), ""));
        (text("version").unwrap(), ["source", "fetch", "missing"].into_iter().find_map(text).unwrap())
    }
}

const GO: (&str, &str) = ("go.mod", "module shop\ngo 1.24\n");
const RUST: (&str, &str) = ("Cargo.toml", "[package]\nname = \"shop\"\n");
const JAVA: (&str, &str) = ("pom.xml", "<project><properties><java.version>25</java.version></properties></project>");

/// The provider, the files of the project, the version, and a part of its folder or of the reason.
type Case = (&'static str, &'static [(&'static str, &'static str)], &'static str, &'static str);

const CASES: &[Case] = &[
    ("go", &[GO], "1.26.0", "usual/go/src"),
    ("go", &[GO, ("mise.toml", "[tools]\ngo = '1.25.5'\n")], "1.25.5", "mise/installs/go/1.25.5/src"),
    ("go", &[GO, (".tool-versions", "golang 1.24.1\n")], "1.24.1", "asdf/installs/golang/1.24.1/go/src"),
    ("go", &[GO, (".config/mise/config.toml", "[tools]\ngo = '1.25'\n")], "1.25.5", "mise/installs/go/1.25.5/src"),
    ("go", &[GO, ("mise.toml", "[tools]\ngo = '1.25.9'\n")], "1.25.9", "asks for Go 1.25.9, which is not installed"),
    ("go", &[GO, ("mise.toml", "[tools]\ngo = '{{ vars.go }}'\n")], "unknown", "only the version manager of the project can tell"),
    // Go itself takes a newer one that the module asks for.
    ("go", &[("go.mod", "module shop\ngo 1.26\n"), ("mise.toml", "[tools]\ngo = '1.25.5'\n")], "1.26.0", "usual/go/src"),
    ("go", &[("go.mod", "module shop\ngo 1.27\n"), ("mise.toml", "[tools]\ngo = '1.25.5'\n")], "1.27.0", "toolchain@v0.0.1-go1.27.0.linux-amd64/src"),
    ("go", &[("go.mod", "module shop\ngo 1.27.10\n"), ("mise.toml", "[tools]\ngo = '1.25.5'\n")], "1.27.10", "toolchain@v0.0.1-go1.27.10.linux-amd64/src"),
    ("go", &[("go.mod", "module shop\ngo 1.24\ntoolchain go1.27.0\n")], "1.27.0", "toolchain@v0.0.1-go1.27.0.linux-amd64/src"),
    ("go", &[("go.mod", "module shop\ngo 1.27.1\n"), ("mise.toml", "[tools]\ngo = '1.25.5'\n")], "1.27.1", "asks for go1.27.1"),
    // A toolchain that is older than the installed Go has no effect.
    ("go", &[("go.mod", "module shop\ngo 1.24\ntoolchain go1.24.1\n")], "1.26.0", "usual/go/src"),
    ("go", &[GO, ("mise.toml", "[tools]\ngo = '../../../project/go'\n")], "unknown", "only the version manager of the project can tell"),
    ("go", &[("app/go.mod", "module shop\ngo 1.24\n"), ("app/mise.toml", "[tools]\ngo = '1.25.5'\n")], "1.25.5", "mise/installs/go/1.25.5/src"),
    ("rust", &[RUST], "unknown", "rustup/toolchains/1.90.0"),
    ("rust", &[RUST, ("mise.toml", "[tools]\nrust = { version = '1.85.0', profile = 'minimal' }\n")], "1.85.0", "rustup/toolchains/1.85.0"),
    ("rust", &[RUST, ("rust-toolchain", "1.90.0\n"), ("mise.toml", "[tools]\nrust = '1.85.0'\n")], "1.85.0", "rustup/toolchains/1.85.0"),
    ("rust", &[RUST, (".tool-versions", "rust 1.84.0\n")], "1.84.0", "asdf/installs/rust/1.84.0/toolchains/1.84.0"),
    // The rustup of asdf reads the file of the project, and mise does not.
    ("rust", &[RUST, ("rust-toolchain", "1.90.0\n"), (".tool-versions", "rust 1.84.0\n")], "1.90.0", "rustup/toolchains/1.90.0"),
    ("jvm", &[JAVA], "25.0.1", "usual/java/lib/src.zip"),
    ("jvm", &[JAVA, ("mise.toml", "[tools]\njava = 'temurin-21.0.5+11.0.LTS'\n")], "21.0.5", "temurin-21.0.5"),
    ("jvm", &[JAVA, (".sdkmanrc", "java=25.0.1-tem\n"), (".tool-versions", "java temurin-21\n")], "21.0.9", "temurin-21.0.9"),
];

#[test]
fn the_version_of_a_manager_comes_before_that_of_the_path() {
    for (provider, files, version, place) in CASES {
        let (found, folder) = Bed::new(files).library(provider, "std");
        assert_eq!(found, *version, "{provider}: {files:?}: {folder}");
        assert!(folder.contains(place), "{provider}: {files:?}: {folder}");
    }
}

#[test]
fn the_build_tool_of_a_manager_comes_before_that_of_the_path() {
    for (build_file, name, version, home, mark) in
        [("pom.xml", "maven-api", "3.9.9", "maven/3.9.9/apache-maven-3.9.9", "bin/mvn"), ("build.gradle", "gradle-api", "8.10.2", "gradle/8.10.2/gradle-8.10.2", "bin/gradle")]
    {
        let tool = name.trim_end_matches("-api");
        let bed = Bed::new(&[(build_file, "<project/>"), ("mise.toml", &format!("[tools]\n{tool} = '{version}'\n"))]);
        assert_eq!(bed.library("jvm", name), (version.to_string(), "not installed".to_string()));
        bed.home.file(&format!("mise/installs/{home}/{mark}"), "");
        bed.home.file(&format!("mise/installs/{home}/lib/{tool}-core-{version}.jar"), "");
        let (found, folder) = bed.library("jvm", name);
        assert!(found.starts_with(version) && folder.contains(&format!("mise/installs/{home}/lib")), "{found}: {folder}");
    }
}
