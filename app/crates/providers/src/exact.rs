//! The version of a library as the index names it. The index keeps one copy of each version for all
//! repositories and work trees, so a version must name one content. This module owns the rule that
//! gives a package such a version, and says when only the work tree tells two contents apart. Each
//! provider whose packages can come from another place than the public registry uses it.

use std::path::Path;

use scratchcrew_index::index::provider::without_mark;
use serde::{Deserialize, Serialize};

/// The digits of a SHA-1, which Git uses. A commit or a checksum in hexadecimal digits has at least as many.
const DIGITS: usize = 40;
/// The digits of a commit or a checksum in a version or in the name of a folder.
const MARK: usize = 12;

/// A version that names one content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Exact {
    pub(crate) version: String,
    /// Only the work tree tells this content from another one. The value of `Library::of_tree`.
    pub(crate) of_tree: bool,
}

impl Exact {
    /// The version of a release of the public registry, which is the same package everywhere.
    pub(crate) fn release(version: &str) -> Exact {
        Exact { version: version.into(), of_tree: false }
    }

    /// The version of any other package, such as a fork, a branch that moves on or a build of one work
    /// tree. It gets a mark of its `content`, which is a commit or a checksum in the build files. Without
    /// one, no work tree can know what another one got from the same address: a server can serve a new
    /// archive under it, and a folder is another one in each work tree. So the mark is one of the address
    /// and the work tree. The caller gives no word in place of a commit, such as the name of a branch:
    /// see [`is_digest`].
    pub(crate) fn marked(version: &str, content: Option<&str>, address: &str, tree: &Path) -> Exact {
        let (mark, of_tree) = match content {
            Some(content) => (mark(content), false),
            None => (mark(&hash(&format!("{} {address}", tree.display()))), true),
        };
        Exact { version: format!("{version}#{mark}"), of_tree }
    }

    /// The version of files that a build left on this computer, with the `digest` of all of them. The
    /// caller says whether another work tree with the same build files can have other files.
    pub(crate) fn of_files(version: &str, digest: &str, of_tree: bool) -> Exact {
        Exact { version: format!("{version}#{}", mark(digest)), of_tree }
    }
}

/// The version that the documentation of a library has: a release without its mark. The version of a branch
/// keeps the mark, because its documentation changes with the commit.
pub(crate) fn documented(version: &str) -> &str {
    let release = without_mark(version);
    if release.trim_start_matches('v').starts_with(|c: char| c.is_ascii_digit()) { release } else { version }
}

/// True for a commit or a checksum in hexadecimal digits.
pub(crate) fn is_digest(text: &str) -> bool {
    text.len() >= DIGITS && text.chars().all(|c| c.is_ascii_hexdigit())
}

/// The start of a commit or a checksum. One in another form than hexadecimal digits, such as the
/// `sha512-` of npm, gives the start of its hash, so that its first letters never stand for it alone.
pub(crate) fn mark(content: &str) -> String {
    if is_digest(content) { content.chars().take(MARK).collect() } else { hash(content).chars().take(MARK).collect() }
}

/// The SHA-1 of a text, in hexadecimal digits.
pub(crate) fn hash(text: &str) -> String {
    super::registry::hex(ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, text.as_bytes()).as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_names_its_content_or_its_work_tree() {
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let of = |content: Option<&str>, address: &str, tree: &str| Exact::marked("1.0.0", content, address, Path::new(tree));
        for (content, address, of_tree) in [
            (Some(sha), "../b", false),
            (Some("sha512-Zm9vYmFyYmF6"), "dist/b.tgz", false),
            (None, "https://packages.example/latest.zip", true),
            (None, "../b", true),
            (None, "http://localhost:8000/b.zip", true),
            (None, "", true),
        ] {
            let (one, two) = (of(content, address, "/w/one"), of(content, address, "/w/two"));
            assert_eq!((one.of_tree, one != two), (of_tree, of_tree), "{content:?} {address}");
            assert!(one.version.strip_prefix("1.0.0#").is_some_and(|mark| mark.len() == MARK), "{}", one.version);
        }
        assert_eq!(Exact::of_files("1.0.0", sha, true), Exact { version: "1.0.0#0123456789ab".into(), of_tree: true });
        assert_eq!(["1.0.0#0123456789ab", "v2.1#0123456789ab", "main#0123456789ab", "1.0.0"].map(documented), ["1.0.0", "v2.1", "main#0123456789ab", "1.0.0"]);
        assert_eq!(of(Some(sha), "../b", "/w/one").version, "1.0.0#0123456789ab", "a commit stays readable");
        // Two checksums that start in the same way, two addresses and two folders are two contents.
        assert_ne!(of(Some("sha512-Zm9vYmFyYmF6"), "", "/w"), of(Some("sha512-Zm9vYmFyYmF7"), "", "/w"));
        assert_ne!(of(None, "https://one.example/b.zip", "/w"), of(None, "https://two.example/b.zip", "/w"));
        assert_ne!(of(None, "../b", "/w"), of(None, "../c", "/w"));
        assert_eq!(Exact::release("1.0.0"), Exact { version: "1.0.0".into(), of_tree: false });
    }

    #[test]
    fn a_word_is_no_commit() {
        for (text, digest) in [("0123456789abcdef0123456789abcdef01234567", true), ("main", false), ("abcdef0", false), ("", false)] {
            assert_eq!(is_digest(text), digest, "{text}");
        }
    }
}
