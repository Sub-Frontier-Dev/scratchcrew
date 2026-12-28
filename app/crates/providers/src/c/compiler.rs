//! The compiler of a project, GCC or Clang, and the folders where it looks for headers. This module
//! owns the rule which compiler a call may start: the name of a compiler comes from a file of the project.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use regex::Regex;
use serde::{Deserialize, Serialize};

use super::database::plain;
use crate::{files, set, tool};

/// A compiler only prints its settings here.
const LIMIT: Duration = Duration::from_secs(30);

/// Programs that start the compiler, which is their next word.
const WRAPPERS: [&str; 5] = ["ccache", "sccache", "distcc", "icecc", "env"];

/// The options that change where a compiler looks for its own headers. An option of a project can also
/// load a program into the compiler, so no other option is passed on.
const WITH_VALUE: [&str; 7] = ["--sysroot", "-isysroot", "-target", "--target", "-stdlib", "--stdlib", "--gcc-toolchain"];
const ALONE: [&str; 5] = ["-m32", "-m64", "-mx32", "-nostdinc", "-nostdinc++"];

/// Variables that add folders to the search path. They are of the user and not of the compiler.
const FOLDER_VARIABLES: [&str; 4] = ["CPATH", "C_INCLUDE_PATH", "CPLUS_INCLUDE_PATH", "OBJC_INCLUDE_PATH"];

/// A compiler as a project calls it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) struct Invocation {
    pub(super) is_cpp: bool,
    /// A full path, or a name on `PATH`.
    pub(super) program: String,
    options: Vec<String>,
}

impl Invocation {
    /// From the words of a call in `directory`.
    pub(super) fn of(words: &[String], directory: &Path, is_cpp: bool) -> Option<Invocation> {
        let is_start = |word: &&String| WRAPPERS.contains(&files::name(Path::new(word)).as_str()) || word.contains('=');
        let mut words = words.iter().skip_while(is_start);
        let named = words.next()?;
        let program = if named.contains('/') { plain(&directory.join(named)).to_str()?.to_string() } else { named.clone() };
        let mut options = Vec::new();
        while let Some(word) = words.next() {
            let (option, joined) = word.split_once('=').map_or((word.as_str(), None), |(option, value)| (option, Some(value.to_string())));
            if ALONE.contains(&word.as_str()) {
                options.push(word.clone());
            } else if WITH_VALUE.contains(&option)
                && let Some(value) = joined.or_else(|| words.next().cloned())
            {
                // A folder of the project counts from the folder of the call, and this program runs elsewhere.
                let value = if value.contains('/') { plain(&directory.join(&value)).to_str()?.to_string() } else { value };
                let joined = option.starts_with("--") || option == "-stdlib";
                options.extend(if joined { vec![format!("{option}={value}")] } else { vec![option.to_string(), value] });
            }
        }
        Some(Invocation { is_cpp, program, options })
    }

    /// The compiler that a build takes if the project names none: `CXX` or `CC`, else the usual names.
    pub(super) fn usual(is_cpp: bool) -> Option<Invocation> {
        let (variable, names) = if is_cpp { ("CXX", ["c++", "g++", "clang++"]) } else { ("CC", ["cc", "gcc", "clang"]) };
        let set = set(variable).and_then(|line| Invocation::of(&tool::words(&line), Path::new("/"), is_cpp));
        set.or_else(|| names.into_iter().find(|name| tool::which(name).is_some()).map(|name| Invocation { is_cpp, program: name.into(), options: Vec::new() }))
    }

    /// The name of the program, as a text for people shows it.
    pub(super) fn name(&self) -> String {
        files::name(Path::new(&self.program))
    }

    /// Ask the compiler for its folders. Without `may_build`, only a compiler that is installed on this
    /// computer runs: it lies in a folder of `PATH` and not in the project `tree`.
    pub(super) fn search(&self, tree: &Path, may_build: bool) -> Result<Search> {
        static KNOWN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:[\w.+]+-)*(?:gcc|g\+\+|cc|c\+\+|clang|clang\+\+)(?:-[\d.]+)?$").expect("the pattern is valid"));
        let name = self.name();
        if !KNOWN.is_match(&name) {
            bail!("the build uses the compiler {}, and scratchcrew knows only GCC and Clang", self.program);
        }
        let program = tool::which(&self.program).with_context(|| format!("the build uses the compiler {}, which is not here", self.program))?;
        if !may_build && !is_installed(&program, tree) {
            bail!("the build uses the compiler {}, which is in no folder of PATH, so only a build may start it", self.program);
        }
        let mut command = Command::new(&program);
        command.args(&self.options).args(["-x", if self.is_cpp { "c++" } else { "c" }, "-E", "-v", "/dev/null"]);
        for variable in FOLDER_VARIABLES {
            command.env_remove(variable);
        }
        let done = tool::run_within(command.env("LC_ALL", "C").current_dir("/").stdin(Stdio::null()), LIMIT)?;
        if !done.status.success() {
            bail!("the compiler {name} does not say where it looks for headers: {}", tool::lines(&done).last().cloned().unwrap_or_default());
        }
        Search::read(&String::from_utf8_lossy(&done.stderr), tree).with_context(|| format!("scratchcrew cannot read what the compiler {name} says about its headers"))
    }
}

/// True for a program in a folder of `PATH`, if neither the folder nor the file is a part of `tree`.
fn is_installed(program: &Path, tree: &Path) -> bool {
    let real = |path: &Path| path.canonicalize().ok().filter(|p| !p.starts_with(tree));
    let (Some(folder), Some(_)) = (program.parent().and_then(real), real(program)) else { return false };
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|p| p.canonicalize().is_ok_and(|p| p == folder)))
}

/// Where a compiler looks for headers that no option names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Search {
    /// `gcc-14.2.0` or `clang-19.1.7`.
    pub(super) compiler: String,
    /// The whole line of the version. It tells two states of a compiler with one version apart.
    pub(super) line: String,
    pub(super) target: String,
    /// The folders in the order of the search.
    pub(super) folders: Vec<PathBuf>,
}

impl Search {
    /// From what `-v` prints. The folders that are not here or that [`real_folder`] refuses are left out.
    fn read(text: &str, tree: &Path) -> Result<Search> {
        static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^.*\b(gcc|clang) version (\d[\w.]*).*$").expect("the pattern is valid"));
        let version = VERSION.captures(text).context("it names no version")?;
        let target = text.lines().find_map(|line| line.strip_prefix("Target: ")).unwrap_or_default().trim().to_string();
        let home = scratchcrew_base::paths::home()?;
        let mut folders: Vec<PathBuf> = Vec::new();
        for line in text.lines().skip_while(|line| !line.starts_with("#include")).take_while(|line| *line != "End of search list.").filter(|line| line.starts_with(' ')) {
            if let Some(folder) = real_folder(Path::new(line.trim()), tree, &home)
                && !folders.contains(&folder)
            {
                folders.push(folder);
            }
        }
        if folders.is_empty() {
            bail!("it names no folder that is here");
        }
        Ok(Search { compiler: format!("{}-{}", &version[1], &version[2]), line: version[0].trim().to_string(), target, folders })
    }

    /// The folders of the C++ library, such as `/usr/include/c++/14`.
    pub(super) fn cpp(&self) -> impl Iterator<Item = &PathBuf> {
        self.folders.iter().filter(|folder| is_cpp_library(folder))
    }

    /// The folders with the C library: those of the compiler and the shared ones.
    pub(super) fn c(&self) -> impl Iterator<Item = &PathBuf> {
        self.folders.iter().filter(|folder| !is_cpp_library(folder))
    }

    /// The folders that the C library shares with the libraries of the system, such as `/usr/include`.
    pub(super) fn shared(&self) -> impl Iterator<Item = &PathBuf> {
        self.folders.iter().filter(|folder| !is_own(folder))
    }
}

/// The real place of a folder that a compiler searches. The index copies its headers for all workers, and
/// the option that names a folder can come from the project. So no link may lead out of the project `tree`,
/// or to another place in the home folder.
fn real_folder(named: &Path, tree: &Path, home: &Path) -> Option<PathBuf> {
    let real = named.canonicalize().ok()?;
    let (tree, true_home) = (tree.canonicalize().ok()?, home.canonicalize().unwrap_or_else(|_| home.to_path_buf()));
    let is_safe = match [named.to_path_buf(), plain(named)].iter().any(|name| name.starts_with(&tree)) {
        true => real.starts_with(&tree),
        false => !real.starts_with(&true_home) || plain(named).strip_prefix(home).is_ok_and(|inside| true_home.join(inside) == real) || plain(named) == real,
    };
    is_safe.then_some(real)
}

fn is_cpp_library(folder: &Path) -> bool {
    folder.iter().any(|part| part == "c++")
}

/// True for a folder that holds only headers of a compiler: `include/c++/14`,
/// `lib/gcc/x86_64-linux-gnu/14/include` and `lib/llvm-19/lib/clang/19/include`.
fn is_own(folder: &Path) -> bool {
    let parts: Vec<String> = folder.iter().map(|part| part.to_string_lossy().into_owned()).collect();
    let below_lib = |pair: &[String]| matches!(pair, [lib, own] if lib.starts_with("lib") && ["gcc", "gcc-cross", "clang"].contains(&own.as_str()));
    is_cpp_library(folder) || parts.windows(2).any(below_lib)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(line: &str) -> Invocation {
        Invocation::of(&tool::words(line), Path::new("/w/b"), true).unwrap()
    }

    #[test]
    fn a_wrapper_is_not_the_compiler_and_only_options_of_the_search_path_stay() {
        for (line, program, options) in [
            ("ccache c++ -O2 -c a.cpp", "c++", vec![]),
            ("/usr/bin/ccache /usr/bin/g++-14 -c a.cpp", "/usr/bin/g++-14", vec![]),
            ("env LANG=C sccache clang++ -stdlib=libc++ -c a.cpp", "clang++", vec!["-stdlib=libc++"]),
            ("../tools/bin/arm-none-eabi-g++ --sysroot ../root -specs=evil.specs -c a.cpp", "/w/tools/bin/arm-none-eabi-g++", vec!["--sysroot=/w/root"]),
            (
                "clang++ -target aarch64-linux-gnu -isysroot /opt/r -fplugin=x.so @more -Xclang -load -m32 a.cpp",
                "clang++",
                vec!["-target", "aarch64-linux-gnu", "-isysroot", "/opt/r", "-m32"],
            ),
        ] {
            let found = call(line);
            assert_eq!((found.program.as_str(), found.options), (program, options.iter().map(|o| o.to_string()).collect()), "{line}");
        }
        assert_eq!(Invocation::of(&[], Path::new("/"), true), None);
        assert_eq!(Invocation::of(&["ccache".into()], Path::new("/"), true), None);
    }

    #[test]
    fn a_compiler_of_the_project_and_an_unknown_one_do_not_run() {
        let root = scratchcrew_testing::Folder::new("c-compiler");
        let ran = root.0.join("ran");
        let program = root.program("tools/g++", &format!("#!/bin/sh\ntouch {}\n", ran.display()));
        let refused = |program: &Path, may_build: bool| {
            let call = Invocation { is_cpp: true, program: program.display().to_string(), options: Vec::new() };
            format!("{:#}", call.search(&root.0, may_build).unwrap_err())
        };
        assert!(refused(&program, false).contains("only a build may start it"));
        assert!(refused(Path::new("/nowhere/g++"), true).contains("which is not here"));
        assert!(refused(Path::new("/bin/sh"), true).contains("knows only GCC and Clang"));
        assert!(!ran.exists());
        assert!(refused(&program, true).contains("cannot read what the compiler g++ says") && ran.exists());
    }

    #[test]
    fn the_folders_of_gcc_and_of_clang_are_read() {
        let folder = scratchcrew_testing::Folder::new("c-search");
        let root = folder.0.canonicalize().unwrap();
        for folder in ["usr/include/c++/14", "usr/lib/gcc/x86_64-linux-gnu/14/include", "usr/lib/llvm/lib/clang/19/include", "usr/include"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let r = root.display();
        let gcc = format!(
            "Using built-in specs.\nTarget: x86_64-linux-gnu\ngcc version 14.2.0 (Debian 14.2.0-19) \nignoring nonexistent directory \"/x\"\n#include \"...\" search starts here:\n#include <...> search starts here:\n {r}/usr/lib/gcc/x86_64-linux-gnu/14/../../../../include/c++/14\n {r}/usr/lib/gcc/x86_64-linux-gnu/14/include\n {r}/gone\n {r}/usr/include\nEnd of search list.\n {r}/usr\n"
        );
        let found = Search::read(&gcc, Path::new("/")).unwrap();
        assert_eq!((found.compiler.as_str(), found.target.as_str(), found.line.as_str()), ("gcc-14.2.0", "x86_64-linux-gnu", "gcc version 14.2.0 (Debian 14.2.0-19)"));
        assert_eq!(found.cpp().collect::<Vec<_>>(), [&root.join("usr/include/c++/14")]);
        assert_eq!(found.c().collect::<Vec<_>>(), [&root.join("usr/lib/gcc/x86_64-linux-gnu/14/include"), &root.join("usr/include")]);
        assert_eq!(found.shared().collect::<Vec<_>>(), [&root.join("usr/include")]);
        let clang = format!(
            "Debian clang version 19.1.7 (3)\nTarget: x86_64-pc-linux-gnu\n#include <...> search starts here:\n {r}/usr/lib/llvm/lib/clang/19/include\n {r}/usr/include\nEnd of search list.\n"
        );
        let found = Search::read(&clang, Path::new("/")).unwrap();
        assert_eq!((found.compiler.as_str(), found.cpp().count(), found.shared().count()), ("clang-19.1.7", 0, 1));
        assert!(Search::read("gcc version 14.2.0\n", Path::new("/")).is_err() && Search::read("", Path::new("/")).is_err());
    }

    #[test]
    fn no_link_leads_a_search_folder_out_of_the_project_or_through_the_home_folder() {
        let root = scratchcrew_testing::Folder::new("c-real-folder");
        let base = root.0.canonicalize().unwrap();
        let at = |path: &str| base.join(path);
        for folder in ["home/tree/inc", "home/tree/deep/inc", "home/private/c++", "home/gcc/inc", "usr/include"] {
            std::fs::create_dir_all(at(folder)).unwrap();
        }
        for (link, target) in [
            ("home/tree/near", "home/tree/deep"),
            ("home/tree/usr", "home/private"),
            ("home/tree/system", "usr"),
            ("home/gcc/usr", "home/private"),
            ("opt", "home/private"),
            ("lib", "usr"),
            ("link", "home"),
        ] {
            std::os::unix::fs::symlink(at(target), at(link)).unwrap();
        }
        let real = |home: &str, folder: &str| real_folder(&at(folder), &at("home/tree"), &at(home));
        for (folder, expected) in [
            ("home/tree/inc", Some("home/tree/inc")),
            ("home/tree/near/inc", Some("home/tree/deep/inc")),
            ("home/tree/deep/../inc", Some("home/tree/inc")),
            ("home/gcc/inc", Some("home/gcc/inc")),
            ("lib/include", Some("usr/include")),
            ("home/tree/usr/c++", None),
            ("home/tree/system/include", None),
            ("home/gcc/usr/c++", None),
            ("opt/c++", None),
            ("home/tree/gone", None),
        ] {
            assert_eq!(real("home", folder), expected.map(at), "{folder}");
        }
        // The home folder itself can be a link, as on some distributions.
        assert_eq!(real("link", "link/gcc/inc"), Some(at("home/gcc/inc")));
        assert_eq!(real("link", "link/gcc/usr/c++"), None);
    }
}
