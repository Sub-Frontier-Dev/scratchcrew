//! Ruby: the standard library and the built-in classes of the Ruby of the project, and the gems of
//! `Gemfile.lock` in the gem folders of RubyGems and Bundler. A `Gemfile` and a gemspec are programs,
//! so this provider runs neither of them, and it installs nothing.

mod engine;
mod gem;
mod installed;
mod lock;
mod private;
mod remote;
mod signatures;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Result, anyhow, bail};
use regex::Regex;

use self::remote::Published;
use super::exact::{Exact, has_content, is_digest, may_ask_registry, released};
use super::{Place, Provider, add_unlisted, files, is_word, origin, registry, strings};
use engine::Engine;
use gem::Installed;
use installed::{Choice, Computer, Wanted};
use lock::{Gem, Lock, Source};
use scratchcrew_index::index::provider::{Library, Origin};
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

/// The library, which counts as public only if rubygems.org has a gem of its name.
fn as_published(library: Library, published: &Published) -> Library {
    Library { public: library.public && published.has(&library.name), ..library }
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
    /// The names of the gems that the project uses itself, by `find_direct`.
    direct: BTreeSet<String>,
}

impl<'a> Gems<'a> {
    fn of(at: &'a Place, project: &'a Project, ruby: Option<&'a installed::Ruby>, computer: &Computer) -> Result<Gems<'a>> {
        let written = installed::written_folders(&project.root);
        let mut others: Vec<PathBuf> = ruby.into_iter().flat_map(|ruby| ruby.gems.clone()).chain(computer.gem_folders()?).collect();
        others.retain(|folder| !written.contains(folder));
        let mut gems = Gems { at, project, written, others, ruby, refused: BTreeMap::new(), direct: BTreeSet::new() };
        gems.find_direct();
        Ok(gems)
    }

    /// Finds the gems that the `Gemfile` names. If one of them has no code of its own, such as `rails`, the
    /// project uses the gems that this one names. That shows only in the files of a gem, so this runs
    /// again when more gems are there. True if it found another one than before.
    fn find_direct(&mut self) -> bool {
        let by_name = self.by_name();
        let mut direct = BTreeSet::new();
        let mut waiting: Vec<&str> = self.project.lock.direct().into_iter().collect();
        while let Some(name) = waiting.pop() {
            if direct.insert(name.to_string())
                && let Some(gem) = by_name.get(name)
                && gem::has_no_code(&self.library(gem))
            {
                waiting.extend(gem.uses.iter().map(String::as_str));
            }
        }
        let has_more = !direct.is_subset(&self.direct);
        self.direct = direct;
        has_more
    }

    fn by_name(&self) -> BTreeMap<&'a str, &'a Gem> {
        let project = self.project;
        project.gems().map(|gem| (gem.name.as_str(), gem)).collect()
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

    fn is_direct(&self, gem: &Gem) -> bool {
        self.direct.contains(&gem.name)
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
fn bring(at: &Place, all: &mut [Gems]) -> Result<()> {
    if remote::server().is_closed() {
        return Ok(());
    }
    let mut failed = BTreeMap::new();
    let published = if all.iter().any(|gems| gems.project.gems().any(|gem| gem.source.is_public())) { Published::now(at) } else { Ok(Published::kept(at)) };
    for gems in all.iter_mut() {
        loop {
            bring_private(at, gems)?;
            for gem in gems.project.gems().filter(|gem| gem.source.is_public() && gems.public_copy(gem).is_none() && (gems.is_direct(gem) || gems.find(gem).is_some())) {
                let name = format!("{} {}", gem.name, gem.version);
                match &published {
                    Ok(published) if !published.has(&gem.name) || failed.contains_key(&name) => continue,
                    Ok(_) => {}
                    Err(e) => {
                        failed.insert(name, format!("{e:#}"));
                        return not_brought(&failed);
                    }
                }
                if let Err(e) = remote::fetch(at, &gem.name, Some(&gem.version)) {
                    failed.insert(name, format!("{e:#}"));
                    if e.is::<registry::NoAnswer>() {
                        return not_brought(&failed);
                    }
                }
            }
            if !gems.find_direct() {
                break;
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

/// Gets the direct gems of other servers. One that a server does not give stays in the list with the reason.
fn bring_private(at: &Place, gems: &mut Gems) -> Result<()> {
    let project = gems.project;
    for gem in project.gems().filter(|gem| !gem.source.is_public()) {
        let Source::Server { addresses } = &gem.source else { continue };
        if !gems.is_direct(gem) || gems.library(gem).source.is_some() {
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
        Choice::Found(ruby) => {
            let standard = Library { source: Some(ruby.library.clone()), exclude: strings(&TOOLS_OF_RUBY), import: Some(REQUIRE.into()), ..part_of_ruby("std", &ruby.label()) };
            let core = part_of_ruby("core", &ruby.label());
            let core = match (signatures_of(at, ruby), public_signatures(ruby)) {
                (Some(signatures), _) => Library { fetch: Some(signatures.key()?), ..core },
                (None, Some(_)) => {
                    let download = "run once in the repository: scratchcrew index --build, which gets them from rubygems.org";
                    Library { missing: Some("this Ruby came without its signatures, the gem rbs".into()), download: Some(download.into()), ..core }
                }
                (None, None) => Library { missing: Some(format!("no signatures are known for Ruby {}", ruby.version)), ..core },
            };
            Ok(vec![standard, core])
        }
    }
}

/// The signatures that came with this Ruby: those of the oldest `rbs` in the gem folders of the
/// installation. A newer one that someone installed there can name methods that this Ruby does not
/// have. The folders of a user and of a work tree can hold an older one, so they do not count. JRuby and
/// the packages of some distributions come without the gem, so the copy of rubygems.org counts next.
fn signatures_of(at: &Place, ruby: &installed::Ruby) -> Option<Signatures> {
    let is_rbs = |name: &str| name.strip_prefix("rbs-").is_some_and(|version| version.starts_with(|c: char| c.is_ascii_digit()));
    let mut found: Vec<PathBuf> = ruby.own_gems.iter().flat_map(|home| files::entries(&home.join("gems"), is_rbs)).collect();
    found.sort_by_key(|folder| super::numbers(&files::name(folder)));
    let held = public_signatures(ruby).and_then(|version| remote::held(at, "rbs", version));
    found.iter().chain(&held).find_map(|rbs| Signatures::of(rbs, ruby))
}

/// The version of the gem `rbs` that the Ruby project ships with each series of the language.
const SHIPPED_SIGNATURES: [(&str, &str); 6] = [("3.0", "1.4.0"), ("3.1", "2.7.0"), ("3.2", "2.8.2"), ("3.3", "3.4.0"), ("3.4", "3.8.0"), ("4.0", "4.0.3")];

fn public_signatures(ruby: &installed::Ruby) -> Option<&'static str> {
    SHIPPED_SIGNATURES.iter().find(|(series, _)| ruby.version.starts_with(&format!("{series}."))).map(|(_, version)| *version)
}

/// Gets the signatures for a Ruby that came without them. A server without an answer fails the list, as
/// for the gems.
fn bring_signatures(at: &Place, ruby: &installed::Ruby) -> Result<()> {
    let Some(version) = public_signatures(ruby).filter(|_| signatures_of(at, ruby).is_none() && !remote::server().is_closed()) else { return Ok(()) };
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
    let locked = projects.iter().find_map(|project| project.lock.ruby.as_ref());
    let usual = Engine::new(if !projects.is_empty() && projects.iter().all(|project| project.lock.is_for_java()) { installed::JAVA } else { "ruby" }, "");
    let folders: Vec<&Path> = std::iter::once(tree).chain(projects.iter().map(|project| project.root.as_path())).collect();
    computer.choose(&folders, locked, &usual)
}

impl Provider for Ruby {
    fn name(&self) -> &'static str {
        "ruby"
    }

    fn registry(&self) -> Option<&'static str> {
        Some(GEMS)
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
            bring(at, &mut gems)?;
        }
        let published = Published::kept(at);
        found.extend(gems.iter().flat_map(|gems| gems.project.gems().map(|gem| gems.library(gem))).map(|library| as_published(library, &published)));
        let own = gems.iter().flat_map(|gems| gems.project.lock.gems().filter(|gem| gems.project.is_own(gem)).map(|gem| gem.name.clone()));
        add_unlisted(self, &mut found, named(&at.tree)?.into_iter().chain(own).filter(|name| !published.has(name)));
        Ok(found)
    }

    /// The gems that the direct gems use, one level.
    fn related(&self, at: &Place) -> Result<Vec<Library>> {
        let projects = projects(&at.tree)?;
        if projects.is_empty() {
            return Ok(Vec::new());
        }
        let look = Look::at(at, projects)?;
        let published = Published::kept(at);
        let mut found = Vec::new();
        for gems in look.gems()? {
            let by_name = gems.by_name();
            let mut told: BTreeSet<&str> = gems.direct.iter().map(String::as_str).collect();
            for from in gems.direct.iter().filter_map(|name| by_name.get(name.as_str())) {
                for used in from.uses.iter().filter_map(|name| by_name.get(name.as_str())) {
                    if told.insert(&used.name) {
                        found.push(Library { near: Some(from.name.clone()), ..as_published(gems.library(used), &published) });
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
        let is_private = || Ok::<_, anyhow::Error>(at.is_private && !Published::kept(at).has(name) && !Published::now(at)?.has(name));
        let from_public = || {
            may_ask_registry(&Place { is_private: is_private()?, ..at.clone() }, name, version)?;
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
