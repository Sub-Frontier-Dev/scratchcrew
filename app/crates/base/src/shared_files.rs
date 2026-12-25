//! The files that scratchcrew writes in a folder that the commands of workers can write too, such as
//! `~/.cache/scratchcrew/state`: a command can put a link where scratchcrew is about to write, so scratchcrew never opens
//! such a file through a link at the end of its path, and makes no folder through a link on its way.
//! It also removes the trees that commands wrote, whose folders they can leave read only.

use std::fs::{File, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use anyhow::{Context, Result, bail};

pub fn open(options: &mut OpenOptions, path: &Path) -> Result<File> {
    options.custom_flags(libc::O_NOFOLLOW).open(path).with_context(|| format!("cannot open {} (a link there is refused)", path.display()))
}

/// Writes `bytes` as the whole new content of `path`: into a new file beside it, which replaces
/// it in one rename. A link at the place of the new file is removed first, and the new file is
/// made with O_EXCL, so that no link that a command puts there leads the write elsewhere. The
/// rename replaces a link at `path` itself and does not follow it.
pub fn write_whole(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let new = path.with_extension("new");
    match std::fs::remove_file(&new) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e).with_context(|| format!("cannot remove {}", new.display())),
        _ => {}
    }
    let mut file = open(OpenOptions::new().write(true).create_new(true), &new)?;
    file.write_all(bytes).with_context(|| format!("cannot write {}", new.display()))?;
    std::fs::rename(&new, path).with_context(|| format!("cannot write {}", path.display()))
}

/// Makes the folder `path` below `root`, each part that is missing, and refuses a link or a file on
/// its way below `root`: a command can put one there, and a folder made through it would land
/// elsewhere. Each part is made and opened from a held handle of the part before it, through
/// /proc/self/fd, so no command can swap the way between two steps. `root` itself is trusted.
pub fn make_folders(root: &Path, path: &Path) -> Result<()> {
    use std::os::unix::io::AsRawFd;
    let rest = path.strip_prefix(root).with_context(|| format!("{} is not below {}", path.display(), root.display()))?;
    std::fs::create_dir_all(root).with_context(|| format!("cannot make {}", root.display()))?;
    let mut folder = File::open(root).with_context(|| format!("cannot open {}", root.display()))?;
    let mut shown = root.to_path_buf();
    for part in rest.components() {
        let std::path::Component::Normal(name) = part else { bail!("{} has a part that is no name of a folder", path.display()) };
        shown.push(name);
        let next = Path::new("/proc/self/fd").join(folder.as_raw_fd().to_string()).join(name);
        if let Err(e) = std::fs::create_dir(&next)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(e).with_context(|| format!("cannot make {}", shown.display()));
        }
        folder = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&next)
            .with_context(|| format!("{} is a link or a file, which a command of a worker can put there, so no folder is made through it", shown.display()))?;
    }
    Ok(())
}

/// Removes a file whose presence says something, such as the mark of a finished copy. A file that
/// is not there is the state that the caller wants. Each other failure is an error: a mark that
/// stays would go on saying what is no longer true.
pub fn remove_mark(path: impl AsRef<Path>) -> Result<()> {
    let path = path.as_ref();
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("cannot remove {}", path.display())),
    }
}

/// Removes `folder` with all that it holds. A command can leave folders that the user cannot write,
/// as an unpacked file system, a Go module cache or `chmod -R a-w` do, and no file in such a folder
/// can go. So after a failed try, each folder gets the permissions of its user, and the removal runs
/// again. A link is removed, never followed.
pub fn remove_tree(folder: &Path) -> std::io::Result<()> {
    if std::fs::remove_dir_all(folder).is_ok() {
        return Ok(());
    }
    open_up(folder)?;
    std::fs::remove_dir_all(folder)
}

/// Gives the user read, write and search permission on `folder` and on each folder below it, so
/// that all of it can be removed. A link is not followed, so nothing outside changes.
pub fn open_up(folder: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::symlink_metadata(folder)?;
    if !meta.is_dir() {
        return Ok(());
    }
    let mode = meta.permissions().mode();
    if mode & 0o700 != 0o700 {
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode | 0o700))?;
    }
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            open_up(&entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_that_is_not_there_is_fine_and_one_that_cannot_go_is_an_error() {
        let folder = scratchcrew_testing::Folder::new("mark");
        let mark = folder.0.join("copy.done");
        remove_mark(&mark).expect("a mark that is not there");
        std::fs::write(&mark, "done").unwrap();
        remove_mark(&mark).expect("a mark that is there");
        assert!(!mark.exists());
        // Each of these is in the way of the mark, and none of them is "not there".
        std::fs::create_dir_all(mark.join("in-the-way")).unwrap();
        let below_a_file = folder.0.join("file");
        std::fs::write(&below_a_file, "x").unwrap();
        for (what, path) in [("a folder with a file in place of the mark", mark.clone()), ("a mark below a file", below_a_file.join("copy.done"))] {
            let error = format!("{:#}", remove_mark(&path).expect_err(what));
            assert!(error.contains("cannot remove") && error.contains(&path.display().to_string()), "{what}: {error}");
        }
        assert!(mark.is_dir(), "what could not be removed stays");
    }

    #[test]
    fn no_write_goes_through_a_link_that_a_command_put_there() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-shared-{}", crate::paths::random_hex(4)));
        let victim = dir.join("victim");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&victim, "keep\n").unwrap();
        // A link at the new file, a link at the file itself, and a link as a lock.
        std::os::unix::fs::symlink(&victim, dir.join("seen.new")).unwrap();
        std::os::unix::fs::symlink(&victim, dir.join("seen.json")).unwrap();
        write_whole(&dir.join("seen.json"), b"{}").unwrap();
        std::os::unix::fs::symlink(&victim, dir.join("a.lock")).unwrap();
        assert!(open(OpenOptions::new().create(true).truncate(false).write(true), &dir.join("a.lock")).is_err());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep\n", "a write went through a link");
        assert_eq!(std::fs::read_to_string(dir.join("seen.json")).unwrap(), "{}");
        assert!(!std::fs::symlink_metadata(dir.join("seen.json")).unwrap().file_type().is_symlink());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn no_folder_is_made_through_a_link_on_its_way() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-folders-{}", crate::paths::random_hex(4)));
        let (root, outside) = (dir.join("state"), dir.join("outside"));
        std::fs::create_dir_all(&outside).unwrap();
        make_folders(&root, &root.join("jvm/abc")).unwrap();
        assert!(root.join("jvm/abc").is_dir());
        // A link in place of the folder of a provider, at the end, and a file on the way.
        std::os::unix::fs::symlink(&outside, root.join("rust")).unwrap();
        assert!(make_folders(&root, &root.join("rust/abc")).is_err());
        std::os::unix::fs::symlink(&outside, root.join("jvm/def")).unwrap();
        assert!(make_folders(&root, &root.join("jvm/def")).is_err());
        std::fs::write(root.join("go"), "").unwrap();
        assert!(make_folders(&root, &root.join("go/abc")).is_err());
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "a folder was made through a link");
        assert!(make_folders(&root, &dir.join("elsewhere")).is_err(), "a folder not below the root");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
