//! The files in which a project chooses the versions of its languages for a version manager of many languages:
//! mise and asdf. Both use the same names for the languages. A file for one language alone, such as
//! `.java-version`, belongs to the provider of this language.

use std::path::Path;

use toml::Value;

use crate::files;

/// The files of mise, the strongest first, and then the one of asdf, which mise reads too.
pub(crate) const FILES: [&str; 7] = ["mise.local.toml", ".mise.local.toml", "mise.toml", ".mise.toml", ".mise/config.toml", ".config/mise.toml", TOOL_VERSIONS];
const TOOL_VERSIONS: &str = ".tool-versions";

/// The name patterns of the build files of a provider that reads these files too.
pub(crate) const fn and_files<const OWN: usize, const ALL: usize>(own: [&'static str; OWN]) -> [&'static str; ALL] {
    let mut all = [""; ALL];
    // Another length than that of both lists stops the compiler here.
    let (first, last) = all.split_at_mut(OWN);
    first.copy_from_slice(&own);
    last.copy_from_slice(&FILES);
    all
}

/// The version that the files in `folder` choose for a language, as they write it, such as `3.4.1` or
/// `temurin-21.0.5+11.0.LTS`. None if they name none, or only the newest one or that of the system.
pub(crate) fn chosen(folder: &Path, language: &str) -> Option<String> {
    let version = FILES.iter().find_map(|file| {
        let path = folder.join(file);
        if *file == TOOL_VERSIONS { of_asdf(&files::text(&path).ok()?, language) } else { of_mise(&files::toml(&path), language) }
    })?;
    // `prefix:3.4` is the newest version that starts with this number.
    let version = version.strip_prefix("prefix:").unwrap_or(&version).trim();
    (!version.is_empty() && !["latest", "lts", "system"].contains(&version)).then(|| version.to_string())
}

/// One line for each language: its name, and its versions with the first choice first.
fn of_asdf(text: &str, language: &str) -> Option<String> {
    let lines = text.lines().map(|line| line.split('#').next().unwrap_or(line).split_whitespace());
    lines.filter_map(|mut words| Some((words.next()?, words.next()?))).find(|(name, _)| *name == language).map(|(_, version)| version.into())
}

fn of_mise(file: &toml::Table, language: &str) -> Option<String> {
    // The name can have the source of the plugin before it, such as `core:ruby`.
    let is_meant = |name: &str| name.split_once(':').map_or(name, |(_, name)| name) == language;
    let (_, choice) = file.get("tools")?.as_table()?.iter().find(|(name, _)| is_meant(name))?;
    let first = if let Value::Array(all) = choice { all.first()? } else { choice };
    match first {
        Value::Table(options) => options.get("version")?.as_str().map(String::from),
        Value::String(version) => Some(version.clone()),
        Value::Integer(number) => Some(number.to_string()),
        Value::Float(number) => Some(number.to_string()),
        Value::Boolean(_) | Value::Datetime(_) | Value::Array(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn each_form_of_a_choice_names_the_version() {
        for (file, text, version) in [
            ("mise.toml", "[tools]\nnode = '22'\nruby = \"3.4.8\"\n", Some("3.4.8")),
            (".mise.toml", "[tools]\nruby = ['3.4.8', '3.3']\n", Some("3.4.8")),
            (".config/mise.toml", "[tools]\nruby = { version = 'prefix:3.4', postinstall = 'x' }\n", Some("3.4")),
            (".mise/config.toml", "[tools.\"core:ruby\"]\nversion = 'jruby-10.0.2.0'\n", Some("jruby-10.0.2.0")),
            ("mise.local.toml", "[tools]\nruby = 3.4\n", Some("3.4")),
            ("mise.toml", "[tools]\nruby = 'latest'\n", None),
            ("mise.toml", "[tools]\n'ubi:some/ruby' = '1'\n", None),
            ("mise.toml", "[env]\nruby = '3.4.8'\n", None),
            ("mise.toml", "no toml", None),
            (".tool-versions", "nodejs 22.1.0\nruby   3.4.1 3.3.0 # ours\n", Some("3.4.1")),
            (".tool-versions", "# ruby 3.3.0\nruby system\n", None),
            (".tool-versions", "rubyfmt 1.0\n", None),
        ] {
            let at = Folder::new("scratchcrew-managers");
            at.file(file, text);
            assert_eq!(chosen(&at.0, "ruby").as_deref(), version, "{file}: {text}");
            assert!(FILES.contains(&file));
        }
        let at = Folder::new("scratchcrew-managers");
        at.file(".tool-versions", "ruby 3.1.0\n");
        at.file("mise.toml", "[tools]\nruby = '3.2.0'\n");
        at.file("mise.local.toml", "[tools]\nnode = '22'\n");
        assert_eq!(chosen(&at.0, "ruby").as_deref(), Some("3.2.0"), "the strongest file that names the language");
    }
}
