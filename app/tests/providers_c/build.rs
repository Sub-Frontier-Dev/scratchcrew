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

/// A project can change a download with any command, and only the run of CMake shows which files count.
#[test]
fn what_a_command_of_the_project_does_to_a_download_is_made_anew_after_a_change() {
    for (command, input) in [
        ("cp \"$(dirname \"$0\")/fixes/own part.h\" fmt-src/own.h", "fixes/own part.h"),
        ("cat \"$(dirname \"$0\")\"/fixes/*.diff > fmt-src/own.h", "fixes/a.diff"),
        ("read -r value < \"$(dirname \"$0\")/.hidden/value\"; [ \"$value\" != bad ] && echo \"$value\" > fmt-src/own.h", ".hidden/value"),
        ("[ -e fmt-src/own.h ] || cp \"$(dirname \"$0\")/fixes/a.diff\" fmt-src/own.h", "fixes/a.diff"),
    ] {
        let bed = Bed::new();
        bed.cmake();
        bed.root.file("project/CMakeLists.txt", "FetchContent_Declare(fmt URL x)\nFetchContent_Declare(json URL x)\n");
        bed.root.file("project/after.sh", command);
        for name in ["fixes/own part.h", "fixes/a.diff", ".hidden/value"] {
            bed.root.file(&format!("project/{name}"), "first\n");
        }
        let own = |build: bool| std::fs::read_to_string(bed.header("project", "fmt", build).0.with_file_name("own.h")).unwrap();
        assert_eq!(own(true), "first\n", "{command}");
        let lines = bed.list();
        assert!(one(&lines, "fmt")["inputs"].as_array().unwrap().contains(&json!(input)), "{command}: {}", one(&lines, "fmt"));
        assert!(one(&lines, "json")["inputs"].is_null(), "a library that no command changed");
        bed.root.file("project/src/main.cpp", "int changed;\n");
        assert_eq!(own(false), "first\n", "a file that the build did not read");
        bed.root.file(&format!("project/{input}"), "second\n");
        assert!(one(&bed.list(), "fmt")["missing"].as_str().unwrap().contains("changed after the build"), "{command}");
        assert_eq!(own(true), "second\n", "{command}");
        // A run for another reason does not use the changed sources again.
        bed.root.file("project/CMakeLists.txt", "FetchContent_Declare(fmt URL x)\nFetchContent_Declare(json URL x)\n#\n");
        assert_eq!(own(true), "second\n", "{command}");
        assert!(one(&bed.list(), "fmt")["inputs"].as_array().unwrap().contains(&json!(input)), "{command}");
        if input == ".hidden/value" {
            bed.root.file("project/.hidden/value", "bad\n");
            bed.build();
            assert!(one(&bed.list(), "dependencies")["missing"].as_str().unwrap().contains("the command failed"));
            bed.root.file("project/.hidden/value", "third\n");
            assert_eq!(own(true), "third\n", "a change ends the failure");
        }
    }
}

/// The kernel reports nothing of a folder whose names the user cannot read, so each file of the project counts.
#[test]
fn a_build_that_nobody_can_watch_goes_on_and_each_change_counts() {
    let bed = Bed::new();
    bed.cmake();
    bed.root.file("project/CMakeLists.txt", "FetchContent_Declare(fmt URL x)\n");
    bed.root.file("project/after.sh", "read -r value < \"$(dirname \"$0\")/.hidden/value\"; [ \"$value\" != bad ] && echo \"$value\" > fmt-src/own.h");
    bed.root.file("project/.hidden/value", "first\n");
    bed.root.file("project/.half/closed", "");
    let mode = |mode: u32| std::fs::set_permissions(bed.at("project/.half"), std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
    mode(0o100);
    let is_administrator = std::fs::read_dir(bed.at("project/.half")).is_ok();
    let own = |build: bool| std::fs::read_to_string(bed.header("project", "fmt", build).0.with_file_name("own.h")).unwrap();
    assert_eq!((own(true), own(false)), ("first\n".into(), "first\n".into()));
    bed.root.file("project/src/main.cpp", "int changed;\n");
    assert_eq!(one(&bed.list(), "fmt")["missing"].is_string(), !is_administrator);
    assert_eq!((own(true), own(false)), ("first\n".into(), "first\n".into()));
    bed.root.file("project/.hidden/value", "bad\n");
    bed.build();
    assert!(one(&bed.list(), "dependencies")["missing"].as_str().unwrap().contains("the command failed"));
    bed.root.file("project/.hidden/value", "second\n");
    assert_eq!(own(true), "second\n", "a change ends the failure");
    mode(0o700);
}

/// Nobody watched a build of the user, so each file of the project can count.
#[test]
fn a_changed_download_of_a_build_of_the_user_counts_until_a_file_of_the_project_changes() {
    let bed = Bed::new();
    bed.root.file("project/CMakeLists.txt", "FetchContent_Declare(fmt URL https://example.org/fmt-9.1.0.zip)\n");
    let at = |path: &str| bed.at(path).display().to_string();
    let notes = "project/build/CMakeFiles/fc-stamp/fmt/fmt";
    bed.root.file(&format!("{notes}-urlinfo.txt"), &format!("source_dir={}\nurl(s)=https://example.org/fmt-9.1.0.zip\n", at("project/build/_deps/fmt-src")));
    bed.root.file(&format!("{notes}-patch-info.txt"), "command=\n");
    bed.root.file("project/build/_deps/fmt-src/fmt.h", "int plain;\n");
    std::thread::sleep(std::time::Duration::from_millis(20));
    bed.root.file(&format!("{notes}-patch"), "");
    let configured = || bed.root.file("project/build/CMakeCache.txt", "FETCHCONTENT_SOURCE_DIR_FMT:PATH=\n");
    configured();
    let has_sources = || !one(&bed.list(), "fmt")["source"].is_null();
    assert!(has_sources() && one(&bed.list(), "fmt")["inputs"].is_null());
    std::thread::sleep(std::time::Duration::from_millis(20));
    bed.root.file("project/fixes/any.txt", "1");
    assert!(has_sources(), "the download is as it came");
    std::thread::sleep(std::time::Duration::from_millis(20));
    bed.root.file("project/build/_deps/fmt-src/fmt.h", "int changed;\n");
    assert!(!has_sources(), "a file of the project is newer than the build");
    std::thread::sleep(std::time::Duration::from_millis(20));
    configured();
    assert!(has_sources() && one(&bed.list(), "fmt")["inputs"] == json!(["CMakeLists.txt", "fixes", "src"]), "{:?}", bed.list());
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
    assert!(one(&bed.list(), "fmt")["missing"].as_str().unwrap().contains("changed after the build"));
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
