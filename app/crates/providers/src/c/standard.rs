//! The standard library: the headers of the compiler, of its C++ library and of the C library. The C
//! library shares its folder with all other libraries of the system, so its headers are those that a
//! standard names, and what they include.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result};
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
const FORMAT: u32 = 2;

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
    let headers = of_cpp_library(&key.cpp).unwrap_or_default().into_iter().map(|(path, _)| path).filter(|path| sources::has_no_ending(path)).collect();
    Ok(Library { of_tree, fetch: Some(fetch), include: strings(&sources::HEADERS), languages: sources::cpp(headers), ..entry(&version, call.is_cpp) })
}

/// Write the headers below `target`, each at the path that a program includes, for the call `fetch`.
pub(super) fn write(key: &str, target: &Path) -> Result<()> {
    let key: Key = serde_json::from_str(key).context("cannot read the key of the headers")?;
    for (path, file) in of_cpp_library(&key.cpp)? {
        copy(&file, &path, target)?;
    }
    for (path, file) in of_c_library(&key.c, key.target.starts_with("arm") || key.target.starts_with("aarch64")) {
        copy(&file, &path, target)?;
    }
    Ok(())
}

/// The first folder of the search path wins, as it does for the compiler.
fn copy(from: &Path, path: &Path, target: &Path) -> Result<()> {
    let to = target.join(path);
    if to.exists() {
        return Ok(());
    }
    if let Some(folder) = to.parent() {
        std::fs::create_dir_all(folder).with_context(|| format!("cannot make {}", folder.display()))?;
    }
    std::fs::copy(from, &to).with_context(|| format!("cannot copy {} to {}", from.display(), to.display())).map(drop)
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
/// program includes, and all that they include.
fn of_c_library(folders: &[PathBuf], is_arm: bool) -> BTreeSet<(PathBuf, PathBuf)> {
    let mut found = BTreeSet::new();
    let first = NAMES.iter().chain(&OF_COMPILER).chain(OF_ARM.iter().filter(|_| is_arm));
    let mut open: Vec<Include> = first.map(|name| Include { path: name.to_string(), quoted: false }).collect();
    let mut seen: BTreeSet<String> = open.iter().map(|include| include.path.clone()).collect();
    while let Some(include) = open.pop() {
        let Some(file) = folders.iter().find_map(|folder| resolve(folder, &include.path)).filter(|file| is_inside(file, folders)) else { continue };
        for mut next in sources::included_by(&file) {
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
        found.insert((include.path.into(), file));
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
