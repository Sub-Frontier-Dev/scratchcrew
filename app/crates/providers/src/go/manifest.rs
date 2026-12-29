//! The files `go.mod` and `go.work` of a repository: one syntax, and the lines that say which code a build
//! takes. `modules.txt` of a vendor folder is here too.

use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::files;

/// What one `go.mod` or `go.work` says.
#[derive(Debug, Default)]
pub(super) struct Manifest {
    /// The folder of the file. A path in the file starts there.
    pub(super) folder: PathBuf,
    /// The name of the module itself.
    pub(super) module: Option<String>,
    pub(super) language: Option<String>,
    pub(super) toolchain: Option<String>,
    pub(super) modules: Vec<Required>,
    pub(super) replaced: Vec<Replaced>,
    /// The folders of the modules of a workspace.
    pub(super) used: Vec<String>,
}

#[derive(Debug)]
pub(super) struct Required {
    pub(super) path: String,
    pub(super) version: String,
    pub(super) direct: bool,
}

/// A line `replace OLD [VERSION] => NEW`.
#[derive(Debug, PartialEq)]
pub(super) struct Replaced {
    pub(super) path: String,
    /// None for each version.
    pub(super) version: Option<String>,
    pub(super) by: By,
}

#[derive(Debug, PartialEq)]
pub(super) enum By {
    Module { path: String, version: String },
    Folder(String),
}

impl Manifest {
    fn read(file: &Path) -> Result<Manifest> {
        Ok(Manifest { folder: file.parent().unwrap_or(file).to_path_buf(), ..parse(&files::text(file)?) })
    }

    /// The `go.mod` or `go.work` in a folder. None if there is none.
    pub(super) fn of(folder: &Path, name: &str) -> Result<Option<Manifest>> {
        let file = folder.join(name);
        file.is_file().then(|| Manifest::read(&file)).transpose()
    }

    /// The oldest Go that can build the project, as the name of its release, such as `go1.25.0`.
    pub(super) fn release(&self) -> Option<String> {
        let of_language = self.language.as_ref().map(|language| match super::numbers(language).as_slice() {
            // The first release of a language has a zero at its end since Go 1.21.
            [1, minor] if *minor >= 21 && language.ends_with(&minor.to_string()) => format!("go{language}.0"),
            _ => format!("go{language}"),
        });
        [self.toolchain.clone(), of_language].into_iter().flatten().filter(|release| super::safe(release)).max_by_key(|release| super::numbers(release))
    }

    pub(super) fn is_newer_than(&self, version: &str) -> bool {
        [&self.toolchain, &self.language].into_iter().flatten().any(|asked| super::numbers(asked) > super::numbers(version))
    }

    /// The files with this name in a repository.
    pub(super) fn all(tree: &Path, name: &str) -> Result<Vec<Manifest>> {
        files::of_project(tree, &super::SKIP, files::DEPTH, &|n| n == name)?.iter().map(|file| Manifest::read(file)).collect()
    }

    fn add(&mut self, verb: &str, words: &[&str], comment: &str) {
        match (verb, words) {
            ("module", [name, ..]) => self.module = Some(name.to_string()),
            ("go", [version, ..]) => self.language = Some(version.to_string()),
            ("toolchain", [name, ..]) => self.toolchain = Some(name.to_string()),
            ("use", [folder, ..]) => self.used.push(folder.to_string()),
            ("require", [path, version, ..]) => self.modules.push(Required { path: path.to_string(), version: version.to_string(), direct: !comment.contains("indirect") }),
            ("replace", words) => {
                let at = words.iter().position(|word| *word == "=>").unwrap_or(words.len());
                let (old, new) = words.split_at(at);
                let by = match new {
                    [_, folder] => By::Folder(folder.to_string()),
                    [_, path, version] => By::Module { path: path.to_string(), version: version.to_string() },
                    _ => return,
                };
                if let [path, version @ ..] = old {
                    self.replaced.push(Replaced { path: path.to_string(), version: version.first().map(|version| version.to_string()), by });
                }
            }
            _ => {}
        }
    }
}

pub(super) fn parse(text: &str) -> Manifest {
    let (mut manifest, mut block) = (Manifest::default(), None);
    for line in text.lines() {
        let (words, comment) = words(line);
        match (block, &words[..]) {
            (Some(_), [")", ..]) => block = None,
            (Some(verb), words) => manifest.add(verb, words, comment),
            (None, [verb, "("]) => block = Some(*verb),
            (None, [verb, words @ ..]) => manifest.add(verb, words, comment),
            (None, []) => {}
        }
    }
    manifest
}

/// The words of a line and its comment. A word with a space is in quotes.
fn words(line: &str) -> (Vec<&str>, &str) {
    let (mut found, mut rest) = (Vec::new(), line.trim_start());
    while let Some(first) = rest.chars().next() {
        if let Some(comment) = rest.strip_prefix("//") {
            return (found, comment);
        }
        let (word, after) = match first {
            '"' | '`' => rest.get(1..).and_then(|inner| inner.split_once(first)).unwrap_or((rest, "")),
            _ => rest.split_at(rest.find(char::is_whitespace).unwrap_or(rest.len())),
        };
        found.push(word);
        rest = after.trim_start();
    }
    (found, "")
}

/// The names of the modules in the vendor folder beside `go.mod` or `go.work`. None if a build does not use
/// this folder: before Go 1.14 it did so only with an option, and the vendor folder of a module is not the one
/// of a workspace.
pub(super) fn vendored(owner: &Manifest, is_workspace: bool) -> Result<Option<Vec<String>>> {
    let list = owner.folder.join(VENDORED);
    let is_old = owner.language.as_deref().is_none_or(|language| super::numbers(language) < vec![1, 14]);
    if is_old || !list.is_file() {
        return Ok(None);
    }
    let text = files::text(&list)?;
    if text.lines().next().is_some_and(|first| first.contains("## workspace")) != is_workspace {
        return Ok(None);
    }
    // The line of a module, `# PATH VERSION`, comes before those of its packages.
    Ok(Some(text.lines().filter_map(|line| line.strip_prefix("# ")?.split_whitespace().next()).map(String::from).collect()))
}

/// The file in which Go notes what it put into a vendor folder.
pub(super) const VENDORED: &str = "vendor/modules.txt";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manifest_names_its_modules() {
        let manifest = parse("module x\ngo 1.22\ntoolchain go1.22.3\nrequire a.org/one v1.0.0\nrequire (\n  b.org/two v2.0.0 // indirect\n\n)\nexclude (\n  c.org/no v1.0.0\n)\n");
        assert_eq!((manifest.module.as_deref(), manifest.language.as_deref(), manifest.toolchain.as_deref()), (Some("x"), Some("1.22"), Some("go1.22.3")));
        let modules: Vec<_> = manifest.modules.iter().map(|m| (m.path.as_str(), m.version.as_str(), m.direct)).collect();
        assert_eq!(modules, [("a.org/one", "v1.0.0", true), ("b.org/two", "v2.0.0", false)]);
    }

    #[test]
    fn a_manifest_names_what_replaces_a_module() {
        let text = "replace a.org/one => ./one // ours\nreplace (\n\ta.org/two v1.0.0 => b.org/two v2.0.0\n\ta.org/three v1.0.0 => \"../a folder\"\n\ta.org/four => a.org/four v1.2.0\n\tbroken\n)\nuse ./app\nuse (\n\t`./lib`\n)\n";
        let manifest = parse(text);
        let module = |path: &str, version: &str| By::Module { path: path.into(), version: version.into() };
        let replaced: Vec<_> = manifest.replaced.iter().map(|r| (r.path.as_str(), r.version.as_deref(), &r.by)).collect();
        assert_eq!(
            replaced,
            [
                ("a.org/one", None, &By::Folder("./one".into())),
                ("a.org/two", Some("v1.0.0"), &module("b.org/two", "v2.0.0")),
                ("a.org/three", Some("v1.0.0"), &By::Folder("../a folder".into())),
                ("a.org/four", None, &module("a.org/four", "v1.2.0")),
            ]
        );
        assert_eq!(manifest.used, ["./app", "./lib"]);
    }
}
