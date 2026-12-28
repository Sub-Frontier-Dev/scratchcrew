//! Ruby: the standard library and the built-in classes of the Ruby of the project, and the gems of
//! `Gemfile.lock` in the gem folders of RubyGems and Bundler. A `Gemfile` and a gemspec are programs,
//! so this provider runs neither of them, and it installs nothing.

mod gem;
mod installed;
mod lock;
mod remote;
mod signatures;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use anyhow::{Result, anyhow, bail};

use super::exact::{Exact, is_digest};
use super::{Place, Provider, files, is_word, origin, registry, strings};
use gem::Installed;
use installed::{Choice, Computer, Wanted};
use lock::{Gem, Lock, Source};
use scratchcrew_index::index::provider::{Library, Origin};
use scratchcrew_sandbox::nuget::is_public_site;
use signatures::Signatures;

pub(crate) struct Ruby;

const SKIP: [&str; 5] = ["target", "node_modules", "vendor", "tmp", "log"];

/// The ecosystem of the gems. What comes with Ruby itself has the ecosystem `ruby`.
const GEMS: &str = "rubygems";
const RUBY: &str = "ruby";

/// True for a name, a version or a platform that can be a part of a path.
fn is_part(text: &str) -> bool {
    is_word(text, "_", "._-")
}

/// A lock file: the folder of its project, and what it names.
struct Project {
    tree: PathBuf,
    root: PathBuf,
    lock: Lock,
}

impl Project {
    /// The gems that are no code of the repository, which the index has already.
    fn gems(&self) -> impl Iterator<Item = &Gem> {
        self.lock.gems().filter(|gem| !self.is_own(gem))
    }

    fn is_own(&self, gem: &Gem) -> bool {
        matches!(&gem.source, Source::Folder { address } if self.is_inside(address))
    }

    /// True for a folder of the repository. The folder can be hidden or missing, so its path tells.
    fn is_inside(&self, folder: &str) -> bool {
        let mut path = PathBuf::new();
        for part in self.root.join(folder).components() {
            if part == Component::ParentDir {
                path.pop();
            } else {
                path.push(part);
            }
        }
        path.starts_with(&self.tree)
    }
}

fn projects(tree: &Path) -> Result<Vec<Project>> {
    let read = |path: PathBuf| Ok(Project { tree: tree.to_path_buf(), root: path.parent().unwrap_or(tree).to_path_buf(), lock: Lock::parse(&files::text(&path)?) });
    files::find(tree, &SKIP, files::DEPTH, &|name| matches!(name, "Gemfile.lock" | "gems.locked"))?.into_iter().map(read).collect()
}

/// True for a repository without a lock file that is still a Ruby project. A gemspec alone counts only
/// with Ruby code beside it, as some packages of other languages have one too.
fn is_unlocked_project(tree: &Path) -> Result<bool> {
    let found = files::find(tree, &SKIP, files::DEPTH, &|name| matches!(name, "Gemfile" | "gems.rb") || name.ends_with(".gemspec"))?;
    let has_code = |file: &PathBuf| !files::entries(&file.with_file_name("lib"), |name| name.ends_with(".rb")).is_empty();
    Ok(found.iter().any(|file| !files::name(file).ends_with(".gemspec") || has_code(file)))
}

fn gem_library(name: &str, exact: Exact) -> Library {
    Library { ecosystem: GEMS.into(), name: name.into(), version: exact.version, of_tree: exact.of_tree, ..Default::default() }
}

/// The address for a gem that can come from each of the servers. One that is no public site decides.
fn place_of(servers: &[String]) -> String {
    servers.iter().find(|server| !is_public_site(server)).cloned().unwrap_or_else(|| servers.join(" "))
}

/// The version of a gem in a gem folder of which nothing says that rubygems.org has the same one. The
/// folder is its address, and each work tree can have another content there.
fn of_folder(version: &str, folder: &Path, tree: &Path) -> Exact {
    Exact::marked(version, None, &folder.to_string_lossy(), tree)
}

fn part_of_ruby(name: &str, version: &str) -> Library {
    Library { ecosystem: RUBY.into(), name: name.into(), version: version.into(), direct: true, standard: true, include: strings(&[".rb"]), ..Default::default() }
}

/// The gems of one project, with the places where they can be.
struct Gems<'a> {
    at: &'a Place,
    project: &'a Project,
    /// The gem folders that commands of the project write.
    written: Vec<PathBuf>,
    /// The other gem folders of the computer.
    others: Vec<PathBuf>,
    ruby: Option<&'a installed::Ruby>,
}

impl<'a> Gems<'a> {
    fn of(at: &'a Place, project: &'a Project, ruby: Option<&'a installed::Ruby>, computer: &Computer) -> Result<Gems<'a>> {
        let written = installed::written_folders(&project.root);
        let mut others: Vec<PathBuf> = ruby.into_iter().flat_map(|ruby| ruby.gems.clone()).chain(computer.gem_folders()?).collect();
        others.retain(|folder| !written.contains(folder));
        Ok(Gems { at, project, written, others, ruby })
    }

    fn find(&self, gem: &Gem) -> Option<Installed> {
        let homes = [self.written.as_slice(), &self.others].concat();
        match &gem.source {
            Source::Git { .. } => gem::find_clone(&homes, gem),
            Source::Server { .. } => gem::find(&homes, &gem.name, &gem.version, &gem.platforms),
            Source::Folder { .. } => None,
        }
    }

    fn is_written(&self, found: &Installed) -> bool {
        self.written.iter().any(|home| found.folder.starts_with(home))
    }

    /// The gem for the index. Only the content that rubygems.org has is a release. A gem in a folder that
    /// commands of the project write can be a build of the project, so it is one of that folder,
    /// whatever source the lock file names.
    fn library(&self, gem: &Gem) -> Library {
        if let Some(public) = self.public_copy(gem) {
            return public;
        }
        let installed = self.find(gem);
        let exact = match (&gem.source, &installed) {
            (Source::Git { address, revision }, _) => Exact::marked(&gem.version, Some(revision.as_str()).filter(|text| is_digest(text)), address, &self.at.tree),
            (_, Some(found)) if self.is_written(found) => of_folder(&gem.version, &found.folder, &self.at.tree),
            (source, _) if source.is_public() => Exact::release(&gem.version),
            (Source::Server { addresses }, found) => match self.part_of_ruby(gem) {
                Some(part) if found.is_none() => return part,
                _ => Exact::marked(&gem.version, None, &place_of(addresses), &self.at.tree),
            },
            (Source::Folder { address }, _) => Exact::marked(&gem.version, None, address, &self.at.tree),
        };
        let library = Library { direct: self.is_direct(gem), ..gem_library(&gem.name, exact) };
        match (installed, &gem.source) {
            (Some(found), _) => found.sources(library),
            (None, Source::Folder { .. }) => Library { missing: Some("its folder is outside of the repository".into()), ..library },
            (None, _) => Library { missing: Some("not installed".into()), download: Some("run: bundle install".into()), ..library },
        }
    }

    fn is_direct(&self, gem: &Gem) -> bool {
        self.project.lock.direct().contains(gem.name.as_str())
    }

    /// A gem of rubygems.org with the content that this server has: the copy that an earlier call got,
    /// which has one path for all work trees, or the installed one in a folder that no command of the
    /// project writes.
    fn public_copy(&self, gem: &Gem) -> Option<Library> {
        if !gem.source.is_public() {
            return None;
        }
        let library = Library { direct: self.is_direct(gem), ..gem_library(&gem.name, Exact::release(&gem.version)) };
        if let Some(folder) = remote::held(self.at, &gem.name, &gem.version) {
            return Some(gem::sources_of_server(&folder, library));
        }
        if let Some(found) = gem::find(&self.others, &gem.name, &gem.version, &gem.platforms) {
            return Some(found.sources(library));
        }
        self.part_of_ruby(gem)
    }

    /// A gem of the standard library, which has its files there.
    fn part_of_ruby(&self, gem: &Gem) -> Option<Library> {
        let ruby = self.ruby?;
        let parts = gem::default_files(&ruby.default_gems, &ruby.library, &gem.name, &gem.version)?;
        let library = Library { direct: self.is_direct(gem), ..gem_library(&gem.name, Exact::release(&gem.version)) };
        Some(if parts.is_empty() {
            Library { missing: Some(format!("a part of Ruby {} without Ruby files", ruby.version)), ..library }
        } else {
            Library { source: Some(ruby.library.clone()), parts, include: strings(&[".rb"]), import: Some(REQUIRE.into()), ..library }
        })
    }
}

/// One gem from the gem server, or the newest version of it.
fn from_server(at: &Place, name: &str, version: Option<&str>) -> Result<Library> {
    let Some((version, folder)) = remote::fetch(at, name, version)? else {
        bail!("{}", format!("{} has no gem {name} {}", remote::server(), version.unwrap_or_default()).trim());
    };
    Ok(gem::sources_of_server(&folder, gem_library(name, Exact::release(&version))))
}

/// Gets gems of rubygems.org that this computer does not have with a known content. These are the
/// direct ones, such as in a new work tree, so that the index has them from the start. They are also
/// those that a command of the project installed, because without a public copy each work tree has
/// its own copy in the index. This runs no code of the project, as `bundle install` would do. A gem
/// that the server does not have stays missing. One gem that fails does not stop the others, but a
/// server without an answer has none for them either.
fn bring(at: &Place, all: &[Gems]) -> Result<()> {
    if remote::server().is_closed() {
        return Ok(());
    }
    let mut failed = Vec::new();
    for gems in all {
        for gem in gems.project.gems().filter(|gem| gem.source.is_public() && gems.public_copy(gem).is_none() && (gems.is_direct(gem) || gems.find(gem).is_some())) {
            if let Err(e) = remote::fetch(at, &gem.name, Some(&gem.version)) {
                failed.push(format!("{} {}: {e:#}", gem.name, gem.version));
                if e.is::<registry::NoAnswer>() {
                    bail!("gems did not come from the gem server: {}", failed.join("\n"));
                }
            }
        }
    }
    if failed.is_empty() { Ok(()) } else { bail!("gems did not come from the gem server: {}", failed.join("\n")) }
}

const REQUIRE: &str = "require \"{module/}\"";

/// The parts of RubyGems and Bundler in the standard library, which no project calls.
const TOOLS_OF_RUBY: [&str; 2] = ["bundler", "rubygems"];

/// The standard library, and the classes that Ruby has built in.
fn from_ruby(choice: &Choice) -> Result<Vec<Library>> {
    let missing = |version: &str, why: String| Ok(vec![Library { missing: Some(why), ..part_of_ruby("std", version) }]);
    match choice {
        Choice::None => missing("unknown", "no Ruby installation found".into()),
        Choice::Other { wanted, have } => {
            let (version, asked) = match wanted {
                Wanted::Version(version) => (version.as_str(), format!("the project asks for Ruby {version}")),
                Wanted::Unreadable => ("unknown", "the project asks for a Ruby with a text that names no version".to_string()),
            };
            missing(version, have.as_ref().map_or_else(|| format!("{asked}, and no Ruby installation was found"), |have| format!("{asked}, this computer has {have}")))
        }
        Choice::Found(ruby) => {
            let standard = Library { source: Some(ruby.library.clone()), exclude: strings(&TOOLS_OF_RUBY), import: Some(REQUIRE.into()), ..part_of_ruby("std", &ruby.version) };
            let mut found = vec![standard];
            if let Some(signatures) = signatures_of(ruby) {
                found.push(Library { fetch: Some(signatures.key()?), ..part_of_ruby("core", &ruby.version) });
            }
            Ok(found)
        }
    }
}

/// The signatures that came with this Ruby: those of the oldest `rbs` in the gem folders of the
/// installation. A newer one that someone installed there can name methods that this Ruby does not
/// have. The folders of a user and of a work tree can hold an older one, so they do not count.
fn signatures_of(ruby: &installed::Ruby) -> Option<Signatures> {
    let is_rbs = |name: &str| name.strip_prefix("rbs-").is_some_and(|version| version.starts_with(|c: char| c.is_ascii_digit()));
    let mut found: Vec<PathBuf> = ruby.own_gems.iter().flat_map(|home| files::entries(&home.join("gems"), is_rbs)).collect();
    found.sort_by_key(|folder| super::numbers(&files::name(folder)));
    found.iter().find_map(|rbs| Signatures::of(rbs, &ruby.compiled))
}

/// The one Ruby for a repository. The file of a version manager lies at its top or beside a lock file.
fn choose(computer: &Computer, tree: &Path, projects: &[Project]) -> Choice {
    let locked = projects.iter().find_map(|project| project.lock.ruby.as_deref());
    let folders: Vec<&Path> = std::iter::once(tree).chain(projects.iter().map(|project| project.root.as_path())).collect();
    computer.choose(&folders, locked)
}

impl Provider for Ruby {
    fn name(&self) -> &'static str {
        "ruby"
    }

    fn build_files(&self) -> &'static [&'static str] {
        &["Gemfile", "Gemfile.lock", "gems.rb", "gems.locked", "*.gemspec", ".ruby-version", ".tool-versions"]
    }

    fn build_files_not_in(&self) -> &'static [&'static str] {
        &SKIP
    }

    /// The folders in the gem folders and never a gem folder itself, as `~/.gem` can hold a key too.
    fn caches(&self) -> Result<Vec<PathBuf>> {
        let computer = Computer::look()?;
        let inside = |home: PathBuf| ["gems", "bundler/gems", "specifications"].map(|folder| home.join(folder));
        Ok(computer.gem_folders()?.into_iter().flat_map(inside).chain(computer.libraries()).collect())
    }

    fn list(&self, at: &Place) -> Result<Vec<Library>> {
        let projects = projects(&at.tree)?;
        let is_unlocked = projects.is_empty() && is_unlocked_project(&at.tree)?;
        if projects.is_empty() && !is_unlocked {
            return Ok(Vec::new());
        }
        let computer = Computer::look()?;
        let choice = choose(computer, &at.tree, &projects);
        let mut found = from_ruby(&choice)?;
        if is_unlocked {
            let why = "the project has no Gemfile.lock, so the versions of its gems are not known".to_string();
            found.push(Library { direct: true, missing: Some(why), download: Some("run: bundle install".into()), ..gem_library("dependencies", Exact::release("unknown")) });
        }
        let gems: Vec<Gems> = projects.iter().map(|project| Gems::of(at, project, choice.ruby(), computer)).collect::<Result<_>>()?;
        if at.build_in.is_some() {
            bring(at, &gems)?;
        }
        found.extend(gems.iter().flat_map(|gems| gems.project.gems().map(|gem| gems.library(gem))));
        Ok(found)
    }

    /// The gems that the direct gems use, one level.
    fn related(&self, at: &Place) -> Result<Vec<Library>> {
        let projects = projects(&at.tree)?;
        if projects.is_empty() {
            return Ok(Vec::new());
        }
        let computer = Computer::look()?;
        let choice = choose(computer, &at.tree, &projects);
        let mut found = Vec::new();
        for project in &projects {
            let gems = Gems::of(at, project, choice.ruby(), computer)?;
            let by_name: BTreeMap<&str, &Gem> = project.gems().map(|gem| (gem.name.as_str(), gem)).collect();
            let direct = project.lock.direct();
            let mut told: BTreeSet<&str> = direct.clone();
            for from in direct.iter().filter_map(|name| by_name.get(name)) {
                for used in from.uses.iter().filter_map(|name| by_name.get(name.as_str())) {
                    if told.insert(&used.name) {
                        found.push(Library { near: Some(from.name.clone()), ..gems.library(used) });
                    }
                }
            }
        }
        Ok(found)
    }

    fn origin(&self, at: &Place, library: &Library) -> Result<Origin> {
        if library.standard {
            let series: Vec<&str> = library.version.split('.').take(2).collect();
            let pages = (series.len() == 2).then(|| format!("https://docs.ruby-lang.org/en/{}/", series.join(".")));
            return Ok(origin::of(Some("https://github.com/ruby/ruby"), [pages.as_deref(), None]));
        }
        if let Some(told) = remote::origin(at, &library.name, &library.version) {
            return Ok(told);
        }
        let computer = Computer::look()?;
        for project in projects(&at.tree)? {
            let gems = Gems::of(at, &project, None, computer)?;
            let Some(gem) = project.gems().find(|gem| gem.name == library.name && gems.library(gem).version == library.version) else { continue };
            if let Source::Git { address, .. } = &gem.source {
                return Ok(origin::of(Some(address), [None, None]));
            }
            if let Some(found) = gems.find(gem) {
                return Ok(found.origin());
            }
        }
        let anywhere = gem::find(&computer.gem_folders()?, &library.name, &library.version, &gem::for_all_platforms());
        Ok(anywhere.map(|found| found.origin()).unwrap_or_default())
    }

    /// Without a version, the lock file of the project gives it. A gem that the lock files have only
    /// from another source than rubygems.org never comes from there, whatever the version: the gem of this
    /// name there can be another one. An installed gem counts after the server, as nothing says
    /// where it is from.
    fn resolve(&self, at: &Place, name: &str, version: Option<&str>) -> Result<Option<Library>> {
        let (name, pinned) = super::at_version(name);
        // The mark says which copy the index has. The gem is asked by the version of its author.
        let version = version.or(pinned).and_then(|version| version.split('#').next());
        if !is_part(name) || version.is_some_and(|v| !is_part(v)) {
            return Ok(None);
        }
        let computer = Computer::look()?;
        let projects = projects(&at.tree)?;
        let choice = choose(computer, &at.tree, &projects);
        let (mut refusal, mut locked, mut installed) = (None, None, None);
        for project in &projects {
            let gems = Gems::of(at, project, choice.ruby(), computer)?;
            for gem in project.lock.gems().filter(|gem| gem.name == name) {
                if project.is_own(gem) {
                    refusal = Some(anyhow!("the gem {name} is code of the repository, which the index has already"));
                    continue;
                }
                let is_public = gem.source.is_public();
                if !is_public {
                    refusal = Some(anyhow!("the project does not get the gem {name} from rubygems.org, and it is not installed"));
                }
                if version.is_some_and(|v| v != gem.version) {
                    continue;
                }
                let library = gems.library(gem);
                let has_sources = library.source.is_some();
                if has_sources && (!is_public || gems.public_copy(gem).is_some()) {
                    return Ok(Some(library));
                }
                if is_public {
                    locked = Some(gem.version.clone());
                    installed = installed.or_else(|| has_sources.then_some(library));
                }
            }
        }
        let is_locked = locked.is_some();
        let wanted = locked.or_else(|| version.map(String::from));
        let served = match refusal {
            Some(refusal) if !is_locked => Err(refusal),
            _ => from_server(at, name, wanted.as_deref()),
        };
        if served.is_err() && installed.is_some() {
            return Ok(installed);
        }
        if served.is_err()
            && let Some(version) = wanted
            && let Some(found) = gem::find(&computer.gem_folders()?, name, &version, &gem::for_all_platforms())
        {
            return Ok(Some(found.sources(gem_library(name, of_folder(&version, &found.folder, &at.tree)))));
        }
        served.map(Some)
    }

    /// A version with a mark is no release of rubygems.org.
    fn is_public(&self, ecosystem: &str, name: &str, version: &str) -> Result<bool> {
        if ecosystem != GEMS || !is_part(name) || !is_part(version) {
            return Ok(false);
        }
        remote::is_public(name, version)
    }

    /// The built-in classes as Ruby code, from their signatures.
    fn fetch(&self, key: &str, target: &Path) -> Result<()> {
        Signatures::write(key, target)
    }
}
