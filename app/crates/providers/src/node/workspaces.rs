//! Which folders a workspace of npm, pnpm, Yarn or Bun names as its packages.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::files;

/// The packages that the manifest in one folder names.
pub(super) struct Members {
    root: PathBuf,
    /// Paths from this folder. A `*` stands for any text in one name, and `**` for any number of folders.
    named: Vec<String>,
}

/// The field `workspaces` of a `package.json`: a list, or a table with one.
#[derive(Deserialize)]
#[serde(untagged)]
enum Workspaces {
    List(Vec<String>),
    Table {
        #[serde(default)]
        packages: Vec<String>,
    },
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Manifest {
    workspaces: Option<Workspaces>,
}

/// `pnpm-workspace.yaml`.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Pnpm {
    packages: Vec<String>,
}

impl Members {
    /// A file that is missing or broken names no package.
    pub(super) fn of(root: &Path) -> Members {
        let manifest: Manifest = files::text(&root.join("package.json")).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        let of_manifest = match manifest.workspaces {
            Some(Workspaces::List(packages) | Workspaces::Table { packages }) => packages,
            None => Vec::new(),
        };
        let of_pnpm = files::yaml::<Pnpm>(&root.join("pnpm-workspace.yaml")).unwrap_or_default().packages;
        Members { root: root.to_path_buf(), named: of_manifest.into_iter().chain(of_pnpm).collect() }
    }

    pub(super) fn hold(&self, folder: &Path) -> bool {
        let Some(below) = folder.strip_prefix(&self.root).ok().and_then(Path::to_str).filter(|below| !below.is_empty()) else { return false };
        let path: Vec<&str> = below.split('/').collect();
        let fits = |pattern: &str| {
            let parts: Vec<&str> = pattern.trim_start_matches("./").trim_end_matches('/').split('/').collect();
            is_path_of(&parts, &path)
        };
        let is_out = self.named.iter().filter_map(|pattern| pattern.strip_prefix('!')).any(fits);
        !is_out && self.named.iter().filter(|pattern| !pattern.starts_with('!')).any(|pattern| fits(pattern))
    }
}

fn is_path_of(pattern: &[&str], path: &[&str]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((&"**", rest)) => (0..=path.len()).any(|at| path.get(at..).is_some_and(|tail| is_path_of(rest, tail))),
        Some((first, rest)) => path.split_first().is_some_and(|(name, tail)| glob(first, name) && is_path_of(rest, tail)),
    }
}

fn glob(pattern: &str, name: &str) -> bool {
    scratchcrew_index::index::provider::glob(pattern.as_bytes(), name.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn a_workspace_names_its_packages_in_each_form() {
        let of = |files: &[(&str, &str)]| {
            let root = Folder::new("scratchcrew-workspace");
            files.iter().for_each(|(name, text)| drop(root.file(name, text)));
            let members = Members::of(&root.0);
            ["packages/a", "packages/a/b", "generated/client", "cdk.out/asset.1", "."].map(|folder| members.hold(&root.join(folder)))
        };
        assert_eq!(of(&[("package.json", r#"{"workspaces": ["packages/*", "./generated/client/"]}"#)]), [true, false, true, false, false]);
        assert_eq!(of(&[("package.json", r#"{"workspaces": {"packages": ["packages/**", "!packages/a/b"]}}"#)]), [true, false, false, false, false]);
        assert_eq!(of(&[("package.json", "{}"), ("pnpm-workspace.yaml", "packages:\n  - 'gen*/client'\n")]), [false, false, true, false, false]);
        assert_eq!(of(&[("package.json", "broken")]), [false; 5]);
    }
}
