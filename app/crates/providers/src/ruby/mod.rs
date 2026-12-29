//! Ruby: the standard library and the built-in classes of the Ruby of the project, and the gems of
//! `Gemfile.lock` in the gem folders of RubyGems and Bundler. A `Gemfile` and a gemspec are programs,
//! so this provider runs neither of them, and it installs nothing.

mod engine;
mod gem;
mod gemfile;
mod installed;
mod lock;
mod private;
mod rbs;
mod remote;
mod signatures;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Result, anyhow, bail};
use regex::Regex;

use self::remote::Published;
use super::asked::{Form, Refused, refusal};
use super::exact::{Exact, has_content, is_digest, mark_of, may_ask_registry, released};
use super::{Owners, Place, Provider, add_unlisted, files, is_word, origin, reads, registry, strings, version_managers};
use engine::Engine;
use gem::Installed;
use gemfile::Allowed;
use installed::{Choice, Computer, Wanted};
use lock::{Gem, Lock, Source};
use scratchcrew_index::index::provider::{Library, Origin};
use scratchcrew_sandbox::sandbox::absolute;
use signatures::Signatures;

pub(crate) struct Ruby;

const SKIP: [&str; 6] = ["target", "node_modules", "vendor", "tmp", "log", files::DEPS_OF_CMAKE];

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
    files::of_project(tree, &SKIP, files::DEPTH, &|name| matches!(name, "Gemfile.lock" | "gems.locked"))?.into_iter().map(read).collect()
}

/// True for a repository without a lock file that is still a Ruby project. A gemspec alone counts only
/// with Ruby code beside it, as some packages of other languages have one too.
fn is_unlocked_project(tree: &Path) -> Result<bool> {
    let found = files::of_project(tree, &SKIP, files::DEPTH, &|name| matches!(name, "Gemfile" | "gems.rb") || name.ends_with(".gemspec"))?;
    let has_code = |file: &PathBuf| !files::entries(&file.with_file_name("lib"), |name| name.ends_with(".rb")).is_empty();
    Ok(found.iter().any(|file| !files::name(file).ends_with(".gemspec") || has_code(file)))
}

/// The gems that the files of a project name, also its own. The files are programs, so the text can name more than the
/// project uses.
fn named(tree: &Path) -> Result<Vec<String>> {
    static NAMES: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?:\.name\s*=|\bgem\b|\badd_(?:runtime_|development_)?dependency\b)\s*\(?\s*(?:%q)?["'<(]([\w.-]+)"#).expect("the pattern is valid"));
    let found = files::of_project(tree, &SKIP, files::DEPTH, &|name| matches!(name, "Gemfile" | "gems.rb") || name.ends_with(".gemspec"))?;
    let texts = found.iter().map(|path| files::text(path)).collect::<Result<Vec<_>>>()?;
    Ok(texts.iter().flat_map(|text| NAMES.captures_iter(text)).map(|gem| gem[1].to_string()).collect())
}

/// The words of Ruby and Bundler before a part that only counts sometimes.
const CONDITIONS: [&str; 4] = ["if", "unless", "case", "install_if"];

/// The gems that a `Gemfile` or a gemspec names, each with the ranges beside its name. The files are programs, so only the
/// ranges that stand there as text count. A gem without one has an empty range,
/// and one that can stand behind a condition has none.
fn asked(text: &str) -> Vec<(String, Option<String>)> {
    static CALL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"^\s*(?:gem|[\w.]+\.add_(?:runtime_|development_)?dependency)\b\s*\(?\s*["']([\w.-]+)["']((?:\s*,\s*\[?\s*["'][^"']*["'](?:\.freeze)?)*)"#)
            .expect("the pattern is valid")
    });
    let ranges = |texts: &str| texts.split(['"', '\'']).skip(1).step_by(2).collect::<Vec<_>>().join(", ");
    let has_condition = text.lines().any(|line| CONDITIONS.iter().any(|word| line.trim_start().strip_prefix(word).is_some_and(|rest| rest.starts_with([' ', '(']))));
    let is_conditional = |line: &str| has_condition && line.starts_with([' ', '\t']) || CONDITIONS.iter().any(|word| line.contains(&format!(" {word} ")));
    text.lines().filter_map(|line| Some((line, CALL.captures(line)?))).map(|(line, call)| (call[1].to_string(), (!is_conditional(line)).then(|| ranges(&call[2])))).collect()
}

/// The library, which counts as public only if rubygems.org has a gem of its name.
fn as_published(library: Library, published: &Published) -> Library {
    Library { public: library.public && published.proves(&library.name), ..library }
}

fn gem_library(name: &str, exact: Exact) -> Library {
    Library { ecosystem: GEMS.into(), name: name.into(), version: exact.version, of_tree: exact.of_tree, public: exact.public, ..Default::default() }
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
    /// Why a gem did not come from a server of the project, by its name and version.
    refused: BTreeMap<(String, String), String>,
}

impl<'a> Gems<'a> {
    fn of(at: &'a Place, project: &'a Project, ruby: Option<&'a installed::Ruby>, computer: &Computer) -> Result<Gems<'a>> {
        let written = installed::written_folders(&project.root);
        let mut others: Vec<PathBuf> = ruby.into_iter().flat_map(|ruby| ruby.gems.clone()).chain(computer.gem_folders()?).collect();
        others.retain(|folder| !written.contains(folder));
        Ok(Gems { at, project, written, others, ruby, refused: BTreeMap::new() })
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
            // Without the public checksum, the file of the gem tells it from others.
            (source, Some(found)) if source.is_public() => Exact::marked(&gem.version, found.checksum().as_deref(), &found.folder.to_string_lossy(), &self.at.tree),
            (source, None) if source.is_public() => Exact::release(&gem.version),
            (Source::Server { addresses }, None) => match (private::held(self.at, gem, addresses), self.part_of_ruby(gem)) {
                (Some(folder), _) => {
                    let exact = private::exact(gem, addresses, &self.at.tree);
                    return gem::sources_of_server(&folder, Library { direct: self.is_direct(gem), ..gem_library(&gem.name, exact) });
                }
                (None, Some(part)) => return part,
                (None, None) => private::exact(gem, addresses, &self.at.tree),
            },
            // Nothing says that the installed files are still those of the checksum in the lock file.
            (Source::Server { addresses }, Some(_)) => Exact::marked(&gem.version, None, &addresses.join(" "), &self.at.tree),
            (Source::Folder { address }, _) => Exact::marked(&gem.version, None, address, &self.at.tree),
        };
        let library = Library { direct: self.is_direct(gem), ..gem_library(&gem.name, exact) };
        match (installed, &gem.source) {
            (Some(found), _) => found.sources(library),
            (None, Source::Folder { .. }) => Library { missing: Some("its folder is outside of the repository".into()), ..library },
            (None, _) => Library { missing: Some(self.why_missing(gem)), download: Some("run: bundle install".into()), ..library },
        }
    }

    fn why_missing(&self, gem: &Gem) -> String {
        let refused = self.refused.get(&(gem.name.clone(), gem.version.clone()));
        refused.map_or_else(|| "not installed".into(), |why| why_not(why))
    }

    /// A gem of another source than rubygems.org, from its server if this computer does not have it.
    fn private_library(&self, gem: &Gem) -> Result<Library> {
        let library = self.library(gem);
        let Source::Server { addresses } = &gem.source else { return Ok(library) };
        if library.source.is_some() {
            return Ok(library);
        }
        Ok(match private::fetch(self.at, gem, addresses)? {
            private::Got::Held => self.library(gem),
            private::Got::Nothing(why) => Library { missing: Some(why_not(&why)), ..library },
        })
    }

    /// The gems that the owners use and the project does not name, each with the first owner.
    fn used_by(&self, owners: &Owners) -> Vec<(&'a Gem, &'a Gem)> {
        let project = self.project;
        let by_name: BTreeMap<&str, &Gem> = project.gems().map(|gem| (gem.name.as_str(), gem)).collect();
        let mut told = project.lock.direct();
        let owners = project.gems().filter(|gem| owners.hold(&gem.name, &gem.version, self.is_direct(gem)));
        let used = owners.flat_map(|owner| owner.uses.iter().map(move |name| (owner, name)));
        used.filter_map(|(owner, name)| Some((owner, *by_name.get(name.as_str())?))).filter(|(_, used)| told.insert(&used.name)).collect()
    }

    fn is_direct(&self, gem: &Gem) -> bool {
        self.project.lock.direct().contains(gem.name.as_str())
    }

    /// A gem of rubygems.org with the content that this server has: the copy that an earlier call got,
    /// which has one path for all work trees, or the installed one in a folder that no command of the
    /// project writes, if its gem file has the public checksum.
    fn public_copy(&self, gem: &Gem) -> Option<Library> {
        if !gem.source.is_public() {
            return None;
        }
        let library = |exact: Exact| Library { direct: self.is_direct(gem), ..gem_library(&gem.name, exact) };
        if let Some((exact, folder)) = remote::held(self.at, &gem.name, &gem.version) {
            return Some(gem::sources_of_server(&folder, library(exact)));
        }
        let library = library(Exact::release(&gem.version));
        if let Some(found) = gem::find(&self.others, &gem.name, &gem.version, &gem.platforms) {
            let is_release = found.checksum().is_some_and(|sum| remote::is_release(self.at, &gem.name, &found.release, &sum));
            return is_release.then(|| found.sources(library));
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
    let Some((exact, folder)) = remote::fetch(at, name, version)? else {
        bail!("{}", format!("{} has no gem {name} {}", remote::server(), version.unwrap_or_default()).trim());
    };
    Ok(gem::sources_of_server(&folder, gem_library(name, exact)))
}

/// Gets what the public gem server says about a gem, and the gem itself if the installed one has another
/// checksum or is not there.
fn bring_public(at: &Place, gems: &Gems, gem: &Gem) -> Result<()> {
    // The server has a checksum of its own for each precompiled gem.
    if let Some(installed) = gem::find(&gems.others, &gem.name, &gem.version, &gem.platforms)
        && remote::learn(at, &gem.name, &installed.release)?
        && gems.public_copy(gem).is_some()
    {
        return Ok(());
    }
    if remote::learn(at, &gem.name, &gem.version)? && gems.public_copy(gem).is_none() {
        remote::fetch(at, &gem.name, Some(&gem.version))?;
    }
    Ok(())
}

/// Gets gems of rubygems.org that this computer does not have with a known content. These are the
/// wanted ones, such as the direct ones in a new work tree, so that the index has them from the start. They
/// are also those that a command of the project installed, because without a public copy each work tree has
/// its own copy in the index. This runs no code of the project, as `bundle install` would do. A gem
/// that the server does not have stays missing. One gem that fails does not stop the others, but a
/// server without an answer has none for them either.
fn bring(at: &Place, all: &mut [Gems], wanted: impl Fn(&Gems, &Gem) -> bool) -> Result<()> {
    if remote::server().is_closed() {
        return Ok(());
    }
    let mut failed = BTreeMap::new();
    let published = if all.iter().any(|gems| gems.project.gems().any(|gem| gem.source.is_public())) { Published::now(at) } else { Ok(Published::kept(at)) };
    for gems in all.iter_mut() {
        bring_private(at, gems, &wanted)?;
        for gem in gems
            .project
            .gems()
            .filter(|gem| gem.source.is_public() && gems.public_copy(gem).is_none() && (wanted(gems, gem) || gems.find(gem).is_some_and(|found| gems.is_written(&found))))
        {
            let name = format!("{} {}", gem.name, gem.version);
            match &published {
                Ok(published) if !published.has(&gem.name) || failed.contains_key(&name) => continue,
                Ok(_) => {}
                Err(e) => {
                    failed.insert(name, format!("{e:#}"));
                    return not_brought(&failed);
                }
            }
            if let Err(e) = bring_public(at, gems, gem) {
                failed.insert(name, format!("{e:#}"));
                if e.is::<registry::NoAnswer>() {
                    return not_brought(&failed);
                }
            }
        }
    }
    not_brought(&failed)
}

fn not_brought(failed: &BTreeMap<String, String>) -> Result<()> {
    if failed.is_empty() {
        return Ok(());
    }
    bail!("gems did not come from the gem server: {}", failed.iter().map(|(gem, why)| format!("{gem}: {why}")).collect::<Vec<_>>().join("\n"))
}

fn why_not(why: &str) -> String {
    format!("not installed, and {why}")
}

/// Gets the wanted gems of other servers. One that a server does not give stays in the list with the reason.
fn bring_private(at: &Place, gems: &mut Gems, wanted: &impl Fn(&Gems, &Gem) -> bool) -> Result<()> {
    let project = gems.project;
    for gem in project.gems().filter(|gem| !gem.source.is_public()) {
        let Source::Server { addresses } = &gem.source else { continue };
        if !wanted(gems, gem) || gems.library(gem).source.is_some() {
            continue;
        }
        let why = match private::fetch(at, gem, addresses) {
            Ok(private::Got::Held) => continue,
            Ok(private::Got::Nothing(why)) => why,
            Err(e) if e.is::<registry::NoAnswer>() => return Err(e),
            Err(e) => format!("{e:#}"),
        };
        gems.refused.insert((gem.name.clone(), gem.version.clone()), why);
    }
    Ok(())
}

const REQUIRE: &str = "require \"{module/}\"";

/// The parts of RubyGems and Bundler in the standard library, which no project calls.
const TOOLS_OF_RUBY: [&str; 2] = ["bundler", "rubygems"];

/// The standard library, and the classes that Ruby has built in.
fn from_ruby(at: &Place, choice: &Choice) -> Result<Vec<Library>> {
    let missing = |version: &str, why: String| Ok(vec![Library { missing: Some(why), ..part_of_ruby("std", version) }]);
    match choice {
        Choice::None => missing("unknown", "no Ruby installation found".into()),
        Choice::Other { wanted, have } => {
            let (version, asked) = match wanted {
                Wanted::Version(engine) => (engine.to_string(), format!("the project asks for Ruby {engine}")),
                Wanted::Unreadable => ("unknown".into(), "the project asks for a Ruby with a text that names no version".to_string()),
            };
            missing(&version, have.as_ref().map_or_else(|| format!("{asked}, and no Ruby installation was found"), |have| format!("{asked}, this computer has {have}")))
        }
        Choice::Found(ruby) => libraries_of(at, ruby, None),
        Choice::Near { ruby, locked } => libraries_of(at, ruby, Some(locked)),
    }
}

/// What the index gets from this Ruby. If the lock file names another one, an entry says so.
fn libraries_of(at: &Place, ruby: &installed::Ruby, locked: Option<&Engine>) -> Result<Vec<Library>> {
    let standard = Library { source: Some(ruby.library.clone()), exclude: strings(&TOOLS_OF_RUBY), import: Some(REQUIRE.into()), ..part_of_ruby("std", &ruby.label()) };
    let core = part_of_ruby("core", &ruby.label());
    let mut partly = Vec::new();
    let core = match (signatures_of(at, ruby), public_signatures(ruby)) {
        (Some((signatures, public)), _) => {
            let files = signatures.unreadable()?;
            partly.extend((!files.is_empty()).then(|| format!("cannot read these files: {}", files.join(", and "))));
            let is_other = |series: &&str| !Engine::new("ruby", &ruby.version).is(&Engine::new("ruby", series));
            let series = public.as_ref().map(|public| public.series).filter(is_other);
            partly.extend(series.map(|series| format!("the library core has the signatures of Ruby {series}, as those of Ruby {} are not known", ruby.version)));
            let version = public.and_then(|public| public.mark).map_or(ruby.label(), |mark| format!("{}#{mark}", ruby.label()));
            Library { fetch: Some(signatures.key()?), version, ..core }
        }
        (None, Some(_)) => {
            let download = "run once in the repository: scratchcrew index --build, which gets them from rubygems.org";
            Library { missing: Some("this Ruby came without its signatures, the gem rbs".into()), download: Some(download.into()), ..core }
        }
        (None, None) => Library { missing: Some(format!("no signatures are known for Ruby {}", ruby.version)), ..core },
    };
    // The rest of the signatures is there, so what is wrong with them is an entry of its own.
    let partly = (!partly.is_empty()).then(|| Library { missing: Some(partly.join(". Also, ")), ..part_of_ruby("signatures", &ruby.label()) });
    let locked = locked.map(|locked| {
        let why = format!("the lock file names Ruby {locked}, which is not on this computer. The library std is that of Ruby {}", ruby.label());
        Library { missing: Some(why), ..part_of_ruby("ruby", &locked.to_string()) }
    });
    Ok([standard, core].into_iter().chain(partly).chain(locked).collect())
}

/// The signatures that came with this Ruby: those of the oldest `rbs` in the gem folders of the
/// installation. A newer one that someone installed there can name methods that this Ruby does not
/// have. The folders of a user and of a work tree can hold an older one, so they do not count. JRuby and
/// the packages of some distributions come without the gem, so the copy of the gem server counts next.
fn signatures_of(at: &Place, ruby: &installed::Ruby) -> Option<(Signatures, Option<PublicSignatures>)> {
    let is_rbs = |name: &str| name.strip_prefix("rbs-").is_some_and(|version| version.starts_with(|c: char| c.is_ascii_digit()));
    let mut found: Vec<PathBuf> = ruby.own_gems.iter().flat_map(|home| files::entries(&home.join("gems"), is_rbs)).collect();
    found.sort_by_key(|folder| super::numbers(&files::name(folder)));
    let own = found.iter().find_map(|rbs| Some((Signatures::of(rbs, ruby)?, None)));
    own.or_else(|| {
        let (series, version) = public_signatures(ruby)?;
        let (exact, folder) = remote::held(at, "rbs", version)?;
        Some((Signatures::of(&folder, ruby)?, Some(PublicSignatures { series, mark: mark_of(&exact.version).map(String::from) })))
    })
}

/// The signatures from the gem server.
struct PublicSignatures {
    /// The series of Ruby that they are for.
    series: &'static str,
    /// The mark of a copy from another server than rubygems.org.
    mark: Option<String>,
}

/// The version of the gem `rbs` that the Ruby project ships with each series of the language.
const SHIPPED_SIGNATURES: [(&str, &str); 7] = [("3.0", "1.4.0"), ("3.1", "2.7.0"), ("3.2", "2.8.2"), ("3.3", "3.4.0"), ("3.4", "3.8.0"), ("4.0", "3.10.0"), ("4.1", "4.4.0")];

/// The entry for the series of this Ruby. For a newer Ruby than the table knows, it is the last one, as a new
/// series keeps nearly all classes and methods of the one before.
fn public_signatures(ruby: &installed::Ruby) -> Option<(&'static str, &'static str)> {
    SHIPPED_SIGNATURES.iter().rev().find(|(series, _)| super::numbers(series) <= super::numbers(&ruby.version)).copied()
}

/// Gets the signatures for a Ruby that came without them. A server without an answer fails the list, as
/// for the gems.
fn bring_signatures(at: &Place, ruby: &installed::Ruby) -> Result<()> {
    let Some((_, version)) = public_signatures(ruby).filter(|_| signatures_of(at, ruby).is_none() && !remote::server().is_closed()) else { return Ok(()) };
    match remote::fetch(at, "rbs", Some(version)) {
        Err(e) if e.is::<registry::NoAnswer>() => Err(e),
        Err(e) => {
            eprintln!("cannot get the signatures of Ruby {}: {e:#}", ruby.version);
            Ok(())
        }
        Ok(_) => Ok(()),
    }
}

/// What a call about a repository starts from. The projects have the builds of gems for their Ruby.
struct Look<'a> {
    at: &'a Place,
    projects: Vec<Project>,
    computer: &'static Computer,
    choice: Choice,
}

impl<'a> Look<'a> {
    fn at(at: &'a Place, mut projects: Vec<Project>) -> Result<Look<'a>> {
        let computer = Computer::look()?;
        let choice = choose(computer, &at.tree, &projects);
        for lock in projects.iter_mut().map(|project| &mut project.lock) {
            let for_java = choice.ruby().map_or_else(|| lock.is_for_java(), installed::Ruby::is_java);
            lock.take_builds(for_java);
        }
        Ok(Look { at, projects, computer, choice })
    }

    fn gems(&self) -> Result<Vec<Gems<'_>>> {
        self.projects.iter().map(|project| Gems::of(self.at, project, self.choice.ruby(), self.computer)).collect()
    }
}

/// The one Ruby for a repository. The file of a version manager lies at its top or beside a lock file.
fn choose(computer: &Computer, tree: &Path, projects: &[Project]) -> Choice {
    let locked = projects.iter().find_map(|project| Some((project.lock.ruby.as_ref()?, Allowed::of(&project.root))));
    let usual = Engine::new(if !projects.is_empty() && projects.iter().all(|project| project.lock.is_for_java()) { installed::JAVA } else { "ruby" }, "");
    computer.choose(tree, &folders_of(tree, projects), locked, &usual)
}

/// The folders whose files choose the Ruby, the best first: those of the projects, the uppermost first. A file nearer to
/// a project counts before one of the repository.
fn folders_of<'a>(tree: &'a Path, projects: &'a [Project]) -> Vec<&'a Path> {
    let mut folders: Vec<&Path> = projects.iter().map(|project| project.root.as_path()).collect();
    folders.sort_by_key(|folder| folder.components().count());
    folders.push(tree);
    folders
}

/// The path of the file that a line of a Gemfile evaluates. Ruby can join it from several texts, and a path from
/// `__FILE__` goes up from the file itself.
fn part_of_gemfile(line: &str) -> Option<String> {
    let (_, call) = line.split_once("eval_gemfile")?;
    let call = [" if ", " unless "].iter().fold(call, |call, word| call.split(word).next().unwrap_or(call));
    let texts = call.split(['"', '\'']).skip(1).step_by(2).take(if call.contains(".join") { usize::MAX } else { 1 });
    let path = texts.collect::<Vec<_>>().join("/");
    let path = path.strip_prefix("#{").and_then(|rest| rest.split_once('}')).map_or(path.as_str(), |(_, below)| below);
    let is_from_file = call.contains("expand_path") && call.contains("__FILE__");
    Some(if is_from_file { path.strip_prefix("../").unwrap_or(path) } else { path }.to_string())
}

/// The files that a `Gemfile` runs as parts of itself.
fn parts_of_gemfiles(tree: &Path) -> Result<Vec<PathBuf>> {
    let from = files::of_project(tree, &SKIP, files::DEPTH, &|n| n == "Gemfile" || n == "gems.rb")?;
    let parts = |_: &Path, text: &str| text.lines().filter_map(part_of_gemfile).collect::<Vec<_>>().join("\n");
    Ok(reads::named(tree, &from, &parts, &|_| true))
}

impl Look<'_> {
    /// The versions of a lock file that is older than the files that it was made from. `parts` are the files that a
    /// `Gemfile` reads.
    fn refused(&self, parts: &[PathBuf]) -> Result<Refused> {
        let mut refused = Refused::default();
        for project in &self.projects {
            let own = project.lock.gems().filter_map(|gem| if let Source::Folder { address } = &gem.source { Some(project.root.join(address)) } else { None });
            let folders: BTreeSet<PathBuf> = own.chain([project.root.clone()]).filter(|folder| absolute(folder).starts_with(&self.at.tree)).collect();
            let is_named = |name: &str| matches!(name, "Gemfile" | "gems.rb") || name.ends_with(".gemspec");
            let files = folders.iter().flat_map(|folder| files::entries(folder, is_named)).chain(parts.iter().filter(|part| part.starts_with(&project.root)).cloned());
            // A `Gemfile` can leave a gemspec beside it out, so one file that allows the version is enough.
            let texts = files.map(|file| files::text(&file)).collect::<Result<Vec<_>>>()?;
            let asked: Vec<_> = texts.iter().flat_map(|text| asked(text)).collect();
            for gem in project.gems() {
                let ranges = asked.iter().filter(|(name, _)| *name == gem.name).map(|(_, range)| range.as_deref());
                // The version of a build for Java has its platform behind it.
                let version = gem.version.split('-').next().unwrap_or_default();
                if let Some(named) = refusal(Form::Ruby, &[version], ranges) {
                    refused.add(&gem.name, &gem.version, named);
                }
            }
        }
        Ok(refused)
    }
}

impl Provider for Ruby {
    fn name(&self) -> &'static str {
        "ruby"
    }

    fn registry(&self) -> Option<&'static str> {
        Some(GEMS)
    }

    fn build_files(&self) -> &'static [&'static str] {
        &["Gemfile*", "*.gemfile", "*.gemfile.lock", "gems.rb", "gems.locked", "*.gemspec", ".ruby-version"]
    }

    /// The parts of a Gemfile in files of their own, and the files that choose the Ruby.
    fn reads(&self, tree: &Path) -> Result<Vec<PathBuf>> {
        let mut found = parts_of_gemfiles(tree)?;
        let projects = projects(tree)?;
        if !projects.is_empty() || is_unlocked_project(tree)? {
            found.extend(version_managers::reads(tree, folders_of(tree, &projects)));
        }
        Ok(found)
    }

    fn build_files_not_in(&self) -> &'static [&'static str] {
        &SKIP
    }

    /// The folders in the gem folders and never a gem folder itself, as `~/.gem` can hold a key too.
    fn caches(&self) -> Result<Vec<PathBuf>> {
        let computer = Computer::look()?;
        let inside = |home: PathBuf| ["gems", "bundler/gems", "specifications"].map(|folder| home.join(folder));
        Ok(computer.gem_folders()?.into_iter().flat_map(inside).chain(computer.libraries()).chain(version_managers::installs(installed::NAMES)?).collect())
    }

    fn refused(&self, at: &Place) -> Result<Refused> {
        Look::at(at, projects(&at.tree)?)?.refused(&parts_of_gemfiles(&at.tree)?)
    }

    fn list(&self, at: &Place) -> Result<Vec<Library>> {
        let projects = projects(&at.tree)?;
        let is_unlocked = projects.is_empty() && is_unlocked_project(&at.tree)?;
        if projects.is_empty() && !is_unlocked {
            return Ok(Vec::new());
        }
        let look = Look::at(at, projects)?;
        if let (Some(ruby), true) = (look.choice.ruby(), at.build_in.is_some()) {
            bring_signatures(at, ruby)?;
        }
        let mut found = from_ruby(at, &look.choice)?;
        if is_unlocked {
            let why = "the project has no Gemfile.lock, so the versions of its gems are not known".to_string();
            found.push(Library { direct: true, missing: Some(why), download: Some("run: bundle install".into()), ..gem_library("dependencies", Exact::plain("unknown")) });
        }
        let mut gems = look.gems()?;
        if at.build_in.is_some() {
            bring(at, &mut gems, |gems, gem| gems.is_direct(gem))?;
        }
        let published = Published::kept(at);
        found.extend(gems.iter().flat_map(|gems| gems.project.gems().map(|gem| gems.library(gem))).map(|library| as_published(library, &published)));
        add_unlisted(self, &mut found, true, named(&at.tree)?.into_iter().filter(|name| published.proves(name)));
        Ok(found)
    }

    /// From the lock file.
    fn related(&self, at: &Place, owners: &Owners) -> Result<Vec<Library>> {
        let projects = projects(&at.tree)?;
        if projects.is_empty() {
            return Ok(Vec::new());
        }
        let look = Look::at(at, projects)?;
        let mut all = look.gems()?;
        let used: BTreeSet<&str> = all.iter().flat_map(|gems| gems.used_by(owners)).map(|(_, used)| used.name.as_str()).collect();
        // The index wants these as it wants the direct ones, which `list` gets in the same way.
        if at.build_in.is_some() && !owners.are_direct() {
            bring(at, &mut all, |_, gem| used.contains(gem.name.as_str()))?;
        }
        let published = Published::kept(at);
        let library = |gems: &Gems, owner: &Gem, used: &Gem| Library { near: Some(owner.name.clone()), ..as_published(gems.library(used), &published) };
        Ok(all.iter().flat_map(|gems| gems.used_by(owners).into_iter().map(|(owner, used)| library(gems, owner, used))).collect())
    }

    fn origin(&self, at: &Place, library: &Library) -> Result<Origin> {
        if library.standard {
            let series: Vec<&str> = library.version.split('.').take(2).collect();
            let pages = (series.len() == 2).then(|| format!("https://docs.ruby-lang.org/en/{}/", series.join(".")));
            let code = if library.version.contains(installed::JAVA) { "https://github.com/jruby/jruby" } else { "https://github.com/ruby/ruby" };
            return Ok(origin::of(Some(code), [pages.as_deref(), None]));
        }
        if let Some(told) = remote::origin(at, &library.name, &library.version) {
            return Ok(told);
        }
        let look = Look::at(at, projects(&at.tree)?)?;
        for gems in look.gems()? {
            let Some(gem) = gems.project.gems().find(|gem| gem.name == library.name && gems.library(gem).version == library.version) else { continue };
            if let Source::Git { address, .. } = &gem.source {
                return Ok(origin::of(Some(address), [None, None]));
            }
            if let Some(found) = gems.find(gem) {
                return Ok(found.origin());
            }
        }
        let anywhere = gem::find(&look.computer.gem_folders()?, &library.name, &library.version, &gem::for_all_platforms());
        Ok(anywhere.map(|found| found.origin()).unwrap_or_default())
    }

    /// Without a version, the lock file of the project gives it. A gem that the lock files have only
    /// from another source than rubygems.org never comes from there, whatever the version: the gem of this
    /// name there can be another one. An installed gem counts after the server, as nothing says
    /// where it is from.
    fn resolve(&self, at: &Place, name: &str, version: Option<&str>) -> Result<Option<Library>> {
        if !is_part(name) || version.is_some_and(|v| !is_part(released(v))) {
            return Ok(None);
        }
        let look = Look::at(at, projects(&at.tree)?)?;
        let (mut refusal, mut locked, mut installed) = (None, None, None);
        for gems in look.gems()? {
            let project = gems.project;
            for gem in project.lock.gems().filter(|gem| gem.name == name) {
                if project.is_own(gem) {
                    refusal = Some(anyhow!("the gem {name} is code of the repository, which the index has already"));
                    continue;
                }
                let is_public = gem.source.is_public();
                let is_wanted = version.map(released).is_none_or(|v| v == gem.version || Some(v) == gem.version.split('-').next());
                let library = if is_wanted && !is_public { gems.private_library(gem)? } else { gems.library(gem) };
                if !is_public {
                    let why = library.missing.as_deref().unwrap_or("not installed");
                    refusal = Some(anyhow!("the project does not get the gem {name} from rubygems.org, and it is {why}"));
                }
                if !is_wanted || version.is_some_and(|v| !has_content(v, &library.version)) {
                    continue;
                }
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
        let wanted = locked.or_else(|| version.map(|v| released(v).to_string()));
        let is_public = || Ok::<_, anyhow::Error>(!at.is_private() || Published::kept(at).has(name) || Published::now(at)?.has(name));
        let from_public = || {
            may_ask_registry(&at.unless(is_public()?), name, version)?;
            from_server(at, name, wanted.as_deref())
        };
        let served = match refusal {
            Some(refusal) if !is_locked => Err(refusal),
            _ => from_public(),
        };
        if served.is_err() && installed.is_some() {
            return Ok(installed);
        }
        if served.is_err()
            && let Some(version) = wanted
            && let Some(found) = gem::find(&look.computer.gem_folders()?, name, &version, &gem::for_all_platforms())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_near_a_project_counts_before_that_of_the_repository() {
        let at = scratchcrew_testing::Folder::new("scratchcrew-ruby");
        let choices = |at: &Path| {
            let projects = projects(at).unwrap();
            let version = |folder: &&Path| version_managers::chosen(at, folder, installed::NAMES)?.version().map(String::from);
            folders_of(at, &projects).iter().find_map(version)
        };
        at.file(".tool-versions", "ruby 4.0.9\n");
        at.file("a/deep/Gemfile.lock", "");
        assert_eq!(choices(&at.0).as_deref(), Some("4.0.9"));
        at.file("a/.tool-versions", "ruby 3.4.8\n");
        assert_eq!(choices(&at.0).as_deref(), Some("3.4.8"));
        at.file("Gemfile.lock", "");
        at.file("A/Gemfile.lock", "");
        at.file("A/.tool-versions", "ruby 3.3.1\n");
        assert_eq!(choices(&at.0).as_deref(), Some("4.0.9"), "the repository is a project itself");
    }

    #[test]
    fn a_gemfile_names_its_parts_in_each_way_of_ruby() {
        for (line, path) in [
            ("eval_gemfile 'gems/common'", "gems/common"),
            ("eval_gemfile(\"gems/common.rb\") if ENV['CI']", "gems/common.rb"),
            ("eval_gemfile File.join('gems', 'common.rb') unless ENV['CI']", "gems/common.rb"),
            ("eval_gemfile File.join(__dir__, \"gems\", \"common.rb\")", "gems/common.rb"),
            ("eval_gemfile \"#{__dir__}/gems/common.rb\"", "/gems/common.rb"),
            ("eval_gemfile File.expand_path('../gems/common.rb', __FILE__)", "gems/common.rb"),
            ("eval_gemfile File.expand_path('../common.rb', __dir__)", "../common.rb"),
        ] {
            assert_eq!(part_of_gemfile(line).as_deref(), Some(path), "{line}");
        }
        assert_eq!(part_of_gemfile("gem 'left'"), None);
    }
}
