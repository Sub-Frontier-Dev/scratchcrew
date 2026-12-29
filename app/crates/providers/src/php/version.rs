//! Which PHP the code of the projects runs with.

use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use super::Project;
use crate::{files, numbers, tool, version_managers};

/// The files that choose a PHP for a folder and all below it. phpenv and other tools read the first two,
/// which hold a version. phpbrew runs the last one, which holds its commands.
pub(super) const FILES: [&str; 3] = [".php-version", ".phpenv-version", ".phpbrewrc"];

/// The lowest version that a constraint such as `^8.2 || ~8.4.1` or `>=8.1 <8.4` allows, as its first
/// two numbers. The code must run with it, so a function that came later is none for this code.
fn lowest(constraint: &str) -> Option<String> {
    static TERM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(<=?|!=|<>)?\s*v?(\d+(?:\.\d+)*)").expect("the pattern is valid"));
    let allowed = TERM.captures_iter(constraint).filter(|c| c.get(1).is_none()).map(|c| numbers(&c[2]));
    let two = |version: Vec<u64>| format!("{}.{}", version.first().unwrap_or(&0), version.get(1).unwrap_or(&0));
    allowed.min().map(two)
}

/// The version that a version manager chooses for `folder`: one of many languages, else one of PHP with a file of
/// [`FILES`]. The nearest file counts, up to the root of the repository. A choice without a number, such as `system`,
/// names no version.
fn chosen(folder: &Path, tree: &Path) -> Option<String> {
    static CHOICE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\s*(?:phpbrew\s+(?:use|switch)\s+)?(?:php-)?v?(\d+(?:\.\d+)*)").expect("the pattern is valid"));
    let choice = version_managers::chosen(tree, folder, &["php"]);
    if let Some(version_managers::Choice::Unreadable(_)) = choice {
        return Some("unknown".into());
    }
    let mut inside = folder.ancestors().take_while(|above| above.starts_with(tree));
    let own = |folder: &Path| FILES.iter().find_map(|name| files::text(&folder.join(name)).ok().filter(|text| !text.trim().is_empty()));
    let text = match choice {
        Some(choice) => choice.version()?.to_string(),
        None => inside.find_map(own)?,
    };
    lowest(&CHOICE.captures(&text)?[1])
}

/// The platform that a project sets for Composer, else the lowest version that it allows, else the one that a
/// file of the repository chooses, else the installed PHP. That one is asked outside the repository, where
/// phpenv gives its global version.
pub(super) fn of(projects: &[Project], tree: &Path) -> Option<String> {
    let of = |project: &Project| {
        let written = project.manifest.config.platform.php.as_ref().or(project.manifest.require.get("php"));
        written.and_then(|constraint| lowest(constraint)).or_else(|| chosen(&project.folder, tree))
    };
    let installed = || tool::which("php").and_then(|php| lowest(&tool::ask(&php, &["-n", "-r", "echo PHP_VERSION;"], &[])));
    projects.iter().filter_map(of).max_by_key(|version| numbers(version)).or_else(installed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn the_nearest_file_that_chooses_a_php_counts() {
        for (name, text, version) in [
            (".php-version", "8.3.38\n", Some("8.3")),
            (".php-version", "php-8.2\n8.1.0\n", Some("8.2")),
            (".php-version", "system\n", None),
            (".php-version", "\n", Some("7.4")),
            (".phpenv-version", "8.1.2:8.0.1", Some("8.1")),
            ("mise.toml", "[tools]\nphp = '8.3.14'\n", Some("8.3")),
            (".tool-versions", "php 8.2.1\n", Some("8.2")),
            (".phpbrewrc", "# 8.0 is too old\nexport A=5\nphpbrew use php-8.2.37\n", Some("8.2")),
        ] {
            let tree = Folder::new("scratchcrew-php-version");
            tree.file(".php-version", "7.4.33\n");
            tree.file(&format!("app/{name}"), text);
            std::fs::create_dir_all(tree.join("app/web")).unwrap();
            assert_eq!(chosen(&tree.join("app/web"), &tree).as_deref(), version, "{name}: {text}");
            assert_eq!(chosen(&tree.join("app/web"), &tree.join("app/web")), None, "a file outside of the repository does not count");
            assert_eq!(chosen(&tree, &tree).as_deref(), Some("7.4"));
        }
    }

    #[test]
    fn the_lowest_php_of_a_constraint_is_the_one_that_the_code_must_run_with() {
        for (constraint, version) in [
            ("^8.2", Some("8.2")),
            ("8.3.14", Some("8.3")),
            (">= 8.1 <8.4", Some("8.1")),
            ("<8.4 >=8.1", Some("8.1")),
            ("~8.3.0 || ~8.2.0", Some("8.2")),
            ("^8.4|^7.10|^7.9", Some("7.9")),
            ("8.1 - 8.3", Some("8.1")),
            ("8.*", Some("8.0")),
            (">=8.1,!=8.0.3", Some("8.1")),
            ("^8", Some("8.0")),
            ("*", None),
            ("<8.4", None),
        ] {
            assert_eq!(lowest(constraint).as_deref(), version, "{constraint}");
        }
    }
}
