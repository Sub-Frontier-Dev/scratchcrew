//! The build files of a work folder, by the name patterns of the providers. This module owns the
//! walk that finds them. The notes of the code index use the stamp to see a change in one folder,
//! and the takeover of a list of libraries uses the digest to compare two folders.

use std::path::{Path, PathBuf};

use super::provider::is_build_file;

/// Folders that the walk does not enter: build output and downloaded dependencies.
const SKIP: [&str; 8] = ["node_modules", "vendor", "build", "target", "out", "dist", "bin", "obj"];
/// How many folders deep the walk looks for build files.
const DEPTH: u32 = 4;

/// The build files of the folder, in a fixed order.
fn build_files(folder: &Path, depth: u32, patterns: &[String], found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().to_string();
        // A link to a folder is not entered: it can lead out of the work tree.
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            if depth > 0 && !name.starts_with('.') && !SKIP.contains(&name.as_str()) {
                build_files(&entry.path(), depth - 1, patterns, found);
            }
        } else if is_build_file(patterns, &name) {
            found.push(entry.path());
        }
    }
}

/// Changes when a build file of the folder changes: the path, size and change time of each.
pub(super) fn build_stamp(folder: &Path, patterns: &[String]) -> String {
    let mut files = Vec::new();
    build_files(folder, DEPTH, patterns, &mut files);
    let mut stamp = String::new();
    for path in files {
        if let Ok(meta) = std::fs::metadata(&path) {
            let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis());
            stamp += &format!("{} {} {modified}\n", path.display(), meta.len());
        }
    }
    stamp
}

/// The most bytes of one build file that the digest reads.
const MOST_BYTES: u64 = 4 * 1024 * 1024;

/// A number for the build files of the folder: the path below the folder and the bytes of each.
/// Two work trees of a repository with the same digest have the same build files. None without a
/// pattern, and for a build file that is no plain file of a usual size: a link could lead anywhere.
pub(super) fn build_digest(folder: &Path, patterns: &[String]) -> Option<String> {
    if patterns.is_empty() {
        return None;
    }
    let mut files = Vec::new();
    build_files(folder, DEPTH, patterns, &mut files);
    let mut all = Vec::new();
    for path in files {
        // A file that cannot be read gives no digest, so the caller builds its own list.
        let meta = std::fs::symlink_metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > MOST_BYTES {
            return None;
        }
        let bytes = std::fs::read(&path).ok()?;
        all.extend_from_slice(path.strip_prefix(folder).ok()?.as_os_str().as_encoded_bytes());
        all.push(0);
        all.extend_from_slice(bytes.len().to_string().as_bytes());
        all.push(0);
        all.extend_from_slice(&bytes);
    }
    Some(format!("{:016x}", super::hash(&all)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn a_link_to_a_folder_is_not_entered_by_the_stamp() {
        let root = Folder::new("scratchcrew-stamp");
        std::fs::create_dir_all(root.join("work/sub")).unwrap();
        std::fs::create_dir_all(root.join("outside")).unwrap();
        std::fs::write(root.join("outside/pom.xml"), "x").unwrap();
        std::fs::write(root.join("work/sub/pom.xml"), "x").unwrap();
        std::os::unix::fs::symlink(root.join("outside"), root.join("work/link")).unwrap();
        let stamp = build_stamp(&root.join("work"), &["pom.xml".into()]);
        assert!(stamp.contains("sub/pom.xml") && !stamp.contains("link"), "{stamp}");
        // A build file counts by the patterns of the providers, also one of a tool that scratchcrew does
        // not know itself, and a file of no pattern does not count.
        std::fs::write(root.join("work/sub/app-1.0.rockspec"), "x").unwrap();
        std::fs::write(root.join("work/sub/Cargo.toml"), "x").unwrap();
        let stamp = build_stamp(&root.join("work"), &["*.rockspec".into()]);
        assert!(stamp.contains("app-1.0.rockspec") && !stamp.contains("Cargo.toml") && !stamp.contains("pom.xml"), "{stamp}");
    }

    #[test]
    fn two_folders_with_the_same_build_files_have_the_same_digest() {
        let root = scratchcrew_testing::Folder::new("scratchcrew-digest");
        let patterns = ["pom.xml".to_string()];
        for name in ["one", "two"] {
            std::fs::create_dir_all(root.0.join(name).join("sub")).unwrap();
            std::fs::write(root.0.join(name).join("sub/pom.xml"), "<a/>").unwrap();
            std::fs::write(root.0.join(name).join("code.x"), name).unwrap();
            // A downloaded dependency brings a build file of its own, and only one folder has it.
            std::fs::create_dir_all(root.0.join(name).join("vendor").join(name)).unwrap();
            std::fs::write(root.0.join(name).join("vendor").join(name).join("pom.xml"), name).unwrap();
        }
        let digest = |name: &str| build_digest(&root.0.join(name), &patterns);
        let same = digest("one").expect("plain build files");
        assert_eq!(digest("two"), Some(same.clone()), "the folder and the other files do not count");
        assert_eq!(build_digest(&root.0.join("one"), &[]), None, "no provider names a build file");
        std::fs::write(root.0.join("two/sub/pom.xml"), "<b/>").unwrap();
        assert_ne!(digest("two"), Some(same.clone()), "other bytes");
        std::fs::write(root.0.join("two/sub/pom.xml"), "<a/>").unwrap();
        std::fs::write(root.0.join("two/pom.xml"), "<a/>").unwrap();
        assert_ne!(digest("two"), Some(same.clone()), "one more build file");
        std::fs::remove_file(root.0.join("two/pom.xml")).unwrap();
        std::fs::rename(root.0.join("two/sub"), root.0.join("two/other")).unwrap();
        assert_ne!(digest("two"), Some(same), "the same bytes at another path");
        std::fs::remove_file(root.0.join("one/sub/pom.xml")).unwrap();
        std::os::unix::fs::symlink("/dev/zero", root.0.join("one/sub/pom.xml")).unwrap();
        assert_eq!(digest("one"), None, "a link is not read");
    }
}
