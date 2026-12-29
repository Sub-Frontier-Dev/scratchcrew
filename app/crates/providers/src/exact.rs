//! The version of a library as the index names it. The index keeps one copy of each version for all
//! repositories and work trees, so a version must name one content. This module owns the rule that
//! gives a package such a version, and says when only the work tree tells two contents apart. Each
//! provider whose packages can come from another place than the public registry uses it.

use std::path::Path;

use anyhow::{Result, bail};
use scratchcrew_index::index::provider::without_mark;
use serde::{Deserialize, Serialize};

use super::Place;
use super::registry::Address;

/// The digits of a SHA-1, which Git uses. A commit or a checksum in hexadecimal digits has at least as many.
const DIGITS: usize = 40;
/// The digits of a commit or a checksum in a version or in the name of a folder.
const MARK: usize = 12;

/// The end of a version whose library has only signature files. It can come after the mark.
const SIGNATURES: &str = "-signatures";

/// A version that names one content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Exact {
    pub(crate) version: String,
    /// Only the work tree tells this content from another one. The value of `Library::of_tree`.
    pub(crate) of_tree: bool,
    /// The files of the project or of its build tool name the public registry as its source. The value of
    /// `Library::public`.
    #[serde(default)]
    pub(crate) public: bool,
}

impl Exact {
    /// The version of a release of the public registry, which is the same package everywhere.
    pub(crate) fn release(version: &str) -> Exact {
        Exact { public: true, ..Exact::plain(version) }
    }

    /// The version of a release that the package registry `server` gave.
    pub(crate) fn served(version: &str, server: &Address) -> Exact {
        Exact { public: server.is_public(), ..Exact::plain(version) }
    }

    /// A version that needs no mark, of a package whose source no file names, or of no package at all.
    pub(crate) fn plain(version: &str) -> Exact {
        Exact { version: version.into(), of_tree: false, public: false }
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
        Exact { version: format!("{version}#{mark}"), of_tree, public: false }
    }

    /// The version of files that lie on this computer, with the `digest` of all of them. The caller says
    /// whether another work tree with the same build files can have other files.
    pub(crate) fn of_files(version: &str, digest: &str, of_tree: bool) -> Exact {
        Exact { version: format!("{version}#{}", mark(digest)), of_tree, public: false }
    }
}

/// The version of a library that has only signature files.
pub(crate) fn of_signatures(version: &str) -> String {
    format!("{version}{SIGNATURES}")
}

/// The version as the author of a library wrote it, without what the index adds.
pub(crate) fn released(version: &str) -> &str {
    without_mark(without_end(version))
}

fn without_end(version: &str) -> &str {
    version.strip_suffix(SIGNATURES).unwrap_or(version)
}

fn mark_of(version: &str) -> Option<&str> {
    without_end(version).split_once('#').map(|(_, mark)| mark)
}

/// True if a caller who asks for the version `asked` can get the content of the version `found`. A mark asks
/// for one content, and a version without a mark takes any.
pub(crate) fn has_content(asked: &str, found: &str) -> bool {
    mark_of(asked).is_none_or(|mark| mark_of(found) == Some(mark))
}

/// True if a caller who asks for the version `asked` means the version `found`. `is_same` compares the two
/// versions of the author, as the registry of the provider does.
pub(crate) fn is_meant(asked: &str, found: &str, is_same: impl Fn(&str, &str) -> bool) -> bool {
    is_same(released(asked), released(found)) && has_content(asked, found)
}

/// True if `index`, a file of the index of the public registry that a package manager keeps on this computer,
/// has the checksum that a lock file names. A lock file that names no registry, or that names the public one
/// although the settings of the user put another one in its place, does not prove that a library is public.
pub(crate) fn is_in_index(index: &Path, checksum: &str) -> bool {
    !checksum.is_empty() && std::fs::read(index).is_ok_and(|text| String::from_utf8_lossy(&text).contains(checksum))
}

/// The last step of a provider that found no installed library, before its first request to the public
/// registry. An error if the registry may not learn the name: see [`Place::may_ask`]. Also one if the caller
/// asks for a version with a mark: the public registry has only releases, and its release is another content.
pub(crate) fn may_ask_registry(at: &Place, name: &str, asked: Option<&str>) -> Result<()> {
    match asked.filter(|asked| mark_of(asked).is_some()) {
        Some(asked) => bail!("{name} {asked} is not installed, and no registry has a version with a mark after a #"),
        None => at.may_ask(name),
    }
}

/// The version that the documentation of a library has: a release without its mark. The version of a branch
/// keeps the mark, because its documentation changes with the commit.
pub(crate) fn documented(version: &str) -> &str {
    let version = without_end(version);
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

    fn place(is_private: bool) -> Place {
        Place { tree: "/t".into(), state: "/s".into(), cache: "/c".into(), build_in: None, private: is_private.then(|| "a test".into()) }
    }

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
        assert_eq!(Exact::of_files("1.0.0", sha, true), Exact { version: "1.0.0#0123456789ab".into(), of_tree: true, public: false });
        assert_eq!(["1.0.0#0123456789ab", "v2.1#0123456789ab", "main#0123456789ab", "1.0.0"].map(documented), ["1.0.0", "v2.1", "main#0123456789ab", "1.0.0"]);
        assert_eq!(of(Some(sha), "../b", "/w/one").version, "1.0.0#0123456789ab", "a commit stays readable");
        // Two checksums that start in the same way, two addresses and two folders are two contents.
        assert_ne!(of(Some("sha512-Zm9vYmFyYmF6"), "", "/w"), of(Some("sha512-Zm9vYmFyYmF7"), "", "/w"));
        assert_ne!(of(None, "https://one.example/b.zip", "/w"), of(None, "https://two.example/b.zip", "/w"));
        assert_ne!(of(None, "../b", "/w"), of(None, "../c", "/w"));
        assert_eq!(Exact::release("1.0.0"), Exact { version: "1.0.0".into(), of_tree: false, public: true });
    }

    #[test]
    fn a_mark_asks_for_one_content_and_a_version_without_one_for_any() {
        for (asked, found, meant) in [
            ("1.0", "1.0", true),
            ("1.0", "1.0#aaaa", true),
            ("1.0#aaaa", "1.0#aaaa", true),
            ("1.0#aaaa", "1.0#bbbb", false),
            ("1.0#aaaa", "1.0", false),
            ("1.0#", "1.0#aaaa", false),
            ("1.0#aaaa", "2.0#aaaa", false),
            ("1.0#aaaa-signatures", "1.0#aaaa", true),
            ("1.0#aaaa", "1.0#aaaa-signatures", true),
            ("1.0#aaaa-signatures", "1.0#bbbb-signatures", false),
            ("1.0-signatures", "1.0", true),
        ] {
            assert_eq!(is_meant(asked, found, |one, other| one == other), meant, "{asked} {found}");
        }
        assert!(is_meant("v1.0#aaaa", "1.0#aaaa", |one, other| one.trim_start_matches('v') == other));
        assert_eq!([None, Some("1.0"), Some("1.0#aaaa")].map(|asked| may_ask_registry(&place(false), "lib", asked).is_ok()), [true, true, false]);
        assert!(may_ask_registry(&place(true), "lib", None).is_err(), "a private library");
    }

    #[test]
    fn a_word_is_no_commit() {
        for (text, digest) in [("0123456789abcdef0123456789abcdef01234567", true), ("main", false), ("abcdef0", false), ("", false)] {
            assert_eq!(is_digest(text), digest, "{text}");
        }
    }
}
