//! The version of a download, from its address, its git revision or its checkout.

use std::path::Path;
use std::sync::LazyLock;

use anyhow::Result;
use regex::Regex;

use crate::files;

/// The part of an address or a tag that looks like a version, without the ending of an archive.
pub(super) fn version_in(text: &str) -> Option<String> {
    static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+(?:[._]\d+)+(?:-?(?:rc|alpha|beta|pre)[.\d]*)?").expect("the pattern is valid"));
    text.rsplit('/').find_map(|part| VERSION.find(part)).map(|found| found.as_str().trim_end_matches('.').to_string())
}

/// The version of a git revision: a tag without its `v`, or the start of a commit.
pub(super) fn version_of_revision(revision: &str) -> String {
    match is_commit(revision) {
        true => revision.chars().take(12).collect(),
        false => version_in(revision).unwrap_or_else(|| revision.to_string()),
    }
}

pub(super) fn is_commit(text: &str) -> bool {
    [40, 64].contains(&text.len()) && text.chars().all(|c| c.is_ascii_hexdigit())
}

/// The version of an archive, from its address, else from a mark of the address.
pub(super) fn version_of_archive(url: &str) -> Result<String> {
    let commit = || url.split(['/', '.', '-']).find(|part| is_commit(part)).map(version_of_revision);
    let digest = || files::digest(&[url], &[]).map(|digest| digest.chars().take(12).collect());
    version_in(url).or_else(commit).map_or_else(digest, Ok)
}

/// The version of a checkout: the tag of its commit, else the start of the commit. It reads the files of
/// git, as git itself would run programs that the settings of a repository name.
pub(super) fn version_of_checkout(folder: &Path) -> Option<String> {
    let git = folder.join(".git");
    let line = |path: &Path| std::fs::read_to_string(path).ok().map(|text| text.trim().to_string());
    let packed = line(&git.join("packed-refs")).unwrap_or_default();
    let head = line(&git.join("HEAD"))?;
    let commit = match head.strip_prefix("ref: ") {
        Some(name) => line(&git.join(name)).or_else(|| packed.lines().find_map(|l| l.strip_suffix(name)).map(|l| l.trim().to_string()))?,
        None => head,
    };
    // An annotated tag has the line of its commit after its own one: `^commit`.
    let (mut last, mut tags) = (None, Vec::new());
    for entry in packed.lines() {
        let tag = entry.split_once(" refs/tags/");
        last = tag.map(|(_, tag)| tag).or(last.filter(|_| entry.starts_with('^')));
        if tag.is_some_and(|(at, _)| at == commit) || entry.strip_prefix('^') == Some(&commit) {
            tags.extend(last.map(String::from));
        }
    }
    let loose = files::entries(&git.join("refs/tags"), |_| true);
    tags.extend(loose.iter().filter(|tag| line(tag).as_ref() == Some(&commit)).map(|tag| files::name(tag)));
    let tag = tags.iter().find(|tag| version_in(tag).is_some()).or(tags.first());
    is_commit(&commit).then(|| version_of_revision(tag.unwrap_or(&commit)))
}

/// The address that a checkout came from. It reads the file of git itself, for the same reason.
pub(super) fn origin_of_checkout(folder: &Path) -> Option<String> {
    let text = std::fs::read_to_string(folder.join(".git/config")).ok()?;
    let lines = text.lines().map(str::trim).skip_while(|line| *line != "[remote \"origin\"]").skip(1).take_while(|line| !line.starts_with('['));
    lines.filter_map(|line| line.split_once('=')).find(|(key, _)| key.trim() == "url").map(|(_, url)| url.trim().to_string()).filter(|url| url.starts_with("http"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMIT: &str = "0c9fce2ffefecfdce794e1859584e25877b7b592";
    const TAG: &str = "a33701196adfad74917046096bf5a2aa0ab0bb50";

    #[test]
    fn an_address_gives_a_version_in_each_form() {
        for (url, version) in [
            ("https://github.com/shop/pay/releases/download/v3.11.3/json.tar.xz", "3.11.3"),
            ("https://github.com/shop/pay/archive/refs/tags/release-1.12.1.zip", "1.12.1"),
            ("https://shop.example/pay-2.0-rc1.tar.gz", "2.0-rc1"),
            ("https://shop.example/pay_1_85_0.tar.gz", "1_85_0"),
            (&format!("https://github.com/shop/pay/archive/{COMMIT}.zip"), "0c9fce2ffefe"),
        ] {
            assert_eq!(version_of_archive(url).unwrap(), version, "{url}");
        }
        let other = |url| version_of_archive(url).unwrap();
        assert_eq!(other("https://shop.example/latest.zip").len(), 12);
        assert_ne!(other("https://shop.example/latest.zip"), other("https://shop.example/newest.zip"));
        assert_eq!((version_of_revision("v11.0.2"), version_of_revision("r58"), version_of_revision("main")), ("11.0.2".into(), "r58".into(), "main".into()));
    }

    #[test]
    fn a_checkout_gives_its_tag_else_its_commit() {
        let root = scratchcrew_testing::Folder::new("c-checkout");
        let version = || version_of_checkout(&root.0);
        assert_eq!(version(), None);
        root.file(".git/HEAD", &format!("{COMMIT}\n"));
        assert_eq!(version().as_deref(), Some("0c9fce2ffefe"));
        root.file(".git/packed-refs", &format!("# pack-refs\n{TAG} refs/tags/9.1.0\n{COMMIT} refs/remotes/origin/main\n{TAG} refs/tags/v2.0\n^{COMMIT}\n"));
        assert_eq!(version().as_deref(), Some("2.0"));
        root.file(".git/packed-refs", "");
        root.file(".git/refs/tags/stable", COMMIT);
        assert_eq!(version().as_deref(), Some("stable"));
        root.file(".git/refs/tags/v2.1", COMMIT);
        assert_eq!(version().as_deref(), Some("2.1"));
        root.file(".git/HEAD", "ref: refs/heads/main\n");
        assert_eq!(version(), None);
        root.file(".git/refs/heads/main", TAG);
        assert_eq!(version().as_deref(), Some("a33701196adf"));
    }
}
