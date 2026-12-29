//! The names in the build files of a project that must stay on this computer. The list has none of them if no
//! build ran or if the build does not use them, so this module reads the text of the files. A build file is a
//! program, and its text can name more than the build uses. That is right only here: a name too many costs a
//! question to a public registry, and a name too few tells it to one. So no list of libraries comes from here.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

use anyhow::Result;
use regex::Regex;

use super::{Project, cmake, conan, vcpkg, xmake};
use crate::{files, is_word};

/// Calls with the name of a library or of the project as their first argument, in lower case.
const FIRST: [&str; 17] = [
    "project",
    "workspace",
    "package",
    "target",
    "set_project",
    "add_library",
    "find_package",
    "find_dependency",
    "externalproject_add",
    "ac_init",
    "ac_check_lib",
    "library",
    "static_library",
    "shared_library",
    "both_libraries",
    "subproject",
    "declare_dependency",
];
/// Calls and lists in which each argument can be such a name.
const EACH: [&str; 10] =
    ["add_requires", "add_packages", "dependency", "find_library", "links", "libs", "fetchcontent_makeavailable", "pkg_check_modules", "pkg_search_module", "ac_search_libs"];

/// The names in the build files of the project, without the version and the package manager in front.
pub(super) fn of(project: &Project) -> Result<BTreeSet<String>> {
    let mut found = BTreeSet::new();
    for path in &project.build_files {
        found.extend(match files::name(path).as_str() {
            vcpkg::MANIFEST => vcpkg::named(path),
            conan::LOCK => conan::named(path).inspect_err(|e| eprintln!("{e:#}")).unwrap_or_default(),
            _ if path.extension().is_some_and(|end| end == "wrap") => path.file_stem().map(|name| name.to_string_lossy().into_owned()).into_iter().collect(),
            _ => in_text(path, &files::text(path)?),
        });
    }
    Ok(found.iter().filter_map(|text| name_in(text)).collect())
}

fn in_text(path: &Path, text: &str) -> Vec<String> {
    static COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)(?:^|\s)#.*$").expect("the pattern is valid"));
    static CALL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)\b(\w+)\s*\+?=?\s*(\([^)]*\)?|\{[^}]*\}?|\[[^\]]*\]?|"[^"\n]*"|'[^'\n]*')"#).expect("the pattern is valid"));
    // The compiler and pkg-config take names in the command of a Makefile or in a variable of qmake.
    static OPTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?:^|[\s"'=])-l([\w.+-]+)"#).expect("the pattern is valid"));
    static PKG_CONFIG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:\bpkg-config\b|\bPKGCONFIG\s*\+?=)([^\n)`|;&]*)").expect("the pattern is valid"));
    // A bracket in a comment would end the arguments of a call too early. In Lua, the mark counts a list.
    let is_lua = path.extension().is_some_and(|end| end == "lua");
    let text = &if is_lua { Cow::Borrowed(text) } else { COMMENT.replace_all(text, "") };
    let mut found: Vec<String> = Vec::new();
    // The arguments of one call can hold another call.
    let mut at = 0;
    while let Some(call) = CALL.captures_at(text, at) {
        let (Some(name), Some(arguments)) = (call.get(1), call.get(2)) else { break };
        let (name, words) = (name.as_str().to_lowercase(), words(arguments.as_str()));
        if FIRST.contains(&name.as_str()) {
            found.extend(words.first().map(|word| word.to_string()));
        } else if EACH.contains(&name.as_str()) {
            found.extend(words.iter().filter(|word| !is_keyword(word)).map(|word| word.to_string()));
        }
        at = arguments.start() + 1;
    }
    found.extend(cmake::declared(&[text.to_string()]).iter().flat_map(|call| of_download(&words(call))));
    found.extend(OPTION.captures_iter(text).map(|option| option[1].to_string()));
    found.extend(PKG_CONFIG.captures_iter(text).flat_map(|call| words(&call[1]).into_iter().map(String::from).collect::<Vec<_>>()));
    if files::name(path).starts_with("conanfile.") {
        found.extend(conan::references(text));
    }
    found
}

fn words(arguments: &str) -> Vec<&str> {
    // A requirement of xmake is one text with a space before the version.
    let split = |c: char| c.is_whitespace() || ",;()[]{}\"'".contains(c);
    arguments.split(split).filter(|word| !word.is_empty()).collect()
}

/// CMake writes the names of its options in capital letters.
fn is_keyword(word: &str) -> bool {
    word.chars().all(|c| c.is_ascii_uppercase() || c == '_') || ["true", "false"].contains(&word)
}

/// The names in the arguments of a download of CMake: the first one, or that of the option `NAME`, and the
/// repository, also in the short form of CPM such as `gh:owner/name#1.0`.
fn of_download(words: &[&str]) -> Vec<String> {
    let named = words.iter().skip_while(|word| **word != "NAME").nth(1);
    let repositories = words.iter().filter(|word| word.contains('/')).filter_map(|word| {
        let path = word.split(['#', '@']).next()?.trim_end_matches(".git");
        path.rsplit(['/', ':']).next()
    });
    let first = words.first().filter(|word| !["NAME", "URI"].contains(word));
    first.into_iter().chain(named).copied().chain(repositories).map(String::from).collect()
}

/// The name in a word, or none for a version, a path or a variable.
fn name_in(text: &str) -> Option<String> {
    let name = xmake::name_in(text).split(['<', '>', '=', '~', '!']).next()?;
    (is_word(name, "_", "._+-") && name.contains(|c: char| c.is_ascii_alphabetic())).then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(file: &str, text: &str) -> Vec<String> {
        let root = scratchcrew_testing::Folder::new("c-names");
        let project = Project { build_files: vec![root.file(file, text)], ..Project::default() };
        of(&project).unwrap().into_iter().collect()
    }

    #[test]
    fn each_build_file_names_the_libraries_that_its_calls_ask_for() {
        for (file, text, wanted) in [
            ("CMakeLists.txt", "project(shop CXX)\n# (old)\nfind_package(Pay 1.2 REQUIRED)\nadd_library(${NAME} a.cpp)\n", &["Pay", "shop"][..]),
            (
                "CMakeLists.txt",
                "FetchContent_Declare( # the (own) copy\n  pay\n  GIT_REPOSITORY https://git.example/team/pay-lib.git\n  GIT_TAG v1)\nfetchcontent_makeavailable(pay tax)",
                &["pay", "pay-lib", "tax"],
            ),
            ("deps.cmake", "CPMAddPackage(\"gh:team/pay#1.0\")\nCPMAddPackage(NAME tax VERSION 1)", &["pay", "tax"]),
            ("CMakeLists.txt", "if(X)\n  pkg_check_modules(PAY REQUIRED IMPORTED_TARGET pay>=1.0 tax)\nendif()", &["pay", "tax"]),
            ("meson.build", "project('shop', 'cpp', version: '1.0')\nx = [dependency('pay', version: '>=1'), cc.find_library('tax')]", &["pay", "shop", "tax"]),
            (
                "xmake.lua",
                "add_requires(\"pay 1.x\", 'conan::tax/1.0', {debug = true})\nadd_requires \"toll\"\ntarget(\"shop\")\n  add_packages(\"pay\")",
                &["pay", "shop", "tax", "toll"],
            ),
            ("premake5.lua", "project \"shop\"\n  links { \"pay\", 'tax' }", &["pay", "shop", "tax"]),
            ("Makefile", "LDLIBS = -lpay $(shell pkg-config --libs tax)\n", &["pay", "tax"]),
            ("shop.pro", "PKGCONFIG += pay\nLIBS += -L/x -ltax\n", &["pay", "tax"]),
            ("configure.ac", "AC_INIT([shop], [1.0])\nPKG_CHECK_MODULES([PAY], [pay >= 1.0 tax])\nAC_CHECK_LIB([toll], [f])", &["pay", "shop", "tax", "toll"]),
            ("conanfile.txt", "[requires]\npay/1.0\ntax/[>1]@team/stable\n[generators]\nCMakeDeps\n", &["pay", "tax"]),
            (
                "conanfile.py",
                "class A(ConanFile):\n  name = \"shop\"\n  requires = 'pay/1.0'\n  def build_requirements(self): self.tool_requires(\"tax/2\")",
                &["pay", "shop", "tax"],
            ),
            ("conan.lock", r#"{"requires": ["pay/1.0#a%1"], "build_requires": ["tax/1"], "python_requires": ["toll/1"]}"#, &["pay", "tax", "toll"]),
            ("vcpkg.json", r#"{"name": "shop", "dependencies": ["pay", {"name": "tax"}], "features": {"x": {"dependencies": ["toll"]}}}"#, &["pay", "shop", "tax", "toll"]),
            ("subprojects/pay.wrap", "[wrap-file]\n", &["pay"]),
        ] {
            let found = names(file, text);
            let absent: Vec<_> = wanted.iter().filter(|name| !found.iter().any(|other| other == *name)).collect();
            assert!(absent.is_empty(), "{file}: {absent:?} not in {found:?}");
            assert!(!found.iter().any(|name| ["REQUIRED", "v1", "1.0", "1.2", "GIT_TAG"].contains(&name.as_str())), "{file}: {found:?}");
        }
    }
}
