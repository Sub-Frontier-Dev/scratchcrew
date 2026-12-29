//! The compile database, `compile_commands.json`: the compiler call of each file of a build. CMake and
//! Meson write it into the build folder, and other tools can write it for a Makefile.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use super::compiler::Invocation;
use super::sources;
use crate::{files, tool};

pub(super) const NAME: &str = "compile_commands.json";

/// The call of the compiler is one line for a shell, or a list of words.
#[derive(Deserialize)]
struct Entry {
    directory: PathBuf,
    file: PathBuf,
    command: Option<String>,
    arguments: Option<Vec<String>>,
}

/// What the calls for the files of the project have in common.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Database {
    /// The compiler of most files. Those of C++ count first, as C++ uses the headers of C too.
    pub(super) compiler: Option<Invocation>,
    /// The folders that a file of the project takes headers from, in the order of the calls.
    pub(super) includes: Vec<PathBuf>,
}

/// A path without `.` and `..`. The folder can be gone, so this does not ask the file system.
pub(super) fn plain(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => drop(plain.pop()),
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => plain.push(part),
        }
    }
    plain
}

/// The options that name a folder with headers, with the value in the same word or in the next one.
const INCLUDES: [&str; 4] = ["-isystem", "-iquote", "-idirafter", "-I"];

fn includes(arguments: &[String], directory: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut words = arguments.iter();
    while let Some(word) = words.next() {
        let Some(value) = INCLUDES.iter().find_map(|option| word.strip_prefix(option)) else { continue };
        let value = if value.is_empty() { words.next().map(String::as_str) } else { Some(value) };
        found.extend(value.map(|v| plain(&directory.join(v))));
    }
    found
}

/// The entries of a database with the folder of its file.
pub(super) struct Calls {
    path: PathBuf,
    entries: Vec<Entry>,
}

pub(super) fn calls(path: &Path) -> Result<Calls> {
    let text = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    let entries = serde_json::from_slice(&text).with_context(|| format!("{} is no compile database", path.display()))?;
    Ok(Calls { path: path.to_path_buf(), entries })
}

impl Calls {
    /// The files that the project compiles, without links in their paths.
    pub(super) fn files(&self) -> BTreeSet<PathBuf> {
        self.entries.iter().filter_map(|entry| self.directory(entry).join(&entry.file).canonicalize().ok()).collect()
    }

    fn directory(&self, entry: &Entry) -> PathBuf {
        plain(&self.path.parent().unwrap_or(Path::new("/")).join(&entry.directory))
    }

    /// The build folder of these calls: that of `builds` in which they run, else the folder of the file.
    /// People copy the file to the root of their project for their editor.
    pub(super) fn build(&self, builds: &[PathBuf]) -> Option<PathBuf> {
        let runs_in = |build: &&PathBuf| self.entries.iter().any(|entry| self.directory(entry).starts_with(build));
        builds.iter().find(runs_in).cloned().or_else(|| self.path.parent().map(Path::to_path_buf))
    }
}

/// What the calls for the project say. The files below `foreign` belong to libraries, whose sources the
/// build compiles too.
pub(super) fn of_project(calls: Calls, foreign: &[PathBuf]) -> Result<Database> {
    let path = calls.path.clone();
    let (mut counts, mut seen, mut folders) = (BTreeMap::<Invocation, usize>::new(), BTreeSet::new(), Vec::new());
    let directories: Vec<PathBuf> = calls.entries.iter().map(|entry| calls.directory(entry)).collect();
    for (entry, directory) in calls.entries.into_iter().zip(directories) {
        let file = plain(&directory.join(&entry.file));
        let Some(is_cpp) = sources::is_cpp(&files::name(&file)).filter(|_| !foreign.iter().any(|f| file.starts_with(f))) else { continue };
        let arguments = match (entry.arguments, entry.command) {
            (Some(arguments), _) => arguments,
            (None, Some(command)) => tool::words(&command),
            (None, None) => bail!("{} names no command for {}", path.display(), entry.file.display()),
        };
        folders.extend(includes(&arguments, &directory).into_iter().filter(|folder| seen.insert(folder.clone())));
        if let Some(call) = Invocation::of(&arguments, &directory, is_cpp) {
            *counts.entry(call).or_default() += 1;
        }
    }
    let compiler = counts.into_iter().max_by_key(|(call, count)| (call.is_cpp, *count)).map(|(call, _)| call);
    Ok(Database { compiler, includes: folders })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_text(text: &str, foreign: &[PathBuf]) -> Result<Database> {
        let folder = scratchcrew_testing::Folder::new("c-database");
        let path = folder.0.join(NAME);
        std::fs::write(&path, text).unwrap();
        of_project(calls(&path)?, foreign)
    }

    #[test]
    fn a_command_and_a_list_of_words_say_the_same() {
        let line = r#"[{"directory":"/w/build","file":"../src/a.cpp","command":"/usr/bin/c++ -DNAME=\\\"x y\\\" -I../include -I '/opt/a b/include' -isystem /opt/c/./include -std=c++17 -c ../src/a.cpp"}]"#;
        let list = r#"[{"directory":"/w/build","file":"../src/a.cpp","output":"a.o","arguments":["/usr/bin/c++","-DNAME=\"x y\"","-I../include","-I","/opt/a b/include","-isystem/opt/c/include","-c","../src/a.cpp"]}]"#;
        let found = read_text(line, &[]).unwrap();
        assert_eq!(found.includes, ["/w/include", "/opt/a b/include", "/opt/c/include"].map(PathBuf::from));
        assert_eq!(found.compiler.as_ref().map(|c| (c.program.as_str(), c.is_cpp)), Some(("/usr/bin/c++", true)));
        assert_eq!(read_text(list, &[]).unwrap(), found);
    }

    #[test]
    fn the_compiler_of_most_cpp_files_of_the_project_counts() {
        let entry = |file: &str, compiler: &str| format!(r#"{{"directory":"/w/b","file":"{file}","command":"{compiler} -c {file}"}}"#);
        let entries =
            [entry("/w/a.c", "gcc"), entry("/w/b.c", "gcc"), entry("/w/c.c", "gcc"), entry("/w/d.cpp", "clang++"), entry("/w/e.cpp", "clang++"), entry("/w/f.cpp", "g++")];
        let lib = ["1", "2", "3", "4"].map(|n| entry(&format!("/w/b/_deps/x-src/{n}.cc"), "g++"));
        let text = format!("[{}]", entries.iter().chain(&lib).cloned().collect::<Vec<_>>().join(","));
        let found = read_text(&text, &["/w/b/_deps/x-src".into()]).unwrap();
        assert_eq!(found.compiler.map(|c| c.program), Some("clang++".into()));
        let only_c = format!("[{}]", entries[..3].join(","));
        assert!(!read_text(&only_c, &[]).unwrap().compiler.unwrap().is_cpp);
    }

    #[test]
    fn an_empty_database_names_nothing_and_a_broken_one_is_an_error() {
        assert_eq!(read_text("[]", &[]).unwrap(), Database::default());
        assert_eq!(read_text(r#"[{"directory":"/w","file":"a.s","command":"as a.s"}]"#, &[]).unwrap(), Database::default());
        for broken in ["", "{}", r#"[{"directory":"/w","file":"a.c"}]"#] {
            assert!(read_text(broken, &[]).is_err(), "{broken}");
        }
    }
}
