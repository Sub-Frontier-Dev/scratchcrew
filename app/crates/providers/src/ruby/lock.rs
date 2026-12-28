//! `Gemfile.lock`, the file where Bundler writes down each gem with its version and its source. The
//! file is text with sections, and its indentation says what a line is: two spaces for a field of a
//! section, four for a gem, six for a gem that this gem uses. A line that Bundler would not write
//! is left out.

use std::collections::{BTreeMap, BTreeSet};

/// Where a gem of a lock file comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Source {
    /// The gem servers of a section. An old lock file can name several for one gem.
    Server { addresses: Vec<String> },
    /// A Git repository. A clone can hold several gems.
    Git { address: String, revision: String },
    /// A folder of the repository or of the computer: code of the project itself.
    Folder,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Gem {
    pub name: String,
    pub version: String,
    pub source: Source,
    /// The platforms of its builds that the file names, such as `x86_64-linux-gnu`. An empty text is
    /// the gem for all platforms.
    pub platforms: BTreeSet<String>,
    /// The names of the gems that it uses.
    pub uses: BTreeSet<String>,
}

#[derive(Debug, Default)]
pub(super) struct Lock {
    gems: BTreeMap<(String, String), Gem>,
    /// The names of the section `DEPENDENCIES`, which the project wrote itself.
    named: BTreeSet<String>,
    /// The version of Ruby, such as `3.4.1`.
    pub ruby: Option<String>,
}

/// `name (version)` or `name (version-platform)`. A version has no hyphen.
fn name_and_version(line: &str) -> Option<(&str, &str, &str)> {
    let (name, rest) = line.split_once(" (")?;
    let full = rest.strip_suffix(')')?;
    let (version, platform) = full.split_once('-').unwrap_or((full, ""));
    let safe = |text: &str| super::is_part(text);
    (safe(name) && safe(version) && (platform.is_empty() || safe(platform))).then_some((name, version, platform))
}

impl Lock {
    pub(super) fn parse(text: &str) -> Lock {
        let mut lock = Lock::default();
        let (mut section, mut addresses, mut revision) = ("", Vec::new(), String::new());
        let mut last: Option<(String, String)> = None;
        for line in text.lines() {
            let content = line.trim();
            match line.len() - line.trim_start().len() {
                _ if content.is_empty() => {}
                0 => {
                    section = content;
                    (addresses, revision, last) = (Vec::new(), String::new(), None);
                }
                // The version of Ruby has three spaces, and two in the files of newer versions of Bundler.
                2 | 3 if section == "RUBY VERSION" => lock.ruby = ruby_version(content),
                2 if section == "DEPENDENCIES" => {
                    let name = content.split_whitespace().next().unwrap_or_default().trim_end_matches('!');
                    lock.named.insert(name.to_string());
                }
                2 => match content.split_once(": ") {
                    Some(("remote", value)) => addresses.push(value.to_string()),
                    Some(("revision", value)) => revision = value.to_string(),
                    _ => {}
                },
                4 => {
                    let source = match section {
                        "GIT" => Source::Git { address: addresses.join(" "), revision: revision.clone() },
                        "PATH" => Source::Folder,
                        "GEM" | "PLUGIN SOURCE" => Source::Server { addresses: addresses.clone() },
                        // `CHECKSUMS` and a section of a later version of Bundler.
                        _ => continue,
                    };
                    last = name_and_version(content).map(|(name, version, platform)| lock.add(name, version, platform, source));
                }
                6 => {
                    if let Some(gem) = last.as_ref().and_then(|key| lock.gems.get_mut(key)) {
                        gem.uses.extend(content.split_whitespace().next().map(String::from));
                    }
                }
                _ => {}
            }
        }
        lock
    }

    fn add(&mut self, name: &str, version: &str, platform: &str, source: Source) -> (String, String) {
        let key = (name.to_string(), version.to_string());
        let gem = self.gems.entry(key.clone()).or_insert_with(|| Gem { name: name.into(), version: version.into(), source, platforms: BTreeSet::new(), uses: BTreeSet::new() });
        gem.platforms.insert(platform.into());
        key
    }

    /// The gems of other people: all but those of a folder.
    pub(super) fn gems(&self) -> impl Iterator<Item = &Gem> {
        self.gems.values().filter(|gem| gem.source != Source::Folder)
    }

    /// The gems that the project names itself: in its `Gemfile`, or in the gemspec of a gem that is
    /// its own code.
    pub(super) fn direct(&self) -> BTreeSet<&str> {
        let own = self.gems.values().filter(|gem| gem.source == Source::Folder).flat_map(|gem| &gem.uses);
        own.chain(&self.named).map(String::as_str).collect()
    }
}

impl Source {
    /// True for a gem that only rubygems.org gives. Another server, a Git repository and a folder can
    /// have other code under the name and version of a public gem.
    pub(super) fn is_public(&self) -> bool {
        let is_rubygems =
            |address: &String| url::Url::parse(address).is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.port().is_none() && url.host_str() == Some("rubygems.org"));
        matches!(self, Source::Server { addresses } if !addresses.is_empty() && addresses.iter().all(is_rubygems))
    }
}

/// The number of a line such as `ruby 3.4.1p0`. Another Ruby, such as `ruby 3.1.4 (jruby 9.4.8.0)`,
/// has libraries of its own, so it gives none.
fn ruby_version(line: &str) -> Option<String> {
    let version = line.strip_prefix("ruby ").filter(|v| !v.contains(' '))?;
    let end = version.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(version.len());
    version.get(..end).map(|v| v.trim_end_matches('.').to_string()).filter(|v| super::is_part(v))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCK: &str = "\
GIT
  remote: https://github.com/shop/pay.git
  revision: 0123456789abcdef0123456789abcdef01234567
  branch: main
  specs:
    pay (1.2.0)
      rack (>= 2)

PATH
  remote: .
  specs:
    shop (0.1.0)
      rack (~> 3.1)
      tilt

GEM
  remote: https://rubygems.org/
  specs:
    nokogiri (1.16.0-arm64-darwin)
      racc (~> 1.4)
    nokogiri (1.16.0-x86_64-linux-gnu)
      racc (~> 1.4)
    racc (1.8.1)
    rack (3.1.8)
    tilt (2.6.0)
    ../bad (1.0)
    bad (../1.0)

PLATFORMS
  arm64-darwin
  x86_64-linux-gnu

DEPENDENCIES
  nokogiri (~> 1.16)
  pay!
  shop!

CHECKSUMS
  rack (3.1.8) sha256=00

RUBY VERSION
   ruby 3.4.1p0

BUNDLED WITH
   2.6.9
";

    #[test]
    fn a_lock_file_names_its_gems_their_sources_and_what_the_project_names_itself() {
        let lock = Lock::parse(LOCK);
        let gems: Vec<String> = lock.gems().map(|g| format!("{} {}", g.name, g.version)).collect();
        assert_eq!(gems, ["nokogiri 1.16.0", "pay 1.2.0", "racc 1.8.1", "rack 3.1.8", "tilt 2.6.0"]);
        assert_eq!(lock.direct().into_iter().collect::<Vec<_>>(), ["nokogiri", "pay", "rack", "shop", "tilt"]);
        assert_eq!(lock.ruby.as_deref(), Some("3.4.1"));
        let gem = |name: &str| lock.gems().find(|g| g.name == name).unwrap();
        assert_eq!(gem("nokogiri").platforms.iter().collect::<Vec<_>>(), ["arm64-darwin", "x86_64-linux-gnu"]);
        assert_eq!(gem("nokogiri").uses.iter().collect::<Vec<_>>(), ["racc"]);
        assert_eq!(gem("rack").platforms.iter().collect::<Vec<_>>(), [""]);
        assert_eq!(gem("pay").source, Source::Git { address: "https://github.com/shop/pay.git".into(), revision: "0123456789abcdef0123456789abcdef01234567".into() });
        assert!(gem("rack").source.is_public() && !gem("pay").source.is_public());
        for remotes in [
            "http://rubygems.org:9292/",
            "file:///rubygems.org/",
            "https://gems.example.org/",
            "https://rubygems.org.example.org/",
            "https://rubygems.org/\n  remote: https://gems.example.org/",
            "",
        ] {
            let other = Lock::parse(&LOCK.replace("https://rubygems.org/", remotes));
            assert!(!other.gems().any(|g| g.source.is_public()), "{remotes}");
        }
        // The file of Windows, and one of a merge that nobody ended.
        assert_eq!(Lock::parse(&LOCK.replace('\n', "\r\n")).gems().count(), 5);
        let merge = LOCK.replace("    tilt (2.6.0)\n", "<<<<<<< ours\n    tilt (2.6.0)\n=======\n    tilt (2.5.0)\n>>>>>>> theirs\n");
        assert!(Lock::parse(&merge).gems().any(|g| g.name == "rack"));
        assert_eq!(Lock::parse("").gems().count() + Lock::parse("no lock file\n  at: all\n").gems().count(), 0);
    }

    #[test]
    fn only_the_ruby_of_the_ruby_project_gives_a_version() {
        for (line, version) in [("ruby 3.4.1p0", Some("3.4.1")), ("ruby 3.3.0.rc1", Some("3.3.0")), ("ruby 3.1.4p0 (jruby 9.4.8.0)", None), ("ruby ", None), ("", None)] {
            assert_eq!(ruby_version(line).as_deref(), version, "{line}");
        }
    }
}
