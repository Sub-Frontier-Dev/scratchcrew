//! What is installed on this computer: the Ruby of a project, and the folders where RubyGems and
//! Bundler keep gems. Ruby says itself where its library and its gems are, as each distribution
//! has other places. It is asked outside the repository. The settings of Bundler are read here,
//! as Bundler runs the `Gemfile`, which is code of the project.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::Result;
use serde::Deserialize;

use super::super::{files, home_or, numbers, set, tool, version_managers};
use super::engine::Engine;
use super::gemfile::Allowed;
use super::is_part;

/// What an installed Ruby says about itself.
#[derive(Debug, Clone, Default, Deserialize)]
pub(super) struct Ruby {
    /// The version of the language.
    pub version: String,
    /// The program, such as `ruby` or `jruby`, and its own version.
    pub engine: String,
    pub engine_version: String,
    /// The folder of the standard library.
    pub library: PathBuf,
    /// The folder of the compiled part of the standard library, if this program has one.
    pub compiled: Option<PathBuf>,
    /// The gem folders, those of the user first.
    pub gems: Vec<PathBuf>,
    /// The gem folders without those of the user.
    pub own_gems: Vec<PathBuf>,
    /// The folder with a gemspec for each gem of the standard library.
    pub default_gems: PathBuf,
}

/// Ruby starts without RubyGems, which would load the newest gem of a name from any gem folder, also for
/// a file of the standard library. So the question loads its files first. Then it asks RubyGems
/// without the variables, as they can name the gem folder of a work tree.
const QUESTION: &str = r#"require "json"; %w[GEM_HOME GEM_PATH].each { |name| ENV.delete(name) }; require "rubygems"; c = RbConfig::CONFIG; puts JSON.generate(version: RUBY_VERSION, engine: RUBY_ENGINE, engine_version: RUBY_ENGINE_VERSION, library: c["rubylibdir"], compiled: c["rubyarchdir"], gems: Gem.path, own_gems: Gem.path - [Gem.user_dir], default_gems: Gem.default_specifications_dir)"#;

/// The program that takes the builds of gems for Java.
pub(super) const JAVA: &str = "jruby";

impl Ruby {
    /// Without the options of the caller, which can load code of a project. JRuby starts faster with the
    /// option for short programs.
    fn ask(program: &Path) -> Option<Ruby> {
        let ruby: Ruby = serde_json::from_str(&tool::ask(program, &["--disable-gems", "-e", QUESTION], &[("RUBYOPT", ""), ("RUBYLIB", ""), ("JRUBY_OPTS", "--dev")])).ok()?;
        let named = [&ruby.version, &ruby.engine, &ruby.engine_version].into_iter().all(|text| is_part(text));
        named.then_some(ruby)
    }

    pub(super) fn is_java(&self) -> bool {
        self.engine == JAVA
    }

    fn engine(&self) -> Engine {
        Engine::new(&self.engine, &self.engine_version)
    }

    /// The version of the standard library: that of the language, and the program if it is not the usual
    /// one, as each program has other files.
    pub(super) fn label(&self) -> String {
        let engine = self.engine();
        if engine.is_usual() { self.version.clone() } else { format!("{}-{engine}", self.version) }
    }
}

/// The Ruby that a project gets on this computer.
#[derive(Debug)]
pub(super) enum Choice {
    Found(Ruby),
    /// The lock file names a version that is not here. This one is of the same series, or the `Gemfile` allows it.
    Near {
        ruby: Ruby,
        locked: Engine,
    },
    /// The project asks for a version, and this computer has another one or none.
    Other {
        wanted: Wanted,
        have: Option<String>,
    },
    None,
}

impl Choice {
    pub(super) fn ruby(&self) -> Option<&Ruby> {
        match self {
            Choice::Found(ruby) | Choice::Near { ruby, .. } => Some(ruby),
            Choice::Other { .. } | Choice::None => None,
        }
    }
}

/// What the files of version managers ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Wanted {
    Version(Engine),
    /// A text that names no version, which no Ruby can be right for.
    Unreadable,
}

fn rvm() -> Result<PathBuf> {
    home_or("rvm_path", ".rvm")
}

/// The names of Ruby in the files of version managers.
pub(super) const NAMES: &[&str] = &["ruby"];

/// The folders of version managers that hold one folder for each installed Ruby.
fn managers() -> Result<Vec<PathBuf>> {
    let mut managers = vec![home_or("RBENV_ROOT", ".rbenv")?.join("versions"), rvm()?.join("rubies"), scratchcrew_base::paths::home()?.join(".rubies"), "/opt/rubies".into()];
    managers.extend(version_managers::installs(NAMES)?);
    Ok(managers)
}

/// The newest one of the `folders` of version managers that fits. The name of a folder tells its program,
/// so that no other one starts.
fn newest(folders: &[PathBuf], wanted: &Engine) -> Option<Ruby> {
    let mut fitting: Vec<&PathBuf> = folders.iter().filter(|folder| Engine::parse(&files::name(folder)).is_some_and(|engine| engine.is(wanted))).collect();
    fitting.sort_by_key(|folder| numbers(&files::name(folder)));
    fitting.iter().rev().find_map(|folder| Ruby::ask(&folder.join("bin/ruby")).filter(|ruby| ruby.engine().is(wanted)))
}

/// The version that the files of version managers ask for in the `folders` of `tree`, best first.
fn wanted(tree: &Path, folders: &[&Path]) -> Option<Wanted> {
    let version = |text: &str| Engine::parse(text).map_or(Wanted::Unreadable, Wanted::Version);
    match folders.iter().find_map(|folder| version_managers::chosen(tree, folder, NAMES)) {
        Some(version_managers::Choice::Open) => return None,
        Some(version_managers::Choice::Unreadable(_)) => return Some(Wanted::Unreadable),
        Some(version_managers::Choice::Version(chosen, _)) => return Some(version(&chosen)),
        None => {}
    }
    let line = |text: String| text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')).map(String::from);
    folders.iter().find_map(|folder| {
        let named = files::text(&folder.join(".ruby-version")).ok().and_then(line)?;
        // rvm puts the name of a set of gems after the version. `system` is the Ruby of the computer.
        let named = named.split('@').next().unwrap_or_default();
        (named != "system").then(|| version(named))
    })
}

/// The Rubies of this computer. Each question to a Ruby starts a program, and each call of a provider
/// is a process of its own, so the first look counts for the whole call.
pub(super) struct Computer {
    on_path: Option<Ruby>,
    /// The folders of all Rubies of the version managers.
    installed: Vec<PathBuf>,
}

impl Computer {
    pub(super) fn look() -> Result<&'static Computer> {
        static FOUND: OnceLock<Computer> = OnceLock::new();
        if let Some(found) = FOUND.get() {
            return Ok(found);
        }
        let program = set("SCRATCHCREW_RUBY").map(PathBuf::from).or_else(|| tool::which("ruby"));
        let installed = managers()?.iter().flat_map(|manager| files::entries(manager, |name| !name.starts_with('.'))).collect();
        Ok(FOUND.get_or_init(|| Computer { on_path: program.and_then(|program| Ruby::ask(&program)), installed }))
    }

    /// The Ruby for a repository whose lock file names the program `locked`. A file of a version
    /// manager in one of the `folders`, best first, is a demand, as the manager takes no other
    /// version. The lock file only notes the version that made it, so another one of the same series or one that
    /// the `Gemfile` allows can stand for it. Without a name, the platforms of the lock file say whether the
    /// gems are for `usual` or for another program.
    pub(super) fn choose(&self, tree: &Path, folders: &[&Path], locked: Option<(&Engine, Allowed)>, usual: &Engine) -> Choice {
        let of = |engine: &Engine| {
            let on_path = self.on_path.clone().filter(|ruby| ruby.engine().is(engine));
            // A package of a distribution can have JRuby only under its own name.
            let by_name = || tool::which(&engine.name).filter(|_| !engine.is_usual()).and_then(|program| Ruby::ask(&program)).filter(|ruby| ruby.engine().is(engine));
            on_path.or_else(|| newest(&self.installed, engine)).or_else(by_name)
        };
        let any = || of(usual).or_else(|| self.on_path.clone());
        let other = |wanted: Wanted| Choice::Other { wanted, have: any().map(|ruby| ruby.engine().to_string()) };
        match (wanted(tree, folders), locked) {
            (Some(wanted), _) => {
                let found = if let Wanted::Version(engine) = &wanted { of(engine) } else { None };
                found.map_or_else(|| other(wanted), Choice::Found)
            }
            (None, Some((locked, allowed))) => {
                let near = || of(&locked.series()).or_else(|| of(&Engine::new(&locked.name, "")).filter(|ruby| locked.is_usual() && allowed.has(&ruby.engine())));
                match of(locked) {
                    Some(ruby) => Choice::Found(ruby),
                    None => near().map_or_else(|| other(Wanted::Version(locked.clone())), |ruby| Choice::Near { ruby, locked: locked.clone() }),
                }
            }
            (None, None) => any().map_or(Choice::None, Choice::Found),
        }
    }

    /// The gem folders of this computer that no project names: those of the variables, of the Ruby
    /// on `PATH` and of each Ruby of a version manager.
    pub(super) fn gem_folders(&self) -> Result<Vec<PathBuf>> {
        let mut folders = of_variable("GEM_HOME");
        folders.extend(of_variable("GEM_PATH"));
        folders.extend(bundle_folders(None));
        folders.extend(self.on_path.iter().flat_map(|ruby| ruby.gems.clone()));
        folders.extend(self.installed.iter().flat_map(|installed| files::entries(&installed.join("lib/ruby/gems"), |_| true)));
        folders.extend(files::entries(&rvm()?.join("gems"), |_| true));
        let mut seen = BTreeSet::new();
        folders.retain(|folder| folder.is_absolute() && seen.insert(folder.clone()));
        Ok(folders)
    }

    /// The folders of the standard library, for the list of folders that this provider reads.
    pub(super) fn libraries(&self) -> Vec<PathBuf> {
        self.on_path.iter().flat_map(|ruby| [Some(ruby.library.clone()), ruby.compiled.clone(), Some(ruby.default_gems.clone())]).flatten().collect()
    }
}

fn of_variable(name: &str) -> Vec<PathBuf> {
    set(name).iter().flat_map(|value| value.split(':')).map(PathBuf::from).collect()
}

/// The gem folders that the commands of a project write: `GEM_HOME` and those of Bundler. A gem in one
/// of them can be a build of the project itself, also under the name and version of a public gem.
pub(super) fn written_folders(root: &Path) -> Vec<PathBuf> {
    let mut folders = bundle_folders(Some(root));
    folders.extend(of_variable("GEM_HOME"));
    folders
}

/// The value of one setting in a file of Bundler, such as `BUNDLE_PATH: "vendor/bundle"`. Bundler
/// writes one setting in a line, and its own parser of this file knows no more of YAML.
fn setting(file: &Path, name: &str) -> Option<String> {
    let text = files::text(file).ok()?;
    let value = text.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))?.trim().trim_matches(['"', '\'']);
    (!value.is_empty()).then(|| value.to_string())
}

/// The folders that Bundler makes below a path that is set, one for each program of the language.
const PROGRAMS: [&str; 3] = ["ruby", "jruby", "truffleruby"];

/// Where Bundler puts the gems of a standalone bundle. It writes no setting for this folder.
const STANDALONE: &str = "bundle";

/// The gem folders of Bundler for the project in `root`: that of its settings, and those that are usual.
/// Without a project, that of the settings of the user.
pub(super) fn bundle_folders(root: Option<&Path>) -> Vec<PathBuf> {
    let of_project = root.map(|root| set("BUNDLE_APP_CONFIG").map_or_else(|| root.join(".bundle"), |folder| root.join(folder)).join("config"));
    let of_user = || {
        let folder = set("BUNDLE_USER_HOME").map(PathBuf::from).or_else(|| Some(scratchcrew_base::paths::home().ok()?.join(".bundle")));
        set("BUNDLE_USER_CONFIG").map(PathBuf::from).or_else(|| Some(folder?.join("config")))
    };
    const PATH: &str = "BUNDLE_PATH";
    let named = of_project.and_then(|file| setting(&file, PATH)).or_else(|| set(PATH)).or_else(|| setting(&of_user()?, PATH));
    let base = root.unwrap_or(Path::new("/"));
    let mut paths: Vec<PathBuf> = named.iter().map(|path| base.join(path)).collect();
    paths.extend(root.into_iter().flat_map(|root| [root.join("vendor/bundle"), root.join(".bundle"), root.join(STANDALONE)]));
    // Each folder of a program has one for each version of its interface.
    let below = |path: &PathBuf| PROGRAMS.iter().flat_map(|program| files::entries(&path.join(program), |_| true)).collect::<Vec<_>>();
    paths.iter().flat_map(|path| below(path).into_iter().chain([path.clone()])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn the_files_of_version_managers_name_the_ruby_of_a_project() {
        for (file, text, version) in [
            (".ruby-version", "3.4.1\n", Some("3.4.1")),
            (".ruby-version", "\n# ours\nruby-3.3\n", Some("3.3")),
            (".ruby-version", "system\n", None),
            (".ruby-version", "ruby-3.3.1@shop\n", Some("3.3.1")),
            (".tool-versions", "nodejs 22.1.0\nruby 3.4.1 3.3.0\n", Some("3.4.1")),
            (".tool-versions", "nodejs 22.1.0\n", None),
            ("mise.toml", "[tools]\nruby = \"3.4.8\"\n", Some("3.4.8")),
            (".tool-versions", "ruby jruby-9.4.8.0\n", Some("jruby-9.4.8.0")),
        ] {
            let at = Folder::new("scratchcrew-ruby-version");
            at.file(file, text);
            assert_eq!(wanted(&at.0, &[&at.0]), version.map(|version| Wanted::Version(Engine::parse(version).unwrap())), "{file}: {text}");
        }
        for text in ["../../evil\n", "3.4 or later\n", "@shop\n"] {
            let at = Folder::new("scratchcrew-ruby-version");
            at.file(".ruby-version", text);
            assert_eq!(wanted(&at.0, &[&at.0]), Some(Wanted::Unreadable), "{text}");
        }
        for (file, text) in [("mise.toml", "[tools]\nruby = '3.4.8'\n"), (".tool-versions", "ruby 3.4.8\n"), ("mise/config.toml", "[tools]\nruby = '3.4.8'\n")] {
            let at = Folder::new("scratchcrew-ruby-version");
            at.file("app/.ruby-version", "4.1.0\n");
            at.file(file, text);
            let found = wanted(&at.0, &[&at.0, &at.join("app")]);
            assert_eq!(found, Some(Wanted::Version(Engine::parse("3.4.8").unwrap())), "mise and asdf leave .ruby-version out: {file}");
        }
        let ruby = |version: &str, engine: &str, own: &str| Ruby { version: version.into(), engine: engine.into(), engine_version: own.into(), ..Default::default() }.label();
        assert_eq!([ruby("3.4.13", "ruby", "3.4.13"), ruby("3.1.7", "jruby", "9.4.14.0")], ["3.4.13", "3.1.7-jruby-9.4.14.0"]);
    }

    #[test]
    fn the_settings_of_bundler_name_its_gem_folder() {
        let at = Folder::new("scratchcrew-ruby-bundle");
        at.file(".bundle/config", "---\nBUNDLE_WITHOUT: \"production\"\nBUNDLE_PATH__SYSTEM: \"false\"\nBUNDLE_PATH: \"deps\"\n");
        std::fs::create_dir_all(at.join("deps/ruby/3.4.0")).unwrap();
        std::fs::create_dir_all(at.join("vendor/bundle/ruby/3.3.0")).unwrap();
        std::fs::create_dir_all(at.join("vendor/bundle/jruby/3.1.0")).unwrap();
        std::fs::create_dir_all(at.join("bundle/ruby/4.1.0")).unwrap();
        let found = bundle_folders(Some(&at.0));
        for folder in ["deps/ruby/3.4.0", "vendor/bundle/ruby/3.3.0", "vendor/bundle/jruby/3.1.0", "bundle/ruby/4.1.0"] {
            assert!(found.contains(&at.join(folder)), "{folder}: {found:?}");
        }
        assert_eq!(setting(&at.join(".bundle/config"), "BUNDLE_WITHOUT").as_deref(), Some("production"));
        assert_eq!(setting(&at.join(".bundle/config"), "BUNDLE_JOBS"), None);
        assert_eq!(setting(&at.join("none"), "BUNDLE_PATH"), None);
    }
}
