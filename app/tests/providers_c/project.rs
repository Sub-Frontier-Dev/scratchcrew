//! What counts as a project, and what a project without a build uses.

use std::path::{Path, PathBuf};

use serde_json::json;

use super::bed::*;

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

/// Without a build, and with one that names the folder of the wrapper.
#[test]
fn a_library_of_the_system_behind_a_header_of_the_project_is_in_the_list() {
    let bed = Bed::new();
    bed.root.file("project/CMakeLists.txt", "project(shop)\n");
    bed.root.file("project/compat/zlib.h", "#pragma once\n#include_next <zlib.h>\n");
    assert!(names(&bed.list()).contains(&ZLIB.to_string()));
    let command = format!("g++ -I{} -c src/main.cpp", bed.at("project/compat").display());
    let entry = json!([{"directory": bed.at("project"), "file": "src/main.cpp", "command": command}]);
    bed.root.file("project/compile_commands.json", &entry.to_string());
    assert!(names(&bed.list()).contains(&ZLIB.to_string()));
    bed.root.file("project/compat/zlib.h", "int own();\n");
    assert!(!names(&bed.list()).contains(&ZLIB.to_string()), "the project has its own");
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
fn the_code_names_the_headers_that_it_takes_from_outside() {
    let bed = Bed::new();
    let tree = bed.at("project");
    let uses = || bed.call(&["uses", tree.to_str().unwrap()], &[]).1.lines().map(String::from).collect::<Vec<_>>();
    assert!(uses().is_empty(), "no build file of C or C++");
    bed.root.file("project/CMakeLists.txt", "");
    assert_eq!(uses(), ["curl/curl.h", "glib.h", "nobody.h", "zlib.h"], "without the standard headers and those of the project");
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
