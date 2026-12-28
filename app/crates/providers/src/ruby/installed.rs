//! What is installed on this computer: the Ruby of a project, and the folders where RubyGems and
//! Bundler keep gems. Ruby says itself where its library and its gems are, as each distribution
//! has other places. It is asked outside the repository. The settings of Bundler are read here,
//! as Bundler runs the `Gemfile`, which is code of the project.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::Result;
use serde::Deserialize;

use super::super::{files, numbers, set, tool};
use super::is_part;

/// What an installed Ruby says about itself.
#[derive(Debug, Clone, Default, Deserialize)]
pub(super) struct Ruby {
    pub version: String,
    /// The program, such as `ruby` or `jruby`.
    engine: String,
    /// The folder of the standard library.
    pub library: PathBuf,
    /// The folder of the compiled part of the standard library.
    pub compiled: PathBuf,
    /// The gem folders, those of the user first.
    pub gems: Vec<PathBuf>,
    /// The folder with a gemspec for each gem of the standard library.
    pub default_gems: PathBuf,
}

const QUESTION: &str = r#"require "json"; c = RbConfig::CONFIG; puts JSON.generate(version: RUBY_VERSION, engine: RUBY_ENGINE, library: c["rubylibdir"], compiled: c["rubyarchdir"], gems: Gem.path, default_gems: Gem.default_specifications_dir)"#;

impl Ruby {
    /// Without the options of the caller, which can load code of a project.
    fn ask(program: &Path) -> Option<Ruby> {
        let ruby: Ruby = serde_json::from_str(&tool::ask(program, &["-e", QUESTION], &[("RUBYOPT", ""), ("RUBYLIB", "")])).ok()?;
        is_part(&ruby.version).then_some(ruby)
    }

    fn is(&self, wanted: &str) -> bool {
        let wanted = plain(wanted);
        self.engine == "ruby" && (self.version == wanted || self.version.starts_with(&format!("{wanted}.")))
    }
}

/// The Ruby that a project gets on this computer.
#[derive(Debug)]
pub(super) enum Choice {
    Found(Ruby),
    /// The project asks for a version, and this computer has another one or none.
    Other {
        wanted: String,
        have: Option<String>,
    },
    None,
}

impl Choice {
    pub(super) fn ruby(&self) -> Option<&Ruby> {
        if let Choice::Found(ruby) = self { Some(ruby) } else { None }
    }
}

fn home_or(variable: &str, below_home: &str) -> Result<PathBuf> {
    Ok(set(variable).map(PathBuf::from).unwrap_or(scratchcrew_base::paths::home()?.join(below_home)))
}

fn rvm() -> Result<PathBuf> {
    home_or("rvm_path", ".rvm")
}

/// The folders of version managers that hold one folder for each installed Ruby.
fn managers() -> Result<Vec<PathBuf>> {
    Ok(vec![
        home_or("RBENV_ROOT", ".rbenv")?.join("versions"),
        rvm()?.join("rubies"),
        scratchcrew_base::paths::home()?.join(".rubies"),
        "/opt/rubies".into(),
        home_or("ASDF_DATA_DIR", ".asdf")?.join("installs/ruby"),
        home_or("MISE_DATA_DIR", ".local/share/mise")?.join("installs/ruby"),
    ])
}

/// A version without the name of the program that some tools put before it.
fn plain(version: &str) -> &str {
    version.strip_prefix("ruby-").unwrap_or(version)
}

fn newest(folders: impl Iterator<Item = PathBuf>) -> Option<Ruby> {
    let mut folders: Vec<PathBuf> = folders.collect();
    folders.sort_by_key(|folder| numbers(&files::name(folder)));
    folders.iter().rev().find_map(|folder| Ruby::ask(&folder.join("bin/ruby")))
}

/// The version that the files of version managers ask for in the folder `root`.
fn wanted(root: &Path) -> Option<String> {
    let line = |text: String| text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')).map(String::from);
    let of_tools = |text: String| text.lines().find_map(|l| l.trim().strip_prefix("ruby ").and_then(|v| v.split_whitespace().next()).map(String::from));
    let named = files::text(&root.join(".ruby-version")).ok().and_then(line).or_else(|| files::text(&root.join(".tool-versions")).ok().and_then(of_tools));
    // `system` stands for the Ruby of the computer.
    named.filter(|version| is_part(version) && version != "system")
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

    /// The Ruby for a repository whose lock file names the version `locked`. A file of a version
    /// manager in one of the `folders`, best first, is a demand, as the manager takes no other version. The lock file only says
    /// which Ruby made it, so that one comes first if it is there.
    pub(super) fn choose(&self, folders: &[&Path], locked: Option<&str>) -> Choice {
        let of_version = |version: &str| {
            let fits = |folder: &&PathBuf| {
                let name = files::name(folder);
                plain(&name) == plain(version) || plain(&name).starts_with(&format!("{}.", plain(version)))
            };
            let on_path = self.on_path.clone().filter(|ruby| ruby.is(version));
            on_path.or_else(|| newest(self.installed.iter().filter(fits).cloned()))
        };
        let any = || self.on_path.clone().or_else(|| newest(self.installed.iter().cloned()));
        match folders.iter().find_map(|folder| wanted(folder)) {
            Some(version) => match of_version(&version) {
                Some(ruby) => Choice::Found(ruby),
                None => Choice::Other { wanted: plain(&version).into(), have: any().map(|ruby| ruby.version) },
            },
            None => locked.and_then(of_version).or_else(any).map_or(Choice::None, Choice::Found),
        }
    }

    /// The gem folders of this computer that no project names: those of the variables, of the Ruby
    /// on `PATH` and of each Ruby of a version manager.
    pub(super) fn gem_folders(&self) -> Result<Vec<PathBuf>> {
        let of_variables = ["GEM_HOME", "GEM_PATH"].into_iter().filter_map(set);
        let mut folders: Vec<PathBuf> = of_variables.flat_map(|value| value.split(':').map(PathBuf::from).collect::<Vec<_>>()).collect();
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
        self.on_path.iter().flat_map(|ruby| [ruby.library.clone(), ruby.compiled.clone(), ruby.default_gems.clone()]).collect()
    }
}

/// The value of one setting in a file of Bundler, such as `BUNDLE_PATH: "vendor/bundle"`. Bundler
/// writes one setting in a line, and its own parser of this file knows no more of YAML.
fn setting(file: &Path, name: &str) -> Option<String> {
    let text = files::text(file).ok()?;
    let value = text.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))?.trim().trim_matches(['"', '\'']);
    (!value.is_empty()).then(|| value.to_string())
}

/// The gem folders of Bundler for the project in `root`: that of its settings, and the two that are usual.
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
    paths.extend(root.into_iter().flat_map(|root| [root.join("vendor/bundle"), root.join(".bundle")]));
    // Bundler puts the program and the version of its interface below a path that is set.
    paths.iter().flat_map(|path| files::entries(&path.join("ruby"), |_| true).into_iter().chain([path.clone()])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn the_files_of_version_managers_name_the_ruby_of_a_project() {
        for (file, text, version) in [
            (".ruby-version", "3.4.1\n", Some("3.4.1")),
            (".ruby-version", "\n# ours\nruby-3.3\n", Some("ruby-3.3")),
            (".ruby-version", "system\n", None),
            (".ruby-version", "../../evil\n", None),
            (".tool-versions", "nodejs 22.1.0\nruby 3.4.1 3.3.0\n", Some("3.4.1")),
            (".tool-versions", "nodejs 22.1.0\n", None),
        ] {
            let at = Folder::new("scratchcrew-ruby-version");
            at.file(file, text);
            assert_eq!(wanted(&at.0).as_deref(), version, "{file}: {text}");
        }
        let ruby = Ruby { version: "3.4.13".into(), engine: "ruby".into(), ..Default::default() };
        assert!(ruby.is("3.4.13") && ruby.is("3.4") && ruby.is("ruby-3.4") && !ruby.is("3.4.1") && !ruby.is("3.3"));
        assert!(!Ruby { engine: "jruby".into(), ..ruby }.is("3.4"));
    }

    #[test]
    fn the_settings_of_bundler_name_its_gem_folder() {
        let at = Folder::new("scratchcrew-ruby-bundle");
        at.file(".bundle/config", "---\nBUNDLE_WITHOUT: \"production\"\nBUNDLE_PATH__SYSTEM: \"false\"\nBUNDLE_PATH: \"deps\"\n");
        std::fs::create_dir_all(at.join("deps/ruby/3.4.0")).unwrap();
        std::fs::create_dir_all(at.join("vendor/bundle/ruby/3.3.0")).unwrap();
        let found = bundle_folders(Some(&at.0));
        for folder in ["deps/ruby/3.4.0", "vendor/bundle/ruby/3.3.0"] {
            assert!(found.contains(&at.join(folder)), "{folder}: {found:?}");
        }
        assert_eq!(setting(&at.join(".bundle/config"), "BUNDLE_WITHOUT").as_deref(), Some("production"));
        assert_eq!(setting(&at.join(".bundle/config"), "BUNDLE_JOBS"), None);
        assert_eq!(setting(&at.join("none"), "BUNDLE_PATH"), None);
    }
}
