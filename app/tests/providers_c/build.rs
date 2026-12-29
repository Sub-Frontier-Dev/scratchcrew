//! The libraries that a build with CMake or Meson downloads.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::bed::*;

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
    bed.root.file("project/build/CMakeFiles/fc-stamp/curl/curl-patch", "");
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
    let asked = || bed.build_with("project", &[("SCRATCHCREW_BUILD_AT_ONCE", Path::new("1"))]);
    assert_eq!((names(&asked()), runs()), (known.map(String::from).to_vec(), 1), "a person asks for the build");
    // A build that fails keeps the last answer with the reason beside it, and does not run again at once.
    bed.root.file("project/CMakeLists.txt", "FetchContent_Declare(fmt GIT_TAG 2)\n");
    bed.root.file("broken", "");
    let after = [&["dependencies unresolved"], &known[..]].concat();
    for expected in [1, 0] {
        assert_eq!((names(&bed.build()), runs()), (after.iter().map(|name| name.to_string()).collect(), expected));
    }
    assert_eq!((names(&asked()).len(), runs()), (after.len(), 1), "also after a failure");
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

/// `ExternalProject_Add` downloads when the project is compiled, and scratchcrew only configures it.
#[test]
fn a_library_that_only_a_compile_downloads_comes_from_the_build_of_the_user() {
    let bed = Bed::new();
    bed.cmake();
    let notes = "ext-prefix/src/ext-stamp";
    bed.root.file("external", "");
    bed.root.file("project/CMakeLists.txt", "ExternalProject_Add(ext URL https://a.example/ext-1.2.3.zip)\n");
    assert!(one(&bed.list(), "dependencies")["download"].as_str().unwrap().contains("index --build"));
    for _ in 0..2 {
        assert!(one(&bed.build(), "ext")["download"].as_str().unwrap().contains("cmake --build build"));
    }
    assert_eq!(bed.calls().iter().filter(|call| call.starts_with("cmake")).count(), 1, "another run of CMake gives nothing new");
    bed.root.file("project/build/CMakeCache.txt", "");
    bed.root.file(&format!("project/build/{notes}/ext-urlinfo.txt"), "url(s)=https://a.example/ext-1.2.3.zip\n");
    bed.root.file(&format!("project/build/{notes}/ext-patch"), "");
    bed.root.file("project/build/ext-prefix/src/ext/ext.h", "");
    for lines in [bed.list(), bed.build(), bed.list()] {
        assert!(one(&lines, "ext")["source"].as_str().unwrap().ends_with("project/build/ext-prefix/src/ext"), "{lines:?}");
    }
}

#[test]
fn a_build_that_fails_late_keeps_the_complete_downloads_and_says_why_others_are_missing() {
    let bed = Bed::new();
    bed.cmake();
    bed.root.file("late", "");
    bed.root.file("usr/lib/pkgconfig/half.pc", &format!("prefix={}/usr\nVersion: 9\nCflags: -I${{prefix}}/include\n", bed.root.0.display()));
    bed.root.file("usr/include/half.h", "");
    bed.root.file("project/src/main.cpp", "#include <fmt.h>\n#include <half.h>\n");
    bed.root.file("project/CMakeLists.txt", "FetchContent_Declare(fmt)\nFetchContent_Declare(half)\nfind_package(NoSuchThing REQUIRED)\n");
    for lines in [bed.build(), bed.list()] {
        assert_eq!(names(&lines), ["dependencies unresolved", "fmt 9.1.0", GCC], "neither the half download nor the library of the system in its place");
        assert!(one(&lines, "fmt")["source"].is_string());
        assert!(one(&lines, "dependencies")["missing"].as_str().unwrap().contains("no package NoSuchThing"), "{lines:?}");
    }
    // Meson has one library, and another one fails.
    let bed = Bed::new();
    bed.root.program("bin/meson", "#!/bin/sh\nmkdir -p \"$3/subprojects/fmt-9.1.0\"\necho 'ERROR: Dependency \"NoSuchThing\" not found'\nexit 1\n");
    bed.root.file("project/meson.build", "project('shop', 'cpp')\n");
    for name in ["fmt", "json"] {
        bed.root.file(
            &format!("project/subprojects/{name}.wrap"),
            &format!("[wrap-file]\ndirectory = {name}-9.1.0\nsource_url = https://github.com/shop/{name}/archive/9.1.0.tar.gz\n"),
        );
    }
    for lines in [bed.build(), bed.list()] {
        assert!(one(&lines, "shop/fmt")["source"].is_string() && one(&lines, "dependencies")["missing"].as_str().unwrap().contains("NoSuchThing"), "{lines:?}");
        let json = one(&lines, "shop/json");
        assert!(json["missing"].as_str().unwrap().contains("the build failed before") && json["download"].is_null(), "another build does not help: {json}");
    }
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

/// No library of the last build is there that could have the hint.
#[test]
fn a_first_library_that_comes_after_a_build_is_not_known_until_the_next_one() {
    let with = |build_files: &str, wrap: bool| {
        let bed = Bed::new();
        bed.cmake();
        bed.root.program("bin/meson", "#!/bin/sh\necho '[]' > \"$2/compile_commands.json\"\n");
        for tree in ["project", "other"] {
            bed.root.file(&format!("{tree}/src/main.cpp"), "#include <zlib.h>\n");
            bed.root.file(&format!("{tree}/{build_files}"), "project(shop)\n");
        }
        assert_eq!(names(&bed.build()), [GCC, ZLIB]);
        for tree in ["project", "other"] {
            bed.root.file(&format!("{tree}/{build_files}"), "project(shop)\n# text\n");
            assert_eq!(names(&bed.of_tree(tree, false)), [GCC, ZLIB], "nothing in {build_files} can be a download");
            match wrap {
                true => bed.root.file(&format!("{tree}/subprojects/zlib.wrap"), "[wrap-file]\ndirectory = zlib-9\nsource_url = https://example.org/zlib-9.zip\n"),
                false => bed.root.file(&format!("{tree}/{build_files}"), "project(shop)\nFetchContent_Declare(zlib URL https://example.org/zlib-9.zip)\n"),
            };
            let lines = bed.of_tree(tree, false);
            let entry = one(&lines, "dependencies");
            assert!(entry["missing"].as_str().unwrap().contains("changed since the last build") && entry["download"].as_str().unwrap().contains("index --build"), "{lines:?}");
            assert!(wrap || !names(&lines).contains(&ZLIB.to_string()), "the build has its own one now: {lines:?}");
        }
        bed
    };
    let bed = with("CMakeLists.txt", false);
    assert!(!bed.build().iter().any(|line| line["name"] == "dependencies"));
    with("meson.build", true);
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
        if tree == "one" {
            // A first build can fail because of the patch.
            assert_eq!(one(&bed.of_tree(tree, false), "dependencies")["inputs"], json!(["fixes/a.patch"]));
        }
        assert_eq!(patched(tree, true), format!("int of_{tree};\n"));
        assert_eq!(one(&bed.of_tree(tree, false), "fmt")["inputs"], json!(["fixes/a.patch"]));
    }
    let version = |build: bool| one(&bed.of_tree("one", build), "fmt")["version"].clone();
    let first = version(false);
    runs();
    version(true);
    assert_eq!(runs(), 0, "nothing changed");
    bed.root.file("one/fixes/a.patch", "int next;\n");
    assert!(patched("one", false) == "int of_one;\n" && is_of_other_build(&bed.of_tree("one", false)), "the sources stay with a hint");
    assert_eq!((patched("one", true), runs()), ("int next;\n".to_string(), 1));
    assert_ne!(version(false), first);
    assert_eq!(patched("two", false), "int of_two;\n");
    // A build that failed because of the patch runs again after the patch changed.
    bed.root.file("one/fixes/a.patch", "bad");
    bed.root.file("broken", "");
    assert!(is_of_other_build(&bed.of_tree("one", true)) && is_of_other_build(&bed.of_tree("one", true)));
    assert_eq!(runs(), 1, "the reason stays for the same files");
    std::fs::remove_file(bed.at("broken")).unwrap();
    bed.root.file("one/fixes/a.patch", "int good;\n");
    assert_eq!(patched("one", true), "int good;\n");
}

/// True if the list says that the project changed after the build that gave `fmt`.
fn is_of_other_build(lines: &[Value]) -> bool {
    one(lines, "fmt")["other_build"].is_object()
}

/// A project whose build runs `command` in the folder of the downloads, and in which `P` is the project.
fn with_command(command: &str) -> Bed {
    let bed = Bed::new();
    bed.cmake();
    bed.root.file("project/CMakeLists.txt", "FetchContent_Declare(fmt URL x)\nFetchContent_Declare(json URL x)\n");
    bed.root.file("project/after.sh", &format!("P=$(dirname \"$0\")\n{command}\n"));
    for name in ["fixes/a.diff", "fixes/own part.h", ".hidden/value", "beside/a.diff", "beside/test.c", "0.patch"] {
        bed.root.file(&format!("project/{name}"), "first\n");
    }
    bed
}

/// What the command of the project wrote into `fmt`, in the folder of the build or in the copy for the index.
fn own(lines: &[Value]) -> String {
    std::fs::read_to_string(PathBuf::from(one(lines, "fmt")["source"].as_str().unwrap()).join("own.h")).unwrap()
}

/// A project can apply a patch with any command, and CMake sees no change of a patch.
#[test]
fn a_patch_that_changes_or_comes_gives_a_hint_until_the_next_build() {
    for (command, patch) in [
        ("cat \"$P\"/fixes/*.diff > fmt-src/own.h", "fixes/a.diff"),
        ("cat \"$P\"/fixes/*.diff > fmt-src/own.h", "fixes/b.diff"),
        ("cat \"$P\"/beside/*.diff > fmt-src/own.h", "beside/b.diff"),
        ("cat \"$P\"/*.patch > fmt-src/own.h", "1.patch"),
        ("F=\"$P/late/x.patch\"; [ -e \"$F\" ] || F=\"$P/0.patch\"; cat \"$F\" > fmt-src/own.h", "late/x.patch"),
        ("[ -e fmt-src/own.h ] || cat \"$P\"/fixes/*.diff > fmt-src/own.h", "fixes/a.diff"),
    ] {
        let bed = with_command(command);
        assert_eq!(own(&bed.build()), "first\n", "{command}");
        bed.root.file("project/src/main.cpp", "int changed;\n");
        assert!(!is_of_other_build(&bed.list()), "{command}: code is no patch");
        bed.root.file(&format!("project/{patch}"), "second\n");
        let old = bed.list();
        assert!(own(&old) == "first\n" && is_of_other_build(&old), "{command} {patch}: {old:?}");
        let new = bed.build();
        assert!(own(&new).ends_with("second\n") && !is_of_other_build(&new), "{command} {patch}: {new:?}");
        assert_eq!(bed.list(), new, "{command} {patch}");
    }
}

/// Nothing shows that such a file counts, so only a person who asks for a build gets the new sources.
#[test]
fn a_build_that_a_person_asks_for_sees_each_change_of_the_project() {
    for (command, input) in [
        ("cp \"$P/fixes/own part.h\" fmt-src/own.h", "fixes/own part.h"),
        ("[ -e fmt-src/own.h ] || cp \"$P/fixes/own part.h\" fmt-src/own.h", "fixes/own part.h"),
        ("cat \"$P/.hidden/value\" > fmt-src/own.h", ".hidden/value"),
        ("cat \"$P/src/main.cpp\" > fmt-src/own.h", "src/main.cpp"),
    ] {
        let bed = with_command(command);
        bed.root.file(&format!("project/{input}"), "first\n");
        let first = bed.build();
        assert_eq!(own(&first), "first\n", "{command}");
        bed.root.file(&format!("project/{input}"), "second\n");
        assert_eq!((bed.list(), bed.build()), (first.clone(), first), "{command}");
        let asked = bed.build_with("project", &[("SCRATCHCREW_BUILD_AT_ONCE", Path::new("1"))]);
        assert_eq!(own(&asked), "second\n", "{command}");
        assert_eq!(bed.list(), asked, "{command}");
    }
}

#[test]
fn a_patch_that_changes_while_the_build_runs_gives_a_hint() {
    let bed = with_command("cat \"$P/fixes/a.diff\" > fmt-src/own.h; echo second > \"$P/fixes/a.diff\"");
    for built in [bed.build(), bed.list()] {
        assert!(own(&built) == "first\n" && is_of_other_build(&built), "{built:?}");
    }
    let new = bed.build();
    assert!(own(&new) == "second\n" && !is_of_other_build(&new));
}

/// Without the web, no library comes again in its first state.
#[test]
fn a_changed_library_stays_with_a_hint_while_the_web_is_closed() {
    let bed = with_command("[ -e fmt-src/own.h ] || cat \"$P/fixes/a.diff\" > fmt-src/own.h");
    bed.build();
    bed.root.file("project/fixes/a.diff", "second\n");
    for at_once in [false, true] {
        let mut environment = vec![("SCRATCHCREW_WEB_CLOSED", Path::new("closed"))];
        environment.extend(at_once.then_some(("SCRATCHCREW_BUILD_AT_ONCE", Path::new("1"))));
        let closed = bed.build_with("project", &environment);
        assert!(own(&closed) == "first\n" && is_of_other_build(&closed), "{closed:?}");
        assert!(!one(&closed, "json")["other_build"].is_object(), "a library that the project did not change");
    }
    let open = bed.build();
    assert!(own(&open) == "second\n" && !is_of_other_build(&open));
}

#[test]
fn a_new_work_tree_takes_the_answer_of_another_one_with_a_hint_if_its_patches_differ() {
    let bed = with_command("[ -e fmt-src/own.h ] || cat \"$P\"/fixes/*.diff > fmt-src/own.h");
    let built = bed.build();
    for (tree, patch, differs) in [("same", "first\n", false), ("other", "second\n", true)] {
        for file in ["CMakeLists.txt", "after.sh", "fixes/a.diff", "beside/a.diff", "0.patch"] {
            bed.root.file(&format!("{tree}/{file}"), &std::fs::read_to_string(bed.at(&format!("project/{file}"))).unwrap());
        }
        bed.root.file(&format!("{tree}/src/main.cpp"), "#include <fmt.h>\n");
        bed.root.file(&format!("{tree}/fixes/a.diff"), patch);
        let taken = bed.of_tree(tree, false);
        assert_eq!((own(&taken), is_of_other_build(&taken)), ("first\n".to_string(), differs), "{tree}");
        assert_eq!(one(&taken, "fmt")["version"], one(&built, "fmt")["version"], "{tree}");
        let own_build = bed.of_tree(tree, true);
        assert_eq!((own(&own_build).as_str(), is_of_other_build(&own_build)), (patch, false), "{tree}");
    }
    // Without the web, the answer of the other tree is better than a build with the old sources of the own one.
    bed.root.file("project/fixes/a.diff", "second\n");
    let closed = [("SCRATCHCREW_WEB_CLOSED", Path::new("closed")), ("SCRATCHCREW_BUILD_AT_ONCE", Path::new("1"))];
    for (environment, header, is_old) in [(&closed[..1], "second\n", false), (&closed[..], "first\n", true)] {
        let lines = bed.build_with("project", environment);
        assert_eq!((own(&lines).as_str(), is_of_other_build(&lines)), (header, is_old));
    }
}

/// A build folder of the user, whose CMake keeps the sources with the old patch.
#[test]
fn each_way_that_the_hint_names_ends_it_for_a_build_of_the_user() {
    let later = || std::thread::sleep(std::time::Duration::from_millis(20));
    let bed = with_command("cat \"$P/fixes/a.diff\" > fmt-src/own.h");
    let notes = "project/build/CMakeFiles/fc-stamp/fmt/fmt";
    // The clock of files makes steps, so the sources and the notes can have the same time.
    for (file, text) in [("urlinfo.txt", "url(s)=https://example.org/fmt-9.1.0.zip\n"), ("patch-info.txt", "command=\n"), ("patch", "")] {
        bed.root.file(&format!("{notes}-{file}"), text);
    }
    bed.root.file("project/build/_deps/fmt-src/own.h", "user\n");
    let configured = || {
        later();
        bed.root.file("project/build/CMakeCache.txt", "FETCHCONTENT_SOURCE_DIR_FMT:PATH=\n");
        bed.database("project/build", "g++ -I_deps/fmt-src -c ../src/main.cpp");
        later();
    };
    configured();
    let first = bed.list();
    assert!(own(&first) == "user\n" && !is_of_other_build(&first) && one(&first, "fmt")["inputs"].is_null());
    bed.root.file("project/new/any.txt", "");
    assert_eq!(bed.list(), first, "another file of the project");
    bed.root.file("project/fixes/a.diff", "second\n");
    assert!(own(&bed.list()) == "user\n" && is_of_other_build(&bed.list()));
    for lines in [bed.build(), bed.list()] {
        assert!(own(&lines) == "second\n" && !is_of_other_build(&lines), "a build of the index: {lines:?}");
    }
    bed.root.file("project/fixes/a.diff", "third\n");
    configured();
    assert_eq!(bed.list(), first, "the user configured the folder again");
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
    for _ in 0..2 {
        assert!(bed.header("project", "fmt", false).1 == text && is_of_other_build(&bed.list()), "{:?}", bed.list());
    }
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
            "\n[ \"$GIT_OPTIONAL_LOCKS\" = 0 ] || exit 1\ncat \"$CPM_SOURCE_CACHE/fmt/2622/fmt.h\" > /dev/null || exit 1\nmkdir -p \"$CPM_SOURCE_CACHE/other/1\" \"$CPM_SOURCE_CACHE/fmt/1\"\n",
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
fn an_archive_on_this_computer_is_unpacked_again_only_after_a_change() {
    let bed = Bed::new();
    bed.cmake();
    bed.root.file("archive", "1");
    bed.root.file("project/CMakeLists.txt", "FetchContent_Declare(fmt)\n");
    let runs = || bed.calls().iter().filter(|call| call.starts_with("cmake")).count();
    for _ in 0..3 {
        assert!(one(&bed.build(), "fmt")["source"].is_string());
    }
    assert_eq!(runs(), 1);
    bed.root.file("archive", "22");
    assert!(is_of_other_build(&bed.list()));
    bed.build();
    assert_eq!(runs(), 1);
}

#[test]
fn a_download_in_a_comment_is_none() {
    let bed = Bed::new();
    for text in ["# FetchContent_Declare(fmt GIT_TAG 1)", "#[==[\nCPMAddPackage(\"gh:a/fmt#1\")\n]==]", "set(X \"\\\"#\") # FetchContent_Declare(fmt)"] {
        bed.root.file("project/CMakeLists.txt", &format!("project(shop)\n{text}\n"));
        assert!(!names(&bed.list()).iter().any(|name| name.starts_with("dependencies")), "{text}");
    }
    bed.root.file("project/CMakeLists.txt", "FetchContent_Declare(fmt # the (good) one\n GIT_TAG \"a#b\")\n");
    assert!(names(&bed.list()).iter().any(|name| name.starts_with("dependencies")));
}
