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

/// Meson has a library of a wrap file in the project itself, so the list can name it before the build has it.
#[test]
fn a_wrap_file_that_comes_after_a_build_replaces_the_library_of_the_system() {
    let bed = Bed::new();
    let wrap = |name: &str| format!("[wrap-file]\ndirectory = {name}-9\nsource_url = https://example.org/{name}-9.zip\nsource_hash = 12\n");
    let (alpha, zlib) = (wrap("alpha"), wrap("zlib"));
    bed.write(1, &[("project/meson.build", "project('a', 'cpp')\nsubproject('alpha')\n"), ("project/subprojects/alpha.wrap", &alpha)]);
    bed.write(2, &[("project/subprojects/alpha-9/alpha.h", "")]);
    bed.built(2, "-I../subprojects/alpha-9");
    let of_system = || bed.seen().system().unwrap().used.into_iter().map(|used| used.library.name).collect::<Vec<_>>();
    assert_eq!(of_system(), ["zlib"], "the build of now has the library of the system");
    bed.write(3, &[("project/meson.build", "project('a', 'cpp')\nsubproject('alpha')\nsubproject('zlib')\n"), ("project/subprojects/zlib.wrap", &zlib)]);
    assert!(of_system().is_empty());
    let seen = bed.seen();
    let fetched: Vec<_> = seen.fetched().unwrap().into_iter().map(|library| (library.name.clone(), library.source.is_dir())).collect();
    assert_eq!(fetched, [("alpha".to_string(), true), ("zlib".to_string(), false)]);
    assert_eq!(seen.unknown().unwrap().map(|entry| entry.name), Some("dependencies".to_string()));
}

/// The times of files do not show these changes.
#[test]
fn a_build_of_the_user_is_old_exactly_while_the_content_of_the_project_differs() {
    const PATCH: &str = "project/fixes/a.patch";
    let bed = Bed::new();
    let is_old = |case: &str, expected: bool| assert_eq!(bed.list().1, expected, "{case}");
    let patch = |time: u64, text: &str| bed.write(time, &[(PATCH, text)]);
    let remove = || std::fs::remove_file(bed.root.0.join(PATCH)).unwrap();
    let build = |time: u64| {
        bed.write(time, &[("project/build/CMakeCache.txt", "FETCHCONTENT_SOURCE_DIR_ALPHA:PATH=\n"), ("project/build/_deps/alpha-src/alpha.h", "")]);
        bed.built(time, "-I_deps/alpha-src");
    };
    bed.write(5, &[("project/CMakeLists.txt", "FetchContent_Declare(alpha URL https://example.org/alpha-1.0.zip)\n")]);
    patch(5, "first\n");
    build(10);
    is_old("the first look", false);
    patch(20, "first\n");
    is_old("a checkout of the same content", false);
    patch(3, "second\n");
    is_old("another file with an older time in its place", true);
    patch(5, "first\n");
    is_old("the content of before is back", false);
    remove();
    is_old("the file is gone", true);
    build(11);
    is_old("the user built again", false);
    build(12);
    patch(13, "third\n");
    is_old("a change before the first look", true);
    remove();
    is_old("nobody knows what the build had", true);
    build(14);
    is_old("the user built again", false);
}
