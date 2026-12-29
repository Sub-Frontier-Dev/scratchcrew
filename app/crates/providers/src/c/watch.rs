//! Which files of a project a run of its build tool read. A project can change a download with any command, script
//! or macro, so no text says from which files the sources are made. The kernel does: it reports each file and each
//! folder that a program opens.

use std::collections::{BTreeSet, HashMap};
use std::ffi::OsStr;
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use rustix::fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags};
use rustix::io::Errno;

use super::sources;
use crate::files;

/// How long the reader sleeps. The kernel keeps some thousand reports and drops the rest.
const PAUSE: Duration = Duration::from_millis(10);
/// Room for the reports of one read.
const BUFFER: usize = 64 * 1024;

/// What is open to the watch: the folders by their number, and the files that were there before the run.
struct Watched {
    queue: OwnedFd,
    folders: HashMap<i32, PathBuf>,
    before: BTreeSet<PathBuf>,
}

/// The files and folders of a project that were opened during a run.
#[derive(Debug, Default, Clone, PartialEq)]
pub(super) struct Opened {
    files: BTreeSet<PathBuf>,
    /// The folders whose names were read, such as for a pattern.
    folders: BTreeSet<PathBuf>,
}

/// A watch over the folders of a project.
pub(super) struct Watch {
    is_over: Arc<AtomicBool>,
    reader: Option<JoinHandle<Result<Opened>>>,
}

impl Drop for Watch {
    /// The reader also ends if the run failed and nobody asks for its answer.
    fn drop(&mut self) {
        self.is_over.store(true, Ordering::Release);
    }
}

impl Watch {
    /// Watches the folder `tree` without the folders for which `skip` is true. It fails if the kernel has no room
    /// for more watches.
    pub(super) fn of(tree: &Path, skip: &dyn Fn(&Path) -> bool) -> Result<Watch> {
        let queue = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK).context("cannot watch the project")?;
        let mut watched = Watched { queue, folders: HashMap::new(), before: BTreeSet::new() };
        watched.add(tree, skip)?;
        let is_over = Arc::new(AtomicBool::new(false));
        let ends = Arc::clone(&is_over);
        Ok(Watch { is_over, reader: Some(std::thread::spawn(move || watched.read(&ends))) })
    }

    /// What was opened until now. It fails if the kernel lost a part of it.
    pub(super) fn end(mut self) -> Result<Opened> {
        let reader = self.reader.take().context("no watch over the project")?;
        self.is_over.store(true, Ordering::Release);
        reader.join().map_err(|_panic| anyhow!("the watch over the project stopped"))?
    }
}

impl Watched {
    fn add(&mut self, folder: &Path, skip: &dyn Fn(&Path) -> bool) -> Result<()> {
        let failed = || format!("cannot watch the folder {}", folder.display());
        // The folder is read before the watch over it starts, so this reading is not reported.
        for entry in std::fs::read_dir(folder).with_context(failed)? {
            let entry = entry.with_context(failed)?;
            let (path, kind) = (entry.path(), entry.file_type().with_context(failed)?);
            if !kind.is_dir() {
                self.before.insert(path);
            } else if !skip(&path) {
                self.add(&path, skip)?;
            }
        }
        // The name leads to the folder itself, also if the project is a link.
        let number = inotify::add_watch(&self.queue, folder, WatchFlags::OPEN | WatchFlags::ONLYDIR).with_context(failed)?;
        self.folders.insert(number, folder.to_path_buf());
        Ok(())
    }

    fn read(self, is_over: &AtomicBool) -> Result<Opened> {
        let mut opened = Opened::default();
        loop {
            // Read before the last look, so that nothing comes between the two.
            let is_last = is_over.load(Ordering::Acquire);
            self.drain(&mut opened)?;
            if is_last {
                return Ok(opened);
            }
            std::thread::sleep(PAUSE);
        }
    }

    fn drain(&self, opened: &mut Opened) -> Result<()> {
        let mut buffer = vec![MaybeUninit::uninit(); BUFFER];
        let mut reader = inotify::Reader::new(&self.queue, &mut buffer);
        loop {
            let event = match reader.next() {
                Ok(event) => event,
                Err(Errno::AGAIN) => return Ok(()),
                Err(Errno::INTR) => continue,
                Err(e) => return Err(e).context("cannot read which files the build opened"),
            };
            if event.events().contains(ReadFlags::QUEUE_OVERFLOW) {
                bail!("the build opened more files than the kernel reports");
            }
            let Some(folder) = self.folders.get(&event.wd()) else { continue };
            let is_folder = event.events().contains(ReadFlags::ISDIR);
            match event.file_name() {
                None if is_folder => {
                    opened.folders.insert(folder.clone());
                }
                Some(name) if !is_folder => {
                    let path = folder.join(OsStr::from_bytes(name.to_bytes()));
                    // What the run itself made says nothing about the project.
                    if self.before.contains(&path) {
                        opened.files.insert(path);
                    }
                }
                _ => {}
            }
        }
    }
}

impl Opened {
    /// The files and folders below `tree` that count for the content of a download, without those for which `skip`
    /// is true. A folder whose names were read counts as a whole, as a new file in it can be the next patch. But a
    /// folder with code that nobody opened is the program itself, and its files change all the time.
    pub(super) fn of_downloads(&self, tree: &Path, skip: &dyn Fn(&Path) -> bool) -> BTreeSet<PathBuf> {
        let is_whole = |folder: &PathBuf| {
            let code = files::find(folder, &[], usize::MAX, &sources::is_source);
            folder != tree && code.is_ok_and(|code| code.iter().all(|file| self.files.contains(file)))
        };
        let files = self.files.iter().filter(|file| file.is_file());
        files.chain(self.folders.iter().filter(|folder| is_whole(folder))).filter(|path| !skip(path)).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    fn opened_by(root: &Folder, run: impl FnOnce()) -> Vec<String> {
        let watch = Watch::of(&root.0, &|path| path.ends_with("build")).unwrap();
        run();
        let found = watch.end().unwrap().of_downloads(&root.0, &|path| path.ends_with("CMakeLists.txt"));
        found.iter().map(|path| path.strip_prefix(&root.0).unwrap().display().to_string()).collect()
    }

    #[test]
    fn a_run_tells_the_files_that_it_opened_and_the_folders_that_it_looked_through() {
        let root = Folder::new("c-watch");
        for name in ["CMakeLists.txt", "src/a.cpp", "src/version.h", "fixes/x.patch", "fixes/README", "over/deep/o.h", "build/made.h", ".own/y.patch", "it's [ä] b/z.diff"] {
            root.file(name, "x");
        }
        let at = |name: &str| root.0.join(name);
        let read = |names: &[&str]| names.iter().for_each(|name| assert!(!std::fs::read(at(name)).unwrap().is_empty()));
        let list = |names: &[&str]| names.iter().for_each(|name| assert!(std::fs::read_dir(at(name)).unwrap().count() > 0));
        assert!(opened_by(&root, || {}).is_empty(), "the watch itself counts for nothing");
        let odd = opened_by(&root, || read(&["CMakeLists.txt", "build/made.h", ".own/y.patch", "it's [ä] b/z.diff"]));
        assert_eq!(odd, [".own/y.patch", "it's [ä] b/z.diff"], "no build file and nothing of another build");
        let both = |folders: &[&str], files: &[&str]| {
            opened_by(&root, || {
                list(folders);
                read(files);
            })
        };
        assert_eq!(both(&["fixes"], &["fixes/x.patch"]), ["fixes", "fixes/x.patch"], "a pattern");
        assert_eq!(both(&["src"], &["src/version.h"]), ["src/version.h"], "code that is not read is the program");
        assert_eq!(both(&["over", "over/deep"], &["over/deep/o.h"]), ["over", "over/deep", "over/deep/o.h"], "a folder that is copied");
        assert!(both(&["."], &[]).is_empty(), "the project itself");
        let made = opened_by(&root, || {
            root.file("fixes/made.h", "x");
            read(&["fixes/made.h"]);
        });
        assert!(made.is_empty(), "a file of the run itself");
        let many = opened_by(&root, || (0..200).for_each(|_| read(&["fixes/x.patch", "src/a.cpp"])));
        assert_eq!(many, ["fixes/x.patch", "src/a.cpp"]);
        let child = opened_by(&root, || assert!(std::process::Command::new("cat").arg(at("fixes/x.patch")).output().unwrap().status.success()));
        assert_eq!(child, ["fixes/x.patch"], "another program");
        assert!(Watch::of(&at("none"), &|_| false).is_err());
    }

    /// A project can stand behind a link, and the build tool then uses its real path.
    #[test]
    fn a_link_to_the_project_hides_nothing() {
        let root = Folder::new("c-watch-link");
        let patch = root.file("real/fixes/x.patch", "x");
        std::os::unix::fs::symlink(root.0.join("real"), root.0.join("link")).unwrap();
        let link = root.0.join("link");
        let watch = Watch::of(&link, &|_| false).unwrap();
        std::fs::read(patch).unwrap();
        assert_eq!(watch.end().unwrap().of_downloads(&link, &|_| false), [link.join("fixes/x.patch")].into());
    }
}
