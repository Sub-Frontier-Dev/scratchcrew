//! Ruby: the standard library and the built-in classes of the Ruby of the project, and the gems of
//! `Gemfile.lock` in the gem folders of RubyGems and Bundler. A `Gemfile` and a gemspec are programs,
//! so this provider runs neither of them, and it installs nothing.

mod gem;
mod installed;
mod lock;
mod remote;
mod signatures;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use super::{Place, Provider, files, is_word, origin, set, strings};
use gem::Installed;
use installed::{Choice, Computer, Wanted};
use lock::{Gem, Lock, Source};
use scratchcrew_index::index::provider::{Library, Origin};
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
    root: PathBuf,
    lock: Lock,
}

fn projects(tree: &Path) -> Result<Vec<Project>> {
    let read = |path: PathBuf| Ok(Project { root: path.parent().unwrap_or(tree).to_path_buf(), lock: Lock::parse(&files::text(&path)?) });
    files::find(tree, &SKIP, files::DEPTH, &|name| matches!(name, "Gemfile.lock" | "gems.locked"))?.into_iter().map(read).collect()
}

/// True for a repository without a lock file that is still a Ruby project. A gemspec alone counts only
/// with Ruby code beside it, as some packages of other languages have one too.
fn is_unlocked_project(tree: &Path) -> Result<bool> {
    let found = files::find(tree, &SKIP, files::DEPTH, &|name| matches!(name, "Gemfile" | "gems.rb") || name.ends_with(".gemspec"))?;
    let has_code = |file: &PathBuf| !files::entries(&file.with_file_name("lib"), |name| name.ends_with(".rb")).is_empty();
    Ok(found.iter().any(|file| !files::name(file).ends_with(".gemspec") || has_code(file)))
}

fn gem_library(name: &str, version: &str) -> Library {
    Library { ecosystem: GEMS.into(), name: name.into(), version: version.into(), ..Default::default() }
}

fn part_of_ruby(name: &str, version: &str) -> Library {
    Library { ecosystem: RUBY.into(), name: name.into(), version: version.into(), direct: true, standard: true, include: strings(&[".rb"]), ..Default::default() }
}

/// The version of a gem for the index, which keeps one copy of each version for all repositories. A
/// version of rubygems.org has one content. Another source can have other code under the same name
/// and version, also at the same address, so its version names the content too: the revision of a
/// Git repository, else the mark of the installed files.
fn version_of(gem: &Gem, found: Option<&Installed>) -> String {
    match &gem.source {
        Source::Git { revision, .. } => format!("{}-git-{}", gem.version, revision.get(..7).unwrap_or(revision)),
        Source::Server { .. } | Source::Folder if gem.source.is_public() => gem.version.clone(),
        Source::Server { .. } | Source::Folder => match found {
            Some(found) => format!("{}-private-{}", gem.version, found.mark()),
            None => format!("{}-private", gem.version),
        },
    }
}

/// The gems of one project, with the places where they can be.
struct Gems<'a> {
    at: &'a Place,
    project: &'a Project,
    homes: Vec<PathBuf>,
    ruby: Option<&'a installed::Ruby>,
}

impl<'a> Gems<'a> {
    fn of(at: &'a Place, project: &'a Project, ruby: Option<&'a installed::Ruby>, computer: &Computer) -> Result<Gems<'a>> {
        let mut homes = installed::bundle_folders(Some(&project.root));
        homes.extend(ruby.into_iter().flat_map(|ruby| ruby.gems.clone()));
        homes.extend(computer.gem_folders()?);
        Ok(Gems { at, project, homes, ruby })
    }

    fn find(&self, gem: &Gem) -> Option<Installed> {
        match &gem.source {
            Source::Git { .. } => gem::find_clone(&self.homes, gem),
            Source::Server { .. } | Source::Folder => gem::find(&self.homes, &gem.name, &gem.version, &gem.platforms),
        }
    }

    fn library(&self, gem: &Gem) -> Library {
        let found = self.find(gem);
        let library = Library { direct: self.project.lock.direct().contains(gem.name.as_str()), ..gem_library(&gem.name, &version_of(gem, found.as_ref())) };
        if let Some(found) = found {
            return found.sources(library);
        }
        if let Some(folder) = remote::held(self.at, &gem.name, &gem.version).filter(|_| gem.source.is_public()) {
            return gem::sources_of_server(&folder, library);
        }
        // A gem of the standard library has its files there.
        if let Some(ruby) = self.ruby.filter(|_| matches!(gem.source, Source::Server { .. }))
            && let Some(parts) = gem::default_files(&ruby.default_gems, &ruby.library, &gem.name, &gem.version)
        {
            let library = Library { version: gem.version.clone(), ..library };
            return if parts.is_empty() {
                Library { missing: Some(format!("a part of Ruby {} without Ruby files", ruby.version)), ..library }
            } else {
                Library { source: Some(ruby.library.clone()), parts, include: strings(&[".rb"]), import: Some(REQUIRE.into()), ..library }
            };
        }
        Library { missing: Some("not installed".into()), download: Some("run: bundle install".into()), ..library }
    }
}

/// One gem from the gem server, or the newest version of it.
fn from_server(at: &Place, name: &str, version: Option<&str>) -> Result<Library> {
    let Some((version, folder)) = remote::fetch(at, name, version)? else {
        bail!("{}", format!("{} has no gem {name} {}", remote::server(), version.unwrap_or_default()).trim());
    };
    Ok(gem::sources_of_server(&folder, gem_library(name, &version)))
}

/// Gets the direct gems that are not installed, such as in a new work tree, so that the index has
/// them from the start. This runs no code of the project, as `bundle install` would do. A gem that the
/// server does not have stays missing. A server that fails would fail for each gem, so that ends it.
fn bring(gems: &Gems) {
    let direct = gems.project.lock.direct();
    for gem in gems.project.lock.gems().filter(|gem| gem.source.is_public() && direct.contains(gem.name.as_str())) {
        if gems.library(gem).download.is_some()
            && let Err(e) = remote::fetch(gems.at, &gem.name, Some(&gem.version))
        {
            eprintln!("the gems that are not installed did not come: {e:#}");
            return;
        }
    }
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
            found.push(Library { direct: true, missing: Some(why), download: Some("run: bundle install".into()), ..gem_library("dependencies", "unknown") });
        }
        for project in &projects {
            let gems = Gems::of(at, project, choice.ruby(), computer)?;
            if at.build_in.is_some() {
                bring(&gems);
            }
            found.extend(project.lock.gems().map(|gem| gems.library(gem)));
        }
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
            let by_name: BTreeMap<&str, &Gem> = project.lock.gems().map(|gem| (gem.name.as_str(), gem)).collect();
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
            let Some(gem) = project.lock.gems().find(|gem| gem.name == library.name && version_of(gem, gems.find(gem).as_ref()) == library.version) else { continue };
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

    /// A gem of the lock file comes from a gem folder, else from the gem server. For another one,
    /// the server comes first, as nothing says where an installed gem is from.
    fn resolve(&self, at: &Place, name: &str, version: Option<&str>) -> Result<Option<Library>> {
        let (name, pinned) = super::at_version(name);
        let version = version.or(pinned);
        if !is_part(name) || version.is_some_and(|v| !is_part(v)) {
            return Ok(None);
        }
        let computer = Computer::look()?;
        let projects = projects(&at.tree)?;
        let choice = choose(computer, &at.tree, &projects);
        for project in &projects {
            let gems = Gems::of(at, project, choice.ruby(), computer)?;
            let is_wanted = |gem: &&Gem| gem.name == name && version.is_none_or(|v| v == gem.version || v == version_of(gem, gems.find(gem).as_ref()));
            let Some(gem) = project.lock.gems().find(is_wanted) else { continue };
            let library = gems.library(gem);
            if library.source.is_some() {
                return Ok(Some(library));
            }
            // The gem of this name on the public server can be another one.
            if !gem.source.is_public() && set("SCRATCHCREW_RUBYGEMS_URL").is_none() {
                bail!("the project does not get the gem {name} from rubygems.org, and it is not installed");
            }
            return from_server(at, name, Some(&gem.version)).map(Some);
        }
        let served = from_server(at, name, version);
        if served.is_err()
            && let Some(version) = version
            && let Some(found) = gem::find(&computer.gem_folders()?, name, version, &gem::for_all_platforms())
        {
            return Ok(Some(found.sources(gem_library(name, &format!("{version}-private-{}", found.mark())))));
        }
        served.map(Some)
    }

    /// A gem of a Git repository has a version that rubygems.org never has.
    fn is_public(&self, ecosystem: &str, name: &str, version: &str) -> Result<bool> {
        if ecosystem != GEMS || !is_part(name) || !is_part(version) || version.contains('-') {
            return Ok(false);
        }
        remote::is_public(name, version)
    }

    /// The built-in classes as Ruby code, from their signatures.
    fn fetch(&self, key: &str, target: &Path) -> Result<()> {
        Signatures::write(key, target)
    }
}
