//! .NET (C#, F#): the reference libraries of the target framework and the NuGet packages of the
//! project. NuGet packages hold compiled files, so the decompiler ILSpy (`ilspycmd`) writes the
//! sources. Only with a build folder it runs `dotnet restore`.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;

use anyhow::{Context, Result, bail};
use regex::Regex;
use serde::{Deserialize, Serialize};

use super::asked::{self, Answer, Form, Refused};
use super::downloads::Shelf;
use super::exact::{Exact, may_ask_registry, released};
use super::last_build::{self, Mark, Named, Watch};
use super::registry::Address;
use super::{Owners, Place, Provider, at_version, files, is_word, numbers, origin, reads, registry, set, strings, tool, version_managers, xml};
use scratchcrew_index::index::provider::{Library, Origin};
use scratchcrew_sandbox::nuget;

pub(crate) struct Dotnet;

/// The names of .NET in the files of version managers.
const NAMES: &[&str] = &["dotnet", "dotnet-core"];
const SKIP: [&str; 5] = ["node_modules", "bin", "obj", "target", files::DEPS_OF_CMAKE];
/// Solutions keep projects deep, such as `src/Company/Product/Layer/Name/Name.csproj`.
const DEPTH: usize = 8;

fn safe(text: &str) -> bool {
    is_word(text, "_", "._+-")
}

fn is_project(name: &str) -> bool {
    [".csproj", ".fsproj", ".vbproj"].iter().any(|end| name.ends_with(end))
}

fn projects(tree: &Path) -> Result<Vec<PathBuf>> {
    files::of_project(tree, &SKIP, DEPTH, &is_project)
}

/// The program that builds the project: the one of the version manager of the project comes before that of `PATH`,
/// which holds it only in a shell of the manager.
fn dotnet(tree: &Path) -> Result<PathBuf> {
    let of_manager = || version_managers::chosen(tree, tree, NAMES)?.program("dotnet");
    Ok(set("SCRATCHCREW_DOTNET").map(PathBuf::from).or_else(of_manager).or_else(|| tool::which("dotnet")).unwrap_or(scratchcrew_base::paths::home()?.join(".dotnet/dotnet")))
}

fn decompiler() -> Result<Option<PathBuf>> {
    let own = scratchcrew_base::paths::home()?.join(".dotnet/tools/ilspycmd");
    Ok(set("SCRATCHCREW_ILSPY").map(PathBuf::from).or_else(|| tool::which("ilspycmd")).or(own.is_file().then_some(own)))
}

/// The fallback folders of NuGet, which it only reads. For the commands of a worker, this is the
/// folder that all workers share.
fn fallback_folders() -> Vec<PathBuf> {
    set("NUGET_FALLBACK_PACKAGES").unwrap_or_default().split(';').filter(|folder| !folder.is_empty()).map(PathBuf::from).collect()
}

/// The folders where NuGet keeps its packages: the one that it writes, then its fallback folders.
fn package_folders() -> Result<Vec<PathBuf>> {
    let own = set("NUGET_PACKAGES").map(PathBuf::from).unwrap_or(scratchcrew_base::paths::home()?.join(".nuget/packages"));
    Ok(std::iter::once(own).chain(fallback_folders()).collect())
}

/// The place of the file `below` a packages folder (`name/version/...`) in `folders`. NuGet takes
/// the folder that it writes before a fallback folder, and so does this. One case differs: a
/// package of the own folder that came from a site has a copy in the fallback folder, and that
/// place counts if it holds the same package, because it is the same for each work tree.
fn place(folders: &[PathBuf], below: &Path) -> Option<PathBuf> {
    let fallback = fallback_folders();
    let (shared, own): (Vec<&PathBuf>, Vec<&PathBuf>) = folders.iter().partition(|folder| fallback.iter().any(|f| f.components().eq(folder.components())));
    fn first<'a>(folders: &[&'a PathBuf], below: &Path) -> Option<(&'a PathBuf, PathBuf)> {
        folders.iter().map(|folder| (*folder, folder.join(below))).find(|(_, path)| path.exists())
    }
    let package: PathBuf = below.components().take(2).collect();
    match (first(&own, below), first(&shared, below)) {
        (Some((folder, _)), Some((other, copy))) if nuget::is_copy_of(&other.join(&package), &folder.join(&package)) => Some(copy),
        (Some((_, path)), _) | (None, Some((_, path))) => Some(path),
        (None, None) => None,
    }
}

fn nuget_org() -> Address {
    Address::of_registry("SCRATCHCREW_NUGET_URL", "https://api.nuget.org/v3-flatcontainer")
}

/// The file that `dotnet restore` writes for a project, `obj/project.assets.json`.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Assets {
    package_folders: BTreeMap<PathBuf, serde_json::Value>,
    project_file_dependency_groups: BTreeMap<String, Vec<String>>,
    targets: BTreeMap<String, BTreeMap<String, Target>>,
    libraries: BTreeMap<String, Location>,
    project: Requested,
}

/// What the project file asked for when the restore ran.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Requested {
    frameworks: BTreeMap<String, Packages>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Packages {
    dependencies: BTreeMap<String, Range>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Range {
    /// Such as `[13.0.1, )`.
    version: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Target {
    #[serde(rename = "type")]
    kind: String,
    compile: BTreeMap<String, serde_json::Value>,
    dependencies: BTreeMap<String, serde_json::Value>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Location {
    path: Option<String>,
}

impl Target {
    fn is_package(&self) -> bool {
        self.kind == "package"
    }

    fn libraries(&self) -> impl Iterator<Item = &String> {
        self.compile.keys().filter(|name| name.ends_with(".dll"))
    }
}

/// A package of the last restore. The provider keeps these between two calls.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Package {
    name: String,
    version: String,
    /// None in a list of an older scratchcrew, which did not save it.
    #[serde(default)]
    exact: Option<Exact>,
    /// The work tree of the restore. All work trees of a repository read the saved list.
    #[serde(default)]
    tree: PathBuf,
    direct: bool,
    dlls: Vec<PathBuf>,
    #[serde(default)]
    uses: BTreeSet<String>,
}

impl Package {
    /// The library of the package for the work tree `tree`.
    fn library(&self, tree: &Path) -> Result<Library> {
        let exact = self.exact.clone().unwrap_or_else(|| Exact::marked(&self.version, None, "", tree));
        let library = Library { direct: self.direct, ..entry_of("nuget", &self.name, &exact) };
        if exact.of_tree && self.tree != tree {
            let missing = Some("only the restore of another work tree installed it".into());
            return Ok(Library { missing, download: Some("run once in the repository: scratchcrew index --build".into()), ..library });
        }
        if self.dlls.is_empty() {
            return Ok(Library { without_code: true, missing: Some("it has no compiled libraries".into()), ..library });
        }
        decompiled(library, &self.dlls)
    }
}

/// The file in which NuGet locks the packages of a project, if the project asks for it.
const LOCK: &str = "packages.lock.json";

#[derive(Deserialize)]
struct Lock {
    dependencies: BTreeMap<String, BTreeMap<String, Locked>>,
}

#[derive(Deserialize)]
struct Locked {
    #[serde(rename = "contentHash", default)]
    content: String,
    /// A project of the repository has none.
    #[serde(default)]
    resolved: String,
}

/// What tells the content of an installed package: its work tree, and the checksums in the lock files there.
struct Project<'a> {
    tree: &'a Path,
    locked: BTreeSet<String>,
    /// The folders of the installations of .NET.
    installations: Vec<PathBuf>,
}

impl Project<'_> {
    /// The project of a work tree, whose lock files are read from `root`, the work tree or its build folder.
    fn of<'a>(tree: &'a Path, root: &Path) -> Result<Project<'a>> {
        let mut locked = BTreeSet::new();
        for path in files::of_project(root, &SKIP, DEPTH, &|name| name == LOCK)? {
            // NuGet itself refuses a lock file that is broken. Here its packages count as not locked.
            let Ok(lock) = serde_json::from_str::<Lock>(&files::text(&path)?) else { continue };
            locked.extend(lock.dependencies.into_values().flat_map(BTreeMap::into_values).map(|package| package.content).filter(|content| !content.is_empty()));
        }
        Ok(Project { tree, locked, installations: installations(tree)? })
    }

    /// The version of the package in this folder. A feed on a public site never serves a second content
    /// under one version, so another work tree gets the same one. So does a package that .NET itself brings,
    /// such as `FSharp.Core`. Any other package of a folder or of a server on this computer can be a build of
    /// this work tree. Another one knows it only if a lock file names it.
    fn exact(&self, version: &str, package: &Path) -> Exact {
        let origin = nuget::Origin::of(package).unwrap_or_default();
        if origin.is_release() {
            return Exact::release(version);
        }
        let content = Some(origin.content.as_str()).filter(|content| !content.is_empty());
        let is_of_dotnet = || self.installations.iter().any(|root| Path::new(&origin.source).starts_with(root));
        let known = content.is_some_and(|content| origin.is_shared() || is_of_dotnet() || self.locked.contains(content));
        // The mark is one of the content also for a package of this work tree, as a new build can have the same version.
        content.map_or_else(|| Exact::marked(version, None, &origin.source, self.tree), |content| Exact::of_files(version, content, !known))
    }
}

impl Assets {
    fn read(path: &Path) -> Result<Option<Assets>> {
        let assets = serde_json::from_str(&files::text(path)?);
        Ok(assets.inspect_err(|e| eprintln!("{} is not read: {e}", path.display())).ok())
    }

    /// True if the restore had `version` as the lowest version of the package. NuGet can then take a higher one, which
    /// another package needs.
    fn had(&self, package: &str, version: &str) -> bool {
        let of_package = self.project.frameworks.values().flat_map(|framework| &framework.dependencies).filter(|(name, _)| name.eq_ignore_ascii_case(package));
        of_package
            .map(|(_, range)| range.version.trim_start_matches('[').split(',').next().unwrap_or_default())
            .any(|lowest| asked::is_same(Form::NuGet, lowest, version) == Answer::Fits)
    }

    /// The packages that the project names.
    fn direct(&self) -> BTreeSet<String> {
        let first = |line: &String| line.split_whitespace().next().map(str::to_lowercase);
        self.project_file_dependency_groups.values().flatten().filter_map(first).collect()
    }

    /// The packages of the newest target framework, as the standard library takes it: a project with
    /// several frameworks resolves each package once for each of them.
    fn newest_target(&self) -> Option<&BTreeMap<String, Target>> {
        let framework = |key: &String| numbers(key.split('/').next().unwrap_or(key));
        let plain = self.targets.iter().filter(|(key, _)| !key.contains('/')).max_by_key(|(key, _)| framework(key));
        plain.or_else(|| self.targets.iter().max_by_key(|(key, _)| framework(key))).map(|(_, target)| target)
    }
}

/// The file that the last restore of a project wrote: in its own `obj`, or in the folder that a
/// solution has for the output of all its projects, such as `artifacts/obj/Name`.
fn assets_file(root: &Path, project: &Path) -> Option<PathBuf> {
    const NAME: &str = "project.assets.json";
    let own = project.with_file_name("obj").join(NAME);
    if own.is_file() {
        return Some(own);
    }
    let stem = project.file_stem()?;
    let above = project.ancestors().skip(1).take_while(|folder| folder.starts_with(root));
    above.flat_map(|folder| files::entries(folder, |n| !n.starts_with('.'))).map(|output| output.join("obj").join(stem).join(NAME)).find(|file| file.is_file())
}

/// The packages that `dotnet restore` wrote down, for all projects below `root`, which is the work
/// tree or its build folder.
fn restored(tree: &Path, root: &Path) -> Result<Vec<Package>> {
    let project_of = Project::of(tree, root)?;
    let mut packages: BTreeMap<(String, String), Package> = BTreeMap::new();
    for project in projects(root)? {
        let Some(path) = assets_file(root, &project) else { continue };
        let Some(assets) = Assets::read(&path)? else { continue };
        let direct = assets.direct();
        for (key, target) in assets.newest_target().into_iter().flatten().filter(|(_, t)| t.is_package()) {
            let (name, version) = key.split_once('/').unwrap_or((key, ""));
            let below = assets.libraries.get(key).and_then(|l| l.path.clone()).unwrap_or(key.to_lowercase());
            let folders: Vec<PathBuf> = assets.package_folders.keys().cloned().collect();
            let mut dlls: Vec<PathBuf> = target.libraries().filter_map(|dll| place(&folders, &Path::new(&below).join(dll))).collect();
            dlls.sort();
            let Some(folder) = place(&folders, Path::new(&below)) else { continue };
            let package = packages.entry((name.into(), version.into())).or_insert_with(|| Package {
                name: name.into(),
                version: version.into(),
                exact: Some(project_of.exact(version, &folder)),
                tree: tree.into(),
                direct: false,
                dlls,
                uses: BTreeSet::new(),
            });
            package.direct |= direct.contains(&name.to_lowercase());
            package.uses.extend(target.dependencies.keys().map(|d| d.to_lowercase()));
        }
    }
    Ok(packages.into_values().collect())
}

/// The packages of an own restore that no longer fit the project files or the lock file.
fn refused(tree: &Path) -> Result<Refused> {
    let (mut refused, shared) = (Refused::default(), files::of_project(tree, &SKIP, DEPTH, &|n| n.ends_with(".props") || n.ends_with(".targets"))?);
    for project in projects(tree)? {
        let Some(assets) = assets_file(tree, &project).map(|path| Assets::read(&path)).transpose()?.flatten() else { continue };
        let is_for_it = |file: &&PathBuf| file.parent().is_some_and(|folder| project.starts_with(folder));
        let texts = shared.iter().filter(is_for_it).chain([&project]).map(|file| files::text(file)).collect::<Result<Vec<_>>>()?;
        let documents: Vec<_> = texts.iter().filter_map(|text| xml::parse(text)).collect();
        // A file with the versions of a whole solution also names packages that this project only gets with another one.
        let own = documents.iter().flat_map(|file| xml::named(file.root_element(), &["PackageReference"])).filter_map(|node| node.attribute("Include"));
        let own: BTreeSet<String> = own.map(|name| name.trim().to_lowercase()).collect();
        let lock: Option<Lock> = files::text(&project.with_file_name(LOCK)).ok().and_then(|text| serde_json::from_str(&text).ok());
        for (name, version) in assets.newest_target().into_iter().flatten().filter(|(_, target)| target.is_package()).filter_map(|(key, _)| key.split_once('/')) {
            let of_it = lock.iter().flat_map(|lock| lock.dependencies.values().flatten()).filter(|(locked, _)| locked.eq_ignore_ascii_case(name));
            refused.compare_locked(Form::NuGet, name, version, &of_it.map(|(_, locked)| locked.resolved.as_str()).filter(|version| !version.is_empty()).collect::<Vec<_>>());
            let ranges = requests(&documents, name);
            if own.contains(&name.to_lowercase()) && !ranges.iter().flatten().any(|range| assets.had(name, range)) {
                let ranges: Vec<Option<String>> = ranges.into_iter().map(|range| range.map(|range| asked::only(&range))).collect();
                refused.compare(Form::NuGet, name, version, ranges.iter().map(Option::as_deref));
            }
        }
    }
    Ok(refused)
}

/// What the files ask for of one package. None for a version behind a condition.
fn requests(documents: &[roxmltree::Document], package: &str) -> Vec<Option<String>> {
    let nodes = documents.iter().flat_map(|file| xml::named(file.root_element(), &["PackageReference", "PackageVersion"]));
    let is_of_it = |node: &roxmltree::Node| ["Include", "Update"].iter().filter_map(|field| node.attribute(*field)).any(|name| name.trim().eq_ignore_ascii_case(package));
    let versions = nodes.filter(is_of_it).map(|node| (node, version_of(node))).filter(|(_, version)| !version.is_empty());
    versions.map(|(node, version)| (!is_conditional(node)).then(|| with_properties(&version, documents))).collect()
}

/// True if MSBuild does not always read the element.
fn is_conditional(node: roxmltree::Node) -> bool {
    node.ancestors().any(|node| node.attribute("Condition").is_some() || node.has_tag_name("Otherwise"))
}

/// A version with the properties in it, such as `$(JsonVersion)`, as far as the files give each one only one text.
fn with_properties(version: &str, documents: &[roxmltree::Document]) -> String {
    static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\$\((\w+)\)").expect("the pattern is valid"));
    let value = |name: &str| {
        let nodes: Vec<roxmltree::Node> = documents.iter().flat_map(|file| xml::named(file.root_element(), &[name])).collect();
        let values: BTreeSet<&str> = nodes.iter().map(|node| node.text().unwrap_or_default().trim()).collect();
        <[&str; 1]>::try_from(values.into_iter().collect::<Vec<_>>()).ok().filter(|_| !nodes.iter().any(|node| is_conditional(*node))).map(|[value]| value.to_string())
    };
    NAME.replace_all(version, |found: &regex::Captures| value(&found[1]).unwrap_or_else(|| found[0].to_string())).into_owned()
}

/// The form of the mark of the build files.
const FORMAT: &str = "1";

/// What a build saves for all work trees of the repository.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Saved {
    Now {
        #[serde(default)]
        mark: Mark,
        packages: Vec<Package>,
    },
    /// An older scratchcrew did not save the mark.
    Before(Vec<Package>),
}

impl Saved {
    fn read(at: &Place) -> Result<Saved> {
        let file = saved(at);
        serde_json::from_str(&files::text(&file)?).with_context(|| format!("cannot read {}", file.display()))
    }
}

/// The packages of the repository: from its own restore, else from that of the last build.
fn packages(at: &Place) -> Result<Vec<Package>> {
    let found = restored(&at.tree, &at.tree)?;
    if !found.is_empty() || !saved(at).is_file() {
        return Ok(found);
    }
    // The list of the last build can come from another work tree. A package of a folder lies
    // only in the packages folder of that work tree, which can be gone.
    let (Saved::Now { mut packages, .. } | Saved::Before(mut packages)) = Saved::read(at)?;
    // Another folder, such as the one of the user, can be out of sight for this call and still be there.
    packages.retain(|package| package.dlls.is_empty() || !package.dlls.iter().all(|dll| nuget::is_of_work_tree(dll) && !dll.is_file()));
    Ok(packages)
}

fn saved(at: &Place) -> PathBuf {
    at.state.join("packages.json")
}

/// Gives the packages that a restore downloaded their place for all work trees, so that a list
/// names that place at once. Outside the sandbox of a worker this does nothing.
fn hand_over() {
    if let Err(problem) = nuget::hand_over_of_command(set) {
        eprintln!("{problem:#}");
    }
}

/// The newest target framework of the projects, such as `8.0`, and whether one of them is a web project.
fn frameworks(tree: &Path, projects: &[PathBuf]) -> Result<(Option<String>, bool)> {
    let props = files::of_project(tree, &SKIP, DEPTH, &|n| n == "Directory.Build.props")?;
    let texts = projects.iter().chain(&props).map(|p| files::text(p)).collect::<Result<Vec<_>>>()?;
    let files: Vec<_> = texts.iter().filter_map(|t| xml::parse(t)).collect();
    let newest = files.iter().flat_map(targets).max_by_key(|v| numbers(v));
    Ok((newest, files.iter().any(is_web)))
}

/// The .NET versions that an MSBuild file names as its targets, such as `8.0`. A target of the old
/// .NET Framework, such as `net48`, is none.
fn targets(file: &roxmltree::Document) -> Vec<String> {
    static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^net(?:coreapp)?(\d+\.\d+)(?:-.*)?$").expect("the pattern is valid"));
    let named = xml::named(file.root_element(), &["TargetFramework", "TargetFrameworks"]);
    named.iter().flat_map(|n| n.text().unwrap_or_default().split(';')).filter_map(|n| NAME.captures(n.trim()).map(|c| c[1].to_string())).collect()
}

/// Whether an MSBuild file uses the web SDK or refers to the web framework, in an attribute such as
/// `Sdk="Microsoft.NET.Sdk.Web"` or `Include="Microsoft.AspNetCore.App"`. An SDK can have a version behind a slash.
fn is_web(file: &roxmltree::Document) -> bool {
    let web = |value: &str| matches!(value.split('/').next().map(str::trim), Some("Microsoft.NET.Sdk.Web" | "Microsoft.AspNetCore.App"));
    file.descendants().any(|n| n.attributes().any(|a| web(a.value())))
}

/// The version of a reference: an attribute or an element below it. `VersionOverride` counts in place of the version that
/// a file has for the whole solution.
fn version_of(node: roxmltree::Node) -> String {
    let field = |name: &str| node.attribute(name).map_or_else(|| xml::text(node, name), |version| version.trim().to_string());
    Some(field("VersionOverride")).filter(|version| !version.is_empty()).unwrap_or_else(|| field("Version"))
}

/// The package references of an MSBuild file: the name and the version of each `PackageReference`
/// and `PackageVersion`. The version is an attribute or an element below the reference, and it is
/// empty if the file names none.
fn references(file: &roxmltree::Document) -> Vec<(String, String)> {
    let of = |node: &roxmltree::Node| node.attribute("Include").map(|name| (name.trim().to_string(), version_of(*node)));
    xml::named(file.root_element(), &["PackageReference", "PackageVersion"]).iter().filter_map(of).collect()
}

/// The version of each package for which all project files name the same exact one. NuGet takes a range, a `*` or a
/// property to another version, so none of them counts.
fn named_versions(tree: &Path) -> Result<Named> {
    let is_exact = |version: &str| version.starts_with(|c: char| c.is_ascii_digit()) && !version.contains(['*', '$', ',']);
    let mut named: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for file in named_packages(tree)? {
        let text = files::text(&file)?;
        for (name, version) in xml::parse(&text).iter().flat_map(references).filter(|(_, version)| !version.is_empty()) {
            // NuGet writes 2.12 as 2.12.0.
            let parts = if version.chars().all(|c| c.is_ascii_digit() || c == '.') { version.split('.').count() } else { 3 };
            named.entry(name.to_lowercase()).or_default().insert(version + &".0".repeat(3_usize.saturating_sub(parts)));
        }
    }
    let only = |(name, versions): (String, BTreeSet<String>)| versions.into_iter().collect::<Vec<_>>().try_into().ok().map(|[version]: [String; 1]| (name, version));
    Ok(named.into_iter().filter_map(only).filter(|(_, version)| is_exact(version)).collect())
}

/// The files that name packages and their versions.
fn named_packages(tree: &Path) -> Result<Vec<PathBuf>> {
    files::of_project(tree, &SKIP, DEPTH, &|n| is_project(n) || n.ends_with(".props") || n.ends_with(".targets"))
}

/// The compiled reference libraries of one framework, with their exact version.
struct Reference {
    version: String,
    dlls: Vec<PathBuf>,
}

/// The folders where .NET can be installed. The first one is that of the program which builds the project.
fn installations(tree: &Path) -> Result<Vec<PathBuf>> {
    let folder_of = |program: PathBuf| program.is_file().then(|| program.canonicalize().ok()).flatten().and_then(|p| p.parent().map(Path::to_path_buf));
    let of_manager = version_managers::chosen(tree, tree, NAMES).and_then(|choice| choice.program("dotnet")).and_then(folder_of);
    let of_program = folder_of(dotnet(tree)?);
    let own = scratchcrew_base::paths::home()?.join(".dotnet");
    let usual = ["/usr/share/dotnet", "/usr/lib/dotnet", "/usr/lib64/dotnet"].map(PathBuf::from);
    Ok(of_manager.into_iter().chain(set("DOTNET_ROOT").map(PathBuf::from)).chain(of_program).chain([own]).chain(usual).collect())
}

/// From an installed SDK. The first installation that has the framework counts, as it is the one that
/// builds the project.
fn installed_pack(tree: &Path, pack: &str, framework: &str) -> Result<Option<Reference>> {
    for root in installations(tree)? {
        let mut folders = files::entries(&root.join("packs").join(pack), |n| n.starts_with(&format!("{framework}.")));
        folders.sort_by_key(|f| std::cmp::Reverse(numbers(&files::name(f))));
        if let Some((folder, reference)) = folders.iter().map(|f| (f, f.join("ref").join(format!("net{framework}")))).find(|(_, r)| r.is_dir()) {
            return Ok(Some(Reference { version: files::name(folder), dlls: files::entries(&reference, |n| n.ends_with(".dll")) }).filter(|r| !r.dlls.is_empty()));
        }
    }
    Ok(None)
}

#[derive(Deserialize)]
struct Versions {
    versions: Vec<String>,
}

/// From nuget.org, during a build, or from the cache of an earlier one. The packs are NuGet packages
/// like any other.
fn downloaded_pack(pack: &str, framework: &str, at: &Place) -> Result<Option<Reference>> {
    let (lower, start) = (pack.to_lowercase(), format!("{framework}."));
    let mut found: Vec<(Exact, PathBuf)> = shelf(at).held(&lower).into_iter().filter(|(exact, _)| exact.version.starts_with(&start)).collect();
    found.sort_by_key(|(exact, _)| std::cmp::Reverse(numbers(released(&exact.version))));
    if found.is_empty() && at.build_in.is_some() {
        let Versions { versions } = registry::json(&nuget_org().at(format!("{lower}/index.json")))?.with_context(|| format!("nuget.org has no package {pack}"))?;
        let newest = versions.into_iter().rfind(|v| v.starts_with(&start) && safe(v) && !v.contains('-'));
        if let Some(version) = newest {
            found.extend(package(&lower, &version, at)?);
        }
    }
    let of = |(exact, folder): &(Exact, PathBuf)| Reference {
        version: exact.version.clone(),
        dlls: files::entries(&folder.join("ref").join(format!("net{framework}")), |n| n.ends_with(".dll")),
    };
    Ok(found.iter().map(of).find(|r| !r.dlls.is_empty()))
}

fn shelf(at: &Place) -> Shelf {
    Shelf::of(&at.cache, "nuget", &nuget_org())
}

/// The version and the unpacked folder of a package from nuget.org. None if it does not have the version.
fn package(lower: &str, version: &str, at: &Place) -> Result<Option<(Exact, PathBuf)>> {
    let name = format!("{lower}.{version}.nupkg");
    let archive = shelf(at).get(&nuget_org().at(format!("{lower}/{version}/{name}")), &name, None)?;
    archive.map(|archive| archive.unpack(lower, version, 0, registry::LARGEST)).transpose()
}

fn entry(ecosystem: &str, name: &str, version: &str) -> Library {
    Library { ecosystem: ecosystem.into(), name: name.into(), version: version.into(), ..Default::default() }
}

fn entry_of(ecosystem: &str, name: &str, exact: &Exact) -> Library {
    Library { of_tree: exact.of_tree, public: exact.public, ..entry(ecosystem, name, &exact.version) }
}

/// A library whose sources the decompiler writes. It writes C#, whose files import the namespace of
/// their folder.
fn decompiled(entry: Library, dlls: &[PathBuf]) -> Result<Library> {
    if decompiler()?.is_none() {
        return Ok(Library { missing: Some("no decompiler".into()), download: Some("install it: dotnet tool install -g ilspycmd".into()), ..entry });
    }
    let fetch = serde_json::to_string(dlls).context("a path of a library is not UTF-8")?;
    Ok(Library { fetch: Some(fetch), include: strings(&[".cs"]), import: Some("using {folder};".into()), ..entry })
}

/// The version that a project file or `Directory.Packages.props` names.
fn pinned(tree: &Path, name: &str) -> Result<Option<String>> {
    for path in files::of_project(tree, &SKIP, DEPTH, &|n| is_project(n) || n.ends_with(".props"))? {
        let text = files::text(&path)?;
        let Some(file) = xml::parse(&text) else { continue };
        if let Some((_, version)) = references(&file).into_iter().find(|(include, version)| include.eq_ignore_ascii_case(name) && safe(version)) {
            return Ok(Some(version));
        }
    }
    Ok(None)
}

/// How well the libraries for a target of a package fit a framework. The largest value fits best:
/// the newest .NET that is not newer than the framework, then .NET Standard.
fn fit(target: &str, framework: &[u64]) -> (u8, Vec<u64>) {
    let version = |text: &str| text.split_once('.').filter(|(a, b)| [a, b].iter().all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))).map(|_| numbers(text));
    if let Some(number) = target.strip_prefix("netstandard").and_then(version) {
        return (2, number);
    }
    match target.strip_prefix("netcoreapp").or_else(|| target.strip_prefix("net")).and_then(version) {
        Some(number) if number.as_slice() <= framework => (3, number),
        Some(number) => (1, number),
        None => (0, Vec::new()),
    }
}

/// The compiled libraries of a package for a framework: the reference libraries first, else the
/// libraries.
fn best(folder: &Path, framework: Option<&str>) -> Vec<PathBuf> {
    let mut groups: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for target in ["ref", "lib"].iter().flat_map(|kind| files::entries(&folder.join(kind), |_| true)) {
        let dlls = files::entries(&target, |n| n.ends_with(".dll"));
        if !dlls.is_empty() {
            groups.entry(files::name(&target).to_lowercase()).or_insert(dlls);
        }
    }
    let wanted = framework.map_or(vec![u64::MAX], numbers);
    groups.into_iter().max_by_key(|(target, _)| fit(target, &wanted)).map(|(_, dlls)| dlls).unwrap_or_default()
}

fn has_code(folder: &Path) -> bool {
    files::find(folder, &[], usize::MAX, &|n| n.ends_with(".cs")).is_ok_and(|found| !found.is_empty())
}

/// Restore each project of the build folder. Gives the reason of the first failure.
fn restore(build: &Path) -> Result<Option<String>> {
    let (mut failure, program) = (None, dotnet(build)?);
    for project in projects(build)? {
        let done = tool::run(Command::new(&program).arg("restore").arg(files::name(&project)).current_dir(project.parent().unwrap_or(build)))?;
        if !done.status.success() && failure.is_none() {
            let reason = tool::reason(&tool::lines(&done), &[": error "], 4).replace(&build.display().to_string(), "the repository");
            let text: String = reason.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(400).collect();
            eprintln!("dotnet restore failed: {text}");
            failure = Some(text);
        }
    }
    Ok(failure)
}

/// Restores the project in `build`, and saves its packages for all work trees. The value says why it failed.
fn restore_and_save(build: &Path, at: &Place) -> Result<Option<String>> {
    let last = match saved(at).is_file().then(|| Saved::read(at)).transpose()? {
        Some(Saved::Now { mark, .. }) => mark,
        Some(Saved::Before(_)) | None => Mark::default(),
    };
    let mut watch = Watch::start(FORMAT, build, &last_build::files_of(&Dotnet, build)?, &at.tree, last)?;
    let mark = loop {
        if let Some(failure) = restore(build)? {
            return Ok(Some(failure));
        }
        if let Some(mark) = watch.ended(&last_build::files_of(&Dotnet, build)?)? {
            break mark;
        }
    };
    hand_over();
    let last = Saved::Now { mark, packages: restored(&at.tree, build)? };
    let text = serde_json::to_string(&last).context("a path of a package is not UTF-8")?;
    std::fs::write(saved(at), text).with_context(|| format!("cannot write {}", saved(at).display()))?;
    Ok(None)
}

impl Provider for Dotnet {
    fn name(&self) -> &'static str {
        "dotnet"
    }

    fn registry(&self) -> Option<&'static str> {
        Some("nuget")
    }

    fn build_files(&self) -> &'static [&'static str] {
        // NuGet reads its settings from each of these three spellings.
        &[
            "*.csproj",
            "*.fsproj",
            "*.vbproj",
            "*.props",
            "*.targets",
            LOCK,
            "packages.config",
            "paket.dependencies",
            "paket.lock",
            "global.json",
            "nuget.config",
            "NuGet.config",
            "NuGet.Config",
        ]
    }

    /// The files that a project imports under a name of another kind, and those that choose the SDK.
    fn reads(&self, tree: &Path) -> Result<Vec<PathBuf>> {
        let from = named_packages(tree)?;
        let imports = |_: &Path, text: &str| {
            let file = xml::parse(text);
            let named = file.iter().flat_map(|file| xml::named(file.root_element(), &["Import"]));
            named.filter_map(|import| import.attribute("Project").map(String::from)).collect::<Vec<_>>().join("\n")
        };
        let mut found = reads::named(tree, &from, &imports, &|_| true);
        if !projects(tree)?.is_empty() {
            found.extend(version_managers::reads(tree, [tree]));
        }
        Ok(found)
    }

    fn build_files_not_in(&self) -> &'static [&'static str] {
        &SKIP
    }

    fn build_files_depth(&self) -> usize {
        DEPTH
    }

    fn caches(&self) -> Result<Vec<PathBuf>> {
        Ok([package_folders()?, version_managers::installs(NAMES)?].concat())
    }

    fn list(&self, at: &Place) -> Result<Vec<Library>> {
        let projects = projects(&at.tree)?;
        if projects.is_empty() {
            return Ok(Vec::new());
        }
        let standard = |name: &str, version: &str| Library { standard: true, direct: true, ..entry("dotnet", name, version) };
        let mut found = Vec::new();
        match frameworks(&at.tree, &projects)? {
            (None, _) => found.push(Library { missing: Some("only targets such as net8.0 are supported for the standard library".into()), ..standard("std", "unknown") }),
            (Some(framework), web) => {
                let packs = [("std", "Microsoft.NETCore.App.Ref"), ("aspnet", "Microsoft.AspNetCore.App.Ref")];
                for (name, pack) in packs.into_iter().take(if web { 2 } else { 1 }) {
                    let downloaded = || downloaded_pack(pack, &framework, at).inspect_err(|e| eprintln!("cannot get {pack} {framework} from NuGet: {e:#}")).ok().flatten();
                    found.push(match installed_pack(&at.tree, pack, &framework)?.or_else(downloaded) {
                        Some(reference) => decompiled(standard(name, &reference.version), &reference.dlls)?,
                        None => {
                            let why = format!("the project targets net{framework}, and its reference pack is not here");
                            let download =
                                format!("install the .NET {framework} SDK, or run once in the repository: scratchcrew index --build, which gets its reference pack from nuget.org");
                            Library { missing: Some(why), download: Some(download), ..standard(name, &framework) }
                        }
                    });
                }
            }
        }
        let mut failure = None;
        // NuGet has no offline mode, and while the way to the web is closed, the packages of the last
        // restore stay.
        if let Some(build) = &at.build_in
            && scratchcrew_web::reach::refusal_for_unnamed_site().is_none()
        {
            failure = restore_and_save(build, at)?;
        }
        // Also what a restore of the worker itself downloaded since the last call.
        hand_over();
        let packages = packages(at)?;
        if packages.is_empty() && projects.iter().any(|p| files::text(p).is_ok_and(|t| xml::parse(&t).is_some_and(|file| !references(&file).is_empty()))) {
            let (why, download) = match failure {
                Some(f) => (format!("dotnet restore failed: {f}"), None),
                None => ("the packages are not restored".to_string(), Some("run once in the repository: scratchcrew index --build".to_string())),
            };
            found.push(Library { direct: true, missing: Some(why), download, ..entry("nuget", "dependencies", "unresolved") });
        }
        // Many packages without code serve only the build, so one counts if the project names it.
        for package in packages.iter().filter(|package| package.direct || !package.dlls.is_empty()) {
            found.push(package.library(&at.tree)?);
        }
        Ok(found)
    }

    fn other_build(&self, at: &Place) -> Result<Option<Named>> {
        if !saved(at).is_file() || !restored(&at.tree, &at.tree)?.is_empty() {
            return Ok(None);
        }
        let fits = match Saved::read(at)? {
            Saved::Now { mark, .. } => mark.fits(FORMAT, &at.tree, &last_build::files_of(&Dotnet, &at.tree)?)?,
            Saved::Before(_) => false,
        };
        Ok(if fits { None } else { Some(named_versions(&at.tree)?) })
    }

    fn refused(&self, at: &Place) -> Result<Refused> {
        refused(&at.tree)
    }

    /// The packages that a project gets with these and does not name.
    fn related(&self, at: &Place, owners: &Owners) -> Result<Vec<Library>> {
        let packages = packages(at)?;
        let known: BTreeMap<String, &Package> = packages.iter().map(|p| (p.name.to_lowercase(), p)).collect();
        let (mut told, mut found) = (BTreeSet::new(), Vec::new());
        for package in packages.iter().filter(|p| owners.hold(&p.name, &p.version, p.direct)) {
            for used in package.uses.iter().filter_map(|u| known.get(u)).filter(|u| !u.direct && (!owners.are_direct() || !u.dlls.is_empty())) {
                if told.insert(&used.name) {
                    found.push(Library { near: Some(package.name.clone()), ..used.library(&at.tree)? });
                }
            }
        }
        Ok(found)
    }

    fn origin(&self, at: &Place, library: &Library) -> Result<Origin> {
        let dll = library.fetch.as_deref().and_then(|key| serde_json::from_str::<Vec<PathBuf>>(key).ok()).and_then(|dlls| dlls.into_iter().next());
        // The folder of a package has its description at the top: `name/version/name.nuspec`.
        // Without the decompiler a library has no files to read, and the package is still there.
        let (name, version) = (library.name.to_lowercase(), released(&library.version).to_lowercase());
        let package = place(&package_folders()?, &Path::new(&name).join(&version));
        // One from nuget.org lies in the cache of this provider.
        let own = shelf(at).place(&name, &library.version.to_lowercase());
        let folders = dll.iter().flat_map(|d| d.ancestors().skip(1).take(5)).chain(package.as_deref()).chain([own.as_path()]);
        let description = folders.into_iter().find_map(|f| files::entries(f, |n| n.ends_with(".nuspec")).into_iter().next());
        let text = description.map(|d| files::text(&d)).transpose()?.unwrap_or_default();
        let Some(package) = xml::parse(&text) else { return Ok(Origin::default()) };
        let repository = xml::all(package.root_element(), "metadata/repository").first().and_then(|r| r.attribute("url")).map(String::from);
        let home = xml::text(package.root_element(), "metadata/projectUrl");
        Ok(origin::of(repository.as_deref(), [Some(&home), None]))
    }

    fn is_public(&self, ecosystem: &str, name: &str, version: &str) -> Result<bool> {
        let lower = name.to_lowercase();
        Ok(ecosystem == "nuget" && safe(name) && safe(version) && registry::is_public(&nuget_org().at(format!("{lower}/{}/{lower}.nuspec", version.to_lowercase())))?)
    }

    /// NuGet itself writes `Name/version`.
    fn parts<'a>(&self, text: &'a str) -> (Cow<'a, str>, Option<&'a str>) {
        let (name, version) = at_version(text);
        let (name, given) = name.split_once('/').map_or((name, None), |(name, version)| (name, Some(version).filter(|v| !v.is_empty())));
        (name.into(), version.or(given))
    }

    /// From the package folder of NuGet, else from nuget.org.
    fn resolve(&self, at: &Place, name: &str, asked: Option<&str>) -> Result<Option<Library>> {
        if !safe(name) || asked.is_some_and(|v| !safe(released(v))) {
            return Ok(None);
        }
        let (projects, lower) = (projects(&at.tree)?, name.to_lowercase());
        let address = nuget_org().at(&lower);
        let version = match asked {
            Some(asked) => released(asked).to_string(),
            None => match pinned(&at.tree, name)? {
                Some(version) => version,
                None => {
                    may_ask_registry(at, name, asked)?;
                    let Some(Versions { versions }) = registry::json(&address.at("index.json"))? else { bail!("nuget.org has no package {name}: {address}") };
                    let usable: Vec<String> = versions.into_iter().filter(|v| safe(v)).collect();
                    let newest = usable.iter().rfind(|v| !v.contains('-')).or(usable.last());
                    newest.with_context(|| format!("nuget.org has no usable version of {name}: {address}"))?.clone()
                }
            },
        };
        let number = version.to_lowercase();
        let (folder, exact) = match place(&package_folders()?, &Path::new(&lower).join(&number)).filter(|installed| installed.is_dir()) {
            Some(installed) => {
                let exact = Project::of(&at.tree, &at.tree)?.exact(&version, &installed);
                (installed, exact)
            }
            None => {
                may_ask_registry(at, name, asked)?;
                let (exact, folder) = package(&lower, &number, at)?.with_context(|| format!("nuget.org has no package {name} {version}: {address}"))?;
                (folder, exact)
            }
        };
        let entry = entry_of("nuget", name, &exact);
        // A source package ships its code as files for the project.
        let parts: Vec<PathBuf> = ["contentFiles", "src"].into_iter().map(PathBuf::from).filter(|p| folder.join(p).is_dir()).collect();
        if parts.iter().any(|p| has_code(&folder.join(p))) {
            return Ok(Some(Library { source: Some(folder), parts, include: strings(&[".cs"]), ..entry }));
        }
        let framework = if projects.is_empty() { None } else { frameworks(&at.tree, &projects)?.0 };
        let dlls = best(&folder, framework.as_deref());
        if dlls.is_empty() {
            bail!("the package {name} {version} has no compiled libraries and no source files");
        }
        decompiled(entry, &dlls).map(Some)
    }

    /// All libraries of a package share one folder of nested namespace folders, as the packages of Java
    /// do: a file `Newtonsoft/Json/JsonConvert.cs` names the type `Newtonsoft.Json.JsonConvert`.
    fn fetch(&self, key: &str, target: &Path) -> Result<()> {
        let program = decompiler()?.context("there is no ilspycmd")?;
        let dlls: Vec<PathBuf> = serde_json::from_str(key).context("the key is no list of libraries")?;
        let mut failed = Vec::new();
        for dll in &dlls {
            let mut command = Command::new(&program);
            command.args(["-p", "--nested-directories", "-o"]).arg(target).arg(dll);
            // The decompiler can be built for an older .NET than the installed one.
            if set("DOTNET_ROLL_FORWARD").is_none() {
                command.env("DOTNET_ROLL_FORWARD", "Major");
            }
            let done = tool::run(&mut command)?;
            if !done.status.success() {
                let words: String = tool::lines(&done).join(" ").chars().take(300).collect();
                failed.push(format!("{}: {words}", files::name(dll)));
            }
        }
        match failed.first() {
            Some(first) if failed.len() == dlls.len() => bail!("{first}"),
            Some(first) => eprintln!("{} of {} libraries failed, first: {first}", failed.len(), dlls.len()),
            None => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn the_newest_target_that_the_framework_can_use_fits_best() {
        let best = |targets: &[&'static str], framework: &[u64]| *targets.iter().max_by_key(|t| fit(t, framework)).unwrap();
        assert_eq!(best(&["net6.0", "net8.0", "net10.0", "netstandard2.0"], &[8, 0]), "net8.0");
        assert_eq!(best(&["net10.0", "netstandard2.0", "netstandard2.1"], &[8, 0]), "netstandard2.1");
        assert_eq!(best(&["net48", "net10.0"], &[8, 0]), "net10.0");
        assert_eq!(best(&["netcoreapp3.1", "netstandard2.0"], &[8, 0]), "netcoreapp3.1");
    }

    #[test]
    fn a_project_file_is_read_as_xml_and_not_as_text() {
        let text = "\u{feff}<?xml version=\"1.0\" encoding=\"utf-8\"?>
<Project Sdk=\"Microsoft.NET.Sdk\">
  <!-- <TargetFramework>net10.0</TargetFramework> <PackageReference Include=\"Old.Lib\" Version=\"0.1\" /> Microsoft.NET.Sdk.Web -->
  <PropertyGroup>
    <TargetFrameworks> net8.0 ; net9.0-windows;net48;netstandard2.0 </TargetFrameworks>
  </PropertyGroup>
  <ItemGroup>
    <PackageReference Include=\"Json.Lib\" Version=\"13.0.1\" />
    <PackageReference Include='Quoted.Lib' Version='2.0.0'/>
    <PackageReference
        Include=\"Lines.Lib\"
        Version=\"3.1.0\">
      <PrivateAssets>all</PrivateAssets>
    </PackageReference>
    <PackageReference Include=\"Child.Lib\"><Version>4.5.6</Version></PackageReference>
    <PackageReference Include=\"Central.Lib\" />
    <PackageVersion Include=\"Central.Lib\" Version=\"7.0.0\" />
    <PackageReference Update=\"Other.Lib\" Version=\"9.9.9\" />
  </ItemGroup>
</Project>";
        let file = xml::parse(text).expect("a project file with a byte order mark is XML");
        assert_eq!(targets(&file), ["8.0", "9.0"], "no target of a comment, of the old framework or of the standard");
        assert!(!is_web(&file), "the web SDK is only named in a comment");
        let pairs: Vec<(String, String)> =
            [("Json.Lib", "13.0.1"), ("Quoted.Lib", "2.0.0"), ("Lines.Lib", "3.1.0"), ("Child.Lib", "4.5.6"), ("Central.Lib", ""), ("Central.Lib", "7.0.0")]
                .map(|(name, version)| (name.to_string(), version.to_string()))
                .to_vec();
        assert_eq!(references(&file), pairs);
        for web in ["<Project Sdk=\"Microsoft.NET.Sdk.Web\"/>", "<Project Sdk=\"Microsoft.NET.Sdk.Web/8.0.100\"/>", "<Project><Sdk Name=\"Microsoft.NET.Sdk.Web\"/></Project>"] {
            assert!(is_web(&xml::parse(web).unwrap()), "{web}");
        }
        assert!(is_web(&xml::parse("<Project><ItemGroup><FrameworkReference Include=\"Microsoft.AspNetCore.App\"/></ItemGroup></Project>").unwrap()));
        assert!(!is_web(&xml::parse("<Project Sdk=\"Microsoft.NET.Sdk.WebAssembly\"/>").unwrap()));
    }

    #[test]
    fn a_solution_can_have_one_folder_for_the_output_of_all_projects() {
        let root = Folder::new("dotnet");
        let project = root.join("src/Pay/Pay.csproj");
        let shared = root.join("artifacts/obj/Pay/project.assets.json");
        let own = root.join("src/Pay/obj/project.assets.json");
        assert_eq!(assets_file(&root, &project), None);
        for file in [&shared, &own] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "{}").unwrap();
            assert_eq!(assets_file(&root, &project).as_ref(), Some(file));
        }
    }
}
