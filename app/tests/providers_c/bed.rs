//! The small system of the tests, with scripts in place of the build tools and the package managers.

use std::path::{Path, PathBuf};
use std::process::Command;

use scratchcrew_testing::Folder;
use serde_json::{Value, json};

/// A computer with a compiler and some libraries, and a project on it.
pub(crate) struct Bed {
    pub(crate) root: Folder,
}

impl Bed {
    pub(crate) fn new() -> Bed {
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

    pub(crate) fn at(&self, path: &str) -> PathBuf {
        self.root.0.join(path)
    }

    /// Whether the call works, with its output or its error output.
    pub(crate) fn call(&self, arguments: &[&str], environment: &[(&str, &Path)]) -> (bool, String) {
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

    pub(crate) fn lines(&self, call: &str, environment: &[(&str, &Path)]) -> Vec<Value> {
        let (worked, text) = self.call(&[call, self.at("project").to_str().unwrap()], environment);
        assert!(worked);
        text.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
    }

    pub(crate) fn list(&self) -> Vec<Value> {
        self.lines("list", &[])
    }

    pub(crate) fn build(&self) -> Vec<Value> {
        self.lines("list", &[("SCRATCHCREW_BUILD_IN", &self.at("project"))])
    }

    /// The answer for the work tree `tree`.
    pub(crate) fn of_tree(&self, tree: &str, build: bool) -> Vec<Value> {
        let tree = self.at(tree);
        let place = [("SCRATCHCREW_BUILD_IN", tree.as_path())];
        let (works, text) = self.call(&["list", tree.to_str().unwrap()], if build { &place } else { &[] });
        assert!(works, "{text}");
        text.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
    }

    /// The text of the header `fmt.h` of the library `name` in an answer for the work tree `tree`.
    pub(crate) fn header(&self, tree: &str, name: &str, build: bool) -> (PathBuf, String) {
        let lines = self.of_tree(tree, build);
        let header = Path::new(one(&lines, name)["source"].as_str().unwrap()).join("fmt.h");
        let text = std::fs::read_to_string(&header).unwrap();
        (header, text)
    }

    /// What the scripts were called with since the last question.
    pub(crate) fn calls(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.at("calls")).unwrap_or_default();
        std::fs::write(self.at("calls"), "").unwrap();
        text.lines().map(|line| line.split_once("/bin/").map_or(line, |(_, call)| call).to_string()).collect()
    }

    /// A compile database for `src/main.cpp`.
    pub(crate) fn database(&self, folder: &str, command: &str) {
        let entry = json!([{"directory": self.at(folder), "file": self.at("project/src/main.cpp"), "command": command}]);
        self.root.file(&format!("{folder}/compile_commands.json"), &entry.to_string());
    }

    /// A script that writes a build folder as CMake does: `cmake -S SOURCE -B BUILD ...`. It downloads the
    /// library of each call, or takes it from the folder `vendor` of the project, which has no address.
    pub(crate) fn cmake(&self) {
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
        [ -e "$4/CMakeFiles/fc-stamp/$name/$name-patch" ] || cp "$2/vendor/"* "$4/_deps/$name-src"
        touch "$4/CMakeFiles/fc-stamp/$name/$name-patch"
    else
        cp "$2/CMakeLists.txt" "$4/_deps/$name-src/fmt.h"
        patch=
        if grep -q PATCH "$2/CMakeLists.txt"; then
            patch="patch;-i;$2/fixes/a.patch"
            # CMake does not patch again if the patch changed, and sources that have the patch refuse it.
            if [ ! -e "$4/CMakeFiles/fc-stamp/$name/$name-patch" ]; then
                cat "$2/fixes/a.patch" > "$4/_deps/$name-src/patched.h" 2> /dev/null
            fi
            touch "$4/CMakeFiles/fc-stamp/$name/$name-patch"
        fi
        echo "command=$patch" > "$4/CMakeFiles/fc-stamp/$name/$name-patch-info.txt"
        echo "url(s)=https://example.org/$name-9.1.0.zip" > "$4/CMakeFiles/fc-stamp/$name/$name-urlinfo.txt"
        [ -e AT/archive ] && echo "url(s)='file://AT/archive'" > "$4/CMakeFiles/fc-stamp/$name/$name-urlinfo.txt"
    fi
    # Sources with the time of the end of the download count as changed after it. CMake is slower than one step of the clock.
    [ -e "$4/CMakeFiles/fc-stamp/$name/$name-patch" ] || { sleep 0.02; touch "$4/CMakeFiles/fc-stamp/$name/$name-download" "$4/CMakeFiles/fc-stamp/$name/$name-patch"; sleep 0.02; }
    # The step of the patch failed.
    [ "$name" = half ] && rm "$4/CMakeFiles/fc-stamp/$name/$name-patch"
    echo "FETCHCONTENT_SOURCE_DIR_$(echo $name | tr a-z A-Z):PATH=" >> "$4/CMakeCache.txt"
done
# A command of the project after the downloads.
if [ -e "$2/after.sh" ]; then
    (cd "$4/_deps" && sh "$2/after.sh") || { echo "CMake Error: the command failed"; exit 1; }
fi
if [ -e AT/external ]; then
    mkdir -p "$4/ext-prefix/src/ext-stamp"
    echo "url(s)=https://a.example/ext-1.2.3.zip" > "$4/ext-prefix/src/ext-stamp/ext-urlinfo.txt"
fi
[ -e AT/late ] && { echo "CMake Error: no package NoSuchThing"; exit 1; }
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
    pub(crate) fn script(&self, name: &str, text: &str) {
        self.root.program(name, &text.replace("AT/", &format!("{}/", self.root.0.display())));
    }

    /// Conan with the package `fmt`. The file `recipe` beside the conanfile holds the revision of its recipe,
    /// and the file `built` says that the package is built.
    pub(crate) fn conan(&self) {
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
    pub(crate) fn vcpkg(&self) {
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

    /// xmake with the package `fmt`, whose version is in the build file. It needs `zlib`, which only
    /// the question in a script names. The packages that the user installed are in `user/packages`.
    pub(crate) fn xmake(&self) {
        self.script(
            "bin/xmake",
            r#"#!/bin/sh
echo "$0 $1 $(basename "$PWD")" >> AT/calls
[ "$2" = core.package.package.installdir ] && { echo '"AT/user/packages"'; exit 0; }
[ "$1" = g ] && exit 0
echo "[info] of the build file"
[ -s xmake.lua ] || exit 0
[ "$1 $2" = "lua -c" ] && [ -e AT/other-xmake ] && { echo "error: cannot import module" >&2; exit 1; }
version=$(sed 's/.*fmt \([0-9.]*\).*/\1/' xmake.lua)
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
    pub(crate) fn install(&self, path: &str, header: &str) {
        for (name, text) in [("manifest.txt", "{ }"), ("share/manifest.txt", ""), (&format!("include/{header}"), "// installed\n")] {
            self.root.file(&format!("user/packages/{path}/{name}"), text);
        }
    }

    pub(crate) fn build_with(&self, tree: &str, environment: &[(&str, &Path)]) -> Vec<Value> {
        let tree = self.at(tree);
        let environment = [&[("SCRATCHCREW_BUILD_IN", tree.as_path())], environment].concat();
        let (works, text) = self.call(&["list", tree.to_str().unwrap()], &environment);
        assert!(works, "{text}");
        text.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
    }
}

/// `name version` of each entry, sorted, without the mark of the content.
pub(crate) fn names(lines: &[Value]) -> Vec<String> {
    let version = |l: &Value| {
        let (version, end) = l["version"].as_str().unwrap().split_once("-signatures").map_or((l["version"].as_str().unwrap(), ""), |(version, _)| (version, "-signatures"));
        let is_mark = |mark: &str| mark.len() == 12 && mark.chars().all(|c| c.is_ascii_hexdigit());
        format!("{}{end}", version.rsplit_once('#').filter(|(_, mark)| is_mark(mark)).map_or(version, |(version, _)| version))
    };
    let mut names: Vec<String> = lines.iter().filter(|l| l["name"] != "").map(|l| format!("{} {}", l["name"].as_str().unwrap(), version(l))).collect();
    names.sort();
    names
}

pub(crate) fn one<'a>(lines: &'a [Value], name: &str) -> &'a Value {
    lines.iter().find(|l| l["name"] == name).unwrap_or_else(|| panic!("no {name} in {lines:?}"))
}

/// The names that stay on this computer although no library of the list has them.
pub(crate) fn unlisted(lines: &[Value]) -> Vec<&str> {
    lines.iter().filter_map(|line| line["unlisted"].as_array()).flatten().map(|name| name.as_str().unwrap()).collect()
}

pub(crate) const GLIB: &str = "glib-2.0 2.84.0-signatures";
pub(crate) const CURL: &str = "libcurl 8.9.0-signatures";
pub(crate) const ZLIB: &str = "zlib 1.3.1-signatures";
pub(crate) const GCC: &str = "std gcc-14.2.0";
