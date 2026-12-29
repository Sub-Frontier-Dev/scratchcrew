//! The packages in `node_modules` that no longer fit the lock file or the `package.json`, because nobody installed them
//! again.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::installs::{self, records};
use super::workspaces::Members;
use super::{Manifest, installed, is_name, packages};
use crate::asked::{Form, Refused};
use crate::files;

/// The versions that a workspace gives its packages under the word `catalog:`, in the settings of pnpm, Yarn or Bun.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Catalogs {
    catalog: BTreeMap<String, String>,
    catalogs: BTreeMap<String, BTreeMap<String, String>>,
}

impl Catalogs {
    fn range<'a>(&'a self, name: &str, range: &'a str) -> Option<&'a str> {
        let Some(catalog) = range.strip_prefix("catalog:") else { return Some(range) };
        let table = if matches!(catalog, "" | "default") { self.catalogs.get("default").unwrap_or(&self.catalog) } else { self.catalogs.get(catalog)? };
        table.get(name).map(String::as_str)
    }
}

/// The parts of the manifest in the root of an install that change what its packages get.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Settings {
    overrides: serde_json::Value,
    resolutions: serde_json::Value,
    pnpm: serde_json::Value,
    #[serde(flatten)]
    catalogs: Catalogs,
}

/// The root of an install.
struct Root {
    members: Members,
    locked: Vec<records::Pinned>,
    catalogs: Vec<Catalogs>,
    /// The names in the settings that replace versions, as one text.
    replaced: String,
}

impl Root {
    fn read(root: &Path) -> Root {
        let manifest = files::text(&root.join("package.json")).unwrap_or_default();
        let settings: Settings = serde_json::from_str(&manifest).unwrap_or_default();
        let of_workspace =
            serde_json::from_str::<BTreeMap<String, serde_json::Value>>(&manifest).ok().and_then(|mut manifest| serde_json::from_value(manifest.remove("workspaces")?).ok());
        let of_files = ["pnpm-workspace.yaml", ".yarnrc.yml"].into_iter().filter_map(|file| files::yaml(&root.join(file)));
        let of_pnpm: serde_json::Value =
            files::yaml::<BTreeMap<String, serde_json::Value>>(&root.join("pnpm-workspace.yaml")).and_then(|mut file| file.remove("overrides")).unwrap_or_default();
        // The program in this file can change each range.
        let has_program = root.join(".pnpmfile.cjs").is_file();
        Root {
            members: Members::of(root),
            locked: records::in_lock(root),
            catalogs: of_files.chain(of_workspace).chain([settings.catalogs]).collect(),
            replaced: if has_program { "*".into() } else { [settings.overrides, settings.resolutions, settings.pnpm, of_pnpm].map(|part| part.to_string()).concat() },
        }
    }

    fn replaces(&self, name: &str) -> bool {
        self.replaced == "*" || self.replaced.contains(name)
    }

    /// The versions that the lock file has at a place, or anywhere if it names no places.
    fn versions(&self, place: &str, name: &str) -> Vec<&str> {
        let of_name = || self.locked.iter().filter(|pinned| pinned.name == name);
        let here: BTreeSet<&str> = of_name().filter(|pinned| pinned.place.as_deref() == Some(place)).map(|pinned| pinned.version.as_str()).collect();
        if here.is_empty() { of_name().map(|pinned| pinned.version.as_str()).collect::<BTreeSet<_>>().into_iter().collect() } else { here.into_iter().collect() }
    }
}

pub(super) fn refused(tree: &Path) -> Result<Refused> {
    let (mut refused, mut roots) = (Refused::default(), BTreeMap::new());
    for folder in packages(tree)? {
        let manifest = Manifest::read(&folder);
        // An install can go on beside a package that asks for another version of a peer.
        let asked: BTreeMap<&String, &str> =
            [&manifest.dev_dependencies, &manifest.dependencies].into_iter().flatten().flatten().filter_map(|(name, range)| Some((name, range.as_str()?))).collect();
        for (name, range) in asked.into_iter().filter(|(name, _)| is_name(name)) {
            let Some((place, real)) = installed(&folder, name, tree) else { continue };
            // A link of the developer leads to a folder that no install wrote.
            let is_link = !real.components().any(|part| part.as_os_str() == "node_modules");
            let (Some(at), Some(version), false) = (installs::root_of(&place, tree), Manifest::read(&real).version, is_link) else { continue };
            let root = roots.entry(at.to_path_buf()).or_insert_with(|| Root::read(at));
            let below = place.strip_prefix(at).unwrap_or(&place).to_string_lossy();
            refused.compare_locked(Form::Npm, name, &version, &root.versions(&below, &manifest.behind(name)));
            // The packages of a folder that is no part of the install are not installed at all.
            if (folder == at || root.members.hold(&folder)) && !root.replaces(name) {
                let range = root.catalogs.iter().find_map(|catalogs| catalogs.range(name, range));
                refused.compare(
                    Form::Npm,
                    name,
                    &version,
                    [range.map(|range| range.strip_prefix("npm:").and_then(|alias| alias.rsplit_once('@')).map_or(range, |(_, range)| range))],
                );
            }
        }
    }
    // The packages that others use.
    for (at, root) in &roots {
        for records::Pinned { place, name, version } in records::in_state(at) {
            refused.compare_locked(Form::Npm, &name, &version, &root.versions(place.as_deref().unwrap_or_default(), &name));
        }
    }
    Ok(refused)
}
