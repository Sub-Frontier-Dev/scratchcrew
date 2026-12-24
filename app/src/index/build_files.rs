//! The build files of a work folder, by the name patterns of the providers. This module owns the
//! walk that finds them. The notes of the code index use the stamp to see a change in one folder.

use std::path::{Path, PathBuf};

use super::provider::is_build_file;

/// Folders that the walk does not enter: build output and downloaded dependencies.
const SKIP: [&str; 7] = ["node_modules", "build", "target", "out", "dist", "bin", "obj"];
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_to_a_folder_is_not_entered_by_the_stamp() {
        let root = std::env::temp_dir().join(format!("scratchcrew-stamp-{}", crate::config::random_hex(8)));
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
        std::fs::remove_dir_all(root).unwrap();
    }
}
