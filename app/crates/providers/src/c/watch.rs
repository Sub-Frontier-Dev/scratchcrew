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
use rustix::fs::Access;
use rustix::fs::inotify::{self, CreateFlags, ReadFlags, WatchFlags};
use rustix::io::Errno;

use super::{inputs, sources};
use crate::files;

/// How long the reader sleeps. The kernel keeps some thousand reports and drops the rest.
const PAUSE: Duration = Duration::from_millis(10);
/// Room for the reports of one read.
const BUFFER: usize = 64 * 1024;

/// How many folders a user can watch with all programs together.
const LIMIT: &str = "/proc/sys/fs/inotify/max_user_watches";

/// What is open to the watch: the folders by their number, and the files that were there before the run.
struct Watched {
    queue: OwnedFd,
    folders: HashMap<i32, PathBuf>,
    /// How many folders it can still take.
    free: usize,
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
    /// for more watches, and before it takes more than half of them, as an editor needs some too.
    pub(super) fn of(tree: &Path, skip: &dyn Fn(&Path) -> bool) -> Result<Watch> {
        let limit = std::fs::read_to_string(LIMIT).with_context(|| format!("cannot read {LIMIT}"))?;
        let limit: usize = limit.trim().parse().with_context(|| format!("{LIMIT} has no number"))?;
        Watch::of_at_most(limit / 2, tree, skip)
    }

    fn of_at_most(most: usize, tree: &Path, skip: &dyn Fn(&Path) -> bool) -> Result<Watch> {
        let mut watched = Watched::new(most)?;
        watched.add_open(tree, skip)?;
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
    fn new(most: usize) -> Result<Watched> {
        let queue = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK).context("cannot watch the project")?;
        Ok(Watched { queue, folders: HashMap::new(), free: most, before: BTreeSet::new() })
    }

    fn add(&mut self, folder: &Path, skip: &dyn Fn(&Path) -> bool) -> Result<()> {
        // The build opens nothing in a folder that is closed to the user, such as that of a database in a container.
        if rustix::fs::access(folder, Access::EXEC_OK) == Err(Errno::ACCESS) {
            return Ok(());
        }
        let done = self.add_open(folder, skip);
        // A build that runs at the same time takes away folders. The build opens nothing in them.
        let is_gone = |folder: &Path| folder.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        if done.is_err() && is_gone(folder) { Ok(()) } else { done }
    }

    fn add_open(&mut self, folder: &Path, skip: &dyn Fn(&Path) -> bool) -> Result<()> {
        let failed = || format!("cannot watch the folder {}", folder.display());
        self.free = self.free.checked_sub(1).context("the project has too many folders to watch them all")?;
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
    pub(super) fn of_downloads(&self, tree: &Path, program: &Program, skip: &dyn Fn(&Path) -> bool) -> BTreeSet<PathBuf> {
        let is_read = |file: &PathBuf| self.files.contains(file) && !program.compiles(file);
        let is_whole = |folder: &&PathBuf| *folder != tree && files::find(folder, &[], usize::MAX, &sources::is_source).is_ok_and(|code| code.iter().all(is_read));
        let whole: BTreeSet<&PathBuf> = self.folders.iter().filter(is_whole).collect();
        let is_code = |file: &Path| sources::is_source(&files::name(file));
        let scripts = self.files.iter().filter(|file| inputs::is_script(file) && !is_code(file)).filter_map(|file| inputs::script(file).ok());
        let texts: Vec<String> = scripts.chain(program.build_files.iter().filter_map(|file| files::text(file).ok())).collect();
        // An editor, a search or another build opens files at the same time, and the kernel does not say who did it.
        // Most of them are code, which only counts if the build can know its name.
        let counts = |file: &&PathBuf| !is_code(file) || file.ancestors().any(|folder| whole.contains(&folder.to_path_buf())) || !program.compiles(file) && is_named(file, &texts);
        let files = self.files.iter().filter(|file| file.is_file()).filter(counts);
        files.chain(whole.iter().copied()).filter(|path| !skip(path)).cloned().collect()
    }
}

/// What is known about the program that the project builds.
pub(super) struct Program<'a> {
    pub(super) build_files: &'a [PathBuf],
    /// The files that it compiles, without links in their paths.
    pub(super) compiled: BTreeSet<PathBuf>,
}

impl Program<'_> {
    fn compiles(&self, file: &Path) -> bool {
        file.canonicalize().is_ok_and(|file| self.compiled.contains(&file))
    }
}

/// True if one of the `texts` has the name of a file, also without its ending, or a pattern that fits it.
fn is_named(file: &Path, texts: &[String]) -> bool {
    let (name, stem) = (files::name(file), file.file_stem().unwrap_or_default().to_string_lossy());
    let is_pattern_of = |word: &str| word.split_once('*').is_some_and(|(start, _)| name.starts_with(start) && name.ends_with(word.rsplit('*').next().unwrap_or_default()));
    let has_pattern = |text: &String| text.split(|c: char| c.is_whitespace() || "\"'()/;=`".contains(c)).any(is_pattern_of);
    texts.iter().any(|text| text.contains(stem.as_ref()) || has_pattern(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    fn opened_by(root: &Folder, run: impl FnOnce()) -> Vec<String> {
        let watch = Watch::of(&root.0, &|path| path.ends_with("build")).unwrap();
        run();
        let build_files = [root.0.join("CMakeLists.txt")];
        let program = Program { build_files: &build_files, compiled: [root.0.join("src/main.cpp")].iter().filter_map(|file| file.canonicalize().ok()).collect() };
        let found = watch.end().unwrap().of_downloads(&root.0, &program, &|path| path.ends_with("CMakeLists.txt"));
        found.iter().map(|path| path.strip_prefix(&root.0).unwrap().display().to_string()).collect()
    }

    #[test]
    fn a_run_tells_the_files_that_it_opened_and_the_folders_that_it_looked_through() {
        let root = Folder::new("c-watch");
        for name in ["CMakeLists.txt", "src/a.cpp", "src/version.h", "fixes/x.patch", "fixes/README", "over/deep/o.h", "build/made.h", ".own/y.patch", "it's [ä] b/z.diff"] {
            root.file(name, "x");
        }
        root.file("CMakeLists.txt", "file(READ src/a.cpp A)\nfile(READ src/${version}.h V)\n");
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

    /// The kernel does not say which program opened a file.
    #[test]
    fn code_that_another_program_opens_at_the_same_time_does_not_count() {
        let root = Folder::new("c-watch-others");
        root.file("CMakeLists.txt", "file(GLOB all src/*.cpp)\nexecute_process(COMMAND sh fixes/run.sh)\n");
        root.file("fixes/run.sh", "cat include/version.h include/part_*.h\n");
        for name in ["src/main.cpp", "src/other.cpp", "include/version.h", "include/part_a.h", "include/shop.h", "include/deep/cart.hpp", "copied/one.h", "copied/two.h", "README"]
        {
            root.file(name, "x");
        }
        let open = |names: &[&str]| names.iter().for_each(|name| drop(std::fs::File::open(root.0.join(name)).unwrap()));
        let list = |names: &[&str]| names.iter().for_each(|name| assert!(std::fs::read_dir(root.0.join(name)).unwrap().count() > 0));
        let of_build = || {
            list(&["src", "copied"]);
            open(&["fixes/run.sh", "include/version.h", "include/part_a.h", "copied/one.h", "copied/two.h"]);
        };
        let alone = opened_by(&root, of_build);
        assert_eq!(alone, ["copied", "copied/one.h", "copied/two.h", "fixes/run.sh", "include/part_a.h", "include/version.h"]);
        // The compiler lists no folder, and an editor lists some.
        for (folders, code) in [(&[][..], &["src/main.cpp", "include/shop.h", "include/deep/cart.hpp"][..]), (&[".", "include", "src"], &["src/main.cpp", "include/shop.h"])] {
            let both = opened_by(&root, || {
                of_build();
                list(folders);
                open(code);
            });
            assert_eq!(both, alone);
        }
        let with_text = opened_by(&root, || open(&["README", "include/shop.h"]));
        assert_eq!(with_text, ["README"], "another file can always be one that the build reads");
    }

    #[test]
    fn a_watch_that_cannot_see_all_fails_and_a_closed_folder_is_no_part_of_it() {
        let root = Folder::new("c-watch-limits");
        let (one, two) = (root.file("a/1", ""), root.file("b/c/2", ""));
        assert!(Watch::of_at_most(3, &root.0, &|_| false).is_err(), "four folders");
        assert!(Watch::of_at_most(4, &root.0, &|_| false).unwrap().end().is_ok());
        assert!(Watch::of_at_most(2, &root.0, &|path| path.ends_with("b")).is_ok(), "a folder that is left out needs no watch");
        // The kernel drops reports if nobody reads them.
        let room: usize = std::fs::read_to_string("/proc/sys/fs/inotify/max_queued_events").unwrap().trim().parse().unwrap();
        if room <= 100_000 {
            let mut watched = Watched::new(4).unwrap();
            watched.add(&root.0, &|_| false).unwrap();
            (0..=room / 2).for_each(|_| [&one, &two].into_iter().for_each(|file| drop(std::fs::File::open(file).unwrap())));
            assert!(watched.read(&AtomicBool::new(true)).unwrap_err().to_string().contains("more files than the kernel reports"));
        }
        let close = |mode: u32| std::fs::set_permissions(root.0.join("b"), std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
        close(0o000);
        let closed = Watch::of(&root.0, &|_| false).map(drop);
        close(0o100);
        // A program can open a file in such a folder by its name. The administrator can read each folder.
        let is_readable = std::fs::read_dir(root.0.join("b")).is_ok();
        let half = Watch::of(&root.0, &|_| false).map(drop);
        close(0o700);
        assert!(closed.is_ok() && half.is_ok() == is_readable);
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
        assert_eq!(watch.end().unwrap().of_downloads(&link, &Program { build_files: &[], compiled: BTreeSet::new() }, &|_| false), [link.join("fixes/x.patch")].into());
    }
}
