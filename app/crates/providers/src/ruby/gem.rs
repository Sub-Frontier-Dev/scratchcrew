//! One installed gem: its folder, and what its gemspec says. RubyGems writes the gemspec of an
//! installed gem itself, always in one form, so its fields are read as text. The gemspec that the
//! author of a gem wrote is a program and is not read.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use scratchcrew_index::index::provider::{Library, Origin};

use super::super::{files, origin, strings};
use super::lock;

/// The folders at the top of a gem that hold no code that a project calls. Folders with these names
/// further down are code, such as `lib/rack/test`.
const LEFT_OUT: [&str; 8] = ["test", "tests", "spec", "specs", "features", "ext", "benchmark", "benchmarks"];

/// A gem with more files than this has something of its own, such as data.
const MOST_OF_NONE: usize = 20;

/// True for a gem that defines no method and has no compiled code, such as `rails` or `rspec`. It only
/// brings other gems. A gem without sources says nothing.
pub(super) fn has_no_code(gem: &Library) -> bool {
    let Some(folder) = gem.source.as_deref().filter(|folder| !folder.join("ext").is_dir()) else { return false };
    let mut code = Vec::new();
    for part in gem.parts.iter().map(|part| folder.join(part)) {
        if part.is_dir() {
            let Ok(found) = files::find(&part, &[], files::DEPTH, &is_code) else { return false };
            code.extend(found);
        } else if is_code(&files::name(&part)) {
            code.push(part);
        }
    }
    let defines = |file: &PathBuf| files::text(file).map_or(true, |text| text.lines().any(|line| line.trim_start().starts_with("def ")));
    code.len() <= MOST_OF_NONE && code.iter().all(|file| file.extension().is_some_and(|end| end == "rb")) && !code.iter().any(defines)
}

fn is_code(name: &str) -> bool {
    [".rb", ".so", ".bundle", ".jar"].iter().any(|end| name.ends_with(end))
}

#[derive(Debug)]
pub(super) struct Installed {
    pub folder: PathBuf,
    gemspec: String,
}

/// The gem in the gem folders `homes`. A gem of one version is the same in each of them. It counts
/// only with the gemspec that RubyGems writes at the end of an installation. The folder of a gem of
/// the standard library is empty and has its gemspec elsewhere.
pub(super) fn find(homes: &[PathBuf], name: &str, version: &str, platforms: &BTreeSet<String>) -> Option<Installed> {
    let full = |platform: &String| if platform.is_empty() { format!("{name}-{version}") } else { format!("{name}-{version}-{platform}") };
    homes.iter().flat_map(|home| platforms.iter().map(move |platform| (home, full(platform)))).find_map(|(home, full)| {
        let folder = home.join("gems").join(&full);
        let gemspec = files::text(&home.join("specifications").join(format!("{full}.gemspec"))).ok()?;
        folder.is_dir().then_some(Installed { folder, gemspec })
    })
}

/// The platforms of a gem that a caller names only by its version.
pub(super) fn for_all_platforms() -> BTreeSet<String> {
    BTreeSet::from([String::new()])
}

/// The gem of a Git repository. Its clone can hold several gems, each with a gemspec of its name.
pub(super) fn find_clone(homes: &[PathBuf], gem: &lock::Gem) -> Option<Installed> {
    let folder = clone_folder(&gem.source)?;
    let file = format!("{}.gemspec", gem.name);
    homes.iter().map(|home| home.join("bundler/gems").join(&folder)).filter(|clone| clone.is_dir()).find_map(|clone| {
        let gemspecs = files::find(&clone, &["vendor", "node_modules"], files::DEPTH, &|name| name == file).ok()?;
        let nearest = gemspecs.into_iter().min_by_key(|path| path.components().count())?;
        Some(Installed { folder: nearest.parent()?.to_path_buf(), gemspec: String::new() })
    })
}

/// The name that Bundler gives a clone: the end of its address and the first 12 digits of the revision.
fn clone_folder(source: &lock::Source) -> Option<String> {
    let lock::Source::Git { address, revision } = source else { return None };
    let name = address.trim_end_matches('/').rsplit(['/', ':']).next()?;
    let folder = format!("{}-{}", name.strip_suffix(".git").unwrap_or(name), revision.get(..12)?);
    super::is_part(&folder).then_some(folder)
}

/// The text values of a line such as `  s.require_paths = ["lib".freeze]`.
fn values(gemspec: &str, field: &str) -> Vec<String> {
    let line = gemspec.lines().find_map(|line| line.trim_start().strip_prefix("s.")?.strip_prefix(field)?.trim_start().strip_prefix('='));
    // The odd parts between quotes are the values.
    line.map(|line| line.split('"').skip(1).step_by(2).map(String::from).collect()).unwrap_or_default()
}

/// The address behind a name of the metadata, such as `"source_code_uri" => "https://example.org"`.
fn metadata(gemspec: &str, name: &str) -> Option<String> {
    let line = gemspec.lines().find(|line| line.trim_start().starts_with("s.metadata = "))?;
    let after = line.split_once(&format!("\"{name}\" => \""))?.1;
    after.split('"').next().map(String::from)
}

/// The Ruby files of a gem of the standard library, from the folder of that library.
pub(super) fn default_files(gemspecs: &Path, library: &Path, name: &str, version: &str) -> Option<Vec<PathBuf>> {
    let gemspec = files::text(&gemspecs.join(format!("{name}-{version}.gemspec"))).ok()?;
    let (listed, paths) = (values(&gemspec, "files"), values(&gemspec, "require_paths"));
    let path = format!("{}/", paths.first().map_or("lib", String::as_str));
    let inside = listed.iter().map(|file| file.strip_prefix(&path).unwrap_or(file)).filter(|file| file.ends_with(".rb")).map(PathBuf::from);
    Some(inside.filter(|file| library.join(file).is_file()).collect())
}

impl Installed {
    pub(super) fn origin(&self) -> Origin {
        let (code, documentation) = (metadata(&self.gemspec, "source_code_uri"), metadata(&self.gemspec, "documentation_uri"));
        let home = values(&self.gemspec, "homepage").into_iter().next();
        origin::of(code.as_deref(), [documentation.as_deref(), home.as_deref()])
    }

    /// The library with the Ruby files of this gem.
    pub(super) fn sources(&self, library: Library) -> Library {
        let path = values(&self.gemspec, "require_paths").into_iter().next().unwrap_or("lib".into());
        sources(&self.folder, &path, library)
    }
}

/// `library` with the Ruby files of the gem in `folder`, which a gem server gave. What such a gem says of
/// its folders is YAML in another file of the gem, so the usual folder counts. A few gems keep
/// their files one folder deeper and have none in `lib` itself. For those, no line that requires
/// a file is sure to be right.
pub(super) fn sources_of_server(folder: &Path, library: Library) -> Library {
    let found = sources(folder, "lib", library);
    let is_usual = !files::entries(&folder.join("lib"), |name| name.ends_with(".rb")).is_empty();
    Library { import: found.import.filter(|_| is_usual), ..found }
}

/// `library` with the Ruby files of the gem in `folder`. `require_path` is the folder that Ruby
/// searches for the files of the gem.
fn sources(folder: &Path, require_path: &str, library: Library) -> Library {
    let parts: Vec<PathBuf> = files::entries(folder, |name| !name.starts_with('.') && !LEFT_OUT.contains(&name)).iter().map(|part| PathBuf::from(files::name(part))).collect();
    let required = folder.join(require_path);
    // Rails loads the files of `app` by their names, so no line that requires them is right.
    let import = (required.is_dir() && !folder.join("app").is_dir()).then(|| "require \"{module/}\"".to_string());
    Library {
        source: Some(folder.to_path_buf()),
        parts,
        include: strings(&[".rb", ".md"]),
        names: other_names(&required, &library.name),
        import,
        import_skip: Path::new(require_path).components().filter(|part| matches!(part, std::path::Component::Normal(_))).count(),
        ..library
    }
}

/// The names under which code requires the gem, if they are other spellings of its name, such as
/// `active_support` for `activesupport` and `rspec/core` for `rspec-core`.
fn other_names(required: &Path, name: &str) -> Vec<String> {
    let letters = |text: &str| text.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_lowercase();
    let stems = files::entries(required, |file| file.ends_with(".rb")).into_iter().filter_map(|file| Some(file.file_stem()?.to_str()?.to_string()));
    let mut names: Vec<String> = stems.filter(|stem| stem != name && letters(stem) == letters(name)).collect();
    let nested = name.replace('-', "/");
    if nested != name && required.join(format!("{nested}.rb")).is_file() {
        names.push(nested);
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    const GEMSPEC: &str = r#"# -*- encoding: utf-8 -*-
# stub: rack 3.1.8 ruby lib

Gem::Specification.new do |s|
  s.name = "rack".freeze
  s.version = "3.1.8".freeze

  s.metadata = { "bug_tracker_uri" => "https://github.com/rack/rack/issues", "documentation_uri" => "https://rubydoc.info/github/rack/rack", "source_code_uri" => "https://github.com/rack/rack" } if s.respond_to? :metadata=
  s.require_paths = ["lib/rack-three".freeze, "ext".freeze]
  s.files = ["lib/optparse.rb".freeze, "optparse/ac.rb".freeze]
  s.homepage = "https://rack.example.org/".freeze
end
"#;

    #[test]
    fn the_gemspec_of_an_installed_gem_gives_its_fields() {
        assert_eq!(values(GEMSPEC, "require_paths"), ["lib/rack-three", "ext"]);
        assert_eq!(values(GEMSPEC, "files"), ["lib/optparse.rb", "optparse/ac.rb"]);
        assert_eq!(metadata(GEMSPEC, "source_code_uri").as_deref(), Some("https://github.com/rack/rack"));
        assert!(values(GEMSPEC, "licenses").is_empty() && metadata(GEMSPEC, "wiki_uri").is_none() && metadata("", "x").is_none());
        let origin = Installed { folder: PathBuf::new(), gemspec: GEMSPEC.into() }.origin();
        assert_eq!((origin.repository.as_deref(), origin.pages.as_deref()), (Some("https://github.com/rack/rack"), Some("https://rack.example.org/")));
    }

    #[test]
    fn a_gem_that_only_brings_others_has_no_code() {
        for (kind, files, wanted) in [
            ("rails", &[("README.md", "def x")][..], true),
            ("rspec", &[("lib/rspec.rb", "require 'rspec/core'\nrequire 'rspec/version'"), ("lib/rspec/version.rb", "module RSpec\n  STRING = '3'\nend")], true),
            ("rack", &[("lib/rack.rb", "module Rack\n  def self.release = 3\nend")], false),
            ("compiled", &[("lib/a.rb", "require 'a.so'"), ("ext/a/a.c", "")], false),
            ("built", &[("lib/a.rb", "require 'a.so'"), ("lib/a.so", "")], false),
        ] {
            let at = scratchcrew_testing::Folder::new("scratchcrew-ruby");
            for (file, text) in files {
                at.file(file, text);
            }
            let parts = files.iter().filter_map(|(file, _)| file.split('/').next()).filter(|part| *part != "ext").map(PathBuf::from).collect();
            assert_eq!(has_no_code(&Library { source: Some(at.0.clone()), parts, ..Default::default() }), wanted, "{kind}");
        }
        assert!(!has_no_code(&Library::default()), "a gem without sources");
    }

    #[test]
    fn a_clone_has_the_name_that_bundler_gives_it() {
        let folder = |address: &str, revision: &str| clone_folder(&lock::Source::Git { address: address.into(), revision: revision.into() });
        for address in ["https://github.com/shop/pay.git", "https://github.com/shop/pay", "git@github.com:shop/pay.git", "/srv/git/pay/", "host:pay.git"] {
            assert_eq!(folder(address, "0123456789abcdef").as_deref(), Some("pay-0123456789ab"), "{address}");
        }
        assert_eq!(folder("https://github.com/shop/pay", "0123"), None);
        assert_eq!(folder("https://github.com/shop/..", "../../../../x"), None);
        assert_eq!(clone_folder(&lock::Source::Folder { address: ".".into() }), None);
    }
}
