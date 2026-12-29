//! The libraries of the system: which headers belong to one library. Hundreds of libraries share a
//! folder such as `/usr/include`. This module owns the rule. The package database of the distribution
//! decides. For a header without a package, only names are left: a library has the folder that it alone adds to the search path, and in a shared folder it has
//! the headers with its own name. If two libraries can have a file, or none, it is in no entry.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::distribution::{Distribution, Installed};
use super::pkgconfig::Package;
use super::sources::{self, Include};
use super::standard;
use crate::content;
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

/// Headers that only the package of the C library, or of the kernel, has.
const OF_BASE: [&str; 2] = ["stdio.h", "linux/types.h"];

/// A library that a project uses, with its address.
pub(super) struct Used {
    pub(super) library: Library,
    pub(super) url: Option<String>,
}

impl Used {
    pub(super) fn names(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.library.name).chain(&self.library.names)
    }
}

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

/// True if two package managers can mean one library by the names, such as `glib` and `glib-2.0`, or `sdl` and `sdl2`.
pub(super) fn is_same_name(one: &str, other: &str) -> bool {
    let name = |name: &str| {
        let whole = name.to_lowercase().replace('_', "-");
        let short = unversioned(bare(&whole)).trim_end_matches(['+', '-']).to_string();
        // `x264` and `x265` differ only in the number.
        if short.len() < 3 { whole } else { short }
    };
    name(one) == name(other)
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

/// True if one of the headers `single` includes a header of `folder` beside them, or the other way round.
/// Two libraries can have one name, such as `mpc.h` for numbers and `mpc/` for music.
fn are_connected(single: &[PathBuf], folder: &Path) -> bool {
    let start = format!("{}/", files::name(folder));
    let names: BTreeSet<String> = single.iter().map(|file| files::name(file)).collect();
    let within = files::find(folder, &[], usize::MAX, &sources::is_header).unwrap_or_default();
    single.iter().any(|file| sources::included_by(file).iter().any(|include| include.path.starts_with(&start)))
        || within.iter().any(|file| sources::included_by(file).iter().any(|include| names.contains(include.path.trim_start_matches("../"))))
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
    let mut found: Vec<(Fit, PathBuf)> = entries.iter().filter_map(|entry| fit(entry).map(|fit| (fit, folder.join(entry)))).collect();
    let (below, single): (Vec<PathBuf>, Vec<PathBuf>) = found.iter().map(|(_, path)| path.clone()).partition(|path| path.is_dir());
    found.retain(|(_, path)| single.is_empty() || !below.contains(path) || are_connected(&single, path));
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
    packages: Vec<Package>,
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
        let mut system = System { packages: packages.to_vec(), owners: Vec::new(), shared: shared.to_vec() };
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

    /// The file that a project gets for an include. `includes` are the folders that its build names, in their
    /// order. Without them, a header counts only if one library alone has it.
    fn file(&self, include: &Include, includes: Option<&[PathBuf]>, own: &[PathBuf]) -> Option<PathBuf> {
        let first = |folders: &[PathBuf]| folders.iter().find_map(|folder| standard::resolve(folder, &include.path));
        if let Some(folders) = includes.filter(|_| include.is_next) {
            // The first one is the wrapper with this line, if the build names its folder.
            let behind = folders.iter().filter_map(|folder| standard::resolve(folder, &include.path)).nth(1);
            return behind.or_else(|| first(&self.shared)).or_else(|| first(folders));
        }
        if let Some(folders) = includes {
            return first(folders).or_else(|| first(&self.shared));
        }
        first(&self.shared).or_else(|| {
            let name = |file: &PathBuf| self.owner(file).map(|owner| owner.package.name.as_str());
            let mut files = own.iter().filter_map(|folder| standard::resolve(folder, &include.path)).filter(|file| name(file).is_some());
            let found = files.next()?;
            files.all(|other| name(&other) == name(&found)).then_some(found)
        })
    }

    /// The libraries whose headers a project includes. The database of the distribution says which package has
    /// a header. The names of the files decide only for a header that is in no package.
    pub(super) fn used(&self, wanted: &BTreeSet<Include>, includes: Option<&[PathBuf]>, distribution: &Distribution) -> Vec<Used> {
        let own: Vec<PathBuf> = self.owners.iter().flat_map(|owner| owner.paths.iter().filter(|path| path.is_dir()).cloned()).collect();
        let found: BTreeSet<PathBuf> = wanted.iter().filter(|include| !standard::is_name(&include.path)).filter_map(|include| self.file(include, includes, &own)).collect();
        // The packages of the C library and of the kernel.
        let system: BTreeSet<PathBuf> = self.shared.iter().flat_map(|folder| OF_BASE.iter().filter_map(|name| standard::resolve(folder, name))).collect();
        let packages = distribution.owners(&found.union(&system).cloned().collect());
        let has = |package: &Installed, file: &PathBuf| package.files.contains(file) || file.canonicalize().is_ok_and(|real| package.files.contains(&real));
        let is_system = |package: &Installed| system.iter().any(|file| has(package, file));
        let mut used: Vec<Used> = packages.iter().filter(|package| !is_system(package)).filter_map(|package| self.installed(package)).collect();
        let without: BTreeSet<&str> =
            found.iter().filter(|file| !packages.iter().any(|package| has(package, file))).filter_map(|file| self.owner(file)).map(|owner| owner.package.name.as_str()).collect();
        let owners = self.owners.iter().filter(|owner| without.contains(owner.package.name.as_str()));
        used.extend(owners.filter_map(|owner| Some(Used { library: self.library(owner, distribution)?, url: owner.package.url.clone() })));
        used.sort_by(|a, b| a.library.name.cmp(&b.library.name));
        // The folder of one library can have the name of another one.
        let names: BTreeSet<String> = used.iter().map(|used| used.library.name.clone()).collect();
        used.iter_mut().for_each(|used| used.library.names.retain(|name| !names.contains(name)));
        used
    }

    /// The entry of a package of the distribution. It has the name of its file for pkg-config, and else the
    /// one of its sources, as the package itself can be `libbz2-dev`, `bzip2-devel` or `bzip2`.
    fn installed(&self, package: &Installed) -> Option<Used> {
        let is_of = |file: &&PathBuf, name: &str| file.extension().is_some_and(|end| end == "pc") && file.file_stem().is_some_and(|stem| stem.to_string_lossy() == name);
        let mut parts: Vec<&Package> = self.packages.iter().filter(|part| package.files.iter().any(|file| is_of(&file, &part.name))).collect();
        parts.sort_by_key(|part| (plain(&part.name) != plain(&package.base), part.name.len(), part.name.clone()));
        // Another project can stand in for a library, such as `zlib-ng` for `zlib`. The version is that of the package,
        // so its name counts if the file for pkg-config has another version.
        let main = parts.first().filter(|part| plain(&part.name) == plain(&package.base) || parts.len() == 1 && part.version == package.version);
        let name = main.map_or(&package.base, |part| &part.name);
        // The file for pkg-config can have an old version that nobody changed, or the one of the interface.
        let version = &package.version;
        let url = main.and_then(|part| part.url.clone()).or_else(|| package.url.clone());
        // A file of pkg-config can name the folder of the whole prefix.
        let own = parts.iter().flat_map(|part| &part.includes).filter(|folder| !self.shared.iter().any(|shared| shared.starts_with(folder)));
        let folders: Vec<&PathBuf> = self.shared.iter().chain(own).collect();
        let is_header = |file: &&PathBuf| sources::is_header(&files::name(file)) || sources::has_no_ending(file);
        let named = package.files.iter().filter(|file| folders.iter().any(|folder| file.starts_with(folder))).filter(is_header).filter(|file| file.is_file());
        let (with_ending, others): (Vec<PathBuf>, Vec<PathBuf>) = named.cloned().partition(|file| !sources::has_no_ending(file));
        let headers: BTreeSet<PathBuf> = with_ending.into_iter().chain(sources::without_ending(others)).collect();
        let names = parts.iter().map(|part| &part.name).chain([&package.name, &package.base]).filter(|other| *other != name).cloned().collect();
        let owner = Owner { package: Package { name: name.clone(), version: version.clone(), ..Package::default() }, others: names, paths: whole_folders(&headers, &self.shared) };
        // Its build number names the content of the package. Some have more than ten thousand headers.
        let state = format!("{} {}", package.name, package.build);
        Some(Used { library: entry(&owner, owner.others.clone(), &owner.paths, Some(&state))?, url })
    }

    /// The entry of a library, without the folders below its own that belong to another library and without
    /// the headers of a package of the distribution.
    fn library(&self, owner: &Owner, distribution: &Distribution) -> Option<Library> {
        let foreign: BTreeSet<&PathBuf> = self.owners.iter().filter(|other| other.package.name != owner.package.name).flat_map(|other| &other.paths).collect();
        let mut paths: BTreeSet<PathBuf> = BTreeSet::new();
        for path in &owner.paths {
            let is_mixed = foreign.iter().any(|other| *other != path && other.starts_with(path));
            let entries = if is_mixed { files::entries(path, |_| true) } else { vec![path.clone()] };
            paths.extend(entries.into_iter().filter(|entry| !is_mixed || !foreign.iter().any(|other| other.starts_with(entry))));
        }
        let all: BTreeSet<PathBuf> = headers(&paths).into_iter().collect();
        let packages = distribution.owners(&all);
        if !packages.is_empty() {
            paths = whole_folders(&all.into_iter().filter(|file| !packages.iter().any(|package| package.files.contains(file))).collect(), &self.shared);
        }
        // A part with headers of its own has its own entry.
        let has_entry = |other: &String| self.owners.iter().any(|owner| owner.package.name == *other);
        entry(owner, owner.others.iter().filter(|other| !has_entry(other)).cloned().collect(), &paths, None)
    }
}

/// The entry of a library with the headers in `paths`. `state` names their content, if it is known.
fn entry(owner: &Owner, mut names: BTreeSet<String>, paths: &BTreeSet<PathBuf>, state: Option<&str>) -> Option<Library> {
    let paths: BTreeSet<PathBuf> = paths.iter().filter(|path| !paths.iter().any(|other| other != *path && path.starts_with(other))).cloned().collect();
    let mut source = paths.first()?.clone();
    while !paths.iter().all(|path| path.starts_with(&source)) || !source.is_dir() {
        source = source.parent()?.to_path_buf();
    }
    let below = |path: &PathBuf| path.strip_prefix(&source).ok().filter(|part| !part.as_os_str().is_empty()).map(Path::to_path_buf);
    let Package { name, version, .. } = &owner.package;
    let version = if version.is_empty() { "unknown" } else { version };
    let headers = headers(&paths);
    // The same version in another prefix can have other headers.
    let digest = match state {
        Some(state) => content::digest_of_state(state, &headers),
        None => content::digest(&source, &headers),
    };
    let marked = digest.map(|digest| Exact::of_files(version, &digest, false).version).inspect_err(|e| eprintln!("{name}: {e:#}")).ok()?;
    names.extend(owner.paths.iter().map(|path| files::name(path)).filter(|other| other != name && other != "include"));
    Some(Library {
        ecosystem: super::ECOSYSTEM.into(),
        name: name.clone(),
        version: format!("{marked}-signatures"),
        direct: true,
        signatures: true,
        parts: paths.iter().filter_map(below).collect(),
        include: strings(&sources::HEADERS),
        languages: sources::cpp(headers.iter().filter(|header| sources::has_no_ending(header)).filter_map(below).collect()),
        names: names.into_iter().collect(),
        source: Some(source),
        ..Default::default()
    })
}

/// The headers in `paths`, which are files and folders.
fn headers(paths: &BTreeSet<PathBuf>) -> Vec<PathBuf> {
    let below = |path: &PathBuf| match path.is_dir() {
        true => files::find(path, &[], usize::MAX, &|name| sources::is_header(name) || !name.contains('.')).unwrap_or_default(),
        false => vec![path.clone()],
    };
    let (without, mut found): (Vec<PathBuf>, Vec<PathBuf>) = paths.iter().flat_map(below).partition(|file| sources::has_no_ending(file));
    found.extend(sources::without_ending(without));
    found.sort();
    found
}

/// The headers `wanted` as the folders that hold only such headers, and as single files. No folder of `shared`
/// counts as one, also if one library has all of its headers today.
fn whole_folders(wanted: &BTreeSet<PathBuf>, shared: &[PathBuf]) -> BTreeSet<PathBuf> {
    /// Adds the paths below `folder` to `found`. True if each header there is wanted.
    fn visit(folder: &Path, wanted: &BTreeSet<PathBuf>, shared: &[PathBuf], found: &mut BTreeSet<PathBuf>) -> bool {
        let mut own = BTreeSet::new();
        let mut is_whole = !shared.iter().any(|other| other == folder);
        for path in files::entries(folder, |name| !name.starts_with('.')) {
            if path.is_dir() {
                is_whole &= !path.is_symlink() && visit(&path, wanted, shared, &mut own);
            } else if wanted.contains(&path) {
                own.insert(path);
            } else {
                is_whole &= !sources::is_header(&files::name(&path)) && sources::without_ending([path]).is_empty();
            }
        }
        if is_whole && !own.is_empty() {
            own = BTreeSet::from([folder.to_path_buf()]);
        }
        found.append(&mut own);
        is_whole
    }
    let top = |file: &PathBuf| {
        let base = shared.iter().filter(|folder| file.starts_with(folder)).max_by_key(|folder| folder.components().count());
        let below = base.and_then(|base| Some(base.join(file.strip_prefix(base).ok()?.iter().next()?)));
        below.or_else(|| file.parent().map(Path::to_path_buf)).unwrap_or_else(|| file.clone())
    };
    let mut found = BTreeSet::new();
    for top in wanted.iter().map(top).collect::<BTreeSet<_>>() {
        if top.is_dir() {
            visit(&top, wanted, shared, &mut found);
        } else {
            found.insert(top);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_managers_name_one_library_in_different_ways() {
        for (one, other) in
            [("zlib", "ZLIB"), ("glib", "glib-2.0"), ("curl", "libcurl"), ("sdl", "sdl2"), ("freetype", "freetype2"), ("sdl2_image", "SDL2-image"), ("lua", "lua5.4")]
        {
            assert!(is_same_name(one, other), "{one} {other}");
        }
        for (one, other) in [("x264", "x265"), ("zlib", "zstd"), ("png", "pngpp"), ("sdl2", "sdl2-image")] {
            assert!(!is_same_name(one, other), "{one} {other}");
        }
    }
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
        let wanted = wanted.iter().map(|path| Include { path: path.to_string(), ..Default::default() }).collect();
        let includes: Option<Vec<PathBuf>> = includes.map(|folders| folders.iter().map(|folder| base.join(folder)).collect());
        let shown = |library: Library| {
            let source = library.source.unwrap();
            let source = source.strip_prefix(&base).unwrap().display().to_string();
            let parts: Vec<String> = library.parts.iter().map(|part| part.display().to_string()).collect();
            format!("{} {} {source}[{}] {}", library.name, plain_version(&library.version), parts.join(" "), library.names.join(" ")).trim_end().to_string()
        };
        let mut shown: Vec<String> = system.used(&wanted, includes.as_deref(), &Distribution::of(&root.0)).into_iter().map(|used| shown(used.library)).collect();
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

    /// The database of dpkg with packages from `name source version files`.
    fn installed(root: &Folder, list: &[(&str, &str, &str, &[&str])]) {
        let base = root.0.canonicalize().unwrap();
        let mut status = String::new();
        for (name, source, version, paths) in list {
            status += &format!("Package: {name}\nSource: {source}\nVersion: {version}\n\n");
            let lines: Vec<String> = paths.iter().map(|path| base.join(path).display().to_string()).collect();
            root.file(&format!("var/lib/dpkg/info/{name}.list"), &lines.join("\n"));
        }
        root.file("var/lib/dpkg/status", &status);
    }

    #[test]
    fn the_package_of_the_distribution_decides_whose_a_header_is() {
        let headers = [
            ("libbz2-dev", "bzip2", "1.0.8-6", &["inc/bzlib.h", "lib/pkgconfig/bzip2.pc"][..]),
            ("libboost1.83-dev", "boost1.83", "1.83.0-4", &["inc/boost/version.hpp", "inc/boost/any/any.hpp"]),
            ("libmpc-dev", "mpclib3", "1.3.1-1", &["inc/mpc.h", "lib/pkgconfig/mpc.pc"]),
            ("libmpcdec-dev", "libmpc", "0.1-2", &["inc/mpc/mpcdec.h"]),
            ("python3-dev", "python3", "3.13.5-1", &["inc/python3.13/Python.h", "lib/pkgconfig/python3.pc"]),
            ("python3-greenlet", "greenlet", "3.1-1", &["inc/python3.13/greenlet/greenlet.h"]),
            ("libc6-dev", "glibc", "2.41-1", &["inc/stdio.h", "inc/net/route.h"]),
            ("zlib-ng-compat-devel", "zlib-ng", "2.3.3-2", &["inc/zlib.h", "lib/pkgconfig/zlib.pc"]),
            ("sdl2-compat-devel", "sdl2-compat", "2.32.1-1", &["inc/SDL2/SDL.h", "lib/pkgconfig/sdl2.pc"]),
        ];
        let root = files(&headers.iter().flat_map(|(_, _, _, paths)| paths.iter().copied()).collect::<Vec<_>>());
        installed(&root, &headers);
        // A header without an ending, and a file that is none.
        root.file("inc/shop/Dense", "#include \"Core\"\n");
        root.file("inc/shop/README", "text\n");
        let list = [
            ("bzip2", "1.0.6", "inc", ""),
            ("mpc", "1.3.1", "inc", "mpc"),
            ("python3", "3.13", "inc/python3.13", ""),
            ("shop", "9", "inc", ""),
            ("zlib", "1.3.1.zlib-ng", "inc", ""),
            ("sdl2", "2.32.1", "inc/SDL2", ""),
        ];
        let wanted = ["zlib.h", "SDL2/SDL.h", "bzlib.h", "boost/version.hpp", "mpc.h", "mpc/mpcdec.h", "Python.h", "python3.13/greenlet/greenlet.h", "net/route.h", "shop/Dense"];
        let expected = [
            "boost 1.83.0-signatures inc/boost[] libboost1.83-dev",
            "bzip2 1.0.8-signatures inc[bzlib.h] bzlib.h libbz2-dev",
            "greenlet 3.1-signatures inc/python3.13/greenlet[] python3-greenlet",
            "libmpc 0.1-signatures inc/mpc[] libmpcdec-dev",
            "mpc 1.3.1-signatures inc[mpc.h] libmpc-dev mpc.h mpclib3",
            "python3 3.13.5-signatures inc/python3.13[Python.h] Python.h python3-dev",
            "sdl2 2.32.1-signatures inc/SDL2[] SDL2 sdl2-compat sdl2-compat-devel",
            "shop 9-signatures inc/shop[]",
            "zlib-ng 2.3.3-signatures inc[zlib.h] zlib zlib-ng-compat-devel zlib.h",
        ];
        assert_eq!(used(&root, &list, &wanted, Some(&["inc/python3.13"])), expected, "the C library stays out");
        let base = root.0.canonicalize().unwrap();
        let shop = System::of(&packages(&base, &list), &[base.join("inc")])
            .used(&BTreeSet::from([Include { path: "shop/Dense".into(), ..Default::default() }]), None, &Distribution::of(&base))
            .remove(0);
        assert_eq!(shop.library.languages, BTreeMap::from([("cpp".to_string(), vec![PathBuf::from("Dense")])]));
    }

    #[test]
    fn a_new_build_of_a_package_gets_an_entry_of_its_own() {
        let root = files(&["inc/bzlib.h"]);
        let base = root.0.canonicalize().unwrap();
        let version = |build: &str| {
            installed(&root, &[("libbz2-dev", "bzip2", build, &["inc/bzlib.h"])]);
            let wanted = BTreeSet::from([Include { path: "bzlib.h".into(), ..Default::default() }]);
            System::of(&[], &[base.join("inc")]).used(&wanted, None, &Distribution::of(&base)).remove(0).library.version
        };
        let first = version("1.0.8-6");
        assert_eq!(first, version("1.0.8-6"));
        assert_ne!(first, version("1.0.8-7"));
    }

    #[test]
    fn without_a_package_a_folder_with_the_name_of_a_header_needs_an_include_between_them() {
        let list = [("mpc", "1", "inc", ""), ("libpcap", "1", "inc", "pcap"), ("near", "1", "inc", "")];
        let root = files(&["inc/mpc.h", "inc/mpc/mpcdec.h", "inc/pcap/pcap.h", "inc/near/part.h"]);
        root.file("inc/pcap.h", "#include <pcap/pcap.h>\n");
        root.file("inc/near.h", "");
        root.file("inc/near/part.h", "#include \"../near.h\"\n");
        assert_eq!(
            used(&root, &list, &["mpc.h", "mpc/mpcdec.h", "pcap.h", "near.h"], None),
            ["libpcap 1-signatures inc[pcap pcap.h] pcap pcap.h", "mpc 1-signatures inc[mpc.h] mpc.h", "near 1-signatures inc[near near.h] near.h"]
        );
        assert!(used(&root, &list, &["mpc/mpcdec.h"], None).is_empty());
    }
}
