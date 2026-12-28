//! The files `go.mod` of a repository.

use std::path::Path;

use anyhow::Result;

use super::SKIP;
use crate::files;

/// What one `go.mod` names.
#[derive(Default)]
pub(super) struct Manifest {
    pub(super) language: Option<String>,
    pub(super) toolchain: Option<String>,
    pub(super) modules: Vec<Required>,
}

pub(super) struct Required {
    pub(super) path: String,
    pub(super) version: String,
    pub(super) direct: bool,
}

pub(super) fn parse(text: &str) -> Manifest {
    let (mut manifest, mut block) = (Manifest::default(), false);
    for line in text.lines() {
        let (code, comment) = line.split_once("//").unwrap_or((line, ""));
        let words: Vec<&str> = code.split_whitespace().collect();
        let mut add = |path: &str, version: &str| manifest.modules.push(Required { path: path.into(), version: version.into(), direct: !comment.contains("indirect") });
        match words[..] {
            [")"] if block => block = false,
            [path, version, ..] if block => add(path, version),
            _ if block => {}
            ["require", "("] => block = true,
            ["require", path, version, ..] => add(path, version),
            ["go", version, ..] => manifest.language = Some(version.into()),
            ["toolchain", name, ..] => manifest.toolchain = Some(name.into()),
            _ => {}
        }
    }
    manifest
}

pub(super) fn manifests(tree: &Path) -> Result<Vec<Manifest>> {
    files::find(tree, &SKIP, files::DEPTH, &|n| n == "go.mod")?.iter().map(|m| Ok(parse(&files::text(m)?))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manifest_names_its_modules() {
        let manifest = parse("module x\ngo 1.22\ntoolchain go1.22.3\nrequire a.org/one v1.0.0\nrequire (\n  b.org/two v2.0.0 // indirect\n\n)\n");
        assert_eq!((manifest.language.as_deref(), manifest.toolchain.as_deref()), (Some("1.22"), Some("go1.22.3")));
        let modules: Vec<_> = manifest.modules.iter().map(|m| (m.path.as_str(), m.version.as_str(), m.direct)).collect();
        assert_eq!(modules, [("a.org/one", "v1.0.0", true), ("b.org/two", "v2.0.0", false)]);
    }
}
