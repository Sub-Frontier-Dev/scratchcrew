//! The copy of the files of a library or a source into the cache of the code index: which files
//! count as text, which folders stay out, and the limits of one copy. Each file that a copy reads
//! must come from a place that its `Reach` allows, by the real place of the open file.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use scratchcrew_base::closed_folders;

use super::MOST_BYTES;
use super::marked::{self, Marks};
use super::provider::Library;

pub(super) const ALWAYS_OUT: [&str; 3] = [".git", "node_modules", "__pycache__"];

pub(super) fn wanted_name(library: &Library, name: &str) -> bool {
    library.include.is_empty() || library.include.iter().any(|end| name.ends_with(end.as_str()))
}

fn skipped_folder(library: &Library, name: &str) -> bool {
    ALWAYS_OUT.contains(&name) || library.exclude.iter().any(|e| e == name)
}

/// A file with a zero byte near its start is not text.
fn is_text(bytes: &[u8]) -> bool {
    !bytes.iter().take(4096).any(|b| *b == 0)
}

/// The files below `folder` that go into the copy. Links are not followed.
fn collect(library: &Library, wanted: &dyn Fn(&Path) -> bool, folder: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        let Ok(what) = entry.file_type() else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if what.is_dir() && !skipped_folder(library, &name) {
            collect(library, wanted, &entry.path(), found);
        } else if what.is_file() && (wanted_name(library, &name) || wanted(&entry.path())) {
            found.push(entry.path());
        }
    }
}

/// Where the files of a copy may come from. Workers read the copies, so a copy holds only what a
/// worker may read anyway, also when a provider resolved a link that a worker left.
#[derive(Debug, Clone)]
pub enum Reach {
    /// A library for the workers of a work tree. A file may come from one of three places. The first is
    /// a place that a worker of the tree sees and that no command covers with its own folder, such as
    /// /tmp (`view`, with the copies of its repository, and `covered`). The second is a folder of the
    /// workers or the work tree (`shared`). The third is a folder of packages that a provider names and
    /// no worker can change (`caches`), such as a registry of Cargo. All else is refused: the room or
    /// work tree of another worker, and every hidden folder. Each list holds the real places of its
    /// folders too.
    Workers { view: Box<scratchcrew_sandbox::sandbox::View>, shared: Vec<PathBuf>, caches: Vec<PathBuf>, covered: Vec<PathBuf> },
    /// A source repository that scratchcrew cloned: each file lies in this folder.
    Within(PathBuf),
}

fn with_real(list: Vec<PathBuf>) -> Vec<PathBuf> {
    let real: Vec<PathBuf> = list.iter().map(|f| scratchcrew_sandbox::sandbox::real(f)).collect();
    list.into_iter().chain(real).collect()
}

impl Reach {
    pub fn workers(view: scratchcrew_sandbox::sandbox::View, cache: &Path, tree: &Path, written: &[PathBuf], caches: &[PathBuf], covered: &[PathBuf]) -> Reach {
        let folders = scratchcrew_sandbox::room::Folders::new(cache);
        let mut changed = folders.written_by_commands();
        changed.push(tree.to_path_buf());
        changed.extend(written.iter().cloned());
        let changed = with_real(changed);
        // A folder of packages that a worker can change, or a link that it left on the way there,
        // is no safe place: a provider names one with the variables of the room.
        let caches: Vec<PathBuf> = caches.iter().filter(|c| !changed.iter().any(|f| c.starts_with(f) || scratchcrew_sandbox::sandbox::real(c).starts_with(f))).cloned().collect();
        let shared: Vec<PathBuf> =
            changed.into_iter().filter(|f| !f.starts_with(folders.rooms()) && !f.starts_with(scratchcrew_sandbox::sandbox::real(&folders.rooms()))).collect();
        Reach::Workers { view: Box::new(view), shared: with_real(shared), caches: with_real(caches), covered: with_real(covered.to_vec()) }
    }

    /// This reach with the folder `folder` allowed besides, such as the folder where a provider
    /// fetched the sources of the one library that this copy is for.
    pub fn with(&self, folder: &Path) -> Reach {
        match self {
            Reach::Workers { view, shared, caches, covered } => {
                let shared = shared.iter().cloned().chain(with_real(vec![folder.to_path_buf()])).collect();
                Reach::Workers { view: view.clone(), shared, caches: caches.clone(), covered: covered.clone() }
            }
            Reach::Within(root) => Reach::Within(root.clone()),
        }
    }

    fn allows(&self, real: &Path) -> bool {
        match self {
            Reach::Within(root) => real.starts_with(scratchcrew_sandbox::sandbox::real(root)),
            Reach::Workers { view, shared, caches, covered } => {
                shared.iter().chain(caches).any(|f| real.starts_with(f)) || (view.visible(real) && !covered.iter().any(|c| real.starts_with(c)))
            }
        }
    }
}

/// `file` opened for the copy, if `reach` allows its real place. It opens without waiting, in case
/// a command put a named pipe in place of a file, and only a plain file counts.
fn open_checked(file: &Path, reach: &Reach) -> Result<Option<File>> {
    let opened = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(file).with_context(|| format!("cannot open {}", file.display()))?;
    let real = std::fs::read_link(format!("/proc/self/fd/{}", opened.as_raw_fd())).with_context(|| format!("cannot find the place of {}", file.display()))?;
    if !reach.allows(&real) {
        bail!(
            "{} leads to {}, which a worker may not read, and no provider names it as a folder of packages. A link that a worker left can do that, so the copy stops. Name the folder in read of [sandbox] if workers may read it",
            file.display(),
            real.display()
        );
    }
    Ok(opened.metadata()?.is_file().then_some(opened))
}

/// Keeps `source`, a file or a folder that a provider named in the room `room` of its run, below
/// `keep` at its path in the room, as the room goes when the provider ends. Only plain files whose
/// real place lies in the room go along, so a link that a command left there takes nothing else.
/// A place that holds it already stays as it is: a download of a package registry does not change.
/// Gives the kept place.
pub(crate) fn keep(source: &Path, room: &Path, keep: &Path) -> Result<PathBuf> {
    let relative = source.strip_prefix(room).with_context(|| format!("{} is not in {}", source.display(), room.display()))?;
    let target = keep.join(relative);
    if target.exists() {
        return Ok(target);
    }
    let reach = Reach::Within(room.to_path_buf());
    let name = target.file_name().context("a source without a name")?.to_string_lossy().into_owned();
    let staging = target.with_file_name(format!(".{name}.{}", scratchcrew_base::paths::random_hex(4)));
    std::fs::create_dir_all(target.parent().context("a source without a folder")?)?;
    let kept = keep_into(source, &staging, &reach).and_then(|()| Ok(std::fs::rename(&staging, &target)?));
    if kept.is_err() {
        #[expect(clippy::let_underscore_must_use, reason = "the error of the copy is the answer, and a staging folder that stays has a name that no one reads")]
        let _ = std::fs::remove_dir_all(&staging).or_else(|_| std::fs::remove_file(&staging));
    }
    kept.map(|()| target)
}

fn keep_into(source: &Path, target: &Path, reach: &Reach) -> Result<()> {
    if std::fs::symlink_metadata(source)?.is_dir() {
        std::fs::create_dir(target)?;
        for entry in closed_folders::entries(source)? {
            if !entry.file_type()?.is_symlink() {
                keep_into(&entry.path(), &target.join(entry.file_name()), reach)?;
            }
        }
        return Ok(());
    }
    let mut file = open_checked(source, reach)?.with_context(|| format!("{} is no file", source.display()))?;
    std::io::copy(&mut file, &mut File::create(target)?)?;
    Ok(())
}

/// Copy `files`, which lie below `source`, to the new folder `target` with their names and their content.
pub fn plain(source: &Path, files: &[PathBuf], target: &Path, reach: &Reach) -> Result<()> {
    if target.exists() {
        std::fs::remove_dir_all(target)?;
    }
    std::fs::create_dir_all(target)?;
    for file in files {
        let to = target.join(file.strip_prefix(source)?);
        std::fs::create_dir_all(to.parent().context("a file without a folder")?)?;
        let mut from = open_checked(file, reach)?.with_context(|| format!("{} is no file", file.display()))?;
        std::io::copy(&mut from, &mut File::create(&to)?)?;
    }
    Ok(())
}

pub fn copy(library: &Library, target: &Path, reach: &Reach) -> Result<usize> {
    copy_within(library, target, None, reach)
}

/// [`copy`], but fail when the text files are more than `most` (files, bytes).
pub(super) fn copy_within(library: &Library, target: &Path, most: Option<(usize, u64)>, reach: &Reach) -> Result<usize> {
    if target.exists() {
        std::fs::remove_dir_all(target)?;
    }
    std::fs::create_dir_all(target)?;
    let source = library.source.as_ref().context("the provider names no sources")?;
    let marks = Marks::of(library);
    let mut folders = BTreeSet::new();
    let (mut count, mut size) = (0, 0);
    let mut place = |relative: &Path, bytes: &[u8]| -> Result<()> {
        if !is_text(bytes) {
            return Ok(());
        }
        size += bytes.len() as u64;
        if let Some((files, total)) = most
            && (count >= files || size > total)
        {
            bail!("too large: more than {files} text files or {} MB of text", total / 1_000_000);
        }
        for part in relative.parent().into_iter().flat_map(Path::components) {
            folders.insert(part.as_os_str().to_string_lossy().into_owned());
        }
        let to = target.join(relative);
        if let Some(folder) = to.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let marked = marks.name(relative).map(|name| target.join(name));
        std::fs::write(marked.as_ref().unwrap_or(&to), bytes)?;
        if let Some(name) = marked.as_ref().and_then(|marked| marked.file_name()) {
            std::os::unix::fs::symlink(name, &to)?;
        }
        count += 1;
        Ok(())
    };
    if source.is_dir() {
        from_folder(library, source, reach, &mut place)?;
    } else {
        from_zip(library, &marks, source, reach, &mut place)?;
    }
    // The graph tool leaves out folders such as "tools", "env" or "dist" by their name.
    // In a library they hold real code, so bring every folder of this copy back.
    let mut keep: String = folders.iter().filter(|f| !f.contains(['*', '?', '[', ']', '!', '#', '\n'])).map(|f| format!("!{f}/\n")).collect();
    if marks.write_settings(target)? {
        // It is no file of the library.
        keep += &format!("{}\n", marked::SETTINGS);
    }
    std::fs::write(target.join(".cbmignore"), keep)?;
    Ok(count)
}

/// The files of a library in the folder `source` that go into the index.
pub fn files_of(library: &Library, source: &Path) -> Vec<PathBuf> {
    let marks = Marks::of(library);
    let is_marked = |file: &Path| file.strip_prefix(source).is_ok_and(|file| marks.holds(file));
    let mut files = Vec::new();
    if library.parts.is_empty() {
        collect(library, &is_marked, source, &mut files);
    }
    for part in library.parts.iter().filter(|p| p.components().all(|c| matches!(c, std::path::Component::Normal(_)))) {
        let part = source.join(part);
        if part.is_file() { files.push(part) } else { collect(library, &is_marked, &part, &mut files) }
    }
    files
}

/// Changes when the sources of a library change, so that a copy of older sources does not stay. The version
/// of a library of one work tree does not name its content, so each of its files counts.
pub(super) fn stamp(library: &Library) -> String {
    use std::os::unix::fs::MetadataExt;
    let about = library.source.as_ref().and_then(|s| s.metadata().ok()).map(|m| (m.len(), m.modified().ok()));
    let place = format!("{:?} {:?} {:?} {:?} {about:?}", library.source, library.fetch, library.parts, (&library.include, &library.exclude, &library.languages));
    let Some(source) = library.source.as_ref().filter(|_| library.of_tree) else { return place };
    let mut files = if source.is_dir() { files_of(library, source) } else { vec![source.clone()] };
    files.sort();
    let mut state = String::new();
    for file in files {
        // The time of the last change of the entry also moves when a program sets the time of the content back.
        let about = file.metadata().ok().map(|m| (m.len(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec()));
        state += &format!("{file:?} {about:?}\n");
    }
    format!("{place} {:016x}", super::hash(state.as_bytes()))
}

fn from_folder(library: &Library, source: &Path, reach: &Reach, place: &mut dyn FnMut(&Path, &[u8]) -> Result<()>) -> Result<()> {
    for file in files_of(library, source) {
        let Some(opened) = open_checked(&file, reach)? else { continue };
        if opened.metadata().is_ok_and(|m| m.len() <= MOST_BYTES) {
            let mut bytes = Vec::new();
            (&opened).take(MOST_BYTES).read_to_end(&mut bytes)?;
            place(file.strip_prefix(source)?, &bytes)?;
        }
    }
    Ok(())
}

fn from_zip(library: &Library, marks: &Marks, source: &Path, reach: &Reach, place: &mut dyn FnMut(&Path, &[u8]) -> Result<()>) -> Result<()> {
    let file = open_checked(source, reach)?.with_context(|| format!("{} is no file", source.display()))?;
    let mut archive = zip::ZipArchive::new(file).with_context(|| format!("not a zip archive: {}", source.display()))?;
    for at in 0..archive.len() {
        let mut entry = archive.by_index(at)?;
        // `enclosed_name` refuses names that leave the target folder.
        let Some(relative) = entry.enclosed_name() else { continue };
        let name = relative.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let skipped = relative.parent().into_iter().flat_map(Path::components).any(|c| skipped_folder(library, &c.as_os_str().to_string_lossy()));
        if entry.is_dir() || skipped || entry.size() > MOST_BYTES || !(wanted_name(library, &name) || marks.holds(&relative)) {
            continue;
        }
        let mut bytes = Vec::new();
        (&mut entry).take(MOST_BYTES).read_to_end(&mut bytes)?;
        place(&relative, &bytes)?;
    }
    Ok(())
}

pub fn folder_bytes(folder: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![folder.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => stack.push(entry.path()),
                Ok(kind) if kind.is_file() => total += entry.metadata().map_or(0, |m| m.len()),
                _ => {}
            }
        }
    }
    total
}

/// A folder with more files or text than this is large for the graph program.
const LARGE_FILES: u64 = 5_000;
pub(super) const LARGE_BYTES: u64 = 64 << 20;

/// True if the graph program needs much memory for this folder. Stops counting at the limits.
pub fn is_large(folder: &Path) -> bool {
    let (mut files, mut bytes) = (0u64, 0u64);
    let mut stack = vec![folder.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                if entry.file_name() != ".git" {
                    stack.push(entry.path());
                }
            } else if kind.is_file() {
                files += 1;
                bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
                if files > LARGE_FILES || bytes > LARGE_BYTES {
                    return true;
                }
            }
        }
    }
    false
}

/// One of the slots for large index jobs, shared by all scratchcrew processes of this computer through
/// lock files. `SCRATCHCREW_INDEX_BIG_JOBS` sets how many run at once (1 by default). The slot is free
/// again when the returned lock is dropped.
pub async fn big_slot(state: &Path) -> Result<scratchcrew_base::flock::Held> {
    let slots: usize = std::env::var("SCRATCHCREW_INDEX_BIG_JOBS").ok().and_then(|v| v.parse().ok()).filter(|n| *n > 0).unwrap_or(1);
    std::fs::create_dir_all(state)?;
    let mut told = false;
    loop {
        for at in 0..slots {
            if let Some(held) = scratchcrew_base::flock::Held::try_take(scratchcrew_base::flock::open(&state.join(format!("index-slot-{at}.lock")))?)? {
                return Ok(held);
            }
        }
        if !told {
            tracing::info!("a large index job waits for a free slot (SCRATCHCREW_INDEX_BIG_JOBS={slots})");
            told = true;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}
