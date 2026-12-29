//! The folders of a project that the user has no right to read, such as the data that a container wrote. The build
//! tools of the user cannot read them either. So this module owns the rule that such a folder counts as not there, and
//! also one that disappears during a walk. Each other error of a folder stays an error.

use std::fs::DirEntry;
use std::io::{ErrorKind, Result};
use std::path::Path;

use rustix::fs::Access;
use rustix::io::Errno;

/// True if the user cannot list the folder or cannot enter it.
pub fn is_closed(folder: &Path) -> bool {
    rustix::fs::access(folder, Access::READ_OK | Access::EXEC_OK) == Err(Errno::ACCESS) && folder.is_dir()
}

/// True if `path` lies in a closed folder below `tree`.
pub fn is_in_one(tree: &Path, path: &Path) -> bool {
    path.ancestors().skip(1).take_while(|folder| *folder != tree && folder.starts_with(tree)).any(is_closed)
}

/// The entries of a folder below the first one of a walk.
pub fn entries(folder: &Path) -> Result<Vec<DirEntry>> {
    if is_closed(folder) {
        return Ok(Vec::new());
    }
    match std::fs::read_dir(folder).and_then(Iterator::collect) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        entries => entries,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_folder_without_a_right_or_without_a_place_has_no_entries() {
        let root = scratchcrew_testing::Folder::new("closed-folders");
        root.file("data/a", "");
        root.file("file", "");
        let folder = root.join("data");
        let mode = |mode: u32| std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap();
        let mut shown = Vec::new();
        for rights in [0o000, 0o100, 0o400, 0o700] {
            mode(rights);
            shown.push((is_closed(&folder), is_in_one(&root.0, &folder.join("a")), entries(&folder).unwrap().len()));
        }
        // The administrator can read each folder.
        let is_administrator = shown.first() == Some(&(false, false, 1));
        let closed = if is_administrator { (false, false, 1) } else { (true, true, 0) };
        let gone = (entries(&root.join("none")).unwrap().len(), is_closed(&root.join("none")));
        assert_eq!(shown, [closed, closed, closed, (false, false, 1)]);
        assert_eq!(gone, (0, false));
        assert!(entries(&root.join("file")).is_err(), "another error stays one");
    }
}
