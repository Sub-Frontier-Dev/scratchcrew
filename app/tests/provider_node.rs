//! The version that the provider `node` gives an installed package. The index keeps one copy of a
//! version for all work trees, so two contents need two versions. Each test makes two work trees with
//! the same build files, and with the state that a real install of each package manager leaves.

use std::path::Path;
use std::process::Command;

use scratchcrew_testing::Folder;
use serde_json::{Value, json};

const SHA: &str = "1c6264b795492e8fdecbc82cb8802fcfbfc08d26";
const SUM: &str = "sha512-Wu1VHeILBK8KAWJUAiSZQX94GmOE45Rg6/538fKwiloUu21KncEkYGPqob2oSZ5mUT73vLGrHQjKw3KMPwfDzg==";
const PUBLIC: &str = "https://registry.npmjs.org/lib/-/lib-1.0.0.tgz";

/// What a version says about its content.
#[derive(Debug, PartialEq)]
enum Kind {
    /// The plain version: a release of the public registry.
    Release,
    /// A mark of a commit or a checksum, which is the same in each work tree.
    Content,
    /// A mark of the work tree.
    OfTree,
}

/// The files of an install and of its lock file, with their paths, and the folder of the package.
struct Install {
    files: Vec<(&'static str, String)>,
    place: &'static str,
}

impl Install {
    fn new(files: Vec<(&'static str, String)>) -> Install {
        Install { files, place: "node_modules/lib" }
    }

    /// npm writes the lock file and the state of the install in the same form.
    fn npm(package: &Value) -> Install {
        let packages = json!({"packages": {"node_modules/lib": package}}).to_string();
        Install::new(vec![("package-lock.json", packages.clone()), ("node_modules/.package-lock.json", packages)])
    }

    /// pnpm does so too. `modules` is its file with the registries.
    fn pnpm(lock: &str, modules: &str) -> Install {
        let files = vec![("pnpm-lock.yaml", lock.to_string()), ("node_modules/.pnpm/lock.yaml", lock.to_string()), ("node_modules/.modules.yaml", modules.to_string())];
        Install { files, place: "node_modules/.pnpm/lib@x/node_modules/lib" }
    }

    fn yarn(resolution: &str, settings: &str) -> Install {
        let lock = format!(
            "__metadata:\n  version: 10\n  cacheKey: 10c0\n\n\"lib@any\":\n  version: 1.0.0\n  resolution: \"{resolution}\"\n  checksum: 10c0/{SHA}{SHA}\n  linkType: hard\n"
        );
        let state = format!("__metadata:\n  version: 1\n  nmMode: classic\n\n\"{resolution}\":\n  locations:\n    - \"node_modules/lib\"\n");
        Install::new(vec![("yarn.lock", lock), ("node_modules/.yarn-state.yml", state), (".yarnrc.yml", settings.to_string())])
    }

    /// The state names a package with peers in another form than the lock file.
    fn yarn_with_peers(resolution: &str) -> Install {
        let (name, reference) = resolution.split_once('@').unwrap();
        let plain = Install::yarn(resolution, "");
        let state = plain.files[1].1.replace(resolution, &format!("{name}@virtual:{SHA}{SHA}#{reference}"));
        plain.with("node_modules/.yarn-state.yml", &state)
    }

    fn yarn_1(pattern: &str, address: &str) -> Install {
        let lock = format!("# yarn lockfile v1\n\n\n\"{pattern}\":\n  version \"1.0.0\"\n  resolved \"{address}\"\n");
        Install::new(vec![("yarn.lock", lock), ("node_modules/.yarn-integrity", json!({"lockfileEntries": {pattern: address}}).to_string())])
    }

    fn bun(package: &str) -> Install {
        Install::new(vec![("bun.lock", format!("{{\n  \"lockfileVersion\": 1,\n  \"packages\": {{\n    \"lib\": {package},\n  }},\n}}\n"))])
    }

    /// The same install with another text in one of its files, or without the file.
    fn with(mut self, file: &'static str, text: &str) -> Install {
        self.files.retain(|(name, _)| *name != file);
        if !text.is_empty() {
            self.files.push((file, text.to_string()));
        }
        self
    }

    fn put(&self, tree: &Folder) {
        tree.file("package.json", r#"{"dependencies":{"lib":"*"}}"#);
        for (name, text) in &self.files {
            tree.file(name, text);
        }
        tree.file(&format!("{}/package.json", self.place), r#"{"name":"lib","version":"1.0.0"}"#);
        tree.file(&format!("{}/index.js", self.place), &format!("// {}", tree.0.display()));
        if self.place != "node_modules/lib" {
            std::os::unix::fs::symlink(tree.0.join(self.place), tree.0.join("node_modules/lib")).unwrap();
        }
    }

    fn kind(&self) -> Kind {
        let trees = [Folder::new("scratchcrew-node"), Folder::new("scratchcrew-node")];
        for tree in &trees {
            self.put(tree);
        }
        kind(&trees)
    }
}

fn call(tree: &Path, call: &[&str]) -> Vec<Value> {
    call_with(&Folder::new("scratchcrew-node"), tree, call)
}

/// With the folder in which the package managers keep what a registry said.
fn call_with(caches: &Folder, tree: &Path, call: &[&str]) -> Vec<Value> {
    let keep = Folder::new("scratchcrew-node");
    let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
    command.args(["provider", "node", call[0]]).arg(tree).args(&call[1..]);
    let output = command.env("SCRATCHCREW_STATE", &keep.0).env("SCRATCHCREW_CACHE", &keep.0).env("XDG_CACHE_HOME", &caches.0).env_remove("SCRATCHCREW_BUILD_IN").output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    scratchcrew_testing::answer_of_registry(&String::from_utf8(output.stdout).unwrap())
}

/// The version of `lib` in two work trees, which must say in both whether it belongs to one of them.
fn kind(trees: &[Folder; 2]) -> Kind {
    let [one, two] = trees.each_ref().map(|tree| {
        let lines = call(&tree.0, &["list"]);
        let library = lines.iter().find(|l| l["name"] == "lib").unwrap_or_else(|| panic!("no lib in {lines:?}")).clone();
        assert_eq!(call(&tree.0, &["resolve", "lib"])[0]["version"], library["version"], "an agent that asks for it gets the same");
        let version = library["version"].as_str().unwrap();
        assert_eq!(call(&tree.0, &["resolve", &format!("lib@{version}")])[0]["of_tree"], library["of_tree"], "also by the version of the list");
        library
    });
    let of_tree = |library: &Value| library["of_tree"] == true;
    assert_eq!((of_tree(&one), of_tree(&two)), (one["version"] != two["version"], one["version"] != two["version"]), "{one} {two}");
    match (of_tree(&one), one["version"] == "1.0.0") {
        (true, _) => Kind::OfTree,
        (false, true) => {
            assert_eq!(one["public"], true, "a plain version is one of the public registry: {one}");
            Kind::Release
        }
        (false, false) => Kind::Content,
    }
}

fn check(cases: Vec<(&str, Install, Kind)>) {
    for (why, install, kind) in cases {
        assert_eq!(install.kind(), kind, "{why}");
    }
}

#[test]
fn npm_names_the_content_of_a_package_or_its_work_tree() {
    let git = format!("git+ssh://git@github.com/acme/lib.git#{SHA}");
    let local = json!({"version": "1.0.0", "resolved": "file:dist/lib.tgz", "integrity": SUM});
    let without_sum = json!({"packages": {"node_modules/lib": {"version": "1.0.0", "resolved": "file:dist/lib.tgz"}}}).to_string();
    check(vec![
        ("a release", Install::npm(&json!({"version": "1.0.0", "resolved": PUBLIC, "integrity": SUM})), Kind::Release),
        ("a release without a lock file", Install::npm(&json!({"version": "1.0.0", "resolved": PUBLIC, "integrity": SUM})).with("package-lock.json", ""), Kind::Release),
        ("another registry", Install::npm(&json!({"version": "1.0.0", "resolved": "http://localhost:4873/lib/-/lib-1.0.0.tgz", "integrity": SUM})), Kind::Content),
        ("a registry that npm does not name", Install::npm(&json!({"version": "1.0.0", "integrity": SUM})), Kind::Content),
        ("a commit", Install::npm(&json!({"version": "1.0.0", "resolved": git})), Kind::Content),
        ("an archive of a site", Install::npm(&json!({"version": "1.0.0", "resolved": "https://site.example/lib.tgz", "integrity": SUM})), Kind::Content),
        ("a local archive", Install::npm(&local), Kind::Content),
        ("a local archive of another build than in the lock file", Install::npm(&local).with("package-lock.json", &without_sum), Kind::OfTree),
        ("a local archive without a lock file", Install::npm(&local).with("package-lock.json", ""), Kind::OfTree),
        (
            "a local archive in the other lock file of npm",
            Install::npm(&local).with("npm-shrinkwrap.json", &json!({"packages": {"node_modules/lib": local}}).to_string()).with("package-lock.json", ""),
            Kind::Content,
        ),
        ("the copy of a folder", Install::npm(&json!({"version": "1.0.0", "resolved": "file:../lib"})), Kind::OfTree),
        ("no state of an install", Install::new(Vec::new()), Kind::OfTree),
    ]);
}

#[test]
fn pnpm_names_the_content_of_a_package_or_its_work_tree() {
    let registry = "registries:\n  default: https://registry.npmjs.org/\n";
    let lock = |key: &str, resolution: &str, more: &str| format!("lockfileVersion: '9.0'\n{more}\npackages:\n\n  {key}:\n    resolution: {{{resolution}}}\n    version: 1.0.0\n");
    let release = format!("integrity: {SUM}");
    let tarball = |address: &str| format!("tarball: {address}");
    let patched = |hash: &str| format!("\npatchedDependencies:\n  lib@1.0.0: {hash}\n");
    check(vec![
        ("a release", Install::pnpm(&lock("lib@1.0.0", &release, ""), registry), Kind::Release),
        ("a version that writes no registries", Install::pnpm(&lock("lib@1.0.0", &release, ""), "layoutVersion: 5\n"), Kind::Content),
        (
            "the public registry in the project, where the user can name another one",
            Install::pnpm(&lock("lib@1.0.0", &release, ""), "layoutVersion: 5\n").with(".npmrc", "registry=https://registry.npmjs.org/\n"),
            Kind::Content,
        ),
        (
            "another registry in the project",
            Install::pnpm(&lock("lib@1.0.0", &release, ""), "layoutVersion: 5\n").with(".npmrc", "registry=http://localhost:4873/\n"),
            Kind::Content,
        ),
        ("a release in the older form", Install::pnpm(&lock("/lib@1.0.0(peer@2.0.0)", &release, ""), registry), Kind::Release),
        ("another registry", Install::pnpm(&lock("lib@1.0.0", &release, ""), "registries:\n  default: http://localhost:4873/\n"), Kind::Content),
        ("a patch", Install::pnpm(&lock("lib@1.0.0", &release, &patched("\n    hash: abc\n    path: p/lib.patch")), registry), Kind::Content),
        ("a patch in the newer form", Install::pnpm(&lock("lib@1.0.0", &release, &patched("abc")), registry), Kind::Content),
        ("a commit", Install::pnpm(&lock("lib@x", &tarball(&format!("https://codeload.github.com/acme/lib/tar.gz/{SHA}")), ""), registry), Kind::Content),
        ("an archive without a checksum", Install::pnpm(&lock("lib@x", &tarball("https://site.example/latest.tgz"), ""), registry), Kind::OfTree),
        ("a local archive", Install::pnpm(&lock("lib@x", &format!("{release}, tarball: file:lib.tgz"), ""), registry), Kind::Content),
        ("a local archive without a lock file", Install::pnpm(&lock("lib@x", &format!("{release}, tarball: file:lib.tgz"), ""), registry).with("pnpm-lock.yaml", ""), Kind::OfTree),
        ("a folder", Install::pnpm(&lock("lib@file:../lib", "directory: ../lib, type: directory", ""), registry), Kind::OfTree),
    ]);
}

#[test]
fn yarn_names_the_content_of_a_package_or_its_work_tree() {
    let git = format!("https://github.com/acme/lib.git#commit={SHA}");
    check(vec![
        ("a registry that Yarn does not name", Install::yarn("lib@npm:1.0.0", ""), Kind::Content),
        ("another registry", Install::yarn("lib@npm:1.0.0", "npmRegistryServer: \"http://localhost:4873\"\n"), Kind::Content),
        ("a release from an address of its own", Install::yarn("lib@npm:1.0.0::__archiveUrl=https%3A%2F%2Fsite.example%2Flib.tgz", ""), Kind::Content),
        ("a patch", Install::yarn("lib@patch:lib@npm%3A1.0.0#./p/lib.patch::version=1.0.0&hash=7cc5ca", ""), Kind::Content),
        ("a commit", Install::yarn(&format!("lib@{git}"), ""), Kind::Content),
        ("a package with peers", Install::yarn_with_peers("lib@npm:1.0.0"), Kind::Content),
        ("a patch with peers", Install::yarn_with_peers("lib@patch:lib@npm%3A1.0.0#./p/lib.patch::version=1.0.0&hash=7cc5ca"), Kind::Content),
        ("an archive with peers", Install::yarn_with_peers("lib@file:dist/lib.tgz#dist/lib.tgz::hash=7cc5ca&locator=app%40workspace%3A."), Kind::Content),
        ("a folder with peers, which Yarn gives no checksum", Install::yarn_with_peers("lib@link:../lib").with("yarn.lock", ""), Kind::OfTree),
        ("Yarn 1: a release", Install::yarn_1("lib@^1.0.0", &format!("https://registry.yarnpkg.com/lib/-/lib-1.0.0.tgz#{SHA}")), Kind::Release),
        ("Yarn 1: another registry", Install::yarn_1("lib@^1.0.0", &format!("http://localhost:4873/lib/-/lib-1.0.0.tgz#{SHA}")), Kind::Content),
        ("Yarn 1: a commit", Install::yarn_1("lib@acme/lib", &format!("git+https://github.com/acme/lib.git#{SHA}")), Kind::Content),
        ("Yarn 1: a folder", Install::yarn_1("lib@file:../lib", ""), Kind::OfTree),
        ("a lock file without the state of an install", Install::new(vec![("yarn.lock", "# yarn lockfile v1\n".to_string())]), Kind::OfTree),
    ]);
}

#[test]
fn bun_names_the_content_of_a_package_of_a_registry_and_else_the_work_tree() {
    check(vec![
        ("a release", Install::bun(&format!(r#"["lib@1.0.0", "", {{}}, "{SUM}"]"#)), Kind::Release),
        ("another registry", Install::bun(&format!(r#"["lib@1.0.0", "http://localhost:4873/lib/-/lib-1.0.0.tgz", {{}}, "{SUM}"]"#)), Kind::Content),
        ("another registry without a checksum", Install::bun(r#"["lib@1.0.0", "http://localhost:4873/lib/-/lib-1.0.0.tgz", {}, ""]"#), Kind::OfTree),
        ("a local archive", Install::bun(&format!(r#"["lib@dist/lib.tgz", {{}}, "{SUM}"]"#)), Kind::OfTree),
        ("a commit", Install::bun(&format!(r#"["lib@github:acme/lib#1c6264b", {{}}, "acme-lib-1c6264b", "{SUM}"]"#)), Kind::OfTree),
        ("a folder", Install::bun(r#"["lib@file:../lib", {}]"#), Kind::OfTree),
        ("a lock file of another version than the install", Install::bun(&format!(r#"["lib@2.0.0", "", {{}}, "{SUM}"]"#)), Kind::OfTree),
    ]);
}

/// pnpm keeps what each registry said about a package. Another project can have a public package with the name of
/// a private one, so only the checksum of the lock file proves that this very package is public.
#[test]
fn a_package_of_pnpm_is_public_if_the_public_registry_named_its_checksum() {
    let (public, company) = ("https%3A+registry.npmjs.org", "http%3A+localhost+4873");
    let lock = format!("lockfileVersion: '9.0'\n\npackages:\n\n  lib@1.0.0:\n    resolution: {{integrity: {SUM}}}\n");
    let said = |sum: &str| json!({"name": "lib", "versions": {"1.0.0": {"dist": {"integrity": sum}}}}).to_string();
    for (why, file, text, is_public) in [
        ("nothing", "other", String::new(), false),
        ("the public registry", &*format!("pnpm/v12/metadata/{public}/lib.jsonl"), said(SUM), true),
        ("the public registry, in an older form", "pnpm/metadata-v1.3/registry.npmjs.org/lib.json", said(SUM), true),
        ("a public package of the same name", &format!("pnpm/v12/metadata/{public}/lib.jsonl"), said("sha512-Zm9v"), false),
        ("another registry", &format!("pnpm/v12/metadata/{company}/lib.jsonl"), said(SUM), false),
    ] {
        let (tree, caches) = (Folder::new("scratchcrew-node"), Folder::new("scratchcrew-node"));
        Install::pnpm(&lock, "layoutVersion: 5\n").put(&tree);
        caches.file(file, &text);
        let list = call_with(&caches, &tree.0, &["list"]);
        let library = list.iter().find(|l| l["name"] == "lib").unwrap();
        let is_plain = library["version"] == "1.0.0";
        assert_eq!((is_plain, library["public"] == true), (is_public, is_public), "{why}: a mirror can have another content under the version");
        let folders = Command::new(env!("CARGO_BIN_EXE_scratchcrew")).args(["provider", "node", "caches"]).env("XDG_CACHE_HOME", &caches.0).output().unwrap();
        let is_visible = String::from_utf8(folders.stdout).unwrap().lines().any(|folder| caches.0.join(file).starts_with(folder));
        assert!(is_visible || !is_public, "{why}: a provider in the sandbox of a worker sees the proof");
    }
}

/// Bun leaves the state of another package manager as it is, so the state can be older than the packages.
#[test]
fn a_package_of_a_project_with_bun_and_another_package_manager_has_the_source_that_both_name() {
    let release = json!({"version": "1.0.0", "resolved": PUBLIC, "integrity": SUM});
    let local = json!({"version": "1.0.0", "resolved": "file:dist/lib.tgz", "integrity": SUM});
    let bun_release = format!(r#"["lib@1.0.0", "", {{}}, "{SUM}"]"#);
    let bun_local = format!(r#"["lib@dist/lib.tgz", {{}}, "{SUM}"]"#);
    let with_bun = |other: Install, package: &str| {
        let lock = &Install::bun(package).files[0].1;
        other.with("bun.lock", lock)
    };
    let pnpm = format!("lockfileVersion: '9.0'\npackages:\n  lib@1.0.0:\n    resolution: {{integrity: {SUM}}}\n");
    check(vec![
        ("a release in both", with_bun(Install::npm(&release), &bun_release), Kind::Release),
        ("npm, then Bun with a local archive", with_bun(Install::npm(&release), &bun_local), Kind::OfTree),
        ("pnpm, then Bun with a local archive", with_bun(Install::pnpm(&pnpm, ""), &bun_local), Kind::OfTree),
        ("Yarn, then Bun with a local archive", with_bun(Install::yarn("lib@npm:1.0.0", ""), &bun_local), Kind::OfTree),
        ("Yarn 1, then Bun with a folder", with_bun(Install::yarn_1("lib@^1.0.0", PUBLIC), r#"["lib@file:../lib", {}]"#), Kind::OfTree),
        ("a local archive, then Bun with a release", with_bun(Install::npm(&local), &bun_release), Kind::OfTree),
        ("a lock file of Bun that cannot be read", Install::npm(&release).with("bun.lock", "{"), Kind::OfTree),
        ("the binary lock file of an older Bun", Install::npm(&release).with("bun.lockb", "#!/usr/bin/env bun"), Kind::OfTree),
    ]);
}

/// The state of the install calls these packages releases.
#[test]
fn a_package_that_the_developer_changed_belongs_to_its_work_tree() {
    let release = || Install::npm(&json!({"version": "1.0.0", "resolved": PUBLIC, "integrity": SUM}));
    let trees = [Folder::new("scratchcrew-node"), Folder::new("scratchcrew-node")];
    for tree in &trees {
        release().put(tree);
        tree.file("patches/other+1.0.0.patch", "");
    }
    assert_eq!(kind(&trees), Kind::Release, "a patch of another package");
    for tree in &trees {
        tree.file("patches/lib+1.0.0.patch", "");
    }
    assert_eq!(kind(&trees), Kind::OfTree, "a patch of the program patch-package");

    let (trees, outside) = ([Folder::new("scratchcrew-node"), Folder::new("scratchcrew-node")], Folder::new("scratchcrew-node"));
    outside.file("lib/package.json", r#"{"name":"lib","version":"1.0.0"}"#);
    for tree in &trees {
        release().put(tree);
        std::fs::remove_dir_all(tree.0.join("node_modules/lib")).unwrap();
        std::os::unix::fs::symlink(outside.0.join("lib"), tree.0.join("node_modules/lib")).unwrap();
    }
    assert_eq!(kind(&trees), Kind::OfTree, "a link to a folder of the developer");
}

/// The folder `node_modules` has only a link to the package. It can lead to a store that all projects of the
/// computer share.
#[test]
fn a_package_in_a_store_has_the_source_that_the_install_of_its_link_names() {
    let store = Folder::new("scratchcrew-node");
    let pnpm = |tree: &Folder, resolution: &str| {
        let lock = format!("lockfileVersion: '9.0'\npackages:\n  lib@x:\n    resolution: {{{resolution}}}\n    version: 1.0.0\n");
        tree.file("pnpm-lock.yaml", &lock);
        tree.file("node_modules/.pnpm/lock.yaml", &lock);
        tree.file("node_modules/.modules.yaml", &json!({"virtualStoreDir": store.0.join("links")}).to_string());
        store.0.join("links/@/lib/1.0.0/aae79d50/node_modules/lib")
    };
    let npm = |tree: &Folder, package: &Value| {
        let packages = json!({"packages": {"node_modules/lib": package}}).to_string();
        tree.file("package-lock.json", &packages);
        tree.file("node_modules/.package-lock.json", &packages);
        tree.0.join("node_modules/.store/lib@1.0.0-TjV3/node_modules/lib")
    };
    type Put<'a> = Box<dyn Fn(&Folder) -> std::path::PathBuf + 'a>;
    let cases: Vec<(&str, Put, Kind)> = vec![
        ("pnpm: a registry that it does not name", Box::new(|tree| pnpm(tree, &format!("integrity: {SUM}"))), Kind::Content),
        ("pnpm: a local archive", Box::new(|tree| pnpm(tree, &format!("integrity: {SUM}, tarball: file:lib.tgz"))), Kind::Content),
        ("pnpm: an archive without a checksum", Box::new(|tree| pnpm(tree, "tarball: https://site.example/latest.tgz")), Kind::OfTree),
        ("npm: a release", Box::new(|tree| npm(tree, &json!({"version": "1.0.0", "resolved": PUBLIC, "integrity": SUM}))), Kind::Release),
        ("npm: a local archive", Box::new(|tree| npm(tree, &json!({"version": "1.0.0", "resolved": "file:dist/lib.tgz", "integrity": SUM}))), Kind::Content),
        (
            "a link of the developer",
            Box::new(|tree| {
                pnpm(tree, &format!("integrity: {SUM}"));
                store.0.join("own/lib")
            }),
            Kind::OfTree,
        ),
    ];
    for (why, put, expected) in cases {
        let trees = [Folder::new("scratchcrew-node"), Folder::new("scratchcrew-node")];
        for tree in &trees {
            tree.file("package.json", r#"{"dependencies":{"lib":"*"}}"#);
            let real = put(tree);
            std::fs::create_dir_all(&real).unwrap();
            std::fs::write(real.join("package.json"), r#"{"name":"lib","version":"1.0.0"}"#).unwrap();
            std::os::unix::fs::symlink(&real, tree.0.join("node_modules/lib")).unwrap();
        }
        assert_eq!(kind(&trees), expected, "{why}");
    }
}

/// The state of a workspace lies in its root, also for a package in a folder of the workspace.
#[test]
fn a_package_of_a_workspace_and_an_indirect_one_follow_the_same_rule() {
    let tree = Folder::new("scratchcrew-node");
    tree.file("package.json", r#"{"workspaces":["packages/*"]}"#);
    tree.file("packages/shop/package.json", r#"{"dependencies":{"lib":"1.0.0"}}"#);
    let packages = json!({"packages": {
        "packages/shop/node_modules/lib": {"version": "1.0.0", "resolved": PUBLIC, "integrity": SUM},
        "node_modules/used": {"version": "2.0.0", "resolved": "file:../used"},
        "node_modules/public": {"version": "3.0.0", "resolved": "https://registry.npmjs.org/public/-/public-3.0.0.tgz"},
    }});
    tree.file("node_modules/.package-lock.json", &packages.to_string());
    tree.file("packages/shop/node_modules/lib/package.json", r#"{"name":"lib","version":"1.0.0","dependencies":{"used":"*","public":"*"}}"#);
    tree.file("node_modules/used/package.json", r#"{"name":"used","version":"2.0.0"}"#);
    tree.file("node_modules/public/package.json", r#"{"name":"public","version":"3.0.0"}"#);
    let list = call(&tree.0, &["list"]);
    assert_eq!((&list[0]["name"], &list[0]["version"]), (&"lib".into(), &"1.0.0".into()));
    let related = call(&tree.0, &["related"]);
    let of = |name: &str| related.iter().find(|l| l["name"] == name).unwrap();
    assert_eq!((&of("public")["version"], of("public")["of_tree"] == true), (&"3.0.0".into(), false));
    assert!(of("used")["version"].as_str().unwrap().starts_with("2.0.0#") && of("used")["of_tree"] == true, "{related:?}");
}

#[test]
fn a_package_that_many_folders_name_is_in_the_list_once() {
    let tree = Folder::new("scratchcrew-node");
    for part in ["", "parts/one/", "parts/two/"] {
        tree.file(&format!("{part}package.json"), r#"{"dependencies": {"lib": "1", "typescript": "5", "absent": "1"}}"#);
    }
    for (name, version) in [("lib", "1.0.0"), ("typescript", "5.0.0")] {
        tree.file(&format!("node_modules/{name}/package.json"), &json!({"name": name, "version": version}).to_string());
    }
    let mut names: Vec<String> = call(&tree.0, &["list"]).iter().map(|library| library["name"].as_str().unwrap().to_string()).collect();
    names.sort();
    assert_eq!(names, ["absent", "lib", "std"]);
}

#[test]
fn a_package_with_an_alias_has_a_mark_and_shows_no_name_to_be_public() {
    const NPM: &str = r#"{"packages": {"node_modules/ui": {"name": "lib", "version": "1.0.0", "resolved": "ADDRESS", "integrity": "SUM"}}}"#;
    let yarn = "ui@npm:lib@1.0.0:\n  version \"1.0.0\"\n  resolved \"ADDRESS\"\n  integrity SUM\n";
    let fill = |text: &str| text.replace("ADDRESS", PUBLIC).replace("SUM", SUM);
    for (tool, state, text) in [("npm", "node_modules/.package-lock.json", NPM), ("Yarn 1", "yarn.lock", yarn), ("no state", "unused", "")] {
        let tree = Folder::new("scratchcrew-node");
        tree.file("package.json", r#"{"dependencies": {"ui": "npm:lib@1.0.0"}}"#);
        tree.file("node_modules/ui/package.json", r#"{"name": "lib", "version": "1.0.0"}"#);
        tree.file("node_modules/ui/index.js", "exports.a = 1;");
        // A package that is newer than the state of the install is an edited one.
        tree.file(state, &fill(text));
        if tool == "Yarn 1" {
            tree.file("node_modules/.yarn-integrity", r#"{"topLevelPatterns": ["ui@npm:lib@1.0.0"]}"#);
        }
        for request in [&["list"][..], &["resolve", "ui"]] {
            let found = call(&tree.0, request);
            let ui = found.iter().find(|library| library["name"] == "ui").unwrap_or_else(|| panic!("{tool}: {found:?}"));
            assert!(ui["version"].as_str().unwrap().starts_with("1.0.0#") && ui["source"].is_string(), "{tool}: {ui}");
            assert!(ui["public"] != true, "{tool}: {ui}");
        }
    }
}

#[test]
fn a_folder_with_another_package_than_the_project_asks_for_is_no_library() {
    let tree = Folder::new("scratchcrew-node");
    tree.file("package.json", r#"{"dependencies": {"ui": "npm:lib@1.0.0", "plain": "1.0.0"}}"#);
    tree.file("node_modules/ui/package.json", r#"{"name": "other", "version": "1.0.0"}"#);
    tree.file("node_modules/plain/package.json", r#"{"name": "other", "version": "1.0.0"}"#);
    let found = call(&tree.0, &["list"]);
    assert!(found.iter().all(|library| library["source"].is_null()), "{found:?}");
}

#[test]
fn a_name_in_the_manifest_of_a_public_package_is_public() {
    let manifest = |other: &str| {
        json!({"peerDependencies": {format!("{other}-peer"): "*", "own": "*"}, "optionalDependencies": {format!("{other}-optional"): "*"},
               "dependencies": {format!("{other}-used"): "*"}, "bin": {format!("{other}-program"): "run.js"}})
    };
    let entry = |address: &str, other: &str| {
        let mut entry = manifest(other);
        entry["resolved"] = address.into();
        entry["integrity"] = SUM.into();
        entry
    };
    const CORP: &str = "https://npm.example/corp/-/corp-1.0.0.tgz";
    let npm = json!({"packages": {"node_modules/lib": entry(PUBLIC, "known"), "node_modules/corp": entry(CORP, "corp")}});
    let bun = json!({"packages": {"lib": ["lib@1.0.0", "", manifest("known"), SUM], "corp": ["corp@1.0.0", CORP, manifest("corp"), SUM]}});
    for (file, lock) in [("package-lock.json", npm), ("bun.lock", bun)] {
        let tree = Folder::new("scratchcrew-node");
        // The project decides where `own` comes from, and nothing says it.
        tree.file("package.json", r#"{"dependencies": {"own": "1"}}"#);
        tree.file(file, &lock.to_string());
        let found = call(&tree.0, &["list"]);
        let public = found.iter().filter(|library| library["public"] == true).flat_map(|library| library["unlisted"].as_array().into_iter().flatten());
        let mut names: Vec<&str> = public.filter_map(Value::as_str).collect();
        names.sort_unstable();
        assert_eq!(names, ["known-optional", "known-peer", "known-program", "known-used", "lib"], "{file}: {found:?}");
    }
}

/// The address of the archive names the public package, and the project gives it a name of its own.
#[test]
fn the_address_of_a_public_package_proves_no_other_name() {
    let of = |name: &str| format!("https://registry.npmjs.org/{name}/-/lib-1.0.0.tgz");
    let own = of("lib");
    let npm = |resolved: &str| json!({"packages": {"node_modules/ui": {"version": "1.0.0", "resolved": resolved, "integrity": SUM}}}).to_string();
    let lock = |resolved: &str| format!("\"ui@{resolved}\":\n  version \"1.0.0\"\n  resolved \"{resolved}\"\n");
    let state = |resolved: &str| json!({"lockfileEntries": {format!("ui@{resolved}"): resolved}}).to_string();
    let bun = |resolved: &str| format!("{{\"packages\": {{\"ui\": [\"ui@1.0.0\", \"{resolved}\", {{}}, \"{SUM}\"]}}}}");
    for (resolved, is_public) in [(own.as_str(), false), (&of("@scope/ui"), false), (&of("ui"), true)] {
        for (tool, files) in [
            ("npm", vec![("package-lock.json", npm(resolved)), ("node_modules/.package-lock.json", npm(resolved))]),
            ("Yarn 1", vec![("yarn.lock", lock(resolved)), ("node_modules/.yarn-integrity", state(resolved))]),
            ("bun", vec![("bun.lock", bun(resolved))]),
        ] {
            let tree = Folder::new("scratchcrew-node");
            tree.file("package.json", &json!({"dependencies": {"ui": resolved}}).to_string());
            tree.file("node_modules/ui/package.json", r#"{"name": "ui", "version": "1.0.0"}"#);
            for (file, text) in &files {
                tree.file(file, text);
            }
            let found = call(&tree.0, &["list"]);
            let ui = found.iter().find(|library| library["name"] == "ui").unwrap();
            assert!((ui["public"] == true) == is_public && ui["version"].as_str().unwrap().contains('#') != is_public, "{tool}, {resolved}: {ui}");
        }
    }
}
