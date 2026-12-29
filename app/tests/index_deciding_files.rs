//! Each file that decides the versions of a project asks for a new list of libraries when it changes. A work tree
//! with such a change must never use the list of the checkout. With the providers of scratchcrew, a made-up graph
//! program, and no tool of any language.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use scratchcrew_index::index::Indexer;
use scratchcrew_index::index::provider::Providers;
use scratchcrew_index::index::takeover::Origin;
use scratchcrew_testing::Folder;

/// The provider, the files of its project, and the file that changes or is new.
type Case = (&'static str, &'static [(&'static str, &'static str)], (&'static str, &'static str));

const NPM: (&str, &str) = ("package.json", r#"{"dependencies": {"left": "1.0.0"}}"#);
const NET: (&str, &str) =
    ("app/app.csproj", r#"<Project><Import Project="../eng/Own.settings" /><ItemGroup><PackageReference Include="left" Version="$(Left)" /></ItemGroup></Project>"#);
const CMAKE: (&str, &str) = ("CMakeLists.txt", "project(own)\n");
const GRADLE: (&str, &str) = ("build.gradle", "apply from: 'gradle/libs.groovy'\ndependencies { implementation Deps.LEFT }\n");
const PIP: (&str, &str) = ("requirements.txt", "-r more/base.in\nleft\n");
const COMPOSER: (&str, &str) = ("composer.json", r#"{"require": {"acme/left": "1.0.0"}, "extra": {"patches": {"acme/left": {"why": "fixes/left.diff"}}}}"#);

const CASES: &[Case] = &[
    ("node", &[NPM], ("patches/left+1.0.0.patch", "+one\n")),
    ("node", &[NPM, ("patches/left+1.0.0.patch", "+one\n")], ("patches/left+1.0.0.patch", "+two\n")),
    ("node", &[NPM, ("pnpm-workspace.yaml", "packages: []\n")], ("pnpm-workspace.yaml", "patchedDependencies:\n  left: patches/left.patch\n")),
    ("dotnet", &[NET, ("eng/Versions.props", "<Project />")], ("eng/Versions.props", "<Project><PropertyGroup><Left>2.0.0</Left></PropertyGroup></Project>")),
    ("dotnet", &[NET, ("eng/Own.settings", "<Project />")], ("eng/Own.settings", "<Project><PropertyGroup><Left>2.0.0</Left></PropertyGroup></Project>")),
    ("dotnet", &[NET], ("eng/more.targets", "<Project />")),
    ("jvm", &[GRADLE, ("buildSrc/src/main/java/Deps.java", "class Deps {}")], ("buildSrc/src/main/java/Deps.java", "class Deps { static String LEFT = \"a:left:2\"; }")),
    ("jvm", &[GRADLE, ("buildSrc/build.gradle", "")], ("buildSrc/src/main/kotlin/own.gradle.kts", "dependencies {}")),
    ("jvm", &[GRADLE, ("gradle/libs.groovy", "")], ("gradle/libs.groovy", "ext.left = '2'")),
    (
        "jvm",
        &[GRADLE, ("settings.gradle", "pluginManagement { includeBuild 'rules' }"), ("rules/build.gradle", ""), ("rules/src/main/java/Deps.java", "class Deps {}")],
        ("rules/src/main/java/Deps.java", "class Deps { static String LEFT = \"a:left:2\"; }"),
    ),
    ("jvm", &[GRADLE, ("gradle.lockfile", "a:left:1=compileClasspath\n")], ("gradle.lockfile", "a:left:2=compileClasspath\n")),
    ("python", &[PIP, ("more/base.in", "-c ../pins.list\n"), ("pins.list", "left==1.0.0\n")], ("pins.list", "left==2.0.0\n")),
    ("python", &[PIP, ("more/base.in", "right==1.0.0\n")], ("more/base.in", "right==2.0.0\n")),
    ("python", &[("pyproject.toml", "[project]\n"), ("requirements/base.txt", "left==1.0.0\n")], ("requirements/base.txt", "left==2.0.0\n")),
    ("python", &[("pyproject.toml", "[project]\n")], ("requirements/dev.in", "left==2.0.0\n")),
    ("python", &[PIP], ("test-requirements.txt", "right==2.0.0\n")),
    ("php", &[COMPOSER, ("fixes/left.diff", "+one\n")], ("fixes/left.diff", "+two\n")),
    ("ruby", &[("Gemfile", "eval_gemfile 'gems/common'\n"), ("gems/common", "gem 'left', '1.0.0'\n")], ("gems/common", "gem 'left', '2.0.0'\n")),
    ("ruby", &[("Gemfile", "eval_gemfile File.join(__dir__, \"gems\", \"common.rb\")\n"), ("gems/common.rb", "")], ("gems/common.rb", "gem 'left', '2.0.0'\n")),
    // A file that a build file names and that comes later.
    ("python", &[PIP], ("more/base.in", "right==2.0.0\n")),
    ("dotnet", &[("own.csproj", "<Project><Import Project=\"eng/versions.xml\" /></Project>\n")], ("eng/versions.xml", "<Project />\n")),
    ("ruby", &[("Gemfile", "eval_gemfile 'gems/common'\n")], ("gems/common", "gem 'left', '2.0.0'\n")),
    ("jvm", &[("build.gradle", "file(\"gradle/deps.txt\").readLines()\n")], ("gradle/deps.txt", "a:left:2\n")),
    ("go", &[("app/go.mod", "module own\n")], ("app/mise.toml", "[tools]\ngo = '1.25.5'\n")),
    ("go", &[("go.mod", "module own\n"), ("mise.toml", "[tools]\ngo = '1.25'\n")], ("mise.lock", "[[tools.go]]\nversion = '1.25.5'\n")),
    ("rust", &[("Cargo.toml", "[package]\nname = \"own\"\n")], (".config/mise/conf.d/rust.toml", "[tools]\nrust = '1.85.0'\n")),
    ("ruby", &[("Gemfile", "gem 'left'\n")], ("mise/config.local.toml", "[tools]\nruby = '3.4.8'\n")),
    ("ruby", &[("Gemfile", "gem 'left'\n")], (".miserc.toml", "env = ['ci']\n")),
    ("jvm", &[GRADLE, (".tool-versions", "java temurin-17\n")], (".tool-versions", "java temurin-21\n")),
    ("php", &[COMPOSER], (".config/mise.toml", "[tools]\nphp = '8.3'\n")),
    ("lua", &[("a-1.0-1.rockspec", "package = 'a'\ndependencies = {}\n")], ("mise.toml", "[tools]\nluajit = '2.1'\n")),
    ("dotnet", &[NET], (".tool-versions", "dotnet 8.0.404\n")),
    ("python", &[PIP], ("mise.toml", "[tools]\npython = '3.12'\n")),
    ("rust", &[("Cargo.toml", "[package]\nname = \"own\"\n"), (".cargo/config.toml", "")], (".cargo/config.toml", "[patch.crates-io]\nleft = { path = \"left\" }\n")),
    ("c", &[CMAKE, ("src/a.c", "int a;\n"), ("fixes/a.patch", "+one\n")], ("fixes/a.patch", "+two\n")),
    ("c", &[CMAKE, ("src/a.c", "int a;\n"), ("fixes/a.patch", "+one\n")], ("fixes/b.diff", "+two\n")),
];

fn git(folder: &Path, arguments: &[&str]) {
    let identity = ["-c", "user.name=test", "-c", "user.email=test@localhost"];
    let done = Command::new("git").arg("-C").arg(folder).args(identity).args(arguments).output().unwrap();
    assert!(done.status.success(), "git {arguments:?}: {}", String::from_utf8_lossy(&done.stderr));
}

fn write(tree: &Path, (file, text): (&str, &str)) {
    std::fs::create_dir_all(tree.join(file).parent().unwrap()).unwrap();
    std::fs::write(tree.join(file), text).unwrap();
}

fn tree_of(repo: &Path, name: &str) -> PathBuf {
    let tree = repo.with_file_name(name);
    git(repo, &["worktree", "add", "--quiet", "--detach", tree.to_str().unwrap(), "HEAD"]);
    tree
}

#[tokio::test]
async fn a_change_of_a_file_that_decides_the_versions_asks_for_a_new_list() {
    // SAFETY: this file has one test, and no other thread reads the variable now.
    unsafe { std::env::set_var("SCRATCHCREW_INDEX_MEMORY_MB", "0") };
    for (provider, files, change) in CASES {
        let what = format!("{provider}: {}", change.0);
        let (root, graph, cache) = (Folder::new("scratchcrew-decides"), Folder::new("scratchcrew-decides"), Folder::new("scratchcrew-decides"));
        let (repo, providers) = (root.0.join("repo"), root.0.join("providers"));
        std::fs::create_dir_all(&providers).unwrap();
        files.iter().for_each(|file| write(&repo, *file));
        git(&repo, &["init", "--quiet", "--initial-branch", "main"]);
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "--quiet", "-m", "start"]);
        root.program(
            &format!("providers/{provider}"),
            &format!(
                "#!/bin/sh\nexec /usr/bin/env -i PATH=/nonexistent HOME={0} SCRATCHCREW_STATE={0} SCRATCHCREW_CACHE={0} {1} provider {provider} \"$@\"\n",
                root.0.join("home").display(),
                env!("CARGO_BIN_EXE_scratchcrew")
            ),
        );
        std::fs::write(graph.0.join("by-folder"), "").unwrap();
        let indexer = Arc::new(Indexer {
            providers: Providers { built_in: Vec::new(), folders: vec![providers] },
            ..Indexer::plain(graph.program("graph", include_str!("data/graph.py")), cache.0.clone())
        });
        let start = async |tree: &Path| indexer.start(tree, None).await.unwrap().1.libraries;
        start(&repo).await;

        let other = tree_of(&repo, "other");
        write(&other, *change);
        assert_eq!(start(&other).await, Origin::Built, "{what}: a change before the start");
        assert!(!indexer.is_outdated(&other).await && !indexer.is_outdated(&repo).await, "{what}: a change before the start");

        let same = tree_of(&repo, "same");
        assert_eq!(start(&same).await, Origin::Borrowed, "{what}: the same files");
        assert!(!indexer.is_outdated(&same).await, "{what}: the same files");
        // Not the content of the other tree, whose list would fit.
        write(&same, (change.0, &format!("{}\n", change.1)));
        assert!(indexer.is_outdated(&same).await, "{what}: a change after the start");
        assert_eq!(start(&same).await, Origin::Built, "{what}: a change after the start");
        assert!(!indexer.is_outdated(&same).await, "{what}: the new list");
    }
}
