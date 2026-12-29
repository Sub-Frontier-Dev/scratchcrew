//! The packages of the Linux distribution: which package has a header, and all files of that package. No
//! header and no file of pkg-config says that, and the names of two libraries can be the same. This module
//! owns the formats of the package databases. It reads those of Debian, Arch Linux and Alpine, and it asks
//! `rpm` for its own.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::{files, tool};

/// A package with at least one of the files that the caller asked for.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Installed {
    pub(super) name: String,
    /// The name of the sources that it was built from. One source often gives several packages.
    pub(super) base: String,
    /// The version of the library, without the parts that the distribution adds.
    pub(super) version: String,
    /// The whole version with its build number, which names one content.
    pub(super) build: String,
    pub(super) url: Option<String>,
    pub(super) files: BTreeSet<PathBuf>,
}

impl Installed {
    fn of(name: &str, base: Option<&str>, build: &str, url: Option<&str>) -> Installed {
        let version = upstream(build).to_string();
        let base = base.filter(|base| !base.is_empty()).unwrap_or(name);
        // Debian names some sources with their version, such as `boost1.83`.
        let own = base.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
        let is_versioned = base.len() > own.len() + 1 && base.get(own.len()..).is_some_and(|end| end.contains('.') && version.starts_with(end));
        let base = if is_versioned && !own.is_empty() { own } else { base };
        Installed { name: name.into(), base: base.into(), version, build: build.into(), url: url.filter(|url| url.starts_with("http")).map(String::from), files: BTreeSet::new() }
    }
}

/// `1.0.8` for `1.0.8-6`, `2:1.0.8-5.1ubuntu0.1` and `1.0.8-r6`: without the epoch and the build number. Debian also
/// marks sources without some of their files, as in `2.9.14+dfsg`, and an older version than the last one, as in
/// `1.3.dfsg+really1.3.1`.
fn upstream(version: &str) -> &str {
    let version = version.split_once(':').filter(|(epoch, _)| epoch.chars().all(|c| c.is_ascii_digit())).map_or(version, |(_, rest)| rest);
    let version = version.rsplit_once('-').map_or(version, |(version, _)| version);
    let version = version.rsplit_once("+really").map_or(version, |(_, real)| real);
    let mark = ["dfsg", "+ds", "~ds", "+repack", "~repack"].iter().filter_map(|mark| version.find(mark)).min().unwrap_or(version.len());
    version.get(..mark).unwrap_or(version).trim_end_matches(['.', '+', '~'])
}

enum Database {
    /// The folder of dpkg, with the text `status` and a list of files for each package.
    Debian(PathBuf),
    /// The folder of pacman, with a folder for each package.
    Arch(PathBuf),
    /// The one text of apk.
    Alpine(PathBuf),
    Rpm(PathBuf),
}

/// The package databases of a computer. One with another form of packages has none.
pub(super) struct Distribution {
    databases: Vec<Database>,
}

impl Distribution {
    /// `root` is `/`, except in a test.
    pub(super) fn of(root: &Path) -> Distribution {
        let mut databases = Vec::new();
        let at = |path: &str| Some(root.join(path)).filter(|path| path.exists());
        databases.extend(at("var/lib/dpkg").filter(|folder| folder.join("status").is_file()).map(Database::Debian));
        databases.extend(at("var/lib/pacman/local").map(Database::Arch));
        databases.extend(at("lib/apk/db/installed").or_else(|| at("usr/lib/apk/db/installed")).map(Database::Alpine));
        if at("usr/lib/sysimage/rpm").or_else(|| at("var/lib/rpm")).is_some() {
            databases.extend(tool::which("rpm").map(Database::Rpm));
        }
        Distribution { databases }
    }

    /// The packages that have at least one of `wanted`.
    pub(super) fn owners(&self, wanted: &BTreeSet<PathBuf>) -> Vec<Installed> {
        // A database can know a file by its place behind a link, such as `/lib` for `/usr/lib`.
        let mut open: BTreeSet<PathBuf> = wanted.iter().flat_map(|path| [path.canonicalize().ok(), Some(path.clone())]).flatten().collect();
        let mut found: Vec<Installed> = Vec::new();
        for database in &self.databases {
            if open.is_empty() {
                break;
            }
            let more = match database {
                Database::Debian(folder) => of_debian(folder, &open),
                Database::Arch(folder) => of_arch(folder, &open),
                Database::Alpine(file) => of_alpine(file, &open),
                Database::Rpm(program) => of_rpm(program, &open),
            };
            open.retain(|path| !more.iter().any(|package| package.files.contains(path)));
            found.extend(more);
        }
        found
    }
}

/// The files `wanted` as the lines of a list whose paths begin after `start`.
fn lines_of<'a>(wanted: &'a BTreeSet<PathBuf>, start: &str) -> HashSet<&'a [u8]> {
    wanted.iter().filter_map(|path| path.as_os_str().as_encoded_bytes().strip_prefix(start.as_bytes())).collect()
}

fn has_any(list: &[u8], wanted: &HashSet<&[u8]>) -> bool {
    list.split(|byte| *byte == b'\n').any(|line| wanted.contains(line))
}

/// The files in `list`, which has one path in a line. A path of pacman ends with `/` if it is a folder.
fn paths(list: &str, start: &str) -> BTreeSet<PathBuf> {
    list.lines().filter(|line| !line.is_empty() && !line.starts_with('%') && !line.ends_with('/')).map(|line| PathBuf::from(format!("{start}{line}"))).collect()
}

fn read(path: &Path) -> String {
    files::text(path).inspect_err(|e| eprintln!("{e:#}")).unwrap_or_default()
}

fn of_debian(folder: &Path, wanted: &BTreeSet<PathBuf>) -> Vec<Installed> {
    let lines = lines_of(wanted, "");
    let mut found: Vec<Installed> = Vec::new();
    let status = std::cell::OnceCell::new();
    for list in files::entries(&folder.join("info"), |name| name.ends_with(".list")) {
        let Some(bytes) = std::fs::read(&list).ok().filter(|bytes| has_any(bytes, &lines)) else { continue };
        let file = files::name(&list);
        // The name of a package for one processor has it after a colon.
        let name = file.trim_end_matches(".list").split(':').next().unwrap_or_default();
        if found.iter().any(|package| package.name == name) {
            continue;
        }
        let status = status.get_or_init(|| read(&folder.join("status")));
        let Some(about) = status.split("\n\n").find(|about| about.lines().any(|line| line.strip_prefix("Package: ") == Some(name))) else { continue };
        let field = |name: &str| about.lines().find_map(|line| line.strip_prefix(name)).map(str::trim);
        // A source with another version stands as `bzip2 (1.0.8)`.
        let base = field("Source:").and_then(|source| source.split(' ').next());
        let package = Installed::of(name, base, field("Version:").unwrap_or_default(), field("Homepage:"));
        found.push(Installed { files: paths(&String::from_utf8_lossy(&bytes), ""), ..package });
    }
    found
}

fn of_arch(folder: &Path, wanted: &BTreeSet<PathBuf>) -> Vec<Installed> {
    let lines = lines_of(wanted, "/");
    let of = |package: PathBuf| {
        let bytes = std::fs::read(package.join("files")).ok().filter(|bytes| has_any(bytes, &lines))?;
        let about = read(&package.join("desc"));
        let field = |name: &str| about.lines().skip_while(|line| *line != name).nth(1);
        let found = Installed::of(field("%NAME%")?, field("%BASE%"), field("%VERSION%")?, field("%URL%"));
        Some(Installed { files: paths(&String::from_utf8_lossy(&bytes), "/"), ..found })
    };
    files::entries(folder, |_| true).into_iter().filter_map(of).collect()
}

fn of_alpine(file: &Path, wanted: &BTreeSet<PathBuf>) -> Vec<Installed> {
    let of = |about: &str| {
        let field = |name: &str| about.lines().find_map(|line| line.strip_prefix(name));
        let mut folder = PathBuf::from("/");
        let mut files = BTreeSet::new();
        for line in about.lines() {
            match line.split_once(':') {
                Some(("F", path)) => folder = Path::new("/").join(path),
                Some(("R", name)) => drop(files.insert(folder.join(name))),
                _ => {}
            }
        }
        let found =
            files.iter().any(|path| wanted.contains(path)).then(|| Installed::of(field("P:").unwrap_or_default(), field("o:"), field("V:").unwrap_or_default(), field("U:")))?;
        Some(Installed { files, ..found })
    };
    read(file).split("\n\n").filter_map(of).collect()
}

fn of_rpm(program: &Path, wanted: &BTreeSet<PathBuf>) -> Vec<Installed> {
    /// How many files one call names.
    const MOST: usize = 500;
    const FIELDS: &str = "%{NAME}\\t%{SOURCERPM}\\t%{VERSION}-%{RELEASE}\\t%{URL}\\t[%{FILENAMES}\\t]\\n";
    let mut found: Vec<Installed> = Vec::new();
    let wanted: Vec<&PathBuf> = wanted.iter().collect();
    for some in wanted.chunks(MOST) {
        // It ends with an error if a file is in no package, and still names the others.
        let done = Command::new(program).args(["-qf", "--qf", FIELDS]).args(some).current_dir("/").stdin(Stdio::null()).output();
        let Ok(done) = done.inspect_err(|e| eprintln!("rpm does not start: {e}")) else { return found };
        for line in String::from_utf8_lossy(&done.stdout).lines() {
            let mut fields = line.split('\t');
            let (Some(name), Some(source), Some(build), Some(url)) = (fields.next(), fields.next(), fields.next(), fields.next()) else { continue };
            if !found.iter().any(|package| package.name == name) {
                // `bzip2-1.0.8-21.fc43.src.rpm`
                let base = source.rsplitn(3, '-').nth(2);
                found.push(Installed { files: fields.filter(|path| !path.is_empty()).map(PathBuf::from).collect(), ..Installed::of(name, base, build, Some(url)) });
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    /// The package of each wanted file as `name base version files`.
    fn found(root: &Path, wanted: &[&str]) -> Vec<String> {
        let wanted = wanted.iter().map(PathBuf::from).collect();
        let shown = |package: Installed| format!("{} {} {} {} {}", package.name, package.base, package.version, package.build, package.files.len());
        Distribution::of(root).owners(&wanted).into_iter().map(shown).collect()
    }

    #[test]
    fn dpkg_names_the_package_of_a_header() {
        let root = Folder::new("c-dpkg");
        root.file("var/lib/dpkg/info/libbz2-dev:amd64.list", "/.\n/usr\n/usr/include\n/usr/include/bzlib.h\n/usr/share/pkgconfig/bzip2.pc\n");
        root.file("var/lib/dpkg/info/libbz2-dev:i386.list", "/usr/include/bzlib.h\n");
        root.file("var/lib/dpkg/info/libboost1.83-dev:amd64.list", "/usr/include/boost/version.hpp\n");
        root.file("var/lib/dpkg/info/other.list", "/usr/include/bzlib.hpp\n");
        let about = |name: &str, source: &str, version: &str| {
            format!("Package: {name}\nStatus: install ok installed\nSource: {source}\nVersion: {version}\nHomepage: https://a.example\n\n")
        };
        root.file(
            "var/lib/dpkg/status",
            &[about("bzip2", "bzip2", "1.0.8-6"), about("libbz2-dev", "bzip2 (1.0.8-6)", "1.0.8-5.1ubuntu0.1"), about("libboost1.83-dev", "boost1.83", "1.83.0-4.2")].concat(),
        );
        assert_eq!(found(&root.0, &["/usr/include/bzlib.h"]), ["libbz2-dev bzip2 1.0.8 1.0.8-5.1ubuntu0.1 5"]);
        assert_eq!(found(&root.0, &["/usr/include/boost/version.hpp"]), ["libboost1.83-dev boost 1.83.0 1.83.0-4.2 1"]);
        assert!(found(&root.0, &["/usr/include/none.h"]).is_empty());
    }

    #[test]
    fn pacman_names_the_package_of_a_header() {
        let root = Folder::new("c-pacman");
        root.file("var/lib/pacman/local/libmpcdec-1:0.1+r475-6/desc", "%NAME%\nlibmpcdec\n\n%VERSION%\n1:0.1+r475-6\n\n%BASE%\nlibmpcdec\n\n%URL%\nhttps://a.example\n");
        root.file("var/lib/pacman/local/libmpcdec-1:0.1+r475-6/files", "%FILES%\nusr/\nusr/include/\nusr/include/mpc/\nusr/include/mpc/mpcdec.h\n\n");
        root.file("var/lib/pacman/local/libmpc-1.4.1-1/desc", "%NAME%\nlibmpc\n\n%VERSION%\n1.4.1-1\n");
        root.file("var/lib/pacman/local/libmpc-1.4.1-1/files", "%FILES%\nusr/include/mpc.h\n");
        root.file("var/lib/pacman/local/ALPM_DB_VERSION", "9\n");
        assert_eq!(found(&root.0, &["/usr/include/mpc.h", "/usr/include/mpc/mpcdec.h"]), ["libmpc libmpc 1.4.1 1.4.1-1 1", "libmpcdec libmpcdec 0.1+r475 1:0.1+r475-6 1"]);
        assert!(found(&root.0, &["/usr/include"]).is_empty(), "a folder is in many packages");
    }

    #[test]
    fn apk_names_the_package_of_a_header() {
        let root = Folder::new("c-apk");
        let text = "C:Q1x=\nP:musl-dev\nV:1.2.5-r9\no:musl\nF:usr\nF:usr/include\nR:stdio.h\n\nP:bzip2-dev\nV:1.0.8-r6\nU:https://a.example\no:bzip2\nF:usr/include\nR:bzlib.h\na:0:0:644\nZ:Q1y=\nF:usr/lib/pkgconfig\nR:bzip2.pc\n\n";
        root.file("lib/apk/db/installed", text);
        assert_eq!(found(&root.0, &["/usr/include/bzlib.h"]), ["bzip2-dev bzip2 1.0.8 1.0.8-r6 2"]);
        assert_eq!(found(&root.0, &["/usr/include/stdio.h"]), ["musl-dev musl 1.2.5 1.2.5-r9 1"]);
    }

    #[test]
    fn a_version_loses_what_the_distribution_adds() {
        for (build, version) in [
            ("1.0.8-6", "1.0.8"),
            ("2:9.1-r3", "9.1"),
            ("1.2", "1.2"),
            ("1.0.8-5.1ubuntu0.1", "1.0.8"),
            ("2.3-rc1-4", "2.3-rc1"),
            ("2.9.14+dfsg-1.3", "2.9.14"),
            ("1:1.3.dfsg+really1.3.1-1", "1.3.1"),
            ("9.1.0+ds1-2", "9.1.0"),
            ("6.5+20250216-2", "6.5+20250216"),
        ] {
            assert_eq!(upstream(build), version);
        }
        let base = |base: &str, build: &str| Installed::of("p", Some(base), build, None).base;
        assert_eq!(
            [base("boost1.83", "1.83.0-4"), base("sqlite3", "3.46-1"), base("glib2.0", "2.84.1-1"), base("gtk4", "4.18-1"), base("", "1")],
            ["boost", "sqlite3", "glib2.0", "gtk4", "p"]
        );
    }
}
