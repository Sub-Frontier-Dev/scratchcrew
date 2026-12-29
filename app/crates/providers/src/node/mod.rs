//! JavaScript and TypeScript: the installed packages that the project names, and the standard types
//! of its TypeScript version.

mod installs;
mod passed_on;
mod refused;
mod types;
mod workspaces;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use base64::Engine;
use serde::Deserialize;

use crate::asked::Refused;
use crate::downloads::Shelf;
use crate::exact::{Exact, is_meant, may_ask_registry, released};
use crate::registry::{self, Address, Checksum};
use crate::{Owners, Place, Provider, add_unlisted, files, is_word, origin, strings};
use installs::Installs;
use scratchcrew_index::index::build_files::in_ignored_folders;
use scratchcrew_index::index::provider::{Library, Origin};

pub(crate) struct Node;

/// A build of .NET copies `package.json` into `bin`.
const SKIP: [&str; 9] = ["target", "node_modules", "dist", "build", "out", "vendor", "bin", "obj", files::DEPS_OF_CMAKE];
const TYPES: [&str; 5] = [".d.ts", ".d.mts", ".d.cts", ".md", "package.json"];
const CODE: [&str; 8] = [".js", ".mjs", ".cjs", ".ts", ".tsx", ".jsx", ".md", "package.json"];
/// The types of a runtime, which belong to the language.
const RUNTIMES: [&str; 2] = ["@types/node", "@types/bun"];

fn safe(text: &str) -> bool {
    is_word(text, "", "._+-")
}

/// The name of a package, with or without a scope.
fn is_name(name: &str) -> bool {
    let part = |p: &str| is_word(p, "", "._-");
    match name.strip_prefix('@') {
        Some(scoped) => scoped.split_once('/').is_some_and(|(scope, name)| part(scope) && part(name)),
        None => part(name),
    }
}

/// A `package.json`. A file that is missing or broken counts as empty.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Manifest {
    name: Option<String>,
    version: Option<String>,
    dependencies: Option<BTreeMap<String, serde_json::Value>>,
    dev_dependencies: Option<BTreeMap<String, serde_json::Value>>,
    peer_dependencies: Option<BTreeMap<String, serde_json::Value>>,
    /// An address, or a table with one.
    repository: Option<serde_json::Value>,
    homepage: Option<String>,
}

impl Manifest {
    fn read(folder: &Path) -> Manifest {
        files::text(&folder.join("package.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    fn named(&self) -> impl Iterator<Item = &String> {
        [&self.dependencies, &self.dev_dependencies, &self.peer_dependencies].into_iter().flatten().flat_map(BTreeMap::keys)
    }

    /// The name of the package that is behind a name of this manifest. It is another one for an alias, as in
    /// `"ui": "npm:@scope/name@1.0"`.
    fn behind(&self, name: &str) -> String {
        let tables = [&self.dependencies, &self.dev_dependencies, &self.peer_dependencies];
        let range = tables.into_iter().flatten().find_map(|table| table.get(name)?.as_str()).unwrap_or_default();
        installs::asked(&format!("{name}@{range}")).unwrap_or(name).to_string()
    }

    fn used(&self) -> impl Iterator<Item = &String> {
        [&self.dependencies, &self.peer_dependencies].into_iter().flatten().flat_map(BTreeMap::keys)
    }
}

/// The folders of the repository with a `package.json`.
fn packages(tree: &Path) -> Result<Vec<PathBuf>> {
    let (known, ignored) = manifests(tree)?;
    let mut folders: Vec<PathBuf> = known.iter().chain(&ignored).filter_map(|m| m.parent()).map(Path::to_path_buf).collect();
    folders.sort();
    Ok(folders)
}

/// Each `package.json` of the project, and apart from them those in a folder that Git ignores, if a workspace names
/// that folder. Any other one there is a copy in the output of a build.
fn manifests(tree: &Path) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let all = files::of_project(tree, &SKIP, files::DEPTH, &|n| n == "package.json")?;
    let ignored = in_ignored_folders(tree, all.iter().map(PathBuf::as_path));
    let known: Vec<PathBuf> = all.into_iter().filter(|file| !ignored.contains(file)).collect();
    if ignored.is_empty() {
        return Ok((known, Vec::new()));
    }
    let members: Vec<workspaces::Members> = known.iter().filter_map(|file| file.parent()).map(workspaces::Members::of).collect();
    let is_named = |file: &PathBuf| file.parent().is_some_and(|folder| members.iter().any(|members| members.hold(folder)));
    Ok((known, ignored.into_iter().filter(is_named).collect()))
}

/// The folder of a package that code in `folder` uses, as Node finds it: in its own `node_modules`
/// first, then in each folder above, up to the repository.
fn place(folder: &Path, name: &str, tree: &Path) -> Option<PathBuf> {
    folder.ancestors().take_while(|above| above.starts_with(tree)).map(|above| above.join("node_modules").join(name)).find(|p| p.is_dir())
}

/// As [`place`], but only a folder that holds the package of this name, and that folder with its links followed.
fn installed(folder: &Path, name: &str, tree: &Path) -> Option<(PathBuf, PathBuf)> {
    let behind = Manifest::read(folder).behind(name);
    let fits = |p: &PathBuf| Manifest::read(p).name.as_ref() == Some(&behind);
    let place = folder.ancestors().take_while(|above| above.starts_with(tree)).map(|above| above.join("node_modules").join(name)).find(fits)?;
    let real = place.canonicalize().ok()?;
    Some((place, real))
}

/// The folder of an installed package that the index names. The index knows it from an answer of this provider,
/// maybe one for another work tree. Then it is the one of its version that Node.js finds from a package of the
/// project. pnpm keeps all others in a folder of its own.
fn folder_of(owner: &Library, packages: &[PathBuf], tree: &Path) -> Option<PathBuf> {
    let is_it = |folder: &PathBuf| {
        let manifest = Manifest::read(folder);
        manifest.name.as_deref() == Some(owner.name.as_str()) && manifest.version.as_deref() == Some(released(&owner.version))
    };
    let known = owner.source.clone().filter(|folder| folder.starts_with(tree));
    let of_pnpm = || tree.join("node_modules/.pnpm/node_modules").join(&owner.name).canonicalize().ok();
    known.into_iter().chain(packages.iter().filter_map(|folder| Some(installed(folder, &owner.name, tree)?.1))).chain(of_pnpm()).find(is_it)
}

/// What a package holds: whether it has type files, and whether it has the same code twice.
fn shape(folder: &Path) -> (bool, bool) {
    let (mut typed, mut twice, mut todo) = (false, false, vec![folder.to_path_buf()]);
    while let Some(folder) = todo.pop() {
        let mut folders = BTreeSet::new();
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                if name != "node_modules" {
                    todo.push(entry.path());
                    folders.insert(name);
                }
            } else {
                typed |= types::is_types(&name);
            }
        }
        twice |= folders.contains("cjs") && folders.contains("esm");
    }
    (typed, twice)
}

fn library(name: &str, version: Exact, folder: &Path) -> Library {
    let (typed, twice) = shape(folder);
    let manifest = Manifest::read(folder);
    Library {
        source: Some(folder.to_path_buf()),
        include: match typed {
            true if types::describe_the_code(folder) => strings(&TYPES),
            true => strings(&CODE).into_iter().chain(strings(&[".d.mts", ".d.cts"])).collect(),
            false => strings(&CODE),
        },
        passes_on: passed_on::of(folder, &manifest.used().collect()),
        exclude: if twice { strings(&["cjs"]) } else { Vec::new() },
        of_tree: version.of_tree,
        public: version.public,
        ..bare(name, &version.version)
    }
}

fn bare(name: &str, version: &str) -> Library {
    Library { ecosystem: "npm".into(), name: name.into(), version: version.into(), import: Some(format!("import {{ {{name}} }} from '{name}';")), ..Default::default() }
}

fn standard(version: &str) -> Library {
    Library { import: None, standard: true, direct: true, ..bare("std", version) }
}

/// The standard types in the folder of an installed TypeScript.
fn types_of(folder: &Path, version: Exact) -> Library {
    let parts = files::entries(&folder.join("lib"), |n| n.starts_with("lib.") && n.ends_with(".d.ts")).iter().map(|p| Path::new("lib").join(files::name(p))).collect();
    Library { source: Some(folder.to_path_buf()), parts, of_tree: version.of_tree, ..standard(&version.version) }
}

/// The answer of the npm registry about one version.
#[derive(Deserialize)]
struct About {
    version: String,
    dist: Dist,
}

#[derive(Deserialize)]
struct Dist {
    tarball: String,
    #[serde(default)]
    integrity: String,
    #[serde(default)]
    shasum: String,
}

impl Dist {
    fn checksum(&self) -> Result<Option<Checksum>> {
        if let Some(text) = self.integrity.strip_prefix("sha512-") {
            let first = text.split_whitespace().next().unwrap_or_default();
            return Ok(Some(Checksum::Sha512(base64::engine::general_purpose::STANDARD.decode(first).context("the registry gives a broken checksum")?)));
        }
        Ok((!self.shasum.is_empty()).then(|| Checksum::Sha1(self.shasum.clone())))
    }
}

/// The version that `package-lock.json` pins.
fn locked(tree: &Path, name: &str) -> Option<String> {
    let lock: serde_json::Value = serde_json::from_str(&files::text(&tree.join("package-lock.json")).ok()?).ok()?;
    lock.get("packages")?.get(format!("node_modules/{name}"))?.get("version")?.as_str().map(String::from)
}

/// npm lets a package write `owner/name` for a repository at GitHub.
fn full_address(repository: &str) -> String {
    let is_short = repository.split('/').count() == 2 && !repository.contains(':');
    if is_short { format!("github:{repository}") } else { repository.to_string() }
}

impl Provider for Node {
    fn name(&self) -> &'static str {
        "node"
    }

    fn registry(&self) -> Option<&'static str> {
        Some("npm")
    }

    fn build_files(&self) -> &'static [&'static str] {
        &[
            "package.json",
            "package-lock.json",
            "npm-shrinkwrap.json",
            "pnpm-lock.yaml",
            "yarn.lock",
            "bun.lock",
            "bun.lockb",
            "pnpm-workspace.yaml",
            ".npmrc",
            ".yarnrc.yml",
            "bower.json",
            "package.yaml",
            "package.json5",
            "deno.json",
            "deno.jsonc",
            "deno.lock",
            installs::PATCHES,
        ]
    }

    fn skips_ignored(&self) -> bool {
        true
    }

    /// The packages of a workspace in folders that Git ignores, such as a generated client.
    fn reads(&self, tree: &Path) -> Result<Vec<PathBuf>> {
        Ok(manifests(tree)?.1)
    }

    fn build_files_not_in(&self) -> &'static [&'static str] {
        &SKIP
    }

    fn list(&self, at: &Place) -> Result<Vec<Library>> {
        let packages = packages(&at.tree)?;
        if packages.is_empty() {
            return Ok(Vec::new());
        }
        let manifests: Vec<Manifest> = packages.iter().map(|folder| Manifest::read(folder)).collect();
        let (public, private) = installs::names(&at.tree, &packages, &manifests.iter().flat_map(Manifest::named).collect())?;
        let (mut found, mut absent, mut installs) = (BTreeMap::new(), BTreeSet::new(), Installs::default());
        let runtimes: Vec<String> = RUNTIMES.iter().filter(|r| at.tree.join("node_modules").join(r).exists()).map(|r| r.to_string()).collect();
        for (folder, manifest) in packages.iter().zip(&manifests) {
            let names: BTreeSet<&String> = manifest.named().chain(&runtimes).filter(|n| is_name(n)).collect();
            for name in names {
                let Some(place) = place(folder, name, &at.tree) else {
                    absent.insert(name.clone());
                    continue;
                };
                let own = Manifest::read(&place);
                // A link must lead to the package that the project asked for.
                let behind = manifest.behind(name);
                if own.name.as_ref() != Some(&behind) {
                    continue;
                }
                let real = place.canonicalize().with_context(|| format!("cannot open {}", place.display()))?;
                // A link to another folder of the repository is the repository's own code.
                if real.starts_with(&at.tree) && !real.components().any(|c| c.as_os_str() == "node_modules") {
                    continue;
                }
                // Many folders of a repository can name the same package, and a look into it takes time.
                found.entry((name.clone(), real.clone())).or_insert_with(|| {
                    let of_version = |exact| if name == "typescript" { types_of(&real, exact) } else { library(name, exact, &real) };
                    installs.library([&place, &real], [name, &behind], own.version.as_deref().unwrap_or("0"), &at.tree, of_version)
                });
            }
        }
        let has_types = found.keys().any(|(name, _)| name == "typescript");
        // Two folders can hold the same version.
        let by_version: BTreeMap<_, _> = found.into_iter().rev().map(|((name, _), library)| ((name != "typescript", name, library.version.clone()), library)).collect();
        let named = |((_, name, _), library): (_, Library)| Library { direct: true, standard: library.standard || RUNTIMES.contains(&String::as_str(&name)), ..library };
        let mut libraries: Vec<Library> = by_version.into_iter().map(named).collect();
        libraries.extend(absent.iter().map(|name| Library {
            direct: true,
            public: public.contains(name),
            missing: Some("not installed".into()),
            download: Some("install the dependencies of the project".into()),
            ..bare(name, "missing")
        }));
        if !has_types && !files::of_project(&at.tree, &SKIP, files::DEPTH, &|n| n.ends_with(".ts") || n.ends_with(".tsx"))?.is_empty() {
            libraries.push(Library { missing: Some("the typescript package is not installed".into()), ..standard("missing") });
        }
        add_unlisted(self, &mut libraries, true, public);
        add_unlisted(self, &mut libraries, false, private);
        Ok(libraries)
    }

    fn refused(&self, at: &Place) -> Result<Refused> {
        refused::refused(&at.tree)
    }

    fn caches(&self) -> Result<Vec<PathBuf>> {
        Ok(installs::proofs())
    }

    /// The packages that the owners use, and for the direct packages the other installed ones of the same
    /// scope, such as `@scope/core` next to `@scope/client`.
    fn related(&self, at: &Place, owners: &Owners) -> Result<Vec<Library>> {
        let packages = packages(&at.tree)?;
        let mut direct = BTreeMap::new();
        for folder in &packages {
            for name in Manifest::read(folder).named().filter(|n| is_name(n)) {
                if let Some((_, real)) = installed(folder, name, &at.tree) {
                    direct.insert(name.clone(), real);
                }
            }
        }
        let mut told: BTreeSet<String> = direct.keys().cloned().collect();
        let asked: Vec<(String, PathBuf)> = if owners.are_direct() {
            direct.into_iter().collect()
        } else {
            owners.named().iter().filter_map(|owner| Some((owner.name.clone(), folder_of(owner, &packages, &at.tree)?))).collect()
        };
        let (mut libraries, mut installs) = (Vec::new(), Installs::default());
        for (name, folder) in &asked {
            let mut used: Vec<String> = Manifest::read(folder).used().cloned().collect();
            if let Some((scope, _)) = name.split_once('/').filter(|_| owners.are_direct()) {
                used.extend(files::entries(&at.tree.join("node_modules").join(scope), |_| true).iter().filter(|p| p.is_dir()).map(|p| format!("{scope}/{}", files::name(p))));
            }
            for other in used {
                // The types of a library that a direct one uses only serve that one.
                if told.contains(&other) || !is_name(&other) || (other.starts_with("@types/") && owners.are_direct()) {
                    continue;
                }
                if let Some((place, real)) = installed(folder, &other, &at.tree)
                    && let Manifest { name: Some(behind), version: Some(version), .. } = Manifest::read(&real)
                    && safe(&version)
                {
                    let library = installs.library([&place, &real], [&other, &behind], &version, &at.tree, |exact| library(&other, exact, &real));
                    libraries.push(Library { near: Some(name.clone()), ..library });
                    told.insert(other);
                }
            }
        }
        Ok(libraries)
    }

    fn origin(&self, _at: &Place, library: &Library) -> Result<Origin> {
        let own = library.source.as_ref().map(|s| Manifest::read(s)).unwrap_or_default();
        let repository = match &own.repository {
            Some(serde_json::Value::String(text)) => Some(text.as_str()),
            Some(table) => table.get("url").and_then(serde_json::Value::as_str),
            None => None,
        };
        Ok(origin::of(repository.map(full_address).as_deref(), [own.homepage.as_deref(), None]))
    }

    fn is_public(&self, ecosystem: &str, name: &str, version: &str) -> Result<bool> {
        Ok(ecosystem == "npm" && name.split('/').all(|part| safe(part.trim_start_matches('@'))) && safe(version) && registry::is_public(&address(name, version))?)
    }

    /// The installed copy, else the archive of the npm registry, which holds the code and the type files.
    fn resolve(&self, at: &Place, name: &str, version: Option<&str>) -> Result<Option<Library>> {
        if !is_name(name) {
            return Ok(None);
        }
        let behind = Manifest::read(&at.tree).behind(name);
        let (flat, mut installs) = (name.replace('/', "+"), Installs::default());
        // A package that another package uses can be installed already, also by pnpm.
        let pnpm = files::entries(&at.tree.join("node_modules/.pnpm"), |n| n.starts_with(&format!("{flat}@")));
        for folder in std::iter::once(at.tree.clone()).chain(pnpm.into_iter().rev()).map(|f| f.join("node_modules").join(name)) {
            let own = Manifest::read(&folder);
            if let Some(have) = own.version.filter(|v| own.name.as_ref() == Some(&behind) && safe(v)) {
                let real = folder.canonicalize().with_context(|| format!("cannot open {}", folder.display()))?;
                let library = installs.library([&folder, &real], [name, &behind], &have, &at.tree, |exact| library(name, exact, &real));
                if version.is_none_or(|wanted| is_meant(wanted, &library.version, |one, other| one == other)) {
                    return Ok(Some(library));
                }
            }
        }
        may_ask_registry(at, name, version)?;
        if let Some(version) = version.filter(|v| !safe(v)) {
            bail!("give an exact version or a tag of {name}, such as 1.2.3 or latest, not {version}");
        }
        let version = version.map(String::from).or_else(|| locked(&at.tree, name)).unwrap_or("latest".into());
        let url = address(name, &version);
        let Some(about) = registry::json::<About>(&url)? else { bail!("the npm registry has no {name}: {url}") };
        if !safe(&about.version) {
            bail!("the npm registry gives {name} a strange version: {}", about.version);
        }
        let tarball = Address::new(&about.dist.tarball);
        let archive = Shelf::of(&at.cache, "npm", &server()).get(&tarball, &format!("{flat}@{}.tgz", about.version), about.dist.checksum()?.as_ref())?;
        let archive = archive.with_context(|| format!("the npm registry has no archive of {name}: {tarball}"))?;
        let (exact, folder) = archive.unpack(name, &about.version, 1, registry::LARGEST_SOURCE)?;
        Ok(Some(library(name, exact, &folder)))
    }
}

fn server() -> Address {
    Address::of_registry("SCRATCHCREW_NPM_REGISTRY", "https://registry.npmjs.org")
}

/// Where the npm registry describes a version of a package.
fn address(name: &str, version: &str) -> Address {
    server().at(format!("{}/{version}", name.replace('/', "%2f")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_short_form_of_a_repository_means_github() {
        for (written, full) in [("shop/pay", "github:shop/pay"), ("gitlab:shop/pay", "gitlab:shop/pay"), ("https://github.com/shop/pay", "https://github.com/shop/pay")] {
            assert_eq!(full_address(written), full);
        }
    }

    #[test]
    fn a_package_name_has_at_most_one_scope() {
        for (name, good) in [("react", true), ("@types/node", true), ("@scope", false), ("a/b", false), ("../x", false), ("@a/../b", false), (".hidden", false)] {
            assert_eq!(is_name(name), good, "{name}");
        }
    }
}
