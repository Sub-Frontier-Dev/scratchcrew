//! The standard library: the headers of the compiler, of its C++ library and of the C library. The C
//! library shares its folder with all other libraries of the system, so its headers are those that a
//! standard names, and what they include.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};

use super::compiler::{Invocation, Search};
use super::sources::{self, Include};
use crate::exact::Exact;
use crate::{files, strings};
use scratchcrew_index::index::provider::Library;

/// The headers of ISO C, POSIX, Linux and glibc that a program includes itself.
#[rustfmt::skip]
const NAMES: [&str; 157] = [
    "assert.h", "complex.h", "ctype.h", "errno.h", "fenv.h", "float.h", "inttypes.h", "iso646.h", "limits.h", "locale.h", "math.h", "setjmp.h", "signal.h", "stdalign.h",
    "stdarg.h", "stdatomic.h", "stdbit.h", "stdbool.h", "stdckdint.h", "stddef.h", "stdint.h", "stdio.h", "stdlib.h", "stdnoreturn.h", "string.h", "tgmath.h", "threads.h",
    "time.h", "uchar.h", "wchar.h", "wctype.h",
    "aio.h", "arpa/inet.h", "cpio.h", "dirent.h", "dlfcn.h", "fcntl.h", "fmtmsg.h", "fnmatch.h", "ftw.h", "glob.h", "grp.h", "iconv.h", "langinfo.h", "libgen.h", "monetary.h",
    "mqueue.h", "net/if.h", "netdb.h", "netinet/in.h", "netinet/tcp.h", "nl_types.h", "poll.h", "pthread.h", "pwd.h", "regex.h", "sched.h", "search.h", "semaphore.h", "spawn.h",
    "strings.h", "sys/ipc.h", "sys/mman.h", "sys/msg.h", "sys/resource.h", "sys/select.h", "sys/sem.h", "sys/shm.h", "sys/socket.h", "sys/stat.h", "sys/statvfs.h", "sys/time.h",
    "sys/times.h", "sys/types.h", "sys/uio.h", "sys/un.h", "sys/utsname.h", "sys/wait.h", "syslog.h", "tar.h", "termios.h", "unistd.h", "utime.h", "utmpx.h", "wordexp.h",
    "alloca.h", "argp.h", "byteswap.h", "endian.h", "err.h", "error.h", "execinfo.h", "features.h", "fts.h", "getopt.h", "ifaddrs.h", "link.h", "malloc.h", "mntent.h", "net/ethernet.h",
    "netinet/ip.h", "netinet/udp.h", "pty.h", "sys/epoll.h", "sys/eventfd.h", "sys/file.h", "sys/inotify.h", "sys/ioctl.h", "sys/mount.h", "sys/param.h", "sys/prctl.h", "sys/ptrace.h",
    "sys/random.h", "sys/sendfile.h", "sys/signalfd.h", "sys/syscall.h", "sys/sysinfo.h", "sys/timerfd.h",
    "aliases.h", "a.out.h", "argz.h", "ar.h", "elf.h", "envz.h", "features-time64.h", "fpu_control.h", "fstab.h", "gconv.h", "gnu-versions.h", "gshadow.h", "ieee754.h",
    "lastlog.h", "libintl.h", "mcheck.h", "memory.h", "nss.h", "obstack.h", "paths.h", "printf.h", "proc_service.h", "re_comp.h", "regexp.h", "resolv.h", "sgtty.h",
    "shadow.h", "stab.h", "stdc-predef.h", "stdio_ext.h", "syscall.h", "sysexits.h", "thread_db.h", "ttyent.h", "ucontext.h", "ulimit.h", "utmp.h", "values.h", "wait.h",
];

/// Headers of the compiler that a program includes itself. GCC has those of its target, and Clang has the
/// intrinsic functions of all processors.
const OF_COMPILER: [&str; 5] = ["cpuid.h", "omp.h", "quadmath.h", "unwind.h", "x86intrin.h"];
const OF_ARM: [&str; 3] = ["arm_acle.h", "arm_neon.h", "arm_sve.h"];

/// Headers with a number for each system call. A search for `epoll_wait` finds these names first and not
/// the function.
const NUMBERS: [&str; 2] = ["asm/unistd", "bits/syscall.h"];

/// Copies of the headers for another word size.
const SKIP: [&str; 2] = ["32", "x32"];
const DEPTH: usize = 8;

/// Raise it when `write` gives more or other files, so that the index takes them anew.
const FORMAT: u32 = 3;

/// What names the headers for the call `fetch`.
#[derive(Serialize, Deserialize)]
struct Key {
    format: u32,
    /// The folders of the C++ library, which the provider takes whole.
    cpp: Vec<PathBuf>,
    c: Vec<PathBuf>,
    target: String,
    /// The state of the compiler and of the C library, so that an upgrade of either gives a new key.
    state: String,
}

/// The headers of the C++ library by their names in the standard.
const CPP_NAMES: [&str; 118] = [
    "algorithm",
    "any",
    "array",
    "atomic",
    "barrier",
    "bit",
    "bitset",
    "cassert",
    "cctype",
    "cerrno",
    "cfenv",
    "cfloat",
    "charconv",
    "chrono",
    "cinttypes",
    "climits",
    "clocale",
    "cmath",
    "codecvt",
    "compare",
    "complex",
    "concepts",
    "condition_variable",
    "contracts",
    "coroutine",
    "csetjmp",
    "csignal",
    "cstdarg",
    "cstddef",
    "cstdint",
    "cstdio",
    "cstdlib",
    "cstring",
    "ctgmath",
    "ctime",
    "cuchar",
    "cwchar",
    "cwctype",
    "debugging",
    "deque",
    "exception",
    "execution",
    "expected",
    "filesystem",
    "flat_map",
    "flat_set",
    "format",
    "forward_list",
    "fstream",
    "functional",
    "future",
    "generator",
    "hazard_pointer",
    "hive",
    "initializer_list",
    "inplace_vector",
    "iomanip",
    "ios",
    "iosfwd",
    "iostream",
    "istream",
    "iterator",
    "latch",
    "limits",
    "linalg",
    "list",
    "locale",
    "map",
    "mdspan",
    "memory",
    "memory_resource",
    "meta",
    "mutex",
    "new",
    "numbers",
    "numeric",
    "optional",
    "ostream",
    "print",
    "queue",
    "random",
    "ranges",
    "ratio",
    "rcu",
    "regex",
    "scoped_allocator",
    "semaphore",
    "set",
    "shared_mutex",
    "simd",
    "source_location",
    "span",
    "spanstream",
    "sstream",
    "stack",
    "stacktrace",
    "stdexcept",
    "stdfloat",
    "stop_token",
    "streambuf",
    "string",
    "string_view",
    "strstream",
    "syncstream",
    "system_error",
    "text_encoding",
    "thread",
    "tuple",
    "type_traits",
    "typeindex",
    "typeinfo",
    "unordered_map",
    "unordered_set",
    "utility",
    "valarray",
    "variant",
    "vector",
    "version",
];

/// True if the C library or the C++ library has a header with this path.
pub(super) fn is_name(path: &str) -> bool {
    NAMES.contains(&path) || CPP_NAMES.contains(&path)
}

/// The include path of a file below `folder`, if it has no part that leaves the folder.
pub(super) fn resolve(folder: &Path, include: &str) -> Option<PathBuf> {
    let inside = Path::new(include).components().all(|c| matches!(c, Component::Normal(_)));
    Some(folder.join(include)).filter(|path| inside && path.is_file())
}

/// True if the real place of a header lies in one of the folders. All workers read the copies, and a link
/// in a folder that a worker can write could lead to any file.
fn is_inside(file: &Path, folders: &[PathBuf]) -> bool {
    file.canonicalize().is_ok_and(|real| folders.iter().any(|folder| real.starts_with(folder)))
}

fn entry(version: &str, is_cpp: bool) -> Library {
    let names = if is_cpp { strings(&["c++", "cpp", "libstdc++", "libc++", "libc"]) } else { strings(&["libc"]) };
    Library { ecosystem: super::ECOSYSTEM.into(), name: "std".into(), version: version.into(), standard: true, direct: true, names, ..Default::default() }
}

/// The entry for a compiler that does not say where its headers are.
pub(super) fn missing(is_cpp: bool, why: &str) -> Library {
    Library { missing: Some(why.into()), ..entry("unknown", is_cpp) }
}

/// The version of the entry. `key` names the headers, and two sets of headers must not have one version.
fn version(search: &Search, is_cpp: bool, key: &str, tree: &Path) -> Result<Exact> {
    let mut version = search.compiler.clone();
    if !is_cpp || search.cpp().next().is_none() {
        version.push_str("-c");
    }
    if search.cpp().any(|folder| folder.ends_with("c++/v1")) {
        version.push_str("-libc++");
    }
    if search.target.split('-').next() != Some(std::env::consts::ARCH) {
        version.push_str(&format!("-{}", search.target));
    }
    let of_tree = search.cpp().chain(search.c()).any(|folder| folder.starts_with(tree));
    Ok(Exact::of_files(&version, &files::digest(&[key], &[])?, of_tree))
}

/// The state of the C library: its first header changes with each version, and with each new build of it.
fn state_of_libc(folders: &[PathBuf]) -> String {
    let about = folders.iter().find_map(|folder| folder.join("features.h").metadata().ok());
    about.map(|m| format!("{} {:?}", m.len(), m.modified().ok())).unwrap_or_default()
}

pub(super) fn library(call: &Invocation, search: &Search, tree: &Path) -> Result<Library> {
    let c: Vec<PathBuf> = search.c().cloned().collect();
    let key = Key { format: FORMAT, state: format!("{} {}", search.line, state_of_libc(&c)), cpp: search.cpp().cloned().collect(), c, target: search.target.clone() };
    let fetch = serde_json::to_string(&key).context("a folder of the compiler is not UTF-8")?;
    let Exact { version, of_tree, .. } = version(search, call.is_cpp, &fetch, tree)?;
    // The call `fetch` reports a folder that cannot be read.
    let headers = key.headers().unwrap_or_default();
    let languages = sources::cpp(headers.iter().map(|header| header.place.clone()).filter(|path| sources::has_no_ending(path)).collect());
    let imports = imports(&headers);
    Ok(Library {
        of_tree,
        fetch: Some(fetch),
        signatures: true,
        include: strings(&sources::HEADERS),
        languages,
        imports,
        imports_of_names: super::home::imports(),
        ..entry(&version, call.is_cpp)
    })
}

/// Write the headers below `target` for the call `fetch`.
pub(super) fn write(key: &str, target: &Path) -> Result<()> {
    let key: Key = serde_json::from_str(key).context("cannot read the key of the headers")?;
    key.headers()?.iter().try_for_each(|header| copy(&header.file, &target.join(&header.place)))
}

/// A header of the standard library.
struct Header {
    /// Its path in the index.
    place: PathBuf,
    /// The path that a program or another header includes.
    include: PathBuf,
    file: PathBuf,
}

impl Key {
    fn headers(&self) -> Result<Vec<Header>> {
        let mut found = of_cpp_library(&self.cpp)?;
        found.extend(of_c_library(&self.c, self.target.starts_with("arm") || self.target.starts_with("aarch64")));
        Ok(placed(found))
    }
}

pub(super) fn include_line(header: &str) -> String {
    format!("#include <{header}>")
}

/// The line that includes each header, as far as it is known. Many headers are only for other headers, and an
/// include of one of them is an error.
fn imports(headers: &[Header]) -> BTreeMap<String, Vec<PathBuf>> {
    let mut found: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    let named: Vec<Option<String>> = headers.iter().map(|header| header.for_programs()).collect();
    let is_public = |path: &str| is_name(path) || OF_COMPILER.contains(&path) || OF_ARM.contains(&path) || named.iter().flatten().any(|other| other == path);
    for (header, other) in headers.iter().zip(&named) {
        let own = header.include.to_str().filter(|path| is_public(path));
        if let Some(path) = own.or(other.as_deref()) {
            found.entry(include_line(path)).or_default().push(header.place.clone());
        }
    }
    found
}

impl Header {
    /// The header that a program includes in place of this one. The C library and the compilers say it in an error
    /// for programs that include the wrong one, the C++ library of GCC in a comment, and the one of LLVM in the name of
    /// the folder.
    fn for_programs(&self) -> Option<String> {
        static IN_ERROR: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?mi)^\s*#\s*error\b.*\bdirectly\b(?:.*\\\r?\n)?.*?(?:use|include)\s+<([^<>]+)>").expect("the pattern is valid"));
        static IN_COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"@headername\{([^},]+)").expect("the pattern is valid"));
        let of_folder = || Some(self.include.iter().next()?.to_str()?.strip_prefix("__")?.to_string()).filter(|name| CPP_NAMES.contains(&name.as_str()));
        let text = files::text(&self.file).ok()?;
        let said = [&IN_ERROR, &IN_COMMENT].iter().find_map(|form| Some(form.captures(&text)?.get(1)?.as_str().trim().to_string()));
        said.or_else(of_folder).filter(|path| self.include != Path::new(path))
    }
}

/// The headers in the order of the search path, each with its path in the index. The first one with a name has the
/// path that a program includes. It can be a wrapper that gets the declarations from the next one with
/// `#include_next`, so each other one is there too, with the end of its folder in front: `usr/include/stdlib.h`.
fn placed(found: Vec<(PathBuf, PathBuf)>) -> Vec<Header> {
    let mut placed: BTreeMap<PathBuf, Header> = BTreeMap::new();
    let mut others = Vec::new();
    for (path, file) in found {
        match placed.get(&path) {
            None => drop(placed.insert(path.clone(), Header { place: path.clone(), include: path, file })),
            Some(first) if is_same(&first.file, &file) => {}
            Some(_) => others.push((path, file)),
        }
    }
    for (path, file) in others {
        // The graph program leaves out a folder whose name starts with a dot.
        let folder = file.ancestors().nth(path.components().count()).unwrap_or(&file);
        let parts: Vec<String> =
            folder.components().filter(|part| matches!(part, Component::Normal(_))).map(|part| part.as_os_str().to_string_lossy().trim_start_matches('.').to_string()).collect();
        let longer = (0..=parts.len().saturating_sub(2)).rev().filter_map(|start| parts.get(start..)).map(|end| end.iter().collect::<PathBuf>().join(&path));
        let free = longer.take_while(|place| placed.get(place).is_none_or(|other| !is_same(&other.file, &file))).find(|place| !placed.contains_key(place));
        if let Some(place) = free {
            placed.insert(place.clone(), Header { place, include: path, file });
        }
    }
    placed.into_values().collect()
}

fn is_same(one: &Path, other: &Path) -> bool {
    matches!((std::fs::read(one), std::fs::read(other)), (Ok(one), Ok(other)) if one == other)
}

fn copy(from: &Path, to: &Path) -> Result<()> {
    if let Some(folder) = to.parent() {
        std::fs::create_dir_all(folder).with_context(|| format!("cannot make {}", folder.display()))?;
    }
    std::fs::copy(from, to).with_context(|| format!("cannot copy {} to {}", from.display(), to.display())).map(drop)
}

/// The headers of the C++ library with the path that includes each, for its folders `folders`.
fn of_cpp_library(folders: &[PathBuf]) -> Result<Vec<(PathBuf, PathBuf)>> {
    let mut found = Vec::new();
    for folder in folders.iter().filter(|folder| !folders.iter().any(|other| other != *folder && folder.starts_with(other))) {
        let files = files::find(folder, &SKIP, DEPTH, &|name| !name.contains('.') || sources::is_header(name))?;
        found.extend(files.into_iter().map(|file| (file.strip_prefix(folder).unwrap_or(&file).to_path_buf(), file)));
    }
    Ok(found)
}

/// The headers of the C library and of the compiler with the path that includes each: those that a
/// program includes, and all that they include. Each is there once for each folder that has it, in their order.
fn of_c_library(folders: &[PathBuf], is_arm: bool) -> Vec<(PathBuf, PathBuf)> {
    let mut found = Vec::new();
    let first = NAMES.iter().chain(&OF_COMPILER).chain(OF_ARM.iter().filter(|_| is_arm));
    let mut open: Vec<Include> = first.map(|name| Include { path: name.to_string(), ..Default::default() }).collect();
    let mut seen: BTreeSet<String> = open.iter().map(|include| include.path.clone()).collect();
    while let Some(include) = open.pop() {
        let files: Vec<PathBuf> = folders.iter().filter_map(|folder| resolve(folder, &include.path)).filter(|file| is_inside(file, folders)).collect();
        for mut next in files.iter().flat_map(|file| sources::included_by(file)) {
            // A quoted path counts from the folder of its file first.
            let beside = Path::new(&include.path).with_file_name(&next.path);
            if next.quoted
                && folders.iter().any(|folder| folder.join(&beside).is_file())
                && let Some(beside) = beside.to_str()
            {
                next.path = beside.into();
            }
            if !NUMBERS.iter().any(|start| next.path.starts_with(start)) && seen.insert(next.path.clone()) {
                open.push(next);
            }
        }
        found.extend(files.into_iter().map(|file| (PathBuf::from(&include.path), file)));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search(target: &str, folders: &[&str]) -> Search {
        Search { compiler: "gcc-14.2.0".into(), line: "gcc version 14.2.0".into(), target: target.into(), folders: folders.iter().map(PathBuf::from).collect() }
    }

    #[test]
    fn two_sets_of_headers_never_have_one_version() {
        let native = format!("{}-linux-gnu", std::env::consts::ARCH);
        let known = |s: &Search, is_cpp| {
            let call = Invocation::of(&["g++".to_string()], Path::new("/"), is_cpp).unwrap();
            library(&call, s, Path::new("/w")).unwrap().version
        };
        let plain = search(&native, &["/usr/include/c++/14", "/usr/include"]);
        let versions = [
            (known(&plain, true), "gcc-14.2.0#"),
            (known(&search(&native, &["/usr/include"]), false), "gcc-14.2.0-c#"),
            (known(&search(&native, &["/usr/lib/llvm/include/c++/v1", "/usr/include"]), true), "gcc-14.2.0-libc++#"),
            (known(&search("mips-linux-gnu", &["/usr/include/c++/14", "/usr/include"]), true), "gcc-14.2.0-mips-linux-gnu#"),
            // The option -m32, a second compiler of one version, another C library and another root.
            (known(&search(&native, &["/usr/include/c++/14", "/usr/include/c++/14/32", "/usr/include"]), true), "gcc-14.2.0#"),
            (known(&search(&native, &["/opt/gcc/include/c++/14", "/usr/include"]), true), "gcc-14.2.0#"),
            (known(&search(&native, &["/usr/lib/musl/include"]), true), "gcc-14.2.0-c#"),
            (known(&search(&native, &["/opt/root/usr/include"]), true), "gcc-14.2.0-c#"),
            // An upgrade that keeps the version.
            (known(&Search { line: "gcc version 14.2.0 (r2)".into(), ..plain.clone() }, true), "gcc-14.2.0#"),
        ];
        for (at, (version, start)) in versions.iter().enumerate() {
            assert_eq!(version.len(), start.len() + 12, "{version}");
            assert!(version.starts_with(start) && !versions[..at].iter().any(|(other, _)| other == version), "{version}");
        }
        assert_eq!(known(&plain, true), versions[0].0);
        let call = Invocation::of(&["g++".to_string()], Path::new("/"), true).unwrap();
        let of_tree = |tree: &str| library(&call, &search(&native, &["/w/one/root/usr/include"]), Path::new(tree)).unwrap().of_tree;
        assert!(of_tree("/w/one") && !of_tree("/w/two"));
    }

    #[test]
    fn the_headers_get_the_path_that_a_program_includes() {
        let root = scratchcrew_testing::Folder::new("c-standard");
        root.file("inc/c++/14/optional", "#include <bits/base.h>\n");
        root.file("inc/c++/14/bits/base.h", "struct base;\n");
        root.file("inc/c++/14/x86/32/bits/word.h", "");
        root.file("inc/stdio.h", "#include <bits/kind.h>\n#include <optional>\n#include <asm/unistd_64.h>\n");
        root.file("inc/asm/unistd_64.h", "");
        root.file("inc/multi/bits/kind.h", "#include \"near.h\"\n#include \"../../../out.h\"\n");
        root.file("inc/multi/bits/near.h", "");
        root.file("inc/zlib.h", "int deflate();\n");
        root.file("out.h", "");
        root.file("lib/x86intrin.h", "#include <x86/vector.h>\n");
        root.file("lib/x86/vector.h", "");
        root.file("lib/arm_neon.h", "");
        let folders = |paths: &[&str]| paths.iter().map(|p| root.0.join(p)).collect::<Vec<_>>();
        let key = Key {
            format: FORMAT,
            cpp: folders(&["inc/c++/14", "inc/c++/14/x86"]),
            c: folders(&["lib", "inc", "inc/multi"]),
            target: "x86_64-linux-gnu".into(),
            state: String::new(),
        };
        let target = root.0.join("target");
        write(&serde_json::to_string(&key).unwrap(), &target).unwrap();
        let found: Vec<_> = files::find(&target, &[], 9, &|_| true).unwrap().iter().map(|f| f.strip_prefix(&target).unwrap().display().to_string()).collect();
        assert_eq!(found, ["bits/base.h", "bits/kind.h", "bits/near.h", "optional", "stdio.h", "x86/vector.h", "x86intrin.h"]);
        assert!(write("no json", &target).is_err());
    }

    /// The lines are those of glibc, GCC and LLVM.
    #[test]
    fn a_header_has_the_line_that_a_program_writes_for_it_or_none() {
        let root = scratchcrew_testing::Folder::new("c-imports");
        let of_c = "#include <bits/one.h>\n#include <bits/two.h>\n#include <bits/three.h>\n#include <bits/four.h>\n#include <bits/five.h>\n#include <types/plain.h>\n#include <immintrin.h>\n#include <avxintrin.h>\n";
        for (path, text) in [
            ("cpp/math.h", "#include_next <math.h>\n"),
            ("cpp/vector", "#include <bits/stl_vector.h>\n"),
            ("cpp/bits/stl_vector.h", "/** @file bits/stl_vector.h\n *  Do not attempt to use it directly. @headername{vector}\n */\n"),
            ("cpp/bits/hash.h", "/* Do not attempt to use it directly. @headername{unordered_map,unordered_set} */\n"),
            ("cpp/__algorithm/sort.h", ""),
            ("cpp/__config", ""),
            ("cpp/debug/vector", "// a debug extension\n"),
            ("usr/include/math.h", of_c),
            ("usr/include/bits/one.h", "#ifndef _MATH_H\n# error \"Never use <bits/one.h> directly; include <math.h> instead.\"\n#endif\n"),
            ("usr/include/bits/two.h", "# error \"Never include this file directly.  Use <sys/two.h> instead\"\n"),
            ("usr/include/bits/three.h", "#error Never include <bits/three.h> directly, include <math.h> instead.\n"),
            ("usr/include/bits/four.h", "# error \"Never include <bits/four.h> directly;\\\n include <math.h> or <tgmath.h> instead.\"\n"),
            ("usr/include/bits/five.h", "#error \"This needs a newer compiler\"\n#include <math.h>\n"),
            ("usr/include/types/plain.h", "typedef int plain;\n"),
            ("usr/include/immintrin.h", ""),
            ("usr/include/avxintrin.h", "# error \"Never use <avxintrin.h> directly; include <immintrin.h> instead.\"\n"),
        ] {
            root.file(path, text);
        }
        let key = Key { format: FORMAT, cpp: vec![root.0.join("cpp")], c: vec![root.0.join("usr/include")], target: String::new(), state: String::new() };
        let found = imports(&key.headers().unwrap());
        let shown: Vec<(&str, Vec<&str>)> = found.iter().map(|(line, files)| (line.as_str(), files.iter().map(|file| file.to_str().unwrap()).collect())).collect();
        assert_eq!(
            shown,
            [
                ("#include <algorithm>", vec!["__algorithm/sort.h"]),
                ("#include <immintrin.h>", vec!["avxintrin.h", "immintrin.h"]),
                ("#include <math.h>", vec!["bits/four.h", "bits/one.h", "bits/three.h", "math.h", "usr/include/math.h"]),
                ("#include <sys/two.h>", vec!["bits/two.h"]),
                ("#include <unordered_map>", vec!["bits/hash.h"]),
                ("#include <vector>", vec!["bits/stl_vector.h", "vector"]),
            ]
        );
    }

    #[test]
    fn a_header_behind_another_one_with_its_name_is_there_too() {
        let root = scratchcrew_testing::Folder::new("c-next");
        for (path, text) in [
            // A wrapper of the C++ library, one of the compiler, and two folders of the C++ library.
            ("usr/include/c++/14/stdlib.h", "#include_next <stdlib.h>\nusing std::exit;\n"),
            ("usr/include/stdlib.h", "#include <bits/kind.h>\nvoid exit(int);\n"),
            ("usr/lib/gcc/14/include/limits.h", "#include_next <limits.h>\n"),
            ("usr/lib/gcc/14/include-fixed/limits.h", "#define FIXED 1\n"),
            ("usr/include/limits.h", "#define INT_MAX 1\n"),
            ("usr/include/c++/14/vector", "class vector;\n"),
            ("opt/.sdk/c++/vector", "class vector { int v1; };\n"),
            // Two folders with one end, and a copy of the same header.
            ("usr/include/math.h", "double sin(double);\n"),
            ("opt/root/usr/include/math.h", "float sin(float);\n"),
            ("opt/more/usr/include/math.h", "long sin(long);\n"),
            ("usr/local/include/math.h", "double sin(double);\n"),
            ("usr/include/bits/kind.h", ""),
        ] {
            root.file(path, text);
        }
        let folders = |paths: &[&str]| paths.iter().map(|p| root.0.join(p)).collect::<Vec<_>>();
        let c = ["usr/lib/gcc/14/include", "usr/lib/gcc/14/include-fixed", "usr/include", "usr/local/include", "opt/root/usr/include", "opt/more/usr/include"];
        let key = Key { format: FORMAT, cpp: folders(&["usr/include/c++/14", "opt/.sdk/c++"]), c: folders(&c), target: String::new(), state: String::new() };
        let target = root.0.join("target");
        write(&serde_json::to_string(&key).unwrap(), &target).unwrap();
        let text = |path: &str| std::fs::read_to_string(target.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert!(text("stdlib.h").contains("using std::exit") && text("usr/include/stdlib.h").contains("void exit(int)"));
        assert!(text("limits.h").contains("include_next") && text("14/include-fixed/limits.h").contains("FIXED") && text("usr/include/limits.h").contains("INT_MAX"));
        assert_eq!((text("vector").as_str(), text("sdk/c++/vector").as_str()), ("class vector;\n", "class vector { int v1; };\n"));
        assert_eq!(
            (text("math.h").as_str(), text("usr/include/math.h").as_str(), text("more/usr/include/math.h").as_str()),
            ("double sin(double);\n", "float sin(float);\n", "long sin(long);\n")
        );
        let found = files::find(&target, &[], 9, &|_| true).unwrap();
        assert_eq!(found.len(), 11, "a copy of the same header is there once: {found:?}");
        let call = Invocation::of(&["g++".to_string()], Path::new("/"), true).unwrap();
        let of_cpp = Search { folders: key.cpp.clone(), ..search("x86_64-linux-gnu", &[]) };
        assert_eq!(library(&call, &of_cpp, Path::new("/w")).unwrap().languages["cpp"].len(), 2, "both are C++");
    }

    #[test]
    fn a_header_that_is_a_link_out_of_the_folders_stays_out() {
        let root = scratchcrew_testing::Folder::new("c-links");
        root.file("inc/errno.h", "");
        root.file("inc/real/math.h", "");
        root.file("inc/c++/v1/vector", "");
        let secret = root.file("hidden/key", "secret");
        for (link, target) in
            [("inc/stdio.h", secret.clone()), ("inc/c++/v1/id", secret.clone()), ("inc/sys", secret.parent().unwrap().into()), ("inc/math.h", root.0.join("inc/real/math.h"))]
        {
            std::os::unix::fs::symlink(target, root.0.join(link)).unwrap();
        }
        root.file("hidden/types.h", "secret");
        let inc = root.0.join("inc").canonicalize().unwrap();
        let key = Key { format: FORMAT, cpp: vec![inc.join("c++/v1")], c: vec![inc], target: String::new(), state: String::new() };
        let target = root.0.join("target");
        write(&serde_json::to_string(&key).unwrap(), &target).unwrap();
        let found: Vec<_> = files::find(&target, &[], 9, &|_| true).unwrap().iter().map(|f| f.strip_prefix(&target).unwrap().display().to_string()).collect();
        assert_eq!(found, ["errno.h", "math.h", "vector"]);
    }
}
