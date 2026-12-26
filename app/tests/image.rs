//! A project whose build command runs in a container image: the Rust provider asks the build
//! command where the crates lie, and reads the crates that only the image has. The build command
//! and the container program are made-up scripts. The "image" is a folder.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use scratchcrew_index::index::Indexer;
use scratchcrew_testing::Folder;
use serde_json::Value;

/// The sentences of a catalog, as the project ships them.
fn texts() -> scratchcrew_base::prompts::Parts {
    scratchcrew_base::prompts::Parts::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../worker"), scratchcrew_index::index::Catalog::TEXTS).unwrap()
}

/// The folder of the crate in the image. No computer has it.
const IN_IMAGE: &str = "/scratchcrew-test-image/registry/real-1.2.3";

/// A build command that runs in an image and gives the places of the image.
const CARGO: &str = r#"#!/bin/sh
[ "$1" = metadata ] || exit 1
echo "$*" >> "$LOG/cargo"
printf '%s' '{"packages":[
  {"name":"app","version":"0.1.0","source":null,"manifest_path":"/work/app/Cargo.toml"},
  {"name":"real","version":"1.2.3","source":"registry+x","manifest_path":"/scratchcrew-test-image/registry/real-1.2.3/Cargo.toml"},
  {"name":"fromgit","version":"0.2.0","source":"git+https://example.invalid/g?rev=abcdef1234567#abcdef1234567","manifest_path":"/scratchcrew-test-image/git/abcdef1/fromgit/Cargo.toml"}]}'
"#;

/// A container program over two images. Only the image `sha256:b01dface` has files, in the folder `$IMAGE`.
/// It knows only the calls that read an image. Any other call fails.
const PODMAN: &str = r#"#!/bin/sh
echo "$*" >> "$LOG/podman"
case "$1" in
  images) printf 'sha256:0badc0de\n%s\n' "$IMAGES" ;;
  create)
    # A marker file in the image folder stands for an image that is gone.
    [ ! -e "$IMAGE/gone" ] || { echo "Error: $4: image not known" >&2; exit 125; }
    echo "container-${4#sha256:}" ;;
  cp)
    container=${2%%:*}
    place=${2#*:}
    [ "$container" = container-b01dface ] || exit 125
    tar -C "$IMAGE$(dirname "$place")" -cf - "$(basename "$place")" ;;
  rm) ;;
  *) exit 2 ;;
esac
"#;

struct Setup {
    project: Folder,
    bin: Folder,
    log: Folder,
    image: Folder,
    cargo_home: Folder,
}

impl Setup {
    fn new() -> Setup {
        let setup = Setup {
            project: Folder::new("scratchcrew-image"),
            bin: Folder::new("scratchcrew-image"),
            log: Folder::new("scratchcrew-image"),
            image: Folder::new("scratchcrew-image"),
            cargo_home: Folder::new("scratchcrew-image"),
        };
        setup.project.file("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\nreal = \"1\"\n");
        setup.project.file("Cargo.lock", "[[package]]\nname = \"app\"\nversion = \"0.1.0\"\n[[package]]\nname = \"real\"\nversion = \"1.2.3\"\nsource = \"registry+x\"\n[[package]]\nname = \"fromgit\"\nversion = \"0.2.0\"\nsource = \"git+https://example.invalid/g?rev=abcdef1234567#abcdef1234567\"\n");
        setup.bin.program("cargo", CARGO);
        setup.bin.program("podman", PODMAN);
        // The compiler of the computer would start its installer when its home folder is empty.
        setup.bin.program("rustc", "#!/bin/sh\nexit 1\n");
        let crate_folder = setup.image.0.join(IN_IMAGE.trim_start_matches('/'));
        std::fs::create_dir_all(crate_folder.join("src")).unwrap();
        std::fs::write(crate_folder.join("Cargo.toml"), "[package]\nname = \"real\"\nversion = \"1.2.3\"\n").unwrap();
        std::fs::write(crate_folder.join("src/lib.rs"), "pub fn only_in_the_image() {}\n").unwrap();
        std::fs::write(crate_folder.join("src/big.rs"), vec![b'x'; 5 * 1024 * 1024]).unwrap();
        let git_folder = setup.image.0.join("scratchcrew-test-image/git/abcdef1/fromgit");
        std::fs::create_dir_all(git_folder.join("src")).unwrap();
        std::fs::write(git_folder.join("Cargo.toml"), "[package]\nname = \"fromgit\"\nversion = { workspace = true }\n").unwrap();
        std::fs::write(git_folder.join("src/lib.rs"), "pub fn from_git() {}\n").unwrap();
        std::os::unix::fs::symlink("/etc/passwd", crate_folder.join("src/link.rs")).unwrap();
        setup
    }

    /// The program `scratchcrew provider rust CALL ARGUMENTS`, with the made-up commands in front of `PATH`.
    fn provider(&self, call: &str, arguments: &[&Path], build: bool, images: &str) -> std::process::Output {
        let path = format!("{}:{}", self.bin.0.display(), std::env::var("PATH").unwrap_or_default());
        let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
        command
            .args(["provider", "rust", call])
            .args(arguments)
            .env("PATH", path)
            .env("CARGO_HOME", &self.cargo_home.0)
            .env("RUSTUP_HOME", &self.cargo_home.0)
            .env("LOG", &self.log.0)
            .env("IMAGE", &self.image.0)
            .env("IMAGES", images)
            .env("SCRATCHCREW_STATE", self.project.0.join(".state"))
            .env("SCRATCHCREW_CACHE", self.project.0.join(".cache"))
            .env_remove("SCRATCHCREW_BUILD_IN");
        if build {
            command.env("SCRATCHCREW_BUILD_IN", &self.project.0);
        }
        std::fs::create_dir_all(self.project.0.join(".state")).unwrap();
        command.output().unwrap()
    }

    fn list(&self, build: bool, images: &str) -> Value {
        self.list_of("real", build, images)
    }

    fn list_of(&self, name: &str, build: bool, images: &str) -> Value {
        let output = self.provider("list", &[&self.project.0], build, images);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let lines: Vec<Value> = String::from_utf8(output.stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        lines.into_iter().find(|l| l["name"] == name).expect("the crate is listed")
    }

    fn calls(&self, program: &str) -> Vec<String> {
        std::fs::read_to_string(self.log.0.join(program)).unwrap_or_default().lines().map(String::from).collect()
    }
}

#[test]
fn a_crate_that_only_the_image_of_the_build_has_is_read_out_of_the_image() {
    let setup = Setup::new();
    let real = setup.list(true, "sha256:b01dface");
    assert!(real["missing"].is_null() && real["source"].is_null(), "{real}");
    let key: Value = serde_json::from_str(real["fetch"].as_str().unwrap()).unwrap();
    assert_eq!((key["image"].as_str(), key["folder"].as_str()), (Some("sha256:b01dface"), Some(IN_IMAGE)), "{key}");
    assert_eq!(setup.calls("cargo"), ["metadata --format-version 1 --locked --offline"]);

    // A crate from git has its folder in the image too, and its manifest takes its version from a workspace.
    let from_git = setup.list_of("fromgit", false, "");
    assert_eq!(from_git["version"], "0.2.0-git-abcdef1");
    let target = setup.project.0.join("made-git");
    std::fs::create_dir_all(&target).unwrap();
    let output = setup.provider("fetch", &[Path::new(from_git["fetch"].as_str().unwrap()), &target], false, "");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(std::fs::read_to_string(target.join("src/lib.rs")).unwrap(), "pub fn from_git() {}\n");

    // A call without a build uses what the build learned, and starts no build command.
    let later = setup.list(false, "");
    assert_eq!(later["fetch"], real["fetch"]);
    assert_eq!(setup.calls("cargo").len(), 1);

    let target = setup.project.0.join("made");
    std::fs::create_dir_all(&target).unwrap();
    let output = setup.provider("fetch", &[Path::new(real["fetch"].as_str().unwrap()), &target], false, "");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(std::fs::read_to_string(target.join("src/lib.rs")).unwrap(), "pub fn only_in_the_image() {}\n");
    assert!(target.join("Cargo.toml").is_file());
    for left_out in ["src/link.rs", "src/big.rs"] {
        assert!(!target.join(left_out).exists(), "{left_out}");
    }

    // Containers are made, read and removed. None starts, and no image is pulled.
    let calls = setup.calls("podman");
    let verbs: std::collections::BTreeSet<&str> = calls.iter().filter_map(|c| c.split(' ').next()).collect();
    assert_eq!(verbs, ["cp", "create", "images", "rm"].into(), "{calls:?}");
    assert!(calls.iter().filter(|c| c.starts_with("create ")).all(|c| c.contains("--pull=never")), "{calls:?}");
}

#[test]
fn a_crate_that_no_image_has_gets_a_note_and_no_sources() {
    let setup = Setup::new();
    // No image holds the folder.
    let real = setup.list(true, "");
    assert!(real["fetch"].is_null() && real["source"].is_null(), "{real}");
    let note = "in the image of the build, could not be read: no image of the container service has the folder of this crate";
    // Each crate names its own reason, and none names the folder of another crate.
    assert_eq!(real["missing"], note);
    assert_eq!(setup.list_of("fromgit", true, "")["missing"], note);

    // The next build does not go through the same images again. A new image is looked at.
    let made = |setup: &Setup| setup.calls("podman").iter().filter(|c| c.starts_with("create ")).count();
    let before = made(&setup);
    setup.list(true, "");
    assert_eq!(made(&setup), before);
    let found = setup.list(true, "sha256:b01dface");
    assert!(found["fetch"].is_string() && made(&setup) > before, "{found}");

    // No container program at all.
    std::fs::remove_file(setup.bin.0.join("podman")).unwrap();
    let path = format!("{}:{}", setup.bin.0.display(), "/scratchcrew-no-such-folder");
    let output = Command::new(env!("CARGO_BIN_EXE_scratchcrew"))
        .args(["provider", "rust", "list"])
        .arg(&setup.project.0)
        .env("PATH", path)
        .env("CARGO_HOME", &setup.cargo_home.0)
        .env("LOG", &setup.log.0)
        .env("SCRATCHCREW_STATE", setup.project.0.join(".state"))
        .env("SCRATCHCREW_CACHE", setup.project.0.join(".cache"))
        .env("SCRATCHCREW_BUILD_IN", &setup.project.0)
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("in the image of the build, could not be read: there is no container program"), "{text}");
}

#[test]
fn a_crate_without_a_report_of_the_build_tool_is_not_downloaded_as_before() {
    let setup = Setup::new();
    // The build command fails, so nothing is known about the folders.
    setup.bin.program("cargo", "#!/bin/sh\necho 'no network' >&2\nexit 101\n");
    let real = setup.list(true, "sha256:b01dface");
    assert_eq!(real["missing"], "not downloaded");
    assert_eq!(real["download"], "run: cargo fetch");
    assert!(real["fetch"].is_null());
}

#[test]
fn a_folder_of_the_image_counts_only_for_the_crate_that_the_key_names() {
    let setup = Setup::new();
    let real = setup.list(true, "sha256:b01dface");
    // The image changed: the folder now holds another crate.
    std::fs::write(setup.image.0.join(IN_IMAGE.trim_start_matches('/')).join("Cargo.toml"), "[package]\nname = \"other\"\nversion = \"1.2.3\"\n").unwrap();
    let target = setup.project.0.join("made");
    std::fs::create_dir_all(&target).unwrap();
    let output = setup.provider("fetch", &[Path::new(real["fetch"].as_str().unwrap()), &target], false, "");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("is not the crate real 1.2.3"), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(!target.exists(), "a copy of another crate stays");
    // A key that names a place outside the folders of an image is refused before a container is made.
    let before = setup.calls("podman").len();
    for place in ["/", "/etc", "relative/place", "/a/../etc/x"] {
        let key = format!(r#"{{"image":"sha256:b01dface","folder":"{place}","name":"real","version":"1.2.3"}}"#);
        let output = setup.provider("fetch", &[Path::new(&key), &setup.project.0.join("made")], false, "");
        assert!(!output.status.success(), "{place}");
    }
    // A text that is no id of an image, such as an option, never reaches the container program.
    for image in ["--volume=/:/x", "localhost/app:latest", ""] {
        let key = format!(r#"{{"image":"{image}","folder":"{IN_IMAGE}","name":"real","version":"1.2.3"}}"#);
        let output = setup.provider("fetch", &[Path::new(&key), &setup.project.0.join("made")], false, "");
        assert!(!output.status.success() && String::from_utf8_lossy(&output.stderr).contains("is no id of an image"), "{image}");
    }
    assert_eq!(setup.calls("podman").len(), before);
}

#[tokio::test]
async fn the_first_message_lists_the_library_of_the_image_as_a_library_project() {
    let setup = Setup::new();
    let (graph, providers, cache) = (Folder::new("scratchcrew-image"), Folder::new("scratchcrew-image"), Folder::new("scratchcrew-image"));
    let path = format!("{}:{}", setup.bin.0.display(), std::env::var("PATH").unwrap_or_default());
    providers.program(
        "rust",
        &format!(
            "#!/bin/sh\nPATH='{path}' CARGO_HOME='{}' RUSTUP_HOME='{}' LOG='{}' IMAGE='{}' IMAGES=sha256:b01dface exec '{}' provider rust \"$@\"\n",
            setup.cargo_home.0.display(),
            setup.cargo_home.0.display(),
            setup.log.0.display(),
            setup.image.0.display(),
            env!("CARGO_BIN_EXE_scratchcrew")
        ),
    );
    std::fs::create_dir(setup.project.0.join(".git")).unwrap();
    let indexer = Arc::new(Indexer {
        tool: graph.program("graph", include_str!("data/graph.py")),
        cache: cache.0.clone(),
        providers: scratchcrew_index::index::provider::Providers { built_in: Vec::new(), folders: vec![providers.0.clone()] },
        background: None,
        answer_within: None,
        graph: Default::default(),
        providers_for_workers: false,
        sandbox: None,
        worktrees: None,
        caches: Default::default(),
        secrets: Vec::new(),
        online: Default::default(),
        docs: None,
    });
    let catalog = indexer.build(&setup.project.0, &[], Some(&setup.project.0)).await.unwrap();
    let text = catalog.text(&texts());
    assert!(text.contains("Library projects: ") && text.contains("lib-rust-real-1.2.3"), "{text}");
    assert!(!text.contains("Not indexed: real"), "{text}");
    let copy: PathBuf = cache.0.join("lib/lib-rust-real-1.2.3");
    assert_eq!(std::fs::read_to_string(copy.join("src/lib.rs")).unwrap(), "pub fn only_in_the_image() {}\n");
    assert!(!copy.join("src/link.rs").exists());
}

#[tokio::test]
async fn a_read_that_fails_gives_the_same_note_as_a_crate_without_an_image() {
    let setup = Setup::new();
    let (graph, providers, cache) = (Folder::new("scratchcrew-image"), Folder::new("scratchcrew-image"), Folder::new("scratchcrew-image"));
    let path = format!("{}:{}", setup.bin.0.display(), std::env::var("PATH").unwrap_or_default());
    providers.program(
        "rust",
        &format!(
            "#!/bin/sh\nPATH='{path}' CARGO_HOME='{}' RUSTUP_HOME='{}' LOG='{}' IMAGE='{}' IMAGES=sha256:b01dface exec '{}' provider rust \"$@\"\n",
            setup.cargo_home.0.display(),
            setup.cargo_home.0.display(),
            setup.log.0.display(),
            setup.image.0.display(),
            env!("CARGO_BIN_EXE_scratchcrew")
        ),
    );
    std::fs::create_dir(setup.project.0.join(".git")).unwrap();
    let indexer = Arc::new(Indexer {
        tool: graph.program("graph", include_str!("data/graph.py")),
        cache: cache.0.clone(),
        providers: scratchcrew_index::index::provider::Providers { built_in: Vec::new(), folders: vec![providers.0.clone()] },
        background: None,
        answer_within: None,
        graph: Default::default(),
        providers_for_workers: false,
        sandbox: None,
        worktrees: None,
        caches: Default::default(),
        secrets: Vec::new(),
        online: Default::default(),
        docs: None,
    });
    indexer.build(&setup.project.0, &[], Some(&setup.project.0)).await.unwrap();
    // The image is gone, and the build learned its folders before: the read fails.
    std::fs::write(setup.image.0.join("gone"), "").unwrap();
    std::fs::remove_dir_all(cache.0.join("lib")).unwrap();
    let text = indexer.build(&setup.project.0, &[], None).await.unwrap().text(&texts());
    let line = text.lines().find(|l| l.starts_with("Not indexed: real ")).unwrap_or_else(|| panic!("{text}"));
    let reason = line.strip_prefix("Not indexed: real 1.2.3 (in the image of the build, could not be read: ").and_then(|r| r.strip_suffix(')'));
    let reason = reason.unwrap_or_else(|| panic!("{line}"));
    assert!(reason.contains("image not known") && !reason.contains("Error:") && reason.len() < 200, "{reason}");
}
