//! The libraries of the system: which headers belong to one library. Hundreds of libraries share a
//! folder such as `/usr/include`, and no file of the C world says which header is whose. This module owns
//! the rule. A library has the folder that it alone adds to the search path, and in a shared folder it has
//! the headers with its own name. If two libraries can have a file, or none, it is in no entry.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::content;
use super::pkgconfig::Package;
use super::sources::{self, Include};
use super::standard;
use crate::exact::Exact;
use crate::{files, strings};
use scratchcrew_index::index::provider::Library;

/// Folders of the C library and of the Linux kernel in `/usr/include`. No library of the system has them,
/// also if its name starts like one.
const OF_SYSTEM: [&str; 34] = [
    "arpa",
    "asm",
    "asm-generic",
    "bits",
    "c++",
    "drm",
    "finclude",
    "gnu",
    "linux",
    "misc",
    "mtd",
    "mtd-user",
    "net",
    "netash",
    "netatalk",
    "netax25",
    "neteconet",
    "netinet",
    "netipx",
    "netiucv",
    "netpacket",
    "netrom",
    "netrose",
    "nfs",
    "protocols",
    "rdma",
    "regulator",
    "regulatory",
    "rpc",
    "scsi",
    "sound",
    "sys",
    "video",
    "xen",
];

/// The headers of one library.
#[derive(Debug, Clone, PartialEq)]
struct Owner {
    package: Package,
    /// Other libraries of the same version with the same headers.
    others: BTreeSet<String>,
    /// Its folders and its single files.
    paths: BTreeSet<PathBuf>,
}

/// How well a name fits. The first kind that a path has decides, so that a guess never takes a file from
/// a library with exactly this name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    /// `sqlite3.h` for `sqlite3`, and `curl/` for `libcurl`.
    Name,
    /// `yaml.h` for `yaml-0.1`, and `zstd.h` for a library that links `-lzstd`.
    Close,
    /// `nlohmann/` for `nlohmann_json`, and `expat_config.h` for `expat`.
    Start,
}

/// The name without a version at its end: `sqlite` for `sqlite3`, `yaml` for `yaml-0.1`.
fn unversioned(name: &str) -> &str {
    name.trim_end_matches(|c: char| c.is_ascii_digit() || "._-".contains(c))
}

/// The name without a version that stands apart: `pcre2` for `pcre2-8`, and `sqlite3` stays.
fn without_suffix(name: &str) -> &str {
    let start = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    start.strip_suffix(['-', '_']).unwrap_or(name)
}

/// The name as headers have it, without `lib` at its start.
fn bare(name: &str) -> &str {
    name.strip_prefix("lib").filter(|rest| !rest.is_empty()).unwrap_or(name)
}

fn plain(name: &str) -> String {
    bare(unversioned(name)).to_lowercase()
}

/// The names that a package can have that a folder of headers is named after, such as `dbus` for
/// `dbus-1.0` and `glib` for `glib-2.0/include`.
fn names_of(folder: &Path) -> Vec<String> {
    folder.iter().rev().take(2).map(|part| plain(&part.to_string_lossy())).filter(|name| !name.is_empty()).collect()
}

fn is_folder_of(folder: &Path, package: &Package) -> bool {
    names_of(folder).contains(&plain(&package.name))
}

/// The words that the headers of a package can have as their name, best first.
fn words(package: &Package) -> Vec<(Fit, String)> {
    let names = [package.name.as_str(), bare(&package.name)];
    let close = names.iter().flat_map(|name| [without_suffix(name), unversioned(name)]).map(|word| (Fit::Close, word));
    let words = names.iter().map(|name| (Fit::Name, *name)).chain(close);
    // A short name such as `z` or `m` says too little.
    words.filter(|(_, word)| word.len() > 1).map(|(fit, word)| (fit, word.to_string())).collect()
}

/// The paths in the shared `folder` that the names of the package claim. A folder that has only the start
/// of its name is a guess, so it counts only if nothing else fits. A package can link another one, and the
/// headers of that one have a name of `names`.
fn claims(folder: &Path, entries: &[String], package: &Package, names: &BTreeSet<&str>) -> Vec<(Fit, PathBuf)> {
    let words = words(package);
    let exact = |text: &str| words.iter().find(|(_, word)| word == text).map(|(fit, _)| *fit);
    let is_start = |text: &str, word: &str| word.len() > 2 && text.strip_prefix(word).is_some_and(|rest| rest.starts_with(['-', '_']));
    let fit = |entry: &String| match sources::HEADERS.iter().find_map(|end| entry.strip_suffix(end)) {
        _ if OF_SYSTEM.contains(&entry.as_str()) || standard::is_name(entry) => None,
        Some(stem) => {
            let linked = || package.links.iter().filter(|link| !names.contains(link.as_str())).any(|link| link == stem || without_suffix(link) == stem).then_some(Fit::Close);
            exact(stem).or_else(linked).or_else(|| words.iter().any(|(_, word)| is_start(stem, word)).then_some(Fit::Start))
        }
        None => exact(entry),
    };
    let found: Vec<(Fit, PathBuf)> = entries.iter().filter_map(|entry| fit(entry).map(|fit| (fit, folder.join(entry)))).collect();
    if !found.is_empty() {
        return found;
    }
    let starts = |entry: &&String| !OF_SYSTEM.contains(&entry.as_str()) && words.iter().any(|(_, word)| is_start(word, entry)) && folder.join(entry).is_dir();
    entries.iter().filter(starts).map(|entry| (Fit::Start, folder.join(entry))).collect()
}

/// The library that has a path, of all that claim it, and the names of its other parts. None if they are
/// no parts of one library, as parts have one version.
fn one<'a>(claimants: &[&'a Package], path: &Path) -> Option<(&'a Package, BTreeSet<String>)> {
    let named: Vec<&Package> = claimants.iter().copied().filter(|p| is_folder_of(path, p)).collect();
    let able = if named.is_empty() { claimants } else { &named };
    let main = able.iter().copied().min_by_key(|p| (p.name.len(), p.name.as_str()))?;
    let others = claimants.iter().filter(|p| p.version == main.version && p.name != main.name).map(|p| p.name.clone()).collect();
    able.iter().all(|p| p.version == main.version).then_some((main, others))
}

/// The headers of all libraries of the system.
pub(super) struct System {
    owners: Vec<Owner>,
    /// The folders of headers that many libraries share.
    shared: Vec<PathBuf>,
}

/// What each path is, by the libraries that claim it.
type Claims<'a> = BTreeMap<PathBuf, Vec<(Fit, &'a Package)>>;

impl System {
    /// `shared`: the folders that the compiler searches by itself, without its own ones.
    pub(super) fn of(packages: &[Package], shared: &[PathBuf]) -> System {
        let mut folders: BTreeMap<PathBuf, Vec<&Package>> = BTreeMap::new();
        for package in packages {
            for folder in package.includes.iter().filter_map(|folder| folder.canonicalize().ok()).collect::<BTreeSet<_>>() {
                folders.entry(folder).or_default().push(package);
            }
        }
        let all: BTreeSet<String> = packages.iter().map(|package| plain(&package.name)).collect();
        let mut system = System { owners: Vec::new(), shared: shared.to_vec() };
        let mut shares: Vec<(PathBuf, Vec<&Package>)> = Vec::new();
        for (folder, claimants) in folders {
            // The folder of a prefix, such as `/usr`, holds no headers itself.
            if !shared.contains(&folder) && shared.iter().any(|other| other.starts_with(&folder)) {
                continue;
            }
            // A folder with the name of a library that does not add it is not of another one alone.
            let is_foreign = !claimants.iter().any(|p| is_folder_of(&folder, p)) && names_of(&folder).iter().any(|name| all.contains(name));
            match one(&claimants, &folder).filter(|_| !is_foreign && !shared.contains(&folder)) {
                Some((main, others)) => system.add(main, others, folder),
                None => shares.push((folder, claimants)),
            }
        }
        let names: BTreeSet<&str> = packages.iter().flat_map(|package| [package.name.as_str(), bare(&package.name)]).collect();
        for (folder, claimants) in shares {
            let entries: Vec<String> = files::entries(&folder, |_| true).iter().map(|entry| files::name(entry)).collect();
            let mut claimed = Claims::new();
            for package in claimants {
                claims(&folder, &entries, package, &names).into_iter().for_each(|(fit, path)| claimed.entry(path).or_default().push((fit, package)));
            }
            system.share(claimed);
            if !system.shared.contains(&folder) {
                system.shared.push(folder);
            }
        }
        system.follow();
        system
    }

    fn add(&mut self, package: &Package, others: BTreeSet<String>, path: PathBuf) {
        match self.owners.iter_mut().find(|owner| owner.package.name == package.name) {
            Some(owner) => {
                owner.others.extend(others);
                owner.paths.insert(path);
            }
            None => self.owners.push(Owner { package: package.clone(), others, paths: BTreeSet::from([path]) }),
        }
    }

    fn share(&mut self, claimed: Claims) {
        for (path, claims) in claimed {
            let best = claims.iter().map(|(fit, _)| *fit).min();
            let claimants: Vec<&Package> = claims.iter().filter(|(fit, _)| Some(*fit) == best).map(|(_, package)| *package).collect();
            // A folder that a library adds to the search path is known already.
            if !self.owners.iter().any(|owner| owner.paths.contains(&path))
                && let Some((main, others)) = one(&claimants, &path)
            {
                self.add(main, others, path);
            }
        }
    }

    /// Adds the headers that the single headers of a library include and that no library claims, such as
    /// `zconf.h` for `zlib.h`. An include in angle brackets counts only with the name of the library.
    fn follow(&mut self) {
        let mut open: Vec<(usize, PathBuf)> =
            self.owners.iter().enumerate().flat_map(|(at, owner)| owner.paths.iter().filter(|p| p.is_file()).map(move |p| (at, p.clone()))).collect();
        while let Some((at, file)) = open.pop() {
            for include in sources::included_by(&file) {
                let Some(owner) = self.owners.get(at) else { continue };
                let is_near = include.quoted || words(&owner.package).iter().any(|(_, word)| word.len() > 2 && include.path.starts_with(word.as_str()));
                let folders = file.parent().filter(|_| include.quoted).into_iter().chain(self.shared.iter().map(PathBuf::as_path));
                let Some(next) = folders.filter_map(|folder| standard::resolve(folder, &include.path)).next().filter(|_| is_near) else { continue };
                if self.owner(&next).is_none() && !standard::is_name(&include.path) && !self.is_of_system(&next) {
                    if let Some(owner) = self.owners.get_mut(at) {
                        owner.paths.insert(next.clone());
                    }
                    open.push((at, next));
                }
            }
        }
    }

    /// True for a header in a folder of the C library or of the kernel.
    fn is_of_system(&self, file: &Path) -> bool {
        let first = |folder: &PathBuf| file.strip_prefix(folder).ok().and_then(|path| path.iter().next()).map(|part| part.to_string_lossy().into_owned());
        self.shared.iter().filter_map(first).any(|first| OF_SYSTEM.contains(&first.as_str()))
    }

    /// The one library that has a file: the one with the longest path.
    fn owner(&self, file: &Path) -> Option<&Owner> {
        let depth = |owner: &Owner| owner.paths.iter().filter(|path| file.starts_with(path)).map(|path| path.components().count()).max();
        self.owners.iter().filter_map(|owner| depth(owner).map(|depth| (depth, owner))).max_by_key(|(depth, _)| *depth).map(|(_, owner)| owner)
    }

    /// The libraries whose headers a project includes. `includes` are the folders that its build names, in
    /// their order. Without them, a header counts only if one library alone has it.
    pub(super) fn used(&self, wanted: &BTreeSet<Include>, includes: Option<&[PathBuf]>) -> Vec<Library> {
        let mut used: BTreeSet<&str> = BTreeSet::new();
        let own: Vec<PathBuf> = self.owners.iter().flat_map(|owner| owner.paths.iter().filter(|path| path.is_dir()).cloned()).collect();
        for include in wanted {
            let first = |folders: &[PathBuf]| folders.iter().find_map(|folder| standard::resolve(folder, &include.path));
            let owner = match includes {
                Some(folders) => first(folders).or_else(|| first(&self.shared)).and_then(|file| self.owner(&file)),
                None => match first(&self.shared) {
                    Some(file) => self.owner(&file),
                    None => {
                        let mut owners =
                            own.iter().filter_map(|folder| standard::resolve(folder, &include.path)).filter_map(|file| self.owner(&file)).map(|owner| owner.package.name.as_str());
                        let one = owners.next().filter(|first| owners.all(|other| other == *first));
                        self.owners.iter().find(|owner| Some(owner.package.name.as_str()) == one)
                    }
                },
            };
            used.extend(owner.map(|owner| owner.package.name.as_str()));
        }
        self.owners.iter().filter(|owner| used.contains(owner.package.name.as_str())).filter_map(|owner| self.library(owner)).collect()
    }

    /// The entry of a library, without the folders below its own that belong to another library.
    fn library(&self, owner: &Owner) -> Option<Library> {
        let foreign: BTreeSet<&PathBuf> = self.owners.iter().filter(|other| other.package.name != owner.package.name).flat_map(|other| &other.paths).collect();
        let mut paths: BTreeSet<PathBuf> = BTreeSet::new();
        for path in &owner.paths {
            let is_mixed = foreign.iter().any(|other| *other != path && other.starts_with(path));
            let entries = if is_mixed { files::entries(path, |_| true) } else { vec![path.clone()] };
            paths.extend(entries.into_iter().filter(|entry| !is_mixed || !foreign.iter().any(|other| other.starts_with(entry))));
        }
        paths = paths.iter().filter(|path| !paths.iter().any(|other| other != *path && path.starts_with(other))).cloned().collect();
        let mut source = paths.first()?.clone();
        while !paths.iter().all(|path| path.starts_with(&source)) || !source.is_dir() {
            source = source.parent()?.to_path_buf();
        }
        let parts = paths.iter().filter_map(|path| path.strip_prefix(&source).ok()).filter(|part| !part.as_os_str().is_empty()).map(Path::to_path_buf).collect();
        let Package { name, version, .. } = &owner.package;
        let version = if version.is_empty() { "unknown" } else { version };
        // The same version in another prefix can have other headers.
        let marked = content::digest(&source, &headers(&paths)).map(|digest| Exact::of_files(version, &digest, false).version).inspect_err(|e| eprintln!("{name}: {e:#}")).ok()?;
        // A part with headers of its own has its own entry.
        let has_entry = |other: &String| self.owners.iter().any(|owner| owner.package.name == *other);
        let mut names: BTreeSet<String> = owner.others.iter().filter(|other| !has_entry(other)).cloned().collect();
        names.extend(owner.paths.iter().map(|path| files::name(path)).filter(|other| other != name && other != "include"));
        Some(Library {
            ecosystem: super::ECOSYSTEM.into(),
            name: name.clone(),
            version: format!("{marked}-signatures"),
            direct: true,
            signatures: true,
            source: Some(source),
            parts,
            include: strings(&sources::HEADERS),
            names: names.into_iter().collect(),
            ..Default::default()
        })
    }
}

/// The headers in `paths`, which are files and folders.
fn headers(paths: &BTreeSet<PathBuf>) -> Vec<PathBuf> {
    let below = |path: &PathBuf| if path.is_dir() { files::find(path, &[], usize::MAX, &sources::is_header).unwrap_or_default() } else { vec![path.clone()] };
    paths.iter().flat_map(below).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_index::index::provider::without_mark;
    use scratchcrew_testing::Folder;

    /// Packages from `name version folders links`, with the folders below `usr` of the test.
    fn packages(root: &Path, list: &[(&str, &str, &str, &str)]) -> Vec<Package> {
        let words = |text: &str| text.split_whitespace().map(String::from).collect::<Vec<_>>();
        let of = |(name, version, folders, links): &(&str, &str, &str, &str)| Package {
            name: name.to_string(),
            version: version.to_string(),
            url: None,
            includes: words(folders).iter().map(|folder| root.join(folder)).collect(),
            links: words(links),
        };
        list.iter().map(of).collect()
    }

    /// The version without the mark of the content.
    fn plain_version(version: &str) -> String {
        let (rest, end) = version.rsplit_once('-').unwrap();
        format!("{}-{end}", without_mark(rest))
    }

    /// The names of the libraries that a program with these includes uses, each with its files.
    fn used(root: &Folder, list: &[(&str, &str, &str, &str)], wanted: &[&str], includes: Option<&[&str]>) -> Vec<String> {
        let base = root.0.canonicalize().unwrap();
        let system = System::of(&packages(&base, list), &[base.join("inc")]);
        let wanted = wanted.iter().map(|path| Include { path: path.to_string(), quoted: false }).collect();
        let includes: Option<Vec<PathBuf>> = includes.map(|folders| folders.iter().map(|folder| base.join(folder)).collect());
        let shown = |library: Library| {
            let source = library.source.unwrap();
            let source = source.strip_prefix(&base).unwrap().display().to_string();
            let parts: Vec<String> = library.parts.iter().map(|part| part.display().to_string()).collect();
            format!("{} {} {source}[{}] {}", library.name, plain_version(&library.version), parts.join(" "), library.names.join(" ")).trim_end().to_string()
        };
        let mut shown: Vec<String> = system.used(&wanted, includes.as_deref()).into_iter().map(shown).collect();
        shown.sort();
        shown
    }

    fn files(paths: &[&str]) -> Folder {
        let root = Folder::new("c-system");
        paths.iter().for_each(|path| drop(root.file(path, "")));
        root
    }

    #[test]
    fn a_library_of_a_shared_folder_gets_the_headers_with_its_name() {
        let root = files(&[
            "inc/curl/curl.h",
            "inc/yaml.h",
            "inc/pcre2.h",
            "inc/expat.h",
            "inc/expat_config.h",
            "inc/nlohmann/json.hpp",
            "inc/bzlib.h",
            "inc/elf.h",
            "inc/net/if.h",
            "inc/shop.h",
        ]);
        let list = [
            ("libcurl", "8", "inc", "curl"),
            ("yaml-0.1", "0.2", "inc", "yaml"),
            ("libpcre2-8", "10", "inc", "pcre2-8"),
            ("expat", "2", "inc", "expat"),
            ("nlohmann_json", "3", "inc", ""),
            ("bzip2", "1", "inc", "bz2"),
            ("libelf", "0", "inc", "elf"),
            ("net-shop", "5", "inc", "shop"),
        ];
        let wanted = ["curl/curl.h", "yaml.h", "pcre2.h", "expat.h", "nlohmann/json.hpp", "bzlib.h", "elf.h", "net/if.h", "shop.h", "none.h"];
        let expected = [
            "libcurl 8-signatures inc/curl[] curl",
            "yaml-0.1 0.2-signatures inc[yaml.h] yaml.h",
            "libpcre2-8 10-signatures inc[pcre2.h] pcre2.h",
            "expat 2-signatures inc[expat.h expat_config.h] expat.h expat_config.h",
            "nlohmann_json 3-signatures inc/nlohmann[] nlohmann",
            "net-shop 5-signatures inc[shop.h] shop.h",
        ];
        let mut expected = expected.map(String::from);
        expected.sort();
        for includes in [None, Some([].as_slice())] {
            let found = used(&root, &list, &wanted, includes);
            assert_eq!(found, expected, "bzip2, the C library and the kernel stay out");
        }
    }

    #[test]
    fn a_header_that_two_libraries_can_have_is_of_none() {
        let root = files(&["inc/shop.h", "inc/shop-extra.h", "inc/png.h", "inc/GL/gl.h", "inc/GL/one.h"]);
        // Parts of one library have one version.
        let list = |second| [("shop-1", "1", "inc", ""), ("shop-2", second, "inc", "")];
        assert_eq!(used(&root, &list("1"), &["shop.h"], None), ["shop-1 1-signatures inc[shop-extra.h shop.h] shop-2 shop-extra.h shop.h"]);
        assert!(used(&root, &list("2"), &["shop.h"], None).is_empty());
        // The exact name comes before a guess.
        let list = [("shop", "1", "inc", ""), ("libshop-extra", "2", "inc", "")];
        assert_eq!(used(&root, &list, &["shop.h", "shop-extra.h"], None), ["libshop-extra 2-signatures inc[shop-extra.h] shop-extra.h", "shop 1-signatures inc[shop.h] shop.h"]);
        // A library links another one, whose header is not its own.
        assert!(used(&root, &[("viewer", "1", "inc", "viewer png"), ("libpng", "2", "gone", "png")], &["png.h"], None).is_empty());
        // A folder with the name of another library.
        assert!(used(&root, &[("one", "1", "inc/GL", ""), ("gl", "2", "inc", "")], &["GL/gl.h"], None).is_empty());
    }

    #[test]
    fn a_library_with_its_own_folders_has_them_whole() {
        let root = files(&["inc/glib-2.0/glib.h", "lib/glib-2.0/include/config.h", "inc/qt/QtCore/qstring.h", "inc/qt/QtGui/qicon.h", "inc/qt/qt.h", "inc/et/com_err.h"]);
        let list = [
            ("glib-2.0", "2", "inc/glib-2.0 lib/glib-2.0/include", ""),
            ("gio-2.0", "2", "inc/glib-2.0", ""),
            ("Qt6Core", "6", "inc/qt inc/qt/QtCore", ""),
            ("Qt6Gui", "6", "inc/qt inc/qt/QtGui", ""),
            ("com_err", "1", "inc/et", ""),
            // The folder of the prefix is no folder of headers.
            ("wide", "9", ".", ""),
        ];
        let found = used(&root, &list, &["glib.h", "qstring.h", "qt/QtGui/qicon.h", "com_err.h"], None);
        assert_eq!(
            found,
            [
                "Qt6Core 6-signatures inc/qt/QtCore[] QtCore",
                "Qt6Gui 6-signatures inc/qt[QtGui qt.h] QtGui qt",
                "com_err 1-signatures inc/et[] et",
                "glib-2.0 2-signatures [inc/glib-2.0 lib/glib-2.0/include] gio-2.0",
            ]
        );
    }

    #[test]
    fn the_folders_of_the_build_say_which_of_two_versions_counts() {
        let root = files(&["inc/gtk-3.0/gtk/gtk.h", "inc/gtk-4.0/gtk/gtk.h", "inc/fmt/core.h", "own/fmt/core.h"]);
        let list = [("gtk+-3.0", "3", "inc/gtk-3.0", ""), ("gtk4", "4", "inc/gtk-4.0", ""), ("fmt", "9", "inc", "")];
        let found = |wanted, includes| used(&root, &list, &[wanted], includes);
        assert!(found("gtk/gtk.h", None).is_empty());
        assert!(found("gtk/gtk.h", Some(&[])).is_empty(), "no folder of the build has it");
        assert_eq!(found("gtk/gtk.h", Some(&["inc/gtk-4.0"])), ["gtk4 4-signatures inc/gtk-4.0[] gtk-4.0"]);
        assert_eq!(found("fmt/core.h", None), ["fmt 9-signatures inc/fmt[]"]);
        assert!(found("fmt/core.h", Some(&["own"])).is_empty(), "the build has its own version");
    }

    #[test]
    fn a_single_header_brings_what_it_includes_and_no_library_has() {
        let root = files(&["inc/zconf.h", "inc/stdio.h", "inc/linux/x.h", "inc/other.h", "inc/shop-more/a.h", "inc/far/b.h"]);
        root.file(
            "inc/shop.h",
            "#include \"zconf.h\"\n#include \"linux/x.h\"\n#include \"other.h\"\n#include <stdio.h>\n#include <shop-more/a.h>\n#include <far/b.h>\n#include \"../out.h\"\n",
        );
        let list = [("shop", "1", "inc", ""), ("other", "2", "inc", "")];
        assert_eq!(used(&root, &list, &["shop.h"], None), ["shop 1-signatures inc[shop-more/a.h shop.h zconf.h] a.h shop.h zconf.h"]);
    }
}
