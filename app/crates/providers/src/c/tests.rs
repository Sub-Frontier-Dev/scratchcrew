//! What a list says of a build folder of the user after a change of the project.

use std::time::{Duration, SystemTime};

use super::*;
use crate::Cache;
use scratchcrew_testing::Folder;

/// A project with a build folder of the user, on a system that has `zlib`.
struct Bed {
    root: Folder,
}

impl Bed {
    fn new() -> Bed {
        let root = Folder::new("c-old-build");
        let at = root.0.display().to_string();
        root.file("usr/lib/pkgconfig/zlib.pc", &format!("prefix={at}/usr\nincludedir=${{prefix}}/include\nVersion: 1.3.1\nCflags: -I${{includedir}}\n"));
        root.file("usr/include/zlib.h", "");
        root.file("project/src/main.cpp", "#include <zlib.h>\n");
        Bed { root }
    }

    /// Writes files with a time in seconds, as the clock of files makes steps.
    fn write(&self, time: u64, files: &[(&str, &str)]) {
        for (name, text) in files {
            let path = self.root.file(name, &text.replace("AT/", &format!("{}/", self.root.0.display())));
            let file = std::fs::File::options().write(true).open(path).unwrap();
            file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(time)).unwrap();
        }
    }

    /// A compile database of the time `time`, for calls with `options`.
    fn built(&self, time: u64, options: &str) {
        let build = self.root.0.join("project/build");
        let entry = serde_json::json!([{"directory": build, "file": "../src/main.cpp", "command": format!("g++ {options} -c ../src/main.cpp")}]);
        self.write(time, &[("project/build/compile_commands.json", &entry.to_string())]);
    }

    fn seen(&self) -> Seen {
        let folder = |name: &str| self.root.0.canonicalize().unwrap().join(name);
        let at = Place { tree: folder("project"), state: folder("state"), cache: Cache::at(folder("cache")), build_in: None, at_once: false, private: None };
        let project = Project::of(&at.tree).unwrap().unwrap();
        let (facts, failure) = build::facts(&at, &project, false).unwrap();
        let call = Invocation::of(&["g++".to_string()], &at.tree, true).unwrap();
        let target = format!("{}-linux-gnu", std::env::consts::ARCH);
        let search = Search { compiler: "gcc-14".into(), line: String::new(), target, folders: vec![folder("usr/include")] };
        Seen { project, facts, failure, is_cpp: true, search: Ok((call, search)) }
    }

    /// The names of the entries, and whether each downloaded library has the hint of an old build.
    fn list(&self) -> (Vec<String>, bool) {
        let seen = self.seen();
        let fetched = seen.fetched().unwrap();
        let of_system = seen.system().unwrap().used.into_iter().map(|used| used.library.name);
        let names = seen.unknown().unwrap().into_iter().map(|entry| entry.name).chain(fetched.iter().map(|library| library.name.clone())).chain(of_system).collect();
        (names, !fetched.is_empty() && fetched.iter().all(|library| library.is_stale))
    }
}

/// The build has a library with the hint, but the hint does not speak of the new one.
#[test]
fn a_further_library_that_comes_after_a_build_never_shows_as_that_of_the_system() {
    const ALPHA: &str = "FetchContent_Declare(alpha URL https://example.org/alpha-1.0.zip)\n";
    let of_cmake = [("project/build/CMakeCache.txt", "FETCHCONTENT_SOURCE_DIR_ALPHA:PATH=\n"), ("project/build/_deps/alpha-src/alpha.h", "")];
    let of_conan = [
        ("project/build/CMakeCache.txt", "CMAKE_TOOLCHAIN_FILE:FILEPATH=AT/project/build/conan_toolchain.cmake\n"),
        ("project/build/alpha-release-x86_64-data.cmake", "set(alpha_PACKAGE_FOLDER_RELEASE \"AT/conan/p/b/1/p\")\n"),
        ("project/build/alpha-config-version.cmake", "set(PACKAGE_VERSION \"1.0\")\n"),
        ("conan/p/b/1/p/include/alpha.h", ""),
    ];
    let of_xmake = [("user/packages/a/alpha/v1.0/a1/manifest.txt", "{ }"), ("user/packages/a/alpha/v1.0/a1/include/alpha.h", "")];
    let lock = r#"{"version": "0.5", "requires": ["zlib/1.2.13#1%1", "alpha/1.0#1%1"]}"#;
    let conanfile = ("project/conanfile.txt", "[requires]\nalpha/1.0\nzlib/1.2.13\n");
    type Files<'a> = &'a [(&'a str, &'a str)];
    let cases: [(&str, Files, &str, Files, Files); 6] = [
        (
            "CMake",
            &of_cmake,
            "-I_deps/alpha-src",
            &[("project/CMakeLists.txt", ALPHA)],
            &[("project/CMakeLists.txt", &format!("{ALPHA}FetchContent_Declare(zlib URL https://example.org/zlib-9.zip)\n"))],
        ),
        (
            "Conan",
            &of_conan,
            "-I../../conan/p/b/1/p/include",
            &[("project/CMakeLists.txt", "find_package(alpha)\n"), ("project/conanfile.txt", "[requires]\nalpha/1.0\n")],
            &[conanfile],
        ),
        (
            "Conan with a lock file",
            &of_conan,
            "-I../../conan/p/b/1/p/include",
            &[("project/CMakeLists.txt", "find_package(alpha)\n"), ("project/conanfile.txt", "[requires]\nalpha/1.0\n")],
            &[conanfile, ("project/conan.lock", lock)],
        ),
        ("vcpkg", &of_cmake, "-I_deps/alpha-src", &[("project/CMakeLists.txt", ALPHA)], &[("project/vcpkg.json", r#"{"dependencies": ["zlib"]}"#)]),
        (
            "xmake",
            &of_xmake,
            "-I../../user/packages/a/alpha/v1.0/a1/include",
            &[("project/xmake.lua", "add_requires(\"alpha 1.0\")\n")],
            &[("project/xmake.lua", "add_requires(\"alpha 1.0\", \"zlib 1.2.13\")\n")],
        ),
        (
            "a file that names no library",
            &of_cmake,
            "-I_deps/alpha-src",
            &[("project/CMakeLists.txt", ALPHA)],
            &[("project/CMakeLists.txt", &format!("{ALPHA}find_package(ZLIB)\n"))],
        ),
    ];
    for (case, build, options, before, after) in cases {
        let bed = Bed::new();
        bed.write(1, before);
        bed.write(2, build);
        bed.built(2, options);
        assert_eq!(bed.list(), (vec!["alpha".into(), "zlib".into()], false), "{case}: a build of now has the library of the system");
        bed.write(3, after);
        let expected: &[&str] = if case.starts_with("a file") { &["dependencies", "alpha", "zlib"] } else { &["dependencies", "alpha"] };
        assert_eq!(bed.list(), (expected.iter().map(|name| name.to_string()).collect(), true), "{case}");
    }
}
