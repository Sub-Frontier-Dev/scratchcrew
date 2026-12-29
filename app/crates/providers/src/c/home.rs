//! The headers that ISO C, POSIX and Linux give for a name. The C library and the compiler define such a name in a
//! header for other headers only, or again in each header that needs it, so the file of a definition does not say
//! which header a program includes.

use std::collections::BTreeMap;

/// Each header with its names. The C++ library has some of them in the namespace `std` too.
#[rustfmt::skip]
const HOMES: [(&str, &str); 28] = [
    ("stddef.h", "NULL max_align_t nullptr_t offsetof ptrdiff_t size_t wchar_t"),
    ("stdarg.h", "va_arg va_copy va_end va_list va_start"),
    (
        "stdint.h",
        "int8_t int16_t int32_t int64_t uint8_t uint16_t uint32_t uint64_t int_least8_t int_least16_t int_least32_t int_least64_t uint_least8_t \
         uint_least16_t uint_least32_t uint_least64_t int_fast8_t int_fast16_t int_fast32_t int_fast64_t uint_fast8_t uint_fast16_t uint_fast32_t \
         uint_fast64_t intmax_t intptr_t uintmax_t uintptr_t",
    ),
    ("stdio.h", "EOF FILE SEEK_CUR SEEK_END SEEK_SET"),
    (
        "time.h",
        "CLOCKS_PER_SEC CLOCK_MONOTONIC CLOCK_PROCESS_CPUTIME_ID CLOCK_REALTIME CLOCK_THREAD_CPUTIME_ID TIMER_ABSTIME clock_t clockid_t itimerspec \
         time_t timer_t timespec tm",
    ),
    ("math.h", "INFINITY NAN"),
    ("wchar.h", "WCHAR_MAX WCHAR_MIN WEOF mbstate_t wint_t"),
    ("locale.h", "locale_t"),
    ("threads.h", "ONCE_FLAG_INIT once_flag"),
    ("signal.h", "sig_atomic_t sigevent siginfo_t sigset_t sigval stack_t"),
    ("limits.h", "HOST_NAME_MAX IOV_MAX LOGIN_NAME_MAX NAME_MAX NGROUPS_MAX PATH_MAX PIPE_BUF PTHREAD_STACK_MIN SSIZE_MAX"),
    ("fcntl.h", "O_CLOEXEC"),
    ("getopt.h", "no_argument optional_argument required_argument"),
    (
        "pthread.h",
        "pthread_attr_t pthread_barrier_t pthread_barrierattr_t pthread_cond_t pthread_condattr_t pthread_key_t pthread_mutex_t pthread_mutexattr_t \
         pthread_once_t pthread_rwlock_t pthread_rwlockattr_t pthread_spinlock_t pthread_t",
    ),
    ("sys/file.h", "LOCK_EX LOCK_NB LOCK_SH LOCK_UN"),
    ("sys/ioctl.h", "FIONBIO FIONREAD TIOCGWINSZ TIOCSWINSZ"),
    ("sys/resource.h", "rusage"),
    (
        "sys/socket.h",
        "SOL_SOCKET SO_ACCEPTCONN SO_BROADCAST SO_ERROR SO_KEEPALIVE SO_LINGER SO_RCVBUF SO_RCVTIMEO SO_REUSEADDR SO_REUSEPORT SO_SNDBUF SO_SNDTIMEO \
         SO_TYPE sa_family_t socklen_t",
    ),
    (
        "sys/stat.h",
        "S_IFBLK S_IFCHR S_IFDIR S_IFIFO S_IFLNK S_IFMT S_IFREG S_IFSOCK S_IRGRP S_IROTH S_IRUSR S_IRWXG S_IRWXO S_IRWXU S_ISGID S_ISUID S_ISVTX \
         S_IWGRP S_IWOTH S_IWUSR S_IXGRP S_IXOTH S_IXUSR",
    ),
    ("sys/time.h", "timeval"),
    ("sys/types.h", "blkcnt_t blksize_t dev_t fsblkcnt_t fsfilcnt_t gid_t id_t ino_t key_t mode_t nlink_t off_t pid_t ssize_t suseconds_t uid_t useconds_t"),
    ("sys/uio.h", "iovec"),
    ("sys/wait.h", "WEXITSTATUS WIFCONTINUED WIFEXITED WIFSIGNALED WIFSTOPPED WSTOPSIG WTERMSIG idtype_t"),
    ("unistd.h", "F_LOCK F_OK F_TEST F_TLOCK F_ULOCK R_OK W_OK X_OK"),
    (
        "errno.h",
        "E2BIG EACCES EADDRINUSE EADDRNOTAVAIL EAFNOSUPPORT EAGAIN EALREADY EBADF EBADMSG EBUSY ECANCELED ECHILD ECONNABORTED ECONNREFUSED ECONNRESET \
         EDEADLK EDESTADDRREQ EDOM EDQUOT EEXIST EFAULT EFBIG EHOSTDOWN EHOSTUNREACH EIDRM EILSEQ EINPROGRESS EINTR EINVAL EIO EISCONN EISDIR ELOOP \
         EMFILE EMLINK EMSGSIZE ENAMETOOLONG ENETDOWN ENETRESET ENETUNREACH ENFILE ENOBUFS ENODATA ENODEV ENOENT ENOEXEC ENOLCK ENOLINK ENOMEM ENOMSG \
         ENOPROTOOPT ENOSPC ENOSR ENOSTR ENOSYS ENOTBLK ENOTCONN ENOTDIR ENOTEMPTY ENOTRECOVERABLE ENOTSOCK ENOTSUP ENOTTY ENXIO EOPNOTSUPP EOVERFLOW \
         EOWNERDEAD EPERM EPFNOSUPPORT EPIPE EPROTO EPROTONOSUPPORT EPROTOTYPE ERANGE EROFS ESHUTDOWN ESOCKTNOSUPPORT ESPIPE ESRCH ESTALE ETIME \
         ETIMEDOUT ETXTBSY EUSERS EWOULDBLOCK EXDEV",
    ),
    ("cstddef", "std.nullptr_t std.ptrdiff_t std.size_t"),
    // Several headers share the file that defines such a name, and the file does not say which one is for programs.
    ("exception", "std.exception"),
    ("ranges", "std.ranges.elements_of"),
];

/// The names that each line brings.
pub(super) fn imports() -> BTreeMap<String, Vec<String>> {
    HOMES.iter().map(|(header, names)| (super::standard::include_line(header), names.split_whitespace().map(str::to_string).collect())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_name_has_one_header() {
        let found = imports();
        let names: Vec<&String> = found.values().flatten().collect();
        let once: std::collections::BTreeSet<&String> = names.iter().copied().collect();
        assert_eq!((names.len(), found.len()), (once.len(), HOMES.len()));
        for (name, line) in [
            ("size_t", "#include <stddef.h>"),
            ("tm", "#include <time.h>"),
            ("ENOENT", "#include <errno.h>"),
            ("std.size_t", "#include <cstddef>"),
            ("std.exception", "#include <exception>"),
        ] {
            assert!(found[line].iter().any(|other| other == name), "{name}");
        }
    }
}
