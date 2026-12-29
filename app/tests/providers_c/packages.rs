//! The packages of Conan, vcpkg and xmake.

use std::path::Path;

use serde_json::{Value, json};

use super::bed::*;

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

/// The system has zlib 1.3.1 and curl, and the code includes both.
#[test]
fn a_library_of_the_system_never_stands_for_the_one_that_a_package_manager_names() {
    let include = "#include <zlib.h>\n#include <curl/curl.h>\n";
    type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [&'a str]);
    let cases: [Case; 10] = [
        ("a lock file of Conan", &[("conanfile.txt", "[requires]\nzlib/1.2.13\n"), ("conan.lock", r#"{"requires": ["zlib/1.2.13#abc%1"]}"#)], &["zlib 1.2.13", CURL]),
        ("Conan before a build", &[("conanfile.txt", "[requires]\nzlib/1.2.13\n")], &["dependencies unresolved", CURL]),
        ("a recipe of Conan", &[("conanfile.py", "class A:\n    def requirements(self):\n        self.requires('zlib/1.2.13')\n")], &["dependencies unresolved", CURL]),
        ("vcpkg before a build", &[("vcpkg.json", r#"{"dependencies": ["zlib", {"name": "curl"}]}"#)], &["dependencies unresolved"]),
        (
            "a recipe with more than its lock file",
            &[("conanfile.txt", "[requires]\nzlib/1.2.13\nlibcurl/8.1.0\n"), ("conan.lock", r#"{"requires": ["zlib/1.2.13"]}"#)],
            &["dependencies unresolved", "zlib 1.2.13"],
        ),
        ("a manager for a part of the project", &[("CMakeLists.txt", "project(a)\n"), ("tools/vcpkg.json", r#"{"dependencies": ["zlib"]}"#)], &["dependencies unresolved", CURL]),
        ("xmake before a run", &[("xmake.lua", "add_requires(\"vcpkg::zlib 1.2.13\", {system = false})\n")], &["dependencies unresolved", CURL]),
        ("xmake with a file of packages", &[("xmake.lua", "includes(\"packages.lua\")\n")], &["dependencies unresolved", CURL, ZLIB]),
        ("xmake without packages", &[("xmake.lua", "includes('sub', \"lib/xmake.lua\")\ntarget('a')\n    add_files('src/*.cpp')\n")], &[CURL, ZLIB]),
        // The recipe only asks the system for the library.
        (
            "a library that Conan takes from the system",
            &[("conanfile.txt", "[requires]\nfmt/9.1.0\n"), ("conan.lock", r#"{"requires": ["fmt/9.1.0", "zlib/system"]}"#)],
            &["fmt 9.1.0", CURL, ZLIB],
        ),
    ];
    for (why, files, expected) in cases {
        let bed = Bed::new();
        bed.root.file("project/src/main.cpp", include);
        files.iter().for_each(|(name, text)| drop(bed.root.file(&format!("project/{name}"), text)));
        let found: Vec<String> = names(&bed.list()).into_iter().filter(|name| *name != GCC).collect();
        let mut expected = expected.to_vec();
        expected.sort_unstable();
        assert_eq!(found, expected, "{why}");
    }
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
    let old = bed.of_tree("one", false);
    assert!(header(&old) == "// one\n" && one(&old, "fmt")["other_build"].is_object(), "{old:?}");
    let other = bed.of_tree("two", false);
    assert!(header(&other) == "// two\n" && one(&other, "fmt")["other_build"].is_null(), "{other:?}");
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
    // vcpkg ends without an error if a download of a port fails, also with other sources of the port already there.
    let port = r#"#!/bin/sh
for argument; do
    case "$argument" in --x-buildtrees-root=*) trees=${argument#*=} ;; --only-binarycaching) exit 1 ;; esac
done
mkdir -p "$trees/fmt/src/11.clean" "$trees/zlib"
echo "    fmt:x64-linux@11.0"
echo "  * zlib:x64-linux@1.3"
echo "  * vcpkg-cmake:x64-linux@2024-04-23"
printf 'error: curl operation failed with response code 401.\nerror: https://a.example/a.zip\nCMake Error at scripts/cmake/vcpkg_download_distfile.cmake:134 (message):\n  scripts/cmake/x.cmake:1 (vcpkg_download_distfile)\n' > "$trees/fmt/stdout-x64-linux.log"
printf 'hint: a name\n' > "$trees/zlib/git-init-x64-linux-err.log"
printf 'fatal: the server is away\n' > "$trees/zlib/git-fetch-x64-linux-err.log"
printf 'CMake Error at scripts/cmake/vcpkg_execute_required_process.cmake:127 (message):\n  ports/zlib/portfile.cmake:1 (vcpkg_from_git)\n' > "$trees/zlib/stdout-x64-linux.log"
"#;
    bed.script("vcpkg/vcpkg", port);
    bed.root.file("four/main.cpp", "#include <fmt.h>\n");
    bed.root.file("four/vcpkg.json", r#"{"dependencies": ["fmt"]}"#);
    let lines = bed.build_with("four", &environment);
    let why = |name: &str| one(&lines, name)["missing"].as_str().unwrap().to_string();
    assert!(why("fmt").starts_with("a server asks for a login") && why("fmt").contains("https://a.example/a.zip"), "{lines:?}");
    assert_eq!((why("zlib").as_str(), names(&lines).iter().any(|name| name.starts_with("vcpkg-cmake"))), ("fatal: the server is away", false));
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

#[test]
fn a_package_of_xmake_is_missing_until_the_user_installs_it() {
    let bed = Bed::new();
    bed.xmake();
    for (tree, version) in [("one", "11.0"), ("two", "10.0")] {
        bed.root.file(&format!("{tree}/xmake.lua"), &format!("add_requires(\"fmt {version}\")\n"));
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
    bed.root.file("three/xmake.lua", "add_requires(\"fmt 11.0\")\n");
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
    bed.root.file("project/xmake.lua", "add_requires(\"fmt 11.0\")\n");
    bed.root.file("other-xmake", "");
    let lines = bed.build();
    assert_eq!(one(&lines, "zlib")["version"], "unknown");
    assert!(one(&lines, "fmt")["missing"].is_string() && one(&lines, "zlib")["missing"].is_string(), "{lines:?}");
    bed.root.file("project/xmake.lua", "");
    assert!(!names(&bed.build()).iter().any(|name| name.starts_with("fmt") || name.starts_with("dependencies")));
    // The first tool in the list builds a project with the files of two.
    bed.cmake();
    bed.root.file("project/xmake.lua", "add_requires(\"fmt 11.0\")\n");
    bed.root.file("project/CMakeLists.txt", "");
    bed.calls();
    bed.build();
    assert!(!bed.calls().iter().any(|call| call.starts_with("xmake")));
}

#[test]
fn a_compile_database_names_the_packages_of_xmake_and_says_that_others_are_not_known() {
    let bed = Bed::new();
    bed.xmake();
    bed.root.file("project/xmake.lua", "add_requires(\"fmt 11.0\")\n");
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
