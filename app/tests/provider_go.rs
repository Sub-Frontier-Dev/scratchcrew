//! The code that the provider `go` gives for a module. A build can take a folder, another module or the copy in
//! a vendor folder in the place of the published module, and the index must have the code of the build. Each
//! project is there twice, as two work trees with the same build files and other code in the folders.

use std::path::{Path, PathBuf};
use std::process::Command;

use scratchcrew_testing::Folder;
use serde_json::Value;

/// The module cache, and two folders with a project `shop` in each.
struct Bed {
    roots: [Folder; 2],
    home: Folder,
}

struct Answer {
    lines: Vec<Value>,
    errors: String,
    ok: bool,
}

impl Bed {
    /// `files` are the files of both roots. A text `CODE` in one becomes another text in each root.
    fn new(files: &[(&str, &str)]) -> Bed {
        let bed = Bed { roots: [Folder::new("scratchcrew-go"), Folder::new("scratchcrew-go")], home: Folder::new("scratchcrew-go") };
        for (at, root) in bed.roots.iter().enumerate() {
            for (name, text) in files {
                root.file(name, &text.replace("CODE", &format!("Of{at}")));
            }
        }
        for module in ["a.org/lib@v1.0.0", "b.org/fork@v2.0.0+incompatible", "a.org/used@v1.0.0"] {
            bed.home.file(&format!("mod/{module}/lib.go"), &format!("package lib // {module}\n"));
        }
        bed.home.file("mod/b.org/fork@v2.0.0+incompatible/go.mod", "module b.org/fork\nrequire a.org/used v0.1.0\n");
        bed
    }

    fn tree(&self, at: usize) -> PathBuf {
        self.roots[at].join("shop")
    }

    fn call(&self, at: usize, call: &[&str]) -> Answer {
        let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
        command.args(["provider", "go", call[0]]).arg(self.tree(at)).args(&call[1..]).env_remove("SCRATCHCREW_BUILD_IN");
        command.env("SCRATCHCREW_STATE", self.home.join("state")).env("SCRATCHCREW_CACHE", self.home.join("cache")).env("GOMODCACHE", self.home.join("mod"));
        command.env("GOROOT", self.home.join("none")).env("GOPROXY", "file:///no/such/proxy").env("SCRATCHCREW_GO", "/nonexistent/go");
        let output = command.output().unwrap();
        let lines = String::from_utf8(output.stdout).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        Answer { lines, errors: String::from_utf8(output.stderr).unwrap(), ok: output.status.success() }
    }

    /// The module `a.org/lib` in the list of each work tree.
    fn libs(&self) -> [Option<Value>; 2] {
        [0, 1].map(|at| {
            let answer = self.call(at, &["list"]);
            assert!(answer.ok, "{}", answer.errors);
            answer.lines.into_iter().find(|line| line["name"] == "a.org/lib")
        })
    }
}

const REQUIRE: &str = "module a.org/shop\ngo 1.23\nrequire a.org/lib v1.0.0\n";

fn version(library: &Value) -> &str {
    library["version"].as_str().unwrap()
}

/// The text of the file `lib.go` of a library.
fn code(library: &Value) -> String {
    std::fs::read_to_string(Path::new(library["source"].as_str().unwrap()).join("lib.go")).unwrap()
}

#[test]
fn a_folder_that_replaces_a_module_is_one_of_its_work_tree() {
    let workspace = ("shop/go.work", "go 1.23\nuse ./app\nreplace a.org/lib => ../lib\n");
    let part = ("shop/go.work", "go 1.23\nuse (\n\t./app\n\t../lib\n)\n");
    let direct = format!("{REQUIRE}replace a.org/lib => ../lib\n");
    let of_version = format!("{REQUIRE}replace (\n\ta.org/lib v1.0.0 => \"../lib\" // ours\n\ta.org/lib => ./nothing\n)\n");
    for (why, files) in [
        ("go.mod", vec![("shop/go.mod", direct.as_str())]),
        ("go.mod, for one version", vec![("shop/go.mod", &of_version)]),
        ("go.work", vec![workspace, ("shop/app/go.mod", REQUIRE)]),
        ("a part of the workspace", vec![part, ("shop/app/go.mod", REQUIRE)]),
    ] {
        let bed = Bed::new(&[files, vec![("lib/go.mod", "module a.org/lib\n"), ("lib/lib.go", "package lib // CODE\n")]].concat());
        let [one, two] = bed.libs().map(Option::unwrap);
        assert_eq!([code(&one), code(&two)], ["package lib // Of0\n", "package lib // Of1\n"], "{why}");
        assert!(version(&one).starts_with("v1.0.0#") && version(&one) != version(&two) && one["of_tree"] == true, "{why}: {one} {two}");
        for asked in ["a.org/lib", "a.org/lib@v1.0.0", &format!("a.org/lib@{}", version(&one))] {
            assert_eq!(bed.call(0, &["resolve", asked]).lines[0]["source"], one["source"], "{why}: {asked}");
        }
        let other = bed.call(1, &["resolve", &format!("a.org/lib@{}", version(&one))]);
        assert!(!other.ok && other.errors.contains(version(&one)), "{why}: the content of the other work tree: {}", other.errors);
        assert_eq!(bed.call(0, &["origin", "a.org/lib"]).lines[0].get("repository"), None, "{why}: nothing says where the folder is from");
    }
}

#[test]
fn a_folder_of_the_repository_is_no_library() {
    let replaced = format!("{REQUIRE}replace a.org/lib => ./lib\n");
    let workspace = [("shop/go.work", "go 1.23\nuse (\n\t./app\n\t./lib\n)\n"), ("shop/app/go.mod", REQUIRE)];
    let vendored = [("shop/go.mod", replaced.as_str()), ("shop/vendor/modules.txt", "# a.org/lib v1.0.0 => ./lib\n"), ("shop/vendor/a.org/lib/lib.go", "")];
    for files in [vec![("shop/go.mod", replaced.as_str())], workspace.to_vec(), vendored.to_vec()] {
        let bed = Bed::new(&[files, vec![("shop/lib/go.mod", "module a.org/lib\n"), ("shop/lib/lib.go", ""), ("shop/lib/part/part.go", "")]].concat());
        assert_eq!(bed.libs(), [None, None]);
        for asked in ["a.org/lib", "a.org/lib/part", "a.org/lib@v1.0.0"] {
            let answer = bed.call(0, &["resolve", asked]);
            assert!(!answer.ok && answer.errors.contains("is a folder of the repository"), "{asked}: {}", answer.errors);
        }
    }
}

#[test]
fn a_folder_that_is_not_there_is_the_reason_of_its_module() {
    let bed = Bed::new(&[("shop/go.mod", &format!("{REQUIRE}replace a.org/lib => ../lib\n"))]);
    for library in bed.libs().map(Option::unwrap) {
        assert!(library["missing"].as_str().unwrap().contains("that replaces it is not here") && library["of_tree"] == true, "{library}");
    }
    let answer = bed.call(0, &["resolve", "a.org/lib"]);
    assert!(!answer.ok && answer.errors.contains("that replaces it is not here"), "the published module is another code: {}", answer.errors);
}

#[test]
fn a_module_that_replaces_another_one_has_the_name_of_the_import() {
    let sum = "b.org/fork v2.0.0+incompatible h1:AAAA=\n";
    let files = |sum| {
        vec![
            ("shop/go.mod", "module a.org/shop\ngo 1.23\nrequire (\n\ta.org/lib v1.0.0\n\ta.org/used v1.0.0 // indirect\n)\nreplace a.org/lib => b.org/fork v2.0.0+incompatible\n"),
            ("shop/go.sum", sum),
        ]
    };
    let bed = Bed::new(&files(sum));
    let [one, two] = bed.libs().map(Option::unwrap);
    assert_eq!((&one, one.get("of_tree")), (&two, None), "the build files name the content");
    assert!(version(&one).starts_with("v2.0.0+incompatible#") && code(&one).contains("b.org/fork"), "{one}");
    assert_eq!(one["import"], "import \"a.org/lib/{folder/}\"");
    assert_ne!(version(&one), version(&Bed::new(&files("b.org/fork v2.0.0+incompatible h1:BBBB=\n")).libs()[0].clone().unwrap()), "another content");
    assert_eq!(bed.call(0, &["resolve", "a.org/lib"]).lines[0]["version"], one["version"]);
    let related = bed.call(0, &["related"]).lines;
    assert_eq!((&related[0]["name"], &related[0]["near"]), (&"a.org/used".into(), &"a.org/lib".into()), "what the module in its place requires");
    // Another version of the same module is a release.
    let bed = Bed::new(&[("shop/go.mod", "module a.org/shop\ngo 1.23\nrequire a.org/lib v0.9.0\nreplace a.org/lib => a.org/lib v1.0.0\n")]);
    let [one, _] = bed.libs().map(Option::unwrap);
    assert_eq!((version(&one), code(&one).contains("v1.0.0")), ("v1.0.0", true));
}

#[test]
fn a_vendor_folder_gives_the_code_of_each_module_in_it() {
    let list = "# a.org/lib v1.0.0\n## explicit; go 1.21\na.org/lib\n# a.org/lib/sub v1.1.0\n## explicit\na.org/lib/sub\n";
    let manifest = "module a.org/shop\ngo 1.23\nrequire (\n\ta.org/lib v1.0.0\n\ta.org/lib/sub v1.1.0\n)\n";
    let files = [("shop/go.mod", manifest), ("shop/vendor/modules.txt", list), ("shop/vendor/a.org/lib/lib.go", "package lib // CODE\n"), ("shop/vendor/a.org/lib/sub/sub.go", "")];
    let bed = Bed::new(&files);
    let [one, two] = bed.libs().map(Option::unwrap);
    assert_eq!([code(&one), code(&two)], ["package lib // Of0\n", "package lib // Of1\n"], "a project can change its copy");
    assert!(version(&one) != version(&two) && one["of_tree"] == true, "{one} {two}");
    assert_eq!(one["parts"], serde_json::json!(["lib.go"]), "the other module below it is a library of its own");
    let sub = bed.call(0, &["resolve", "a.org/lib/sub"]).lines;
    assert_eq!((&sub[0]["name"], sub[0]["source"].as_str()), (&"a.org/lib/sub".into(), bed.tree(0).join("vendor/a.org/lib/sub").to_str()));
    // The same copy in both work trees is one content.
    let bed = Bed::new(&files.map(|(name, text)| (name, if name.ends_with("lib.go") { "package lib\n" } else { text })));
    let [one, two] = bed.libs().map(Option::unwrap);
    assert_eq!(version(&one), version(&two));
}

#[test]
fn a_package_path_can_come_after_the_version() {
    let bed = Bed::new(&[("shop/go.mod", REQUIRE)]);
    bed.home.file("mod/a.org/lib@v1.0.0/part/deep/deep.go", "");
    for asked in [&["a.org/lib@v1.0.0/part/deep"][..], &["a.org/lib/part/deep"], &["a.org/lib/part/deep@v1.0.0"], &["a.org/lib/part/deep", "v1.0.0"]] {
        let answer = bed.call(0, &[&["resolve"], asked].concat());
        assert!(answer.ok, "{asked:?}: {}", answer.errors);
        assert_eq!((&answer.lines[0]["name"], &answer.lines[0]["version"]), (&"a.org/lib".into(), &"v1.0.0".into()), "{asked:?}");
    }
    // A path below a module can be another module, which the project does not have. The proxy learns its name
    // only if the module of the project is public.
    let answer = bed.call(0, &["resolve", "a.org/lib/other"]);
    assert!(!answer.ok && answer.errors.contains("the registry was not asked for it"), "{}", answer.errors);
    bed.home.file("mod/cache/download/sumdb/sum.golang.org/lookup/a.org/lib@v1.0.0", "");
    let answer = bed.call(0, &["resolve", "a.org/lib/other"]);
    assert!(!answer.ok && answer.errors.contains("has no module for a.org/lib/other"), "{}", answer.errors);
}
