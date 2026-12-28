//! The room of a worker that writes: a folder of its own in the cache of scratchcrew, with the /tmp of its
//! commands, their home folder, their /var/tmp, a folder for podman and the own caches of the tools
//! of `OWN_CACHES` (`own_cache`), the packages folders of NuGet (`nuget`), the gem folders of Ruby
//! (`rubygems`), the rocks of Lua (`luarocks`), and the folders of the cache that the commands of all
//! workers write. This module owns their layout, the lists of the caches and the variables that the
//! commands get.

use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::cache_layout::Layout;
use crate::own_cache::{OwnCache, Seeds};

/// The variables of the build tools that point a shared download cache into the folder `workers`,
/// each with its folder there.
const CACHES: [(&str, &str); 7] = [
    ("npm_config_cache", "npm"),
    ("npm_config_store_dir", "pnpm"),
    ("YARN_CACHE_FOLDER", "yarn"),
    ("PIP_CACHE_DIR", "pip"),
    ("UV_CACHE_DIR", "uv"),
    ("GOMODCACHE", "go/mod"),
    ("GOCACHE", "go/build"),
];

/// The caches that each worker keeps on its own, filled from a snapshot (`own_cache`). Gradle asks
/// the owner of a lock of its caches over the loopback, which each worker has of its own, so a
/// shared home makes builds fail after a minute of waiting. Its wrapper versions and toolchain JDKs
/// stay shared, as Gradle locks those by locks of files. An init script turns off the cleanup of
/// its caches, as the cache becomes the next snapshot.
pub const OWN_CACHES: [OwnCache; 1] = [OwnCache {
    name: "gradle",
    variable: "GRADLE_USER_HOME",
    snapshot: "caches/modules-2",
    fixed: "files-2.1",
    shared: &["wrapper", "jdks"],
    files: &[("init.d/scratchcrew-no-cache-cleanup.gradle", include_str!("gradle-no-cache-cleanup.gradle"))],
}];

/// True for a folder that a command of a worker sees inside one of the own caches of its room.
pub fn in_own_cache(path: &Path) -> bool {
    OWN_CACHES.iter().any(|cache| path.starts_with(cache.place_for_commands()))
}

pub struct Folders {
    root: PathBuf,
}

impl Folders {
    pub fn new(root: &Path) -> Folders {
        Folders { root: root.to_path_buf() }
    }

    pub fn rooms(&self) -> PathBuf {
        self.root.join("rooms")
    }

    pub fn workers(&self) -> PathBuf {
        self.root.join("workers")
    }

    pub fn seeds<'a>(&self, cache: &'a OwnCache) -> Seeds<'a> {
        Seeds::new(&self.root, cache)
    }

    pub fn kotlin(&self) -> PathBuf {
        self.root.join("kotlin")
    }

    /// The local repository of Maven that all workers share.
    pub fn maven(&self) -> PathBuf {
        self.workers().join("m2")
    }

    /// The folder that the workers share in place of `entry` of ~/.cargo, `registry` or `git`. It
    /// lies outside `workers`, as a command could swap a folder there for a link.
    pub fn cargo(&self, entry: &str) -> PathBuf {
        self.root.join("cargo").join(entry)
    }

    /// Every folder of the cache of scratchcrew that the commands of workers can write, also through a
    /// place of the sandbox: a link in it can come from a command.
    pub fn written_by_commands(&self) -> Vec<PathBuf> {
        let layout = Layout::new(&self.root);
        vec![layout.state(), layout.shared(), self.workers(), self.kotlin(), self.root.join("cargo"), crate::luarocks::trees(&self.root).folder(), self.rooms()]
    }

    /// SCRATCHCREW_WRITABLE: the folders that the commands of a worker that writes may write, with the
    /// Kotlin folder of the user shown as the one of the workers.
    fn writable(&self, home: &Path) -> String {
        let layout = Layout::new(&self.root);
        format!("{}:{}:{}:{}={}", layout.state().display(), layout.shared().display(), self.workers().display(), self.kotlin().display(), kotlin_of_user(home).display())
    }
}

fn kotlin_of_user(home: &Path) -> PathBuf {
    home.join(".local/share/kotlin")
}

/// The folder in a local repository of Maven for what builds install themselves, with a folder
/// for each room in it.
const MAVEN_INSTALLED: &str = "installed";

/// The starts of the names of the options of Maven that keep what a build installs apart from
/// the downloads. Maven 3.9 knows only the first. Maven 3.10 knows both, and names the first as
/// one that it will drop.
const MAVEN_SPLIT: [&str; 2] = ["aether.enhancedLocalRepository", "aether.lrm.enhanced"];

/// The most characters of the name of a work tree in the name of its room.
const NAME_CHARS: usize = 16;

/// The room of a worker that writes: a folder of its own that no command can reach. Its folder
/// `tmp` is the /tmp of the commands for the whole run (SCRATCHCREW_TMP). The home folder, the /var/tmp and
/// the folder of podman lie beside it and not in it, as a command could swap a folder in its /tmp
/// for a link to a hidden folder, which the next command would get.
#[derive(Debug, Clone, PartialEq)]
pub struct Room {
    pub tmp: PathBuf,
    pub home: PathBuf,
    pub var_tmp: PathBuf,
    pub libpod: PathBuf,
    /// The folder of settings of the podman program for a worker that only reads, whose home is
    /// empty and cannot be written.
    pub config: PathBuf,
}

impl Room {
    /// The room whose `tmp` is this folder. None for a folder that is not named `tmp`.
    pub fn of(tmp: &Path) -> Option<Room> {
        let room = tmp.parent().filter(|_| tmp.file_name().is_some_and(|n| n == "tmp"))?;
        Some(Room { tmp: tmp.to_path_buf(), home: room.join("home"), var_tmp: room.join("var-tmp"), libpod: room.join("libpod"), config: room.join("config") })
    }

    pub fn folder(&self) -> &Path {
        self.tmp.parent().unwrap_or(&self.tmp)
    }

    pub fn make(folders: &Folders, home: &Path, work: &Path) -> Result<Room> {
        let room = Room::for_call(folders, home, work, false)?;
        let fill = |cache: &OwnCache| -> Result<()> {
            let taken = folders.seeds(cache).fill(&cache.home(&room.tmp), &folders.workers().join(cache.name))?;
            std::fs::write(room.seed_file(cache), taken.map_or(String::new(), |n| n.to_string())).context("cannot write the snapshot of the room")
        };
        if let Err(error) = OWN_CACHES.iter().try_for_each(fill) {
            // A room that is half filled has no owner that would remove it later.
            #[expect(clippy::let_underscore_must_use, reason = "the error of the fill is the answer")]
            let _ = scratchcrew_base::shared_files::remove_tree(room.folder());
            return Err(error);
        }
        Ok(room)
    }

    /// The room of one call that scratchcrew runs for workers, such as a provider of the code index.
    /// It gets the own caches only if the call reads or writes them (`own_caches`): a fill copies
    /// a whole snapshot, and most calls of a worker start never open a cache.
    pub fn for_call(folders: &Folders, home: &Path, work: &Path, own_caches: bool) -> Result<Room> {
        if own_caches {
            return Room::make(folders, home, work);
        }
        let layout = Layout::new(&folders.root);
        for folder in [layout.state(), layout.shared(), folders.workers().join("gradle"), folders.maven(), folders.kotlin(), kotlin_of_user(home)] {
            std::fs::create_dir_all(&folder).with_context(|| format!("cannot make {}", folder.display()))?;
        }
        let room = Room::bare(folders, work)?;
        // Only a command of NuGet, Bundler or LuaRocks needs these folders, and each tool says what it misses.
        let (workers, owner) = (folders.workers(), room.owner());
        for made in [crate::nuget::prepare(&workers, &owner, work), crate::rubygems::prepare(&workers, &owner, work), crate::luarocks::prepare(&folders.root, &owner, work, home)] {
            if let Err(e) = made {
                eprintln!("scratchcrew: {e:#}");
            }
        }
        Ok(room)
    }

    /// Makes a room for the container socket of a worker that only reads: its owner, its socket and
    /// its end, without the caches of a worker that writes.
    pub fn for_containers(folders: &Folders, work: &Path) -> Result<Room> {
        Room::bare(folders, work)
    }

    fn bare(folders: &Folders, work: &Path) -> Result<Room> {
        std::fs::create_dir_all(folders.rooms()).with_context(|| format!("cannot make {}", folders.rooms().display()))?;
        // The wrapper shows a folder of the room in place of this one, for the podman program.
        let podman = crate::sandbox_containers::upstream().is_some_and(|socket| crate::sandbox_containers::is_podman(&socket));
        if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").filter(|r| podman && !r.is_empty()) {
            let libpod = PathBuf::from(runtime).join("libpod");
            std::fs::create_dir_all(&libpod).with_context(|| format!("cannot make {}", libpod.display()))?;
        }
        // The path of the container socket of a room has at most 107 bytes, so a long name of a work
        // tree gives only its start to the name of the room.
        let name: String = work.file_name().map_or("work".into(), |n| n.to_string_lossy().into_owned()).chars().take(NAME_CHARS).collect();
        let folder = loop {
            let folder = folders.rooms().join(format!("{name}.{}", scratchcrew_base::paths::random_hex(6)));
            match std::fs::DirBuilder::new().mode(0o700).create(&folder) {
                Ok(()) => break folder,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e).with_context(|| format!("cannot make the room {}", folder.display())),
            }
        };
        let tmp = folder.join("tmp");
        std::fs::create_dir(&tmp).with_context(|| format!("cannot make {}", tmp.display()))?;
        let room = Room::of(&tmp).context("a room without its folder tmp")?;
        std::fs::write(folder.join("owner"), Room::owner_of(work)).context("cannot write the owner of the room")?;
        Ok(room)
    }

    /// The owner of the containers that the commands of this room make (`sandbox_containers`): one
    /// for each work tree, so that a check or a later worker of the task stops what an earlier
    /// worker started there. A room without its owner file owns only what it made itself.
    pub fn owner(&self) -> String {
        match std::fs::read_to_string(self.folder().join("owner")) {
            Ok(owner) if !owner.trim().is_empty() => owner.trim().to_string(),
            _ => self.folder().file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned()),
        }
    }

    /// The owner for the work tree `work`: its name and a number of its full path, as two trees of
    /// one name can lie in two places.
    fn owner_of(work: &Path) -> String {
        let work = work.canonicalize().unwrap_or_else(|_| work.components().collect());
        let name = work.file_name().map_or("work".into(), |n| n.to_string_lossy().into_owned());
        format!("{name}.{:012x}", scratchcrew_base::paths::hash(work.as_os_str().as_encoded_bytes()) & 0xffff_ffff_ffff)
    }

    /// The container socket of the room (`sandbox_containers`), beside its tmp, where no command
    /// writes. A short name, as the path of a socket has at most 107 bytes.
    pub fn containers_socket(&self) -> PathBuf {
        self.folder().join("c.sock")
    }

    /// The error output of the container socket of the room.
    pub(crate) fn containers_log(&self) -> PathBuf {
        self.folder().join("c.log")
    }

    fn seed_file(&self, cache: &OwnCache) -> PathBuf {
        self.folder().join(format!("{}-seed", cache.name))
    }

    /// The options of Maven for the commands of this room, with the repository that all workers share.
    fn maven_options(&self, repository: &Path) -> String {
        // Maven locks the shared repository by locks of files, which reach across the network of
        // each worker. Its default locks hold only in one process.
        let locks = "-Daether.syncContext.named.factory=file-lock -Daether.syncContext.named.nameMapper=file-gav";
        // What a build installs itself gets a folder of this room. At the top of the repository,
        // the build of another worker would take it as a library, in place of the code of its
        // own work tree. The downloads stay at the top. The folder is named from the repository,
        // so it also fits a repository that a command names itself.
        let own = Room::maven_installed(self.folder()).map(|installed| {
            let options = |name| format!("-D{name}.split=true -D{name}.remotePrefix=. -D{name}.localPrefix={}", installed.display());
            MAVEN_SPLIT.map(options).join(" ")
        });
        let shared = format!("-Dmaven.repo.local={} {locks}", repository.display());
        std::iter::once(shared).chain(own).collect::<Vec<_>>().join(" ")
    }

    /// The folder of the room `folder` in a local repository of Maven, from that repository. Its
    /// name is the random part of the name of the room, which has no space: Maven splits its
    /// options at spaces. None for a name without such a part, which all such rooms would share.
    fn maven_installed(folder: &Path) -> Option<PathBuf> {
        let name = folder.file_name()?.to_string_lossy().into_owned();
        let id: String = name.rsplit('.').next()?.chars().filter(char::is_ascii_alphanumeric).collect();
        (!id.is_empty()).then(|| Path::new(MAVEN_INSTALLED).join(id))
    }

    /// The variables of the commands of a worker in this room. `inherited` gives a variable of the
    /// caller, whose options the commands keep.
    pub fn variables(&self, folders: &Folders, home: &Path, inherited: impl Fn(&str) -> Option<String>) -> Vec<(String, String)> {
        let workers = folders.workers();
        let mut vars = vec![
            ("SCRATCHCREW_TMP".to_string(), self.tmp.display().to_string()),
            // The runner shows the folder at this place too, which services outside the sandbox
            // find, while /tmp is the same folder only inside it.
            ("TMPDIR".to_string(), self.tmp.display().to_string()),
            ("SCRATCHCREW_WRITABLE".to_string(), folders.writable(home)),
            // The commands build no graph of the code index: scratchcrew does that outside the sandbox.
            ("SCRATCHCREW_NO_GRAPH".to_string(), "1".to_string()),
            // Composer names a downloaded archive by its address alone and takes it without a
            // question. An address such as `dist/lib.zip` or a server on localhost is another
            // package in each work tree, so the workers share no cache of Composer.
            ("COMPOSER_CACHE_DIR".to_string(), self.tmp.join("composer-cache").display().to_string()),
        ];
        vars.extend(CACHES.iter().map(|(name, folder)| (name.to_string(), workers.join(folder).display().to_string())));
        let with = |name: &str, option: String| (name.to_string(), format!("{} {option}", inherited(name).unwrap_or_default()));
        vars.extend(crate::nuget::variables(&workers, &self.owner()));
        vars.extend(crate::rubygems::variables(&workers, &self.owner(), &inherited));
        vars.push(with("MAVEN_ARGS", self.maven_options(&folders.maven())));
        // The daemons of Gradle belong to each worker too: "gradle --stop" of one worker stops only
        // the daemons of that worker. The commands see the room only at /tmp.
        vars.extend(OWN_CACHES.iter().map(|c| (c.variable.to_string(), c.place_for_commands())));
        vars.push(with("GRADLE_OPTS", "-Dorg.gradle.daemon.registry.base=/tmp/gradle-daemons".to_string()));
        vars
    }

    /// Removes the room whose /tmp is `tmp`, with all that its commands left in it. A folder that
    /// is not a room in `rooms`, or a link in place of one, stays, so that a wrong path never
    /// removes other files.
    pub fn remove(folders: &Folders, tmp: &Path) -> Result<()> {
        let Some(room) = Room::of(tmp) else { bail!("{} is no folder tmp of a room", tmp.display()) };
        if std::fs::symlink_metadata(room.folder()).is_ok_and(|m| m.file_type().is_symlink()) {
            bail!("{} is a link, not a room", room.folder().display());
        }
        let rooms = folders.rooms().canonicalize().with_context(|| format!("cannot find {}", folders.rooms().display()))?;
        let folder = room.folder().canonicalize().with_context(|| format!("cannot find {}", room.folder().display()))?;
        if folder.parent() != Some(rooms.as_path()) {
            bail!("{} is no room in {}", room.folder().display(), rooms.display());
        }
        // The builds of the worker have ended, so its own caches can become the next snapshots. A
        // failure loses only the downloads of this worker for the next ones.
        for cache in &OWN_CACHES {
            let taken = std::fs::read_to_string(room.seed_file(cache)).ok().and_then(|n| n.trim().parse().ok());
            if let Err(e) = folders.seeds(cache).give_back(&cache.home(&room.tmp), taken) {
                eprintln!("scratchcrew: the {} cache of {} is no snapshot for the next workers: {e:#}", cache.name, room.folder().display());
            }
        }
        // A failure loses only the downloads of this worker for the next ones.
        let workers = folders.workers();
        if let Err(e) = crate::nuget::hand_over(&crate::nuget::own(&workers, &room.owner()), &crate::nuget::shared(&workers)) {
            eprintln!("scratchcrew: {e:#}");
        }
        // What the builds of the room installed in the shared repository of Maven goes with it. A
        // command can write there, so a link in place of a folder stays.
        let is_folder = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_dir());
        if let Some(installed) = Room::maven_installed(&folder).map(|installed| folders.maven().join(installed))
            && is_folder(&folders.maven().join(MAVEN_INSTALLED))
            && is_folder(&installed)
            && let Err(e) = scratchcrew_base::shared_files::remove_tree(&installed)
        {
            eprintln!("scratchcrew: cannot remove {}: {e:#}", installed.display());
        }
        scratchcrew_base::shared_files::remove_tree(&folder).with_context(|| format!("cannot remove {}", folder.display()))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use scratchcrew_testing::Folder;
    use std::collections::BTreeMap;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_long_name_of_a_work_tree_keeps_the_container_socket_of_its_room_short() {
        let root = Folder::new("scratchcrew-room");
        let folders = Folders::new(&root.join("cache"));
        for (work, start) in [("a-very-long-name-of-a-checkout-of-a-service", "a-very-long-name"), ("ünïcödé-ünïcödé-ünïcödé", "ünïcödé-ünïcödé-"), ("coder-x", "coder-x")]
        {
            let room = Room::for_containers(&folders, &Path::new("/w").join(work)).unwrap();
            let name = room.folder().file_name().unwrap().to_string_lossy().into_owned();
            assert_eq!(name.split_once('.').map(|(head, _)| head), Some(start), "{work}");
            let beyond_cache = room.containers_socket().as_os_str().len() - folders.rooms().as_os_str().len();
            assert!(beyond_cache <= 1 + 16 * 2 + 1 + 12 + "/c.sock".len(), "{work}: {}", room.containers_socket().display());
        }
    }

    #[test]
    fn what_maven_installs_has_a_folder_for_each_room_that_goes_with_the_room() {
        let root = Folder::new("scratchcrew-room-maven");
        let (folders, home) = (Folders::new(&root.join("cache")), root.join("home"));
        let options = |room: &Room| room.variables(&folders, &home, |_| None).into_iter().find(|(name, _)| name == "MAVEN_ARGS").unwrap().1;
        let make = |work: &str| Room::for_call(&folders, &home, Path::new(work), false).unwrap();
        // Each room has its own folder, also two rooms of one work tree. A name of a work tree
        // with a space adds no word to the options, which Maven splits at spaces.
        let (first, second, spaced) = (make("/w/coder-x"), make("/w/coder-x"), make("/w/my tree"));
        assert_ne!(options(&first), options(&second));
        assert_eq!(options(&spaced).split_whitespace().count(), 9, "{}", options(&spaced));
        let named = |folder: &str| Room::maven_installed(Path::new(folder));
        assert_eq!(named("/r/my room.ab12"), Some(PathBuf::from("installed/ab12")));
        // A name without a part that tells rooms apart gives no folder, as all such rooms would share it.
        assert_eq!([named("/r/foo."), named("/r/work.\u{2026}"), named("/")], [None, None, None]);
        // The folder goes with its room, and that of another room stays.
        let installed = |room: &Room| folders.maven().join(Room::maven_installed(room.folder()).unwrap());
        for room in [&first, &second, &spaced] {
            std::fs::create_dir_all(installed(room).join("g/a/1")).unwrap();
        }
        Room::remove(&folders, &second.tmp).unwrap();
        assert!(!installed(&second).exists() && installed(&first).join("g/a/1").is_dir() && installed(&spaced).join("g/a/1").is_dir());
        // A room without such a part in its name removes nothing in the repository.
        let nameless = folders.rooms().join("foo.");
        std::fs::create_dir_all(nameless.join("tmp")).unwrap();
        Room::remove(&folders, &nameless.join("tmp")).unwrap();
        assert!(!nameless.exists() && installed(&first).join("g/a/1").is_dir());
        // A command can write the repository. Where it left a link in place of the folder of all
        // rooms, the folder that the link leads to keeps its files.
        let (all, kept) = (folders.maven().join(MAVEN_INSTALLED), root.join("kept"));
        std::fs::rename(&all, &kept).unwrap();
        std::os::unix::fs::symlink(&kept, &all).unwrap();
        Room::remove(&folders, &spaced.tmp).unwrap();
        assert!(!spaced.folder().exists() && kept.join(installed(&spaced).file_name().unwrap()).join("g/a/1").is_dir(), "a link is not followed");
        // A room without anything installed goes as before.
        std::fs::remove_file(&all).unwrap();
        Room::remove(&folders, &first.tmp).unwrap();
        assert!(!first.folder().exists());
    }

    #[test]
    fn a_room_is_made_with_its_variables_and_removed_only_in_its_place() {
        let root = Folder::new("scratchcrew-room");
        let (folders, home) = (Folders::new(&root.join("cache")), root.join("home"));
        let room = Room::make(&folders, &home, Path::new("/w/coder-x")).unwrap();
        assert!(room.tmp.is_dir() && room.folder().parent() == Some(folders.rooms().as_path()));
        assert!(room.folder().file_name().unwrap().to_string_lossy().starts_with("coder-x."));
        assert_eq!(std::fs::metadata(room.folder()).unwrap().permissions().mode() & 0o777, 0o700, "only the user enters a room");
        for made in [root.join("cache/state"), root.join("cache/shared"), folders.workers().join("gradle"), folders.kotlin(), home.join(".local/share/kotlin")] {
            assert!(made.is_dir(), "{}", made.display());
        }
        let vars: BTreeMap<String, String> = room.variables(&folders, &home, |name| (name == "GRADLE_OPTS").then(|| "-Xmx1g".to_string())).into_iter().collect();
        assert_eq!(vars["SCRATCHCREW_TMP"], room.tmp.display().to_string());
        assert_eq!(vars["TMPDIR"], room.tmp.display().to_string(), "a temporary file has a path that services outside the sandbox find");
        let cache = root.join("cache").display().to_string();
        assert_eq!(vars["SCRATCHCREW_WRITABLE"], format!("{cache}/state:{cache}/shared:{cache}/workers:{cache}/kotlin={}/.local/share/kotlin", home.display()));
        // Gradle locks its caches by asking the owner over the loopback, which each worker has of its
        // own, so each worker gets a home of its own. Maven locks its shared repository by files.
        assert_eq!(vars["GRADLE_USER_HOME"], "/tmp/gradle-home");
        assert_eq!(vars["GRADLE_OPTS"], "-Xmx1g -Dorg.gradle.daemon.registry.base=/tmp/gradle-daemons", "the options of the caller stay");
        // What a Maven build installs itself goes into a folder of the room in the repository,
        // and the downloads stay at the top of that repository.
        let id = room.folder().file_name().unwrap().to_string_lossy().rsplit('.').next().unwrap().to_string();
        assert!(id.len() == 12 && id.chars().all(|c| c.is_ascii_hexdigit()), "{id}");
        assert_eq!(
            vars["MAVEN_ARGS"],
            format!(
                " -Dmaven.repo.local={cache}/workers/m2 -Daether.syncContext.named.factory=file-lock -Daether.syncContext.named.nameMapper=file-gav \
                 -Daether.enhancedLocalRepository.split=true -Daether.enhancedLocalRepository.remotePrefix=. -Daether.enhancedLocalRepository.localPrefix=installed/{id} \
                 -Daether.lrm.enhanced.split=true -Daether.lrm.enhanced.remotePrefix=. -Daether.lrm.enhanced.localPrefix=installed/{id}"
            )
        );
        assert_eq!(vars["COMPOSER_CACHE_DIR"], room.tmp.join("composer-cache").display().to_string(), "no other worker has this folder");
        // NuGet writes the packages folder of the work tree and only reads the folder that all
        // workers share. Each room of one work tree gets the same folder.
        let packages = PathBuf::from(&vars["NUGET_PACKAGES"]);
        assert_eq!(vars["NUGET_FALLBACK_PACKAGES"], format!("{cache}/workers/nuget-shared"));
        assert!(packages.is_dir() && packages.starts_with(format!("{cache}/workers/nuget-trees")) && packages.ends_with("packages"), "{}", packages.display());
        let second = Room::for_call(&folders, &home, Path::new("/w/coder-x"), false).unwrap();
        let of_second: BTreeMap<String, String> = second.variables(&folders, &home, |_| None).into_iter().collect();
        assert_eq!(of_second["NUGET_PACKAGES"], vars["NUGET_PACKAGES"]);
        Room::remove(&folders, &second.tmp).unwrap();
        let package = |source: &str| {
            let folder = packages.join(source).join("1.0.0");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join(".nupkg.metadata"), format!(r#"{{"version": 2, "source": "{source}://feed.example/index.json"}}"#)).unwrap();
        };
        package("https");
        package("file");
        let beside = root.join("cache/elsewhere/tmp");
        std::fs::create_dir_all(&beside).unwrap();
        std::os::unix::fs::symlink(room.folder(), folders.rooms().join("to-room")).unwrap();
        for wrong in [beside.clone(), root.join("cache/rooms/tmp"), room.folder().to_path_buf(), folders.rooms().join("to-room/tmp")] {
            assert!(Room::remove(&folders, &wrong).is_err(), "{}", wrong.display());
        }
        assert!(room.tmp.is_dir(), "a link removed the room it leads to");
        assert!(beside.is_dir());
        // The Gradle home of the room becomes the first snapshot when the room goes, and the next
        // room starts from it.
        let gradle = &OWN_CACHES[0];
        let jar = |tmp: &Path| gradle.home(tmp).join("caches/modules-2/files-2.1/g/m/1/m.jar");
        assert!(std::fs::symlink_metadata(gradle.home(&room.tmp).join("wrapper")).unwrap().is_symlink());
        assert!(gradle.home(&room.tmp).join("init.d/scratchcrew-no-cache-cleanup.gradle").is_file(), "Gradle cleans no cache of a worker");
        std::fs::create_dir_all(jar(&room.tmp).parent().unwrap()).unwrap();
        std::fs::write(jar(&room.tmp), "jar").unwrap();
        Room::remove(&folders, &room.tmp).unwrap();
        assert!(!room.folder().exists());
        // The package that the room downloaded has a copy for the other work trees. The one of a
        // folder has none, and both stay for the next room of this work tree.
        assert!(folders.workers().join("nuget-shared/https/1.0.0/.nupkg.metadata").is_file() && !folders.workers().join("nuget-shared/file").exists());
        assert!(packages.join("https/1.0.0").is_dir() && packages.join("file/1.0.0").is_dir());
        let next = Room::make(&folders, &home, Path::new("/w/coder-y")).unwrap();
        assert_eq!(std::fs::read_to_string(jar(&next.tmp)).unwrap(), "jar");
        Room::remove(&folders, &next.tmp).unwrap();
    }

    #[test]
    fn a_room_whose_commands_left_read_only_folders_is_removed_and_a_link_out_of_it_is_not_followed() {
        let root = Folder::new("scratchcrew-room");
        let (folders, home) = (Folders::new(&root.join("cache")), root.join("home"));
        let room = Room::make(&folders, &home, Path::new("/w/coder-x")).unwrap();
        scratchcrew_testing::leave_read_only_folders(&room.tmp).unwrap();
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("file"), "keep").unwrap();
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o555)).unwrap();
        std::os::unix::fs::symlink(&outside, room.tmp.join("rootfs/link")).unwrap();
        Room::remove(&folders, &room.tmp).unwrap();
        assert!(!room.folder().exists(), "the room stays");
        assert_eq!(std::fs::metadata(&outside).unwrap().permissions().mode() & 0o777, 0o555, "a link was followed");
        assert_eq!(std::fs::read_to_string(outside.join("file")).unwrap(), "keep");
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn the_rooms_of_one_work_tree_own_the_same_containers_and_those_of_another_tree_do_not() {
        let root = Folder::new("scratchcrew-room");
        let (folders, home) = (Folders::new(&root.join("cache")), root.join("home"));
        let owner = |work: &str| {
            let room = Room::make(&folders, &home, Path::new(work)).unwrap();
            let owner = Room::of(&room.tmp).unwrap().owner();
            Room::remove(&folders, &room.tmp).unwrap();
            owner
        };
        // The worker, the check of its task and a later fix each get a room of their own in the
        // same work tree, and each must stop what the others started there.
        let (worker, check, fix) = (owner("/w/coder-x"), owner("/w/coder-x"), owner("/w/coder-x/"));
        assert!(worker.starts_with("coder-x."), "{worker}");
        assert_eq!((&check, &fix), (&worker, &worker));
        // A tree of the same name in another place, or another tree, is another worker.
        assert_ne!(owner("/v/coder-x"), worker);
        assert_ne!(owner("/w/coder-y"), worker);
        let room = Room::make(&folders, &home, Path::new("/w/coder-x")).unwrap();
        std::fs::remove_file(room.folder().join("owner")).unwrap();
        assert_eq!(room.owner(), room.folder().file_name().unwrap().to_string_lossy());
        Room::remove(&folders, &room.tmp).unwrap();
    }

    #[test]
    fn a_room_of_a_call_that_opens_no_cache_gets_none_and_leaves_the_snapshots_alone() {
        let root = Folder::new("scratchcrew-room");
        let (folders, home, gradle) = (Folders::new(&root.join("cache")), root.join("home"), &OWN_CACHES[0]);
        // A worker with downloads gave a first snapshot.
        let first = Room::make(&folders, &home, Path::new("/w/coder-x")).unwrap();
        let file = gradle.home(&first.tmp).join("caches/modules-2/files-2.1/g/a/1/f00d/a-1.jar");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"jar").unwrap();
        Room::remove(&folders, &first.tmp).unwrap();
        let current = std::fs::read_to_string(root.join("cache/gradle-seeds/current")).unwrap();
        for own_caches in [false, true] {
            let room = Room::for_call(&folders, &home, Path::new("/w/coder-y"), own_caches).unwrap();
            assert_eq!(gradle.home(&room.tmp).join("caches/modules-2/files-2.1/g/a/1/f00d/a-1.jar").is_file(), own_caches);
            assert_eq!(room.seed_file(gradle).is_file(), own_caches, "only a filled room names its snapshot");
            assert!(folders.workers().join("gradle").is_dir(), "the shared folders are there for both");
            let vars: BTreeMap<String, String> = room.variables(&folders, &home, |_| None).into_iter().collect();
            assert_eq!(vars["GRADLE_USER_HOME"], "/tmp/gradle-home", "the commands of both get the same variables");
            Room::remove(&folders, &room.tmp).unwrap();
            assert!(!room.folder().exists());
            assert_eq!(std::fs::read_to_string(root.join("cache/gradle-seeds/current")).unwrap(), current, "no room without downloads makes a snapshot");
        }
        assert!(in_own_cache(Path::new("/tmp/gradle-home/caches")) && in_own_cache(Path::new("/tmp/gradle-home")));
        assert!(!in_own_cache(Path::new("/tmp/gradle-homes")) && !in_own_cache(Path::new("/home/u/.gradle/caches")) && !in_own_cache(Path::new("/tmp")));
    }
}
