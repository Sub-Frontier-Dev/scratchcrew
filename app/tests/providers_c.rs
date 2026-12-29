//! The provider for C and C++, with a small system of its own: a compiler, CMake and Meson are scripts, and
//! the headers and the files of pkg-config lie in a folder of the test.

use std::path::{Path, PathBuf};
use std::process::Command;

use scratchcrew_testing::Folder;
use serde_json::{Value, json};

/// A computer with a compiler and some libraries, and a project on it.
struct Bed {
    root: Folder,
}

impl Bed {
    fn new() -> Bed {
        let root = Folder::new("scratchcrew-c");
        let at = root.0.display().to_string();
        let compiler = |version: &str| {
            format!(
                "#!/bin/sh\necho \"$0 $*\" >> {at}/calls\ncat >&2 <<END\nTarget: {arch}-linux-gnu\n{version}\n#include <...> search starts here:\n {at}/usr/lib/gcc/x/14/../../../../include/c++/14\n {at}/usr/include\nEnd of search list.\nEND\n",
                arch = std::env::consts::ARCH
            )
        };
        root.program("bin/g++", &compiler("gcc version 14.2.0 (Test)"));
        root.program("bin/clang++", &compiler("clang version 19.1.7"));
        std::fs::create_dir_all(root.0.join("usr/lib/gcc/x/14")).unwrap();
        root.file("usr/include/c++/14/optional", "class optional;\n");
        root.file("usr/include/stdio.h", "int printf();\n");
        for (name, version, options) in
            [("zlib", "1.3.1", ""), ("libcurl", "8.9.0", ""), ("glib-2.0", "2.84.0", "/glib-2.0"), ("gio-2.0", "2.84.0", "/glib-2.0"), ("other", "7", "")]
        {
            root.file(
                &format!("usr/lib/pkgconfig/{name}.pc"),
                &format!("prefix={at}/usr\nincludedir=${{prefix}}/include\nURL: https://github.com/shop/{name}\nVersion: {version}\nCflags: -I${{includedir}}{options}\n"),
            );
        }
        root.file("usr/include/zlib.h", "#include \"zconf.h\"\n#include <stdio.h>\n");
        root.file("usr/include/zconf.h", "");
        root.file("usr/include/curl/curl.h", "");
        root.file("usr/include/glib-2.0/glib.h", "");
        root.file("usr/include/nobody.h", "");
        root.file("project/src/main.cpp", "#include <curl/curl.h>\n#include <glib.h>\n#include <zlib.h>\n#include <nobody.h>\n#include <optional>\n#include \"own.h\"\n");
        root.file("project/src/own.h", "");
        Bed { root }
    }

    fn at(&self, path: &str) -> PathBuf {
        self.root.0.join(path)
    }

    /// Whether the call works, with its output or its error output.
    fn call(&self, arguments: &[&str], environment: &[(&str, &Path)]) -> (bool, String) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_scratchcrew"));
        command.args(["provider", "c"]).args(arguments).env("SCRATCHCREW_STATE", self.at("state")).env("SCRATCHCREW_CACHE", self.at("cache"));
        command.env("PATH", format!("{}:/usr/bin:/bin", self.at("bin").display()));
        for variable in [
            "SCRATCHCREW_BUILD_IN",
            "SCRATCHCREW_WEB_CLOSED",
            "CC",
            "PKG_CONFIG_PATH",
            "PKG_CONFIG_LIBDIR",
            "CPM_SOURCE_CACHE",
            "MESON_PACKAGE_CACHE_DIR",
            "CONAN_HOME",
            "VCPKG_ROOT",
            "VCPKG_INSTALLATION_ROOT",
            "VCPKG_DOWNLOADS",
        ] {
            command.env_remove(variable);
        }
        std::fs::create_dir_all(self.at("state")).unwrap();
        let output = command.env("CXX", "g++").env("CONAN_PASSWORD", "made-up").envs(environment.iter().copied()).output().unwrap();
        let works = output.status.success();
        (works, String::from_utf8(if works { output.stdout } else { output.stderr }).unwrap())
    }

    fn lines(&self, call: &str, environment: &[(&str, &Path)]) -> Vec<Value> {
        let (worked, text) = self.call(&[call, self.at("project").to_str().unwrap()], environment);
        assert!(worked);
        text.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
    }

    fn list(&self) -> Vec<Value> {
        self.lines("list", &[])
    }

    fn build(&self) -> Vec<Value> {
        self.lines("list", &[("SCRATCHCREW_BUILD_IN", &self.at("project"))])
    }

    /// The answer for the work tree `tree`.
    fn of_tree(&self, tree: &str, build: bool) -> Vec<Value> {
        let tree = self.at(tree);
        let place = [("SCRATCHCREW_BUILD_IN", tree.as_path())];
        let (works, text) = self.call(&["list", tree.to_str().unwrap()], if build { &place } else { &[] });
        assert!(works, "{text}");
        text.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
    }

    /// The text of the header `fmt.h` of the library `name` in an answer for the work tree `tree`.
    fn header(&self, tree: &str, name: &str, build: bool) -> (PathBuf, String) {
        let lines = self.of_tree(tree, build);
        let header = Path::new(one(&lines, name)["source"].as_str().unwrap()).join("fmt.h");
        let text = std::fs::read_to_string(&header).unwrap();
        (header, text)
    }

    /// What the scripts were called with since the last question.
    fn calls(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.at("calls")).unwrap_or_default();
        std::fs::write(self.at("calls"), "").unwrap();
        text.lines().map(|line| line.split_once("/bin/").map_or(line, |(_, call)| call).to_string()).collect()
    }

    /// A compile database for `src/main.cpp`.
    fn database(&self, folder: &str, command: &str) {
        let entry = json!([{"directory": self.at(folder), "file": self.at("project/src/main.cpp"), "command": command}]);
        self.root.file(&format!("{folder}/compile_commands.json"), &entry.to_string());
    }

    /// A script that writes a build folder as CMake does: `cmake -S SOURCE -B BUILD ...`. It downloads the
    /// library of each call, or takes it from the folder `vendor` of the project, which has no address.
    fn cmake(&self) {
        let command = format!("g++ -I{}", self.at("usr/include/glib-2.0").display());
        let entry = json!([{"directory": "/", "file": self.at("project/src/main.cpp"), "command": command}]);
        let script = r#"#!/bin/sh
echo "$0 $*" >> AT/calls
[ -e AT/broken ] && { echo "CMake Error at $2/CMakeLists.txt:1"; exit 1; }
case "$*" in
*TOP_LEVEL_INCLUDES*CMAKE_PROJECT_INCLUDE=*) without_packages=1 ;;
*) without_packages= ; [ -e AT/unfound ] && { echo "CMake Error: Could not find a package"; exit 1; } ;;
esac
echo 'CMAKE_GENERATOR:INTERNAL=Unix Makefiles' > "$4/CMakeCache.txt"
for name in $(sed -n 's/.*FetchContent_Declare(\([a-z0-9]*\).*/\1/p' "$2/CMakeLists.txt"); do
    mkdir -p "$4/_deps/$name-src" "$4/CMakeFiles/fc-stamp/$name"
    if [ -d "$2/vendor" ]; then
        # CMake does not unpack an archive again that changed at the same path.
        [ -e "$4/CMakeFiles/fc-stamp/$name/done" ] || cp "$2/vendor/"* "$4/_deps/$name-src"
        touch "$4/CMakeFiles/fc-stamp/$name/done"
    else
        cp "$2/CMakeLists.txt" "$4/_deps/$name-src/fmt.h"
        patch=
        if grep -q PATCH "$2/CMakeLists.txt"; then
            patch="patch;-i;$2/fixes/a.patch"
            # CMake does not patch again if the patch changed, and sources that have the patch refuse it.
            if [ ! -e "$4/CMakeFiles/fc-stamp/$name/done" ]; then
                cat "$2/fixes/a.patch" > "$4/_deps/$name-src/patched.h" 2> /dev/null
            fi
            touch "$4/CMakeFiles/fc-stamp/$name/done"
        fi
        echo "command=$patch" > "$4/CMakeFiles/fc-stamp/$name/$name-patch-info.txt"
        echo "url(s)=https://example.org/$name-9.1.0.zip" > "$4/CMakeFiles/fc-stamp/$name/$name-urlinfo.txt"
    fi
    echo "FETCHCONTENT_SOURCE_DIR_$(echo $name | tr a-z A-Z):PATH=" >> "$4/CMakeCache.txt"
done
cat > "$4/compile_commands.json" <<'END'
ENTRY
END
[ -z "$without_packages" ] || { echo "-- Configuring done (0.1s)"; echo "CMake Error: the target was not found"; exit 1; }
"#;
        self.root.program("bin/cmake", &script.replace("AT/", &format!("{}/", self.root.0.display())).replace("ENTRY", &entry.to_string()));
    }
}

/// A package manager on the computer of the test.
impl Bed {
    fn script(&self, name: &str, text: &str) {
        self.root.program(name, &text.replace("AT/", &format!("{}/", self.root.0.display())));
    }

    /// Conan with the package `fmt`. The file `recipe` beside the conanfile holds the revision of its recipe,
    /// and the file `built` says that the package is built.
    fn conan(&self) {
        self.root.file("conan/profiles/default", "");
        self.root.file("conan/credentials.json", "");
        self.script(
            "bin/conan",
            r#"#!/bin/sh
echo "$0 $1 $2 ${CONAN_HOME##*/}" >> AT/calls
home="${CONAN_HOME:-AT/conan}"
case "$1 $2" in
"config home") echo "$home" ;;
"profile detect") mkdir -p "$home/profiles" ;;
"cache path") exit 1 ;;
"graph info")
    if [ -n "$CONAN_PASSWORD" ] || [ "$GIT_CONFIG_GLOBAL" != /dev/null ] || [ -e "$CONAN_HOME/credentials.json" ]; then echo "ERROR: a login of the user" >&2; exit 1; fi
    recipe="${3%/*}/recipe"
    [ "$3" = --requires ] && recipe=AT/one/recipe
    if [ "$3" != --requires ] && [ -e AT/without-sources ] && [ "${*%download_source=True}" != "$*" ]; then echo "ERROR: sources not found" >&2; exit 1; fi
    revision=$(cat "$recipe")
    source="$home/p/$revision/s"
    mkdir -p "$source" && echo "// $revision" > "$source/fmt.h"
    folder="\"$source\""
    [ "$3" != --requires ] && [ -e AT/without-sources ] && folder=null
    lost=
    if grep -q nowhere "$3"; then echo "ERROR: Package 'nowhere/1' not resolved" >&2; lost=1; fi
    cat <<END
{"graph": {"nodes": {
    "0": {"ref": "conanfile", "recipe": "Consumer", "dependencies": {"1": {"direct": true}}},
    "1": {"ref": "fmt/11.0#$revision", "name": "fmt", "version": "11.0", "rrev": "$revision", "package_id": "1", "recipe": "Cache",
          "recipe_folder": "/", "source_folder": $folder, "homepage": "https://github.com/shop/fmt", "context": "host", "dependencies": {}},
    "2": {"ref": "tool/1#1", "name": "tool", "version": "1", "rrev": "1", "recipe": "Cache", "source_folder": "$source", "context": "build"}
}}}
END
    [ -z "$lost" ] ;;
"install "*)
    [ -e AT/built ] || { echo "ERROR: Missing prebuilt package for 'fmt/11.0'" >&2; exit 1; }
    mkdir -p "$4" && touch "$4/conan_toolchain.cmake" ;;
esac
"#,
        );
    }

    /// vcpkg with the port `fmt`, whose header is the file `ports/fmt/fmt.h` of the project.
    fn vcpkg(&self) {
        self.root.file("vcpkg/.vcpkg-root", "");
        self.script(
            "vcpkg/vcpkg",
            r#"#!/bin/sh
echo "x/bin/vcpkg $(echo "$*" | tr ' ' '\n' | grep -v = | tr '\n' ' ')" >> AT/calls
[ "$GIT_CONFIG_GLOBAL" = /dev/null ] || exit 1
for argument; do
    case "$argument" in
    --x-manifest-root=*) project=${argument#*=} ;;
    --x-buildtrees-root=*) trees=${argument#*=} ;;
    --only-binarycaching) exit 1 ;;
    esac
done
mkdir -p "$trees/fmt/src/11.clean" && cp "$project/ports/fmt/fmt.h" "$trees/fmt/src/11.clean"
echo "    fmt[core]:x64-linux@11.0#3 -- $project/ports/fmt"
echo "  * vcpkg-cmake:x64-linux@2024-04-23"
"#,
        );
    }

    /// xmake with the package `fmt`, whose version is the content of the build file. It needs `zlib`, which only
    /// the question in a script names. The packages that the user installed are in `user/packages`.
    fn xmake(&self) {
        self.script(
            "bin/xmake",
            r#"#!/bin/sh
echo "$0 $1 $(basename "$PWD")" >> AT/calls
[ "$2" = core.package.package.installdir ] && { echo '"AT/user/packages"'; exit 0; }
[ "$1" = g ] && exit 0
echo "[info] of the build file"
[ -s xmake.lua ] || exit 0
[ "$1 $2" = "lua -c" ] && [ -e AT/other-xmake ] && { echo "error: cannot import module" >&2; exit 1; }
version=$(cat xmake.lua)
mkdir -p build .xmake && touch build/new .xmake/new
package() {
    folder="$XMAKE_PKG_INSTALLDIR/$2/$3/$4/a1"
    found=
    [ -e "$folder/manifest.txt" ] && touch "$folder/references.txt" && found=", \"fetchinfo\": {\"sysincludedirs\": [\"$folder/include\"]}"
    echo "{\"require\": \"$1\", \"version\": \"$4\", \"installdir\": \"$folder\", \"platforms\": [\"all\"]$5$found}"
}
[ "$1" = lua ] && echo "[\"fmt $version\",\"cmake\",\"expat\"]"
echo "["
[ "$1" = lua ] && package zlib z zlib v1.4 && echo ,
package "fmt $version" f fmt "v$version" ', "deps": ["zlib"], "repo": {"url": "https://github.com/shop/packages.git"}'
echo ', {"require": "cmake", "version": "4.0", "installdir": "/", "platforms": ["@linux"]}'
echo ', {"require": "expat", "version": "2.6", "installdir": "/", "fetchinfo": {"links": ["expat"]}}]'
"#,
        );
    }

    /// Installs a package as the xmake of the user does it. It has a second manifest deep in it.
    fn install(&self, path: &str, header: &str) {
        for (name, text) in [("manifest.txt", "{ }"), ("share/manifest.txt", ""), (&format!("include/{header}"), "// installed\n")] {
            self.root.file(&format!("user/packages/{path}/{name}"), text);
        }
    }

    fn build_with(&self, tree: &str, environment: &[(&str, &Path)]) -> Vec<Value> {
        let tree = self.at(tree);
        let environment = [&[("SCRATCHCREW_BUILD_IN", tree.as_path())], environment].concat();
        let (works, text) = self.call(&["list", tree.to_str().unwrap()], &environment);
        assert!(works, "{text}");
        text.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
    }
}

/// `name version` of each entry, sorted, without the mark of the content.
fn names(lines: &[Value]) -> Vec<String> {
    let version = |l: &Value| {
        let (version, end) = l["version"].as_str().unwrap().split_once("-signatures").map_or((l["version"].as_str().unwrap(), ""), |(version, _)| (version, "-signatures"));
        let is_mark = |mark: &str| mark.len() == 12 && mark.chars().all(|c| c.is_ascii_hexdigit());
        format!("{}{end}", version.rsplit_once('#').filter(|(_, mark)| is_mark(mark)).map_or(version, |(version, _)| version))
    };
    let mut names: Vec<String> = lines.iter().map(|l| format!("{} {}", l["name"].as_str().unwrap(), version(l))).collect();
    names.sort();
    names
}

fn one<'a>(lines: &'a [Value], name: &str) -> &'a Value {
    lines.iter().find(|l| l["name"] == name).unwrap_or_else(|| panic!("no {name} in {lines:?}"))
}

/// The names that stay on this computer although no library of the list has them.
fn unlisted(lines: &[Value]) -> Vec<&str> {
    lines.iter().filter_map(|line| line["unlisted"].as_array()).flatten().map(|name| name.as_str().unwrap()).collect()
}

const GLIB: &str = "glib-2.0 2.84.0-signatures";
const CURL: &str = "libcurl 8.9.0-signatures";
const ZLIB: &str = "zlib 1.3.1-signatures";
const GCC: &str = "std gcc-14.2.0";

#[test]
fn a_project_without_a_build_gets_the_usual_compiler_and_the_libraries_that_it_includes() {
    let bed = Bed::new();
    assert!(bed.list().is_empty(), "C++ files without a build file");
    bed.root.file("project/CMakeLists.txt", "project(shop)\n");
    let lines = bed.list();
    assert_eq!(names(&lines), [GLIB, CURL, GCC, ZLIB]);
    let zlib = one(&lines, "zlib");
    assert_eq!((&zlib["source"], &zlib["parts"]), (&json!(bed.at("usr/include").canonicalize().unwrap()), &json!(["zconf.h", "zlib.h"])), "{zlib}");
    assert_eq!((&zlib["direct"], &zlib["signatures"]), (&json!(true), &json!(true)));
    assert_eq!(one(&lines, "glib-2.0")["names"], json!(["gio-2.0"]));
    let origins = bed.lines("origins", &[]);
    assert_eq!(
        (&one(&origins, "zlib")["repository"], &one(&origins, "zlib")["version"]),
        (&json!("https://github.com/shop/zlib"), &json!("1.3.1")),
        "the documentation knows no mark"
    );
    assert!(bed.lines("related", &[]).is_empty());
    let (works, reason) = bed.call(&["resolve", bed.at("project").to_str().unwrap(), "zlib"], &[]);
    assert!(!works && reason.contains("C and C++ have no package registry"), "{reason}");
    assert_eq!(bed.call(&["public", "c", "zlib", "1.3.1"], &[]), (true, "false\n".into()));
}

#[test]
fn headers_alone_are_a_project_and_a_c_file_in_another_language_is_none() {
    let bed = Bed::new();
    std::fs::remove_file(bed.at("project/src/main.cpp")).unwrap();
    bed.root.file("project/meson.build", "project('shop', 'cpp')\n");
    assert_eq!(names(&bed.list()), [GCC]);
    std::fs::remove_file(bed.at("project/src/own.h")).unwrap();
    assert!(bed.list().is_empty(), "a build file without code");
    std::fs::remove_file(bed.at("project/meson.build")).unwrap();
    bed.calls();
    bed.root.file("project/setup.py", "");
    bed.root.file("project/ext/fast.c", "#include <zlib.h>\n");
    assert!(bed.list().is_empty() && bed.calls().is_empty());
}

#[test]
fn a_makefile_counts_only_if_it_names_c_code() {
    let bed = Bed::new();
    bed.root.file("project/Makefile", "test:\n\tpython3 -m pytest tests/test.py\n");
    assert!(bed.list().is_empty(), "a Makefile of another language");
    for (name, text) in [
        ("Makefile", "shop: src/main.o\n\t$(CXX) -o $@ $^\n"),
        ("GNUmakefile", "SOURCES = $(wildcard src/*.cpp)\n"),
        ("SConstruct", "Program('src/main.cpp')\n"),
        ("shop.pro", "SOURCES += src/main.cpp\n"),
        ("configure.ac", "AC_INIT([shop], [1])\n"),
    ] {
        bed.root.file(&format!("project/{name}"), text);
        assert!(names(&bed.list()).contains(&ZLIB.to_string()), "{name}");
        std::fs::remove_file(bed.at("project").join(name)).unwrap();
    }
}

#[test]
fn the_standard_headers_keep_their_names_and_the_entry_names_the_language_of_those_without_an_ending() {
    let bed = Bed::new();
    bed.root.file("project/CMakeLists.txt", "project(shop)\n");
    let list = bed.list();
    let key = one(&list, "std")["fetch"].as_str().unwrap().to_string();
    assert_eq!(one(&list, "std")["languages"], json!({"cpp": ["optional"]}));
    let target = bed.at("target");
    assert_eq!(bed.call(&["fetch", &key, target.to_str().unwrap()], &[]), (true, String::new()));
    assert_eq!(std::fs::read_to_string(target.join("optional")).unwrap(), "class optional;\n");
    assert!(target.join("stdio.h").is_file() && !target.join("zlib.h").exists());
}

#[test]
fn a_build_folder_names_the_compiler_the_folders_and_the_downloaded_libraries() {
    let bed = Bed::new();
    bed.root.file("project/CMakeLists.txt", "FetchContent_Declare(curl)\n");
    let without = bed.list();
    assert!(one(&without, "dependencies")["missing"].as_str().unwrap().contains("not configured"));
    assert!(!without.iter().any(|l| l["name"] == "libcurl"), "the build downloads its own version");
    bed.root.file("project/build/_deps/curl-src/include/curl/curl.h", "");
    bed.root.file("project/build/_deps/curl-src/tests/a.c", "");
    bed.root.file("project/build/CMakeCache.txt", "FETCHCONTENT_SOURCE_DIR_CURL:PATH=\n");
    bed.root.file("project/build/CMakeFiles/fc-stamp/curl/curl-urlinfo.txt", "url(s)=https://github.com/curl/curl/releases/download/curl-8_1_0/curl-8.1.0.tar.gz\n");
    bed.database("project/build", "ccache clang++ -I_deps/curl-src/include -c ../src/main.cpp");
    let lines = bed.list();
    assert_eq!(names(&lines), ["curl/curl 8.1.0", "std clang-19.1.7", ZLIB], "glib is in no folder of the build");
    let curl = one(&lines, "curl/curl");
    assert_eq!((&curl["direct"], &curl["names"], &curl["signatures"]), (&json!(true), &json!(["curl"]), &Value::Null));
    let origin = one(&bed.lines("origins", &[]), "curl/curl").clone();
    assert_eq!((&origin["repository"], &origin["version"]), (&json!("https://github.com/curl/curl"), &json!("8.1.0")));
    bed.root.file("project/build/compile_commands.json", "[{\"direc");
    assert!(names(&bed.list()).contains(&GCC.into()), "a file that a build writes at the moment");
}

#[test]
fn a_compiler_of_the_project_runs_only_in_a_build_and_its_answer_stays() {
    let bed = Bed::new();
    let text = std::fs::read_to_string(bed.at("bin/clang++")).unwrap();
    let own = bed.root.program("project/tools/bin/clang++", &text);
    bed.database("project", &format!("{} -c src/main.cpp", own.display()));
    let missing = |lines: &[Value]| one(lines, "std")["missing"].as_str().map(str::to_string);
    assert!(missing(&bed.list()).unwrap().contains("only a build may start it"));
    assert!(bed.calls().is_empty());
    assert_eq!(missing(&bed.build()), None);
    assert!(!bed.calls().is_empty());
    assert!(names(&bed.list()).contains(&"std clang-19.1.7".into()));
    assert!(bed.calls().is_empty());
    bed.database("project", "/opt/gone/bin/g++ -c src/main.cpp");
    assert!(missing(&bed.list()).is_some_and(|why| why.contains("/opt/gone/bin/g++, which is not here")), "never the answer of another compiler");
}

#[test]
fn cmake_runs_only_in_a_build_outside_the_project_and_once_for_the_same_build_files() {
    let bed = Bed::new();
    bed.cmake();
    let runs = || bed.calls().iter().filter(|call| call.starts_with("cmake")).count();
    bed.root.file("project/CMakeLists.txt", "FetchContent_Declare(fmt)\n");
    bed.list();
    assert_eq!(runs(), 0);
    let lines = bed.build();
    let known = ["fmt 9.1.0", GLIB, CURL, GCC, ZLIB];
    assert_eq!((names(&lines), runs()), (known.map(String::from).to_vec(), 1));
    assert!(one(&lines, "fmt")["source"].as_str().unwrap().contains("/state/"));
    assert!(!bed.at("project/build").exists());
    for lines in [bed.build(), bed.list()] {
        assert_eq!((names(&lines), runs()), (known.map(String::from).to_vec(), 0));
    }
    // A build that fails keeps the last answer and does not run again at once.
    bed.root.file("project/CMakeLists.txt", "FetchContent_Declare(fmt GIT_TAG 2)\n");
    bed.root.file("broken", "");
    for expected in [1, 0] {
        assert_eq!((names(&bed.build()), runs()), (known.map(String::from).to_vec(), expected));
    }
}

#[test]
fn a_closed_web_configures_without_downloads_and_an_open_one_does_it_again() {
    let bed = Bed::new();
    bed.cmake();
    bed.root.file("project/CMakeLists.txt", "project(shop)\n");
    let (project, closed) = (bed.at("project"), PathBuf::from("closed"));
    let offline = || bed.calls().iter().filter(|call| call.starts_with("cmake")).map(|call| call.contains("-DFETCHCONTENT_FULLY_DISCONNECTED=ON")).collect::<Vec<_>>();
    for expected in [vec![true], vec![]] {
        bed.lines("list", &[("SCRATCHCREW_BUILD_IN", &project), ("SCRATCHCREW_WEB_CLOSED", &closed)]);
        assert_eq!(offline(), expected);
    }
    bed.build();
    assert_eq!(offline(), [false]);
}

#[test]
fn a_failed_first_build_is_an_entry_with_its_reason() {
    let bed = Bed::new();
    bed.cmake();
    bed.root.file("broken", "");
    bed.root.file("project/CMakeLists.txt", "project(shop)\n");
    let lines = bed.build();
    let why = one(&lines, "dependencies")["missing"].as_str().unwrap();
    assert!(why.contains("the build failed: CMake Error at CMakeLists.txt:1"), "{why}");
    assert!(names(&lines).contains(&GCC.into()));
}

#[test]
fn meson_unpacks_its_wraps_outside_the_project() {
    let bed = Bed::new();
    // `meson setup BUILD SOURCE` writes the libraries into the source folder.
    bed.root.program(
        "bin/meson",
        "#!/bin/sh\n[ -e \"$3/src/main.cpp\" ] || exit 1\nmkdir -p \"$3/subprojects/fmt-9.1.0\" \"$3/subprojects/packagecache\"\necho '[]' > \"$2/compile_commands.json\"\n",
    );
    bed.root.file("project/meson.build", "project('shop', 'cpp')\n");
    bed.root.file("project/subprojects/fmt.wrap", "[wrap-file]\ndirectory = fmt-9.1.0\nsource_url = https://github.com/fmtlib/fmt/archive/9.1.0.tar.gz\n");
    bed.root.file("project/subprojects/own/meson.build", "project('own')\n");
    let fmt = |lines: &[Value]| one(lines, "fmtlib/fmt").clone();
    assert!(fmt(&bed.list())["missing"].is_string());
    let built = fmt(&bed.build());
    assert_eq!((built["version"].as_str().unwrap().split('#').next(), built["source"].as_str().unwrap().contains("/state/")), (Some("9.1.0"), true));
    assert_eq!(fmt(&bed.list()), built);
    assert!(!bed.at("project/subprojects/fmt-9.1.0").exists());
    // After a change of the wrap files, the unpacked libraries go, and the archives stay.
    bed.root.file("project/subprojects/extra.wrap", "[wrap-git]\nurl = https://github.com/shop/extra\nrevision = v2\n");
    let tree = std::fs::read_dir(bed.at("state/trees")).unwrap().next().unwrap().unwrap().path();
    let unpacked = ["old/a.h", "packagecache/a.zip"].map(|name| {
        let file = tree.join("source/subprojects").join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "").unwrap();
        file
    });
    let lines = bed.build();
    assert_eq!(unpacked.map(|path| path.exists()), [false, true]);
    assert!(!lines.iter().any(|l| l["name"] == "shop/extra"), "the build took the library from the system");
}

/// The work trees of a repository share the state folder, and the index copies the sources after the
/// call ended.
#[test]
fn two_work_trees_with_other_versions_never_get_the_sources_of_each_other() {
    let bed = Bed::new();
    bed.cmake();
    let wrap = "mkdir -p \"$3/subprojects/fmt-9\"\ncp \"$3/subprojects/fmt.wrap\" \"$3/subprojects/fmt-9/fmt.h\"\necho '[]' > \"$2/compile_commands.json\"\n";
    bed.root.program("bin/meson", &format!("#!/bin/sh\n{wrap}"));
    for (tool, trees) in [("CMakeLists.txt", ["one", "two"]), ("subprojects/fmt.wrap", ["three", "four"])] {
        for tree in trees {
            bed.root.file(&format!("{tree}/src/main.cpp"), "#include <fmt.h>\n");
            if tool != "CMakeLists.txt" {
                bed.root.file(&format!("{tree}/meson.build"), "project('shop', 'cpp')\n");
            }
            bed.root
                .file(&format!("{tree}/{tool}"), &format!("[wrap-file]\ndirectory = fmt-9\nsource_url = https://example.org/fmt.zip\n# FetchContent_Declare(fmt) for {tree}\n"));
        }
        let built = trees.map(|tree| bed.header(tree, "fmt", true));
        for (tree, (header, text)) in trees.iter().zip(&built) {
            assert!(text.contains(&format!("for {tree}\n")), "{tool}: {text}");
            assert_eq!(&std::fs::read_to_string(header).unwrap(), text, "{tool}: the build of the other tree changed the sources of {tree}");
            assert_eq!(&bed.header(tree, "fmt", false), &(header.clone(), text.clone()), "{tool}: {tree} got the answer of the other tree");
        }
    }
}

/// The build files are the same in both trees, and other files of the tree say what the library is.
#[test]
fn an_answer_counts_only_for_its_own_work_tree() {
    let bed = Bed::new();
    bed.cmake();
    bed.root.program("bin/meson", "#!/bin/sh\necho '[]' > \"$2/compile_commands.json\"\n");
    let wrap = "[wrap-file]\ndirectory = fmt-9\nsource_url = https://example.org/fmt-9.0.zip\n";
    // An archive of the project, a folder of a wrap in the project, and a build folder of the project.
    for (kind, header) in [("archive", "vendor/fmt.h"), ("wrap", "subprojects/fmt-9/fmt.h"), ("own", "build/_deps/fmt-src/fmt.h")] {
        let trees = ["one", "two"].map(|tree| format!("{kind}-{tree}"));
        for tree in &trees {
            bed.root.file(&format!("{tree}/src/main.cpp"), "#include <fmt.h>\n");
            bed.root.file(&format!("{tree}/{header}"), &format!("int of_{tree};\n"));
            match kind {
                "wrap" => drop([bed.root.file(&format!("{tree}/meson.build"), "project('shop')\n"), bed.root.file(&format!("{tree}/subprojects/fmt.wrap"), wrap)]),
                _ => drop(bed.root.file(&format!("{tree}/CMakeLists.txt"), "FetchContent_Declare(fmt)\n")),
            }
        }
        if kind == "own" {
            // Only the first tree is built.
            bed.root.file("own-one/build/CMakeCache.txt", "FETCHCONTENT_SOURCE_DIR_FMT:PATH=\n");
            let entry = json!([{"directory": bed.at("own-one/build"), "file": "../src/main.cpp", "command": "g++ -I_deps/fmt-src"}]);
            bed.root.file("own-one/build/compile_commands.json", &entry.to_string());
            std::fs::remove_dir_all(bed.at("own-two/build")).unwrap();
            assert!(bed.header("own-one", "fmt", true).1.contains("own-one"));
            assert_eq!(bed.header("own-two", "fmt", true).1, "FetchContent_Declare(fmt)\n");
            continue;
        }
        let versions = trees.clone().map(|tree| {
            for build in [true, false] {
                assert!(bed.header(&tree, "fmt", build).1.contains(&tree), "{tree} {build}");
            }
            let library = one(&bed.of_tree(&tree, false), "fmt").clone();
            assert_eq!(library["of_tree"], true, "{tree}: a worker of another work tree must not take over this library");
            library["version"].clone()
        });
        assert_ne!(versions[0], versions[1], "{kind}: the index keeps one copy of a version for all repositories");
        // A change that no build file shows.
        bed.root.file(&format!("{}/{header}", trees[0]), "int changed;\n");
        assert_eq!(bed.header(&trees[0], "fmt", true).1, "int changed;\n", "{kind}");
        assert_ne!(one(&bed.of_tree(&trees[0], false), "fmt")["version"], versions[0], "{kind}");
    }
}

#[test]
fn a_library_of_an_earlier_run_in_the_shared_build_folder_is_not_in_the_list() {
    let bed = Bed::new();
    bed.cmake();
    for (tree, text) in [("one", "FetchContent_Declare(fmt)\n"), ("two", "find_package(fmt)\n")] {
        bed.root.file(&format!("{tree}/src/main.cpp"), "#include <fmt.h>\n");
        bed.root.file(&format!("{tree}/CMakeLists.txt"), text);
    }
    let has_fmt = |tree: &str| bed.of_tree(tree, true).iter().any(|line| line["name"] == "fmt");
    assert_eq!([has_fmt("one"), has_fmt("two")], [true, false]);
    // The same project moves from a download to a package of the system.
    bed.root.file("one/CMakeLists.txt", "find_package(fmt)\n");
    assert!(!has_fmt("one"));
}

#[test]
fn one_version_in_two_prefixes_gives_two_versions() {
    let bed = Bed::new();
    bed.root.file("project/CMakeLists.txt", "project(shop)\n");
    bed.root.file("project/src/main.cpp", "#include <pay.h>\n");
    let version = |prefix: &str, text: &str| {
        let at = bed.at(prefix);
        bed.root.file(&format!("{prefix}/include/pay/pay.h"), text);
        bed.root.file(&format!("{prefix}/lib/pkgconfig/pay.pc"), &format!("Name: pay\nVersion: 1.0\nCflags: -I{}/include/pay\n", at.display()));
        one(&bed.lines("list", &[("PKG_CONFIG_PATH", &at.join("lib/pkgconfig"))]), "pay")["version"].as_str().unwrap().to_string()
    };
    let (first, same, other) = (version("opt-a", "int a;"), version("opt-b", "int a;"), version("opt-c", "int c;"));
    assert!(first.starts_with("1.0#") && first.ends_with("-signatures"), "{first}");
    assert_eq!(first, same);
    assert_ne!(first, other);
}

#[test]
fn a_copy_of_the_compile_database_keeps_the_downloaded_libraries() {
    let bed = Bed::new();
    bed.root.file("project/CMakeLists.txt", "FetchContent_Declare(fmt)\n");
    bed.root.file("project/build/_deps/fmt-src/fmt.h", "int x;\n");
    bed.root.file("project/build/CMakeCache.txt", "FETCHCONTENT_SOURCE_DIR_FMT:PATH=\n");
    bed.database("project/build", "g++ -I_deps/fmt-src");
    let known = names(&bed.list());
    assert!(known.contains(&"fmt unknown".to_string()), "{known:?}");
    std::fs::copy(bed.at("project/build/compile_commands.json"), bed.at("project/compile_commands.json")).unwrap();
    std::fs::File::open(bed.at("project/build/compile_commands.json")).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
    assert_eq!(names(&bed.list()), known);
}

#[test]
fn a_moved_build_file_is_another_state_of_the_build_files() {
    let bed = Bed::new();
    bed.cmake();
    let runs = || bed.calls().iter().filter(|call| call.starts_with("cmake")).count();
    bed.root.file("project/CMakeLists.txt", "project(shop)\n");
    bed.root.file("project/a/one.cmake", "set(a 1)\n");
    bed.build();
    assert_eq!(runs(), 1);
    std::fs::rename(bed.at("project/a/one.cmake"), bed.at("project/a/two.cmake")).unwrap();
    bed.build();
    assert_eq!(runs(), 1);
}

#[test]
fn a_patch_of_one_work_tree_reaches_no_other_one_and_old_build_folders_go() {
    let bed = Bed::new();
    bed.cmake();
    let is_patched = |tree: &str| bed.header(tree, "fmt", true).0.with_file_name("patched.h").exists();
    for (number, patch) in ["", " PATCH_COMMAND x", "", "", "", ""].iter().enumerate() {
        let tree = format!("tree-{number}");
        bed.root.file(&format!("{tree}/src/main.cpp"), "#include <fmt.h>\n");
        bed.root.file(&format!("{tree}/CMakeLists.txt"), &format!("FetchContent_Declare(fmt{patch})\n# {number}\n"));
        assert_eq!(is_patched(&tree), !patch.is_empty(), "{tree}");
        assert_eq!(one(&bed.of_tree(&tree, false), "fmt")["of_tree"] == true, !patch.is_empty(), "{tree}");
    }
    assert_eq!(std::fs::read_dir(bed.at("state/trees")).unwrap().count(), 4);
    // The answer of a tree stays without its build folder.
    assert!(is_patched("tree-1") && bed.calls().iter().filter(|call| call.starts_with("cmake")).count() == 6);
}

/// A patch is no build file, and CMake does not see that it changed.
#[test]
fn a_changed_patch_gives_new_sources_though_no_build_file_changed() {
    let bed = Bed::new();
    bed.cmake();
    let runs = || bed.calls().iter().filter(|call| call.starts_with("cmake")).count();
    let patched = |tree: &str, build: bool| std::fs::read_to_string(bed.header(tree, "fmt", build).0.with_file_name("patched.h")).unwrap();
    for tree in ["one", "two"] {
        bed.root.file(&format!("{tree}/src/main.cpp"), "#include <fmt.h>\n");
        bed.root.file(&format!("{tree}/CMakeLists.txt"), "FetchContent_Declare(fmt PATCH_COMMAND patch -i ${CMAKE_SOURCE_DIR}/fixes/a.patch)\n");
        bed.root.file(&format!("{tree}/fixes/a.patch"), &format!("int of_{tree};\n"));
        // A first build can fail because of the patch.
        assert_eq!(one(&bed.of_tree(tree, false), "dependencies")["inputs"], json!(["fixes/a.patch"]));
        assert_eq!(patched(tree, true), format!("int of_{tree};\n"));
        assert_eq!(one(&bed.of_tree(tree, false), "fmt")["inputs"], json!(["fixes/a.patch"]));
    }
    let version = |build: bool| one(&bed.of_tree("one", build), "fmt")["version"].clone();
    let first = version(false);
    runs();
    version(true);
    assert_eq!(runs(), 0, "nothing changed");
    bed.root.file("one/fixes/a.patch", "int next;\n");
    let old = bed.of_tree("one", false);
    assert!(one(&old, "fmt")["missing"].as_str().unwrap().contains("changed after the build") && one(&old, "fmt")["source"].is_null(), "old sources are no answer");
    assert_eq!((patched("one", true), runs()), ("int next;\n".to_string(), 1));
    assert_ne!(version(false), first);
    assert_eq!(patched("two", false), "int of_two;\n");
    // A build that failed because of the patch runs again after the patch changed.
    bed.root.file("one/fixes/a.patch", "bad");
    bed.root.file("broken", "");
    assert!(one(&bed.of_tree("one", true), "fmt")["source"].is_null() && one(&bed.of_tree("one", true), "fmt")["source"].is_null());
    assert_eq!(runs(), 1, "the reason stays for the same files");
    std::fs::remove_file(bed.at("broken")).unwrap();
    bed.root.file("one/fixes/a.patch", "int good;\n");
    assert_eq!(patched("one", true), "int good;\n");
}

/// CMake writes no compile database unless a project asks for it, and the downloads can lie anywhere.
#[test]
fn a_build_of_the_user_shows_its_downloads_without_a_compile_database() {
    let bed = Bed::new();
    bed.root.file("project/CMakeLists.txt", "FetchContent_Declare(fmt URL https://example.org/fmt-9.1.0.zip PATCH_COMMAND patch -i ${CMAKE_SOURCE_DIR}/fixes/a.patch)\n");
    bed.root.file("project/fixes/a.patch", "1");
    let at = |path: &str| bed.at(path).display().to_string();
    let stamps = "project/build/CMakeFiles/fc-stamp/fmt";
    let file = |name: &str, text: &str| drop(bed.root.file(&format!("{stamps}/{name}"), text));
    file("fmt-urlinfo.txt", &format!("source_dir={}\nurl(s)=https://example.org/fmt-9.1.0.zip\n", at("downloads/fmt-src")));
    file("fmt-patch-info.txt", &format!("command=patch;-i;{}\n", at("project/fixes/a.patch")));
    file("fmt-patch", "");
    bed.root.file("project/build/CMakeCache.txt", &format!("FETCHCONTENT_BASE_DIR:PATH={}\nFETCHCONTENT_SOURCE_DIR_FMT:PATH=\n", at("downloads")));
    bed.root.file("downloads/fmt-src/fmt.h", "int patched;\n");
    let (header, text) = bed.header("project", "fmt", false);
    assert!(header.starts_with(bed.at("state/kept")) && text == "int patched;\n", "a worker cannot read the folder: {}", header.display());
    assert!(bed.calls().iter().all(|call| !call.starts_with("cmake")));
    // The patch changes, and the build folder still has the sources of before.
    let old = std::fs::File::options().write(true).open(bed.at(&format!("{stamps}/fmt-patch"))).unwrap();
    old.set_modified(std::time::UNIX_EPOCH).unwrap();
    bed.root.file("project/fixes/a.patch", "2");
    let found = bed.list();
    assert!(one(&found, "fmt")["missing"].as_str().unwrap().contains("changed after the build"), "{found:?}");
    assert!(one(&bed.list(), "fmt")["source"].is_null(), "also in the next call");
}

/// The cache of CPM can be one that a worker can only read.
#[test]
fn a_build_reads_the_shared_downloads_of_the_user_and_writes_none_there() {
    let bed = Bed::new();
    bed.cmake();
    bed.root.file("project/CMakeLists.txt", "FetchContent_Declare(fmt)\n");
    bed.root.file("shared/fmt/2622/fmt.h", "int shared;\n");
    bed.root.program(
        "bin/cmake",
        &std::fs::read_to_string(bed.at("bin/cmake")).unwrap().replacen(
            "\n",
            "\ncat \"$CPM_SOURCE_CACHE/fmt/2622/fmt.h\" > /dev/null || exit 1\nmkdir -p \"$CPM_SOURCE_CACHE/other/1\" \"$CPM_SOURCE_CACHE/fmt/1\"\n",
            1,
        ),
    );
    let (tree, shared) = (bed.at("project"), bed.at("shared"));
    for _ in 0..2 {
        let found = bed.lines("list", &[("SCRATCHCREW_BUILD_IN", &tree), ("CPM_SOURCE_CACHE", &shared)]);
        assert!(one(&found, "fmt")["source"].is_string(), "{found:?}");
        bed.root.file("project/CMakeLists.txt", "FetchContent_Declare(fmt)\n# more\n");
    }
    // The shared package can have another patch than the one of the project, so the build makes its own.
    bed.root.file("patched/main.cpp", "#include <fmt.h>\n");
    bed.root.file("patched/CMakeLists.txt", "CPMAddPackage(NAME fmt VERSION 1 PATCHES a.patch)\n");
    let found = bed.build_with("patched", &[("CPM_SOURCE_CACHE", &shared)]);
    assert!(one(&found, "dependencies")["missing"].as_str().unwrap().contains("build failed"), "{found:?}");
    let names: Vec<_> = std::fs::read_dir(&shared).unwrap().chain(std::fs::read_dir(shared.join("fmt")).unwrap()).map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(names, ["fmt", "2622"]);
    let (_, caches) = bed.call(&["caches"], &[("CPM_SOURCE_CACHE", &shared), ("MESON_PACKAGE_CACHE_DIR", &tree)]);
    assert_eq!(caches.lines().collect::<Vec<_>>(), [shared.to_str().unwrap(), tree.to_str().unwrap()]);
}

#[test]
fn the_code_names_the_headers_that_it_takes_from_outside() {
    let bed = Bed::new();
    let tree = bed.at("project");
    let uses = || bed.call(&["uses", tree.to_str().unwrap()], &[]).1.lines().map(String::from).collect::<Vec<_>>();
    assert!(uses().is_empty(), "no build file of C or C++");
    bed.root.file("project/CMakeLists.txt", "");
    assert_eq!(uses(), ["curl/curl.h", "glib.h", "nobody.h", "zlib.h"], "without the standard headers and those of the project");
}

#[test]
fn a_package_of_conan_has_the_sources_of_the_recipe_of_its_work_tree() {
    let bed = Bed::new();
    bed.cmake();
    bed.conan();
    bed.root.file("built", "");
    for tree in ["one", "two"] {
        bed.root.file(&format!("{tree}/main.cpp"), "#include <fmt.h>\n");
        bed.root.file(&format!("{tree}/CMakeLists.txt"), "find_package(fmt)\n");
        bed.root.file(&format!("{tree}/conanfile.txt"), "[requires]\nfmt/11.0\n");
        bed.root.file(&format!("{tree}/recipe"), &format!("of-{tree}"));
    }
    assert!(one(&bed.of_tree("one", false), "dependencies")["missing"].as_str().unwrap().contains("not configured"));
    for tree in ["one", "two"] {
        assert_eq!(bed.header(tree, "shop/fmt", true).1, format!("// of-{tree}\n"));
    }
    let calls = bed.calls();
    assert!(calls.iter().any(|call| call.starts_with("cmake") && call.contains("-DCMAKE_TOOLCHAIN_FILE=")), "{calls:?}");
    for tree in ["one", "two"] {
        let lines = bed.of_tree(tree, false);
        assert_eq!(bed.header(tree, "shop/fmt", false).1, format!("// of-{tree}\n"));
        assert!(!names(&lines).iter().any(|name| name.starts_with("tool") || name.starts_with("dependencies")), "{lines:?}");
        assert_eq!((&one(&lines, "shop/fmt")["of_tree"], unlisted(&lines).contains(&"tool")), (&json!(true), true));
    }
    // The lock file names the revision, so each work tree with it has the same content.
    bed.root.file("three/conanfile.txt", "[requires]\nfmt/11.0\n");
    bed.root.file("three/main.cpp", "#include <fmt.h>\n");
    bed.root.file("three/recipe", "of-one");
    bed.root.file("three/conan.lock", r#"{"requires": ["fmt/11.0#of-one%17.2"]}"#);
    let locked = bed.of_tree("three", false);
    assert_eq!((names(&locked).contains(&"fmt 11.0".to_string()), one(&locked, "fmt")["missing"].is_string()), (true, true));
    assert_ne!(one(&bed.of_tree("three", true), "shop/fmt")["of_tree"], true);
}

#[test]
fn a_package_that_is_not_built_or_not_found_leaves_the_others_in_the_list() {
    let bed = Bed::new();
    bed.conan();
    bed.root.file("one/main.cpp", "#include <fmt.h>\n");
    bed.root.file("one/recipe", "first");
    let conanfile = |text: &str| bed.root.file("one/conanfile.txt", text);
    // Without a build tool, the packages are all that the project has.
    conanfile("[requires]\nfmt/11.0\n");
    let lines = bed.of_tree("one", true);
    assert_eq!((names(&lines).contains(&"shop/fmt 11.0".to_string()), names(&lines).iter().any(|name| name.starts_with("dependencies"))), (true, false), "{lines:?}");
    // The build tool goes on to the downloads without the package.
    bed.cmake();
    bed.root.file("unfound", "");
    bed.root.file("one/main.cpp", "#include <fmt.h>\n#include <zlib.h>\n");
    bed.root.file("usr/lib/pkgconfig/fmt.pc", &format!("prefix={}/usr\nVersion: 9\nCflags: -I${{prefix}}/include\n", bed.root.0.display()));
    bed.root.file("usr/include/fmt.h", "");
    bed.root.file("one/CMakeLists.txt", "find_package(fmt REQUIRED)\nFetchContent_Declare(json URL https://example.org/json-9.1.0.zip)\n");
    let lines = bed.of_tree("one", true);
    assert!(one(&lines, "json")["source"].is_string() && one(&lines, "shop/fmt")["source"].is_string());
    assert!(!names(&lines).iter().any(|name| name.starts_with("dependencies") || name.starts_with("fmt ")), "{lines:?}");
    assert!(names(&lines).contains(&ZLIB.to_string()), "the system still has the rest: {lines:?}");
    // It needs the package for more.
    bed.root.file("broken", "");
    bed.root.file("one/CMakeLists.txt", "include(fmt)\nFetchContent_Declare(json URL https://example.org/json-9.1.0.zip)\n");
    let lines = bed.of_tree("one", true);
    assert_eq!(one(&lines, "shop/fmt")["version"].as_str().unwrap().split('#').next(), Some("11.0"));
    assert!(one(&lines, "dependencies")["download"].as_str().unwrap().contains("conan install conanfile.txt --build=missing"), "{lines:?}");
    // One package without sources stops Conan, and the others still come.
    bed.root.file("without-sources", "");
    bed.calls();
    conanfile("[requires]\nfmt/11.0\n# more\n");
    assert!(one(&bed.of_tree("one", true), "shop/fmt")["source"].is_string());
    assert_eq!(bed.calls().iter().filter(|call| call.starts_with("conan graph info")).count(), 3, "with sources, without them, and for the one package");
    // A package that no server has.
    conanfile("[requires]\nfmt/11.0\nnowhere/1\n");
    let lines = bed.of_tree("one", true);
    assert!(one(&lines, "dependencies")["missing"].as_str().unwrap().contains("nowhere/1"), "{lines:?}");
    assert!(one(&lines, "shop/fmt")["source"].is_string());
}

#[test]
fn conan_without_a_profile_of_the_user_gets_a_folder_for_each_work_tree() {
    let bed = Bed::new();
    bed.conan();
    std::fs::remove_dir_all(bed.at("conan")).unwrap();
    bed.root.file("one/main.cpp", "#include <fmt.h>\n");
    bed.root.file("one/recipe", "first");
    bed.root.file("one/conanfile.py", "requires = 'fmt/11.0'\n");
    assert_eq!(bed.header("one", "shop/fmt", true).1, "// first\n");
    let calls = bed.calls();
    assert!(calls.contains(&"conan graph info conan".to_string()), "{calls:?}");
    assert!(!bed.at("conan").exists());
}

#[test]
fn a_port_of_the_project_has_the_content_of_its_work_tree_and_is_old_after_a_change() {
    let bed = Bed::new();
    bed.vcpkg();
    let root = bed.at("vcpkg");
    let environment = [("VCPKG_ROOT", root.as_path())];
    let header = |lines: &[Value]| std::fs::read_to_string(Path::new(one(lines, "fmt")["source"].as_str().unwrap()).join("fmt.h")).unwrap();
    for tree in ["one", "two"] {
        bed.root.file(&format!("{tree}/main.cpp"), "#include <fmt.h>\n");
        bed.root.file(&format!("{tree}/vcpkg.json"), r#"{"dependencies": ["fmt"], "builtin-baseline": "1"}"#);
        bed.root.file(&format!("{tree}/ports/fmt/portfile.cmake"), "");
        bed.root.file(&format!("{tree}/ports/fmt/fmt.h"), &format!("// {tree}\n"));
    }
    for tree in ["one", "two"] {
        let lines = bed.build_with(tree, &environment);
        assert_eq!(header(&lines), format!("// {tree}\n"));
        assert_eq!((&one(&lines, "fmt")["of_tree"], &one(&lines, "fmt")["inputs"]), (&json!(true), &json!(["ports/fmt"])));
        assert!(!names(&lines).iter().any(|name| name.starts_with("vcpkg-cmake")));
    }
    bed.root.file("one/ports/fmt/fmt.h", "// changed\n");
    assert!(one(&bed.of_tree("one", false), "fmt")["missing"].is_string());
    assert_eq!(header(&bed.of_tree("two", false)), "// two\n");
    assert_eq!(header(&bed.build_with("one", &environment)), "// changed\n");
    // A server that asks for a login gives nothing, and an installation in the project counts instead.
    bed.script("vcpkg/vcpkg", "#!/bin/sh\necho 'error: fatal: could not read Username: terminal prompts disabled'\nexit 1\n");
    bed.root.file("three/main.cpp", "#include <fmt.h>\n");
    bed.root.file("three/vcpkg.json", r#"{"dependencies": ["fmt"]}"#);
    let lines = bed.build_with("three", &environment);
    assert!(one(&lines, "dependencies")["missing"].as_str().unwrap().contains("Run vcpkg install in the project first"), "{lines:?}");
    bed.root.file("three/vcpkg_installed/vcpkg/status", "Package: fmt\nVersion: 11.0\nArchitecture: x64-linux\nStatus: install ok installed\n");
    bed.root.file("three/vcpkg_installed/vcpkg/info/fmt_11.0_x64-linux.list", "x64-linux/include/fmt.h\n");
    bed.root.file("three/vcpkg_installed/x64-linux/include/fmt.h", "");
    bed.root.file("three/more.cmake", "");
    let lines = bed.build_with("three", &environment);
    assert_eq!((&one(&lines, "fmt")["parts"], names(&lines).iter().any(|name| name.starts_with("dependencies"))), (&json!(["fmt.h"]), false), "{lines:?}");
    // Without vcpkg, the entry says so.
    bed.root.file("one/vcpkg.json", r#"{"dependencies": ["fmt", "zlib"]}"#);
    assert!(one(&bed.of_tree("one", true), "dependencies")["missing"].as_str().unwrap().contains("VCPKG_ROOT"));
}

#[test]
fn the_packages_of_a_build_of_the_user_are_headers() {
    let bed = Bed::new();
    bed.root.file("project/CMakeLists.txt", "find_package(fmt)\n");
    bed.root.file("project/conanfile.txt", "[requires]\nfmt/11.0\n");
    bed.root.file("conan/p/b/1/p/include/fmt.h", "// built\n");
    let folder = bed.at("conan/p/b/1/p");
    bed.root.file("project/build/fmt-release-x86_64-data.cmake", &format!("set(fmt_PACKAGE_FOLDER_RELEASE \"{}\")\n", folder.display()));
    bed.root.file("project/build/fmt-config-version.cmake", "set(PACKAGE_VERSION \"11.0\")\n");
    let toolchain = bed.at("project/build/conan_toolchain.cmake");
    bed.root.file("project/build/CMakeCache.txt", &format!("CMAKE_GENERATOR:INTERNAL=Ninja\nCMAKE_TOOLCHAIN_FILE:FILEPATH={}\n", toolchain.display()));
    let installed = "other/vcpkg_installed";
    let paragraph = |name: &str, status: &str| format!("Package: {name}\nVersion: 2.0\nPort-Version: 1\nArchitecture: x64-linux\nStatus: {status}\n");
    bed.root.file(&format!("{installed}/vcpkg/status"), &[paragraph("shop", "install ok installed"), paragraph("gone", "purge ok not-installed")].join("\n"));
    bed.root.file(&format!("{installed}/vcpkg/info/shop_2.0_x64-linux.list"), "x64-linux/\nx64-linux/include/\nx64-linux/include/shop.h\n");
    bed.root.file(&format!("{installed}/x64-linux/include/shop.h"), "");
    bed.root.file(&format!("{installed}/x64-linux/include/gone.h"), "");
    let compile = format!("g++ -I{}", folder.join("include").display());
    bed.database("project/build", &compile);
    let lines = bed.list();
    let fmt = one(&lines, "fmt");
    assert_eq!((&fmt["signatures"], names(&lines).contains(&"fmt 11.0-signatures".to_string())), (&json!(true), true), "{lines:?}");
    assert_eq!(fmt["inputs"], json!(["build/fmt-config-version.cmake", "build/fmt-release-x86_64-data.cmake"]), "the next installation can change them without a build");
    // Without a build folder, the folder of vcpkg in the project says what is installed.
    bed.root.file("other/main.cpp", "#include <shop.h>\n");
    bed.root.file("other/vcpkg.json", r#"{"dependencies": ["shop"]}"#);
    let lines = bed.of_tree("other", false);
    assert_eq!(one(&lines, "shop")["parts"], json!(["shop.h"]));
    assert!(!names(&lines).iter().any(|name| name.starts_with("gone")));
}

/// The place of a build must not decide what is seen of it. The list must also follow a change of the build.
#[test]
fn a_build_of_the_user_counts_in_each_folder_and_hides_no_project() {
    let c = scratchcrew_providers::built_in().into_iter().find(|provider| provider.name == "c").unwrap();
    for (source, build) in [("", "build"), ("", "cmake-build-debug"), ("", "out/linux"), ("", ""), ("engine", "engine"), ("build/engine", "build/engine/made")] {
        let bed = Bed::new();
        let case = format!("source in {source:?}, build in {build:?}");
        let (source, build) = (Path::new("project").join(source), Path::new("project").join(build));
        let file = |folder: &Path, name: &str| folder.join(name).display().to_string();
        std::fs::remove_file(bed.at("project/main.cpp")).unwrap_or_default();
        bed.root.file(&file(&source, "CMakeLists.txt"), "FetchContent_Declare(fmt)\n");
        bed.root.file(&file(&source, "main.cpp"), "#include <fmt.h>\n");
        let build_files = || scratchcrew_index::index::build_files::build_files(&bed.at("project"), &c.patterns());
        let own = [bed.root.0.join(&source).components().collect::<PathBuf>().join("CMakeLists.txt")];
        assert_eq!(build_files(), own, "{case}");
        assert_eq!(one(&bed.list(), "dependencies")["version"], "unresolved", "{case}");

        bed.root.file(&file(&build, "_deps/fmt-src/fmt.h"), "int x;\n");
        bed.root.file(&file(&build, "_deps/fmt-src/CMakeLists.txt"), "project(fmt)\n");
        bed.root.file(&file(&build, "CMakeCache.txt"), "FETCHCONTENT_SOURCE_DIR_FMT:PATH=\n");
        bed.database(&build.components().collect::<PathBuf>().display().to_string(), "g++ -I_deps/fmt-src");
        assert!(names(&bed.list()).contains(&"fmt unknown".to_string()), "{case}: {:?}", names(&bed.list()));
        let known = build_files();
        assert!(known.iter().any(|path| path.ends_with("compile_commands.json")), "{case}: {known:?}");
        assert!(!known.iter().any(|path| path.components().any(|part| part.as_os_str() == "_deps")), "{case}: {known:?}");
        if source != build {
            bed.root.file(&file(&build, "cmake_install.cmake"), "a build wrote it\n");
            bed.root.file(&file(&build, "sub/Makefile"), "all: a.o\n");
            assert_eq!(build_files(), known, "{case}");
        }
    }
}

#[test]
fn a_package_of_xmake_is_missing_until_the_user_installs_it() {
    let bed = Bed::new();
    bed.xmake();
    for (tree, version) in [("one", "11.0"), ("two", "10.0")] {
        bed.root.file(&format!("{tree}/xmake.lua"), version);
        bed.root.file(&format!("{tree}/a.cpp"), "#include <fmt.h>\n#include <zlib.h>\n");
    }
    let before = bed.of_tree("one", false);
    assert!(one(&before, "dependencies")["download"].as_str().unwrap().contains("index --build"));
    let lines = bed.of_tree("one", true);
    // The library `zlib` of the system is not the one of the build.
    assert_eq!((names(&lines), unlisted(&lines)), (vec!["fmt 11.0".into(), GCC.into(), "zlib 1.4".into()], vec!["cmake", "expat"]));
    let fmt = one(&lines, "fmt");
    assert!(fmt["missing"].as_str().unwrap().contains("did not install") && fmt["download"].as_str().unwrap().ends_with("xmake f -y"), "{fmt}");
    assert_eq!((&fmt["direct"], &one(&lines, "zlib")["direct"]), (&json!(true), &json!(false)));

    // With other settings, the folder has another name. The recipe of `zlib` is in the project and can differ.
    bed.install("f/fmt/v11.0/b2", "fmt.h");
    bed.install("z/zlib/v1.4/b2", "zlib.h");
    bed.root.file("user/xmake.conf", "{ }");
    std::fs::set_permissions(bed.at("user/xmake.conf"), std::os::unix::fs::PermissionsExt::from_mode(0o400)).unwrap();
    assert_eq!(names(&bed.of_tree("one", true)), ["fmt 11.0-signatures", GCC, "zlib 1.4"]);
    bed.install("f/fmt/v11.0/a1", "fmt.h");
    let (header, text) = bed.header("one", "fmt", true);
    assert!(header.starts_with(bed.at("state")), "{header:?}");
    assert_eq!(text, "// installed\n");
    // Another work tree wants another version, and nobody installed that one.
    let lines = bed.of_tree("two", true);
    assert!(names(&lines).contains(&"fmt 10.0".to_string()) && one(&lines, "fmt")["missing"].is_string(), "{lines:?}");
    bed.install("z/zlib/v1.4/a1", "zlib.h");
    assert_eq!(names(&bed.of_tree("one", true)), ["fmt 11.0-signatures", GCC, "zlib 1.4-signatures"]);

    // A worker does not see the packages of the user. The index has those whose content the version fixes, and the
    // project itself defines `zlib`.
    std::fs::rename(bed.at("user"), bed.at("hidden")).unwrap();
    bed.root.file("three/xmake.lua", "11.0");
    bed.root.file("three/a.cpp", "");
    assert_eq!(names(&bed.of_tree("three", true)), ["fmt 11.0-signatures", GCC, "zlib 1.4"]);
    std::fs::rename(bed.at("hidden"), bed.at("user")).unwrap();

    let entries = |path: &str| std::fs::read_dir(bed.at(path)).unwrap().count();
    assert_eq!((entries("one"), entries("user/packages/f/fmt/v11.0/a1"), entries("user/packages/f/fmt/v11.0/a1/share")), (2, 3, 1));
}

#[test]
fn xmake_names_each_package_although_one_of_its_answers_is_short_or_empty() {
    let bed = Bed::new();
    bed.xmake();
    bed.root.file("project/xmake.lua", "11.0");
    bed.root.file("other-xmake", "");
    let lines = bed.build();
    assert_eq!(one(&lines, "zlib")["version"], "unknown");
    assert!(one(&lines, "fmt")["missing"].is_string() && one(&lines, "zlib")["missing"].is_string(), "{lines:?}");
    bed.root.file("project/xmake.lua", "");
    assert!(!names(&bed.build()).iter().any(|name| name.starts_with("fmt") || name.starts_with("dependencies")));
    // The first tool in the list builds a project with the files of two.
    bed.cmake();
    bed.root.file("project/xmake.lua", "11.0");
    bed.root.file("project/CMakeLists.txt", "");
    bed.calls();
    bed.build();
    assert!(!bed.calls().iter().any(|call| call.starts_with("xmake")));
}

#[test]
fn a_compile_database_names_the_packages_of_xmake_and_says_that_others_are_not_known() {
    let bed = Bed::new();
    bed.xmake();
    bed.root.file("project/xmake.lua", "11.0");
    bed.install("f/fmt/v11.0/a1", "fmt.h");
    let folder = |path: &str| bed.at(path).display().to_string();
    let of_fmt = format!("g++ -I{}", folder("user/packages/f/fmt/v11.0/a1/include"));
    bed.database("project", &of_fmt);
    let lines = bed.list();
    assert!(names(&lines).contains(&"fmt 11.0-signatures".to_string()) && !lines.iter().any(|line| line["name"] == "dependencies"), "{lines:?}");
    // The path of a package of Conan does not tell its name.
    bed.root.file("conan/p/b/expat1/p/conaninfo.txt", "");
    bed.root.file("conan/p/b/expat1/p/include/expat.h", "");
    bed.database("project", &format!("{of_fmt} -I{}", folder("conan/p/b/expat1/p/include")));
    let lines = bed.list();
    assert!(one(&lines, "dependencies")["missing"].as_str().unwrap().contains("only xmake knows"), "{lines:?}");
    let lines = bed.build();
    assert!(!lines.iter().any(|line| line["name"] == "dependencies") && one(&lines, "fmt")["direct"] == true, "{lines:?}");
}
