//! Which code a build takes for each module that it names. A line `replace` puts a folder or another module
//! in the place of a module, a workspace builds its own modules from their folders, and a vendor folder has a
//! copy of each module. A module is known by the name that the code imports, wherever its code is from.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::Result;

use scratchcrew_sandbox::sandbox::absolute;

use super::manifest::{By, Manifest, Replaced, vendored};

/// A module of a build.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Module {
    /// The name that the code imports.
    pub(super) name: String,
    /// The version that the build chooses for this name.
    pub(super) version: String,
    /// The project names the module itself.
    pub(super) direct: bool,
    pub(super) code: Code,
    pub(super) vendored: Option<Vendored>,
}

impl Module {
    /// The version of the code, which can be another one than the build chooses for the name.
    pub(super) fn code_version(&self) -> &str {
        match &self.code {
            Code::Cached { version, .. } => version,
            Code::Outside(_) | Code::Own(_) => &self.version,
        }
    }
}

/// The place of the code.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Code {
    /// A module of the module cache.
    Cached { path: String, version: String },
    /// A folder outside of the repository, which can be missing.
    Outside(PathBuf),
    /// A folder of the repository. The index has its code from there.
    Own(PathBuf),
}

/// The copy of a module in a vendor folder. Go builds with it and not with the original.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Vendored {
    pub(super) folder: PathBuf,
    /// The folders of other modules below this one.
    pub(super) others: Vec<PathBuf>,
}

/// The modules that Go builds together: those of a workspace, or one module alone.
struct Build<'a> {
    tree: &'a Path,
    workspace: Option<Manifest>,
    members: Vec<Manifest>,
}

/// The modules of all builds of a repository.
pub(super) fn modules(tree: &Path) -> Result<Vec<Module>> {
    let mut found: Vec<Module> = Vec::new();
    for module in builds(tree)?.iter().map(Build::modules).collect::<Result<Vec<_>>>()?.into_iter().flatten() {
        match found.iter_mut().find(|known| (&known.name, &known.version, &known.code, &known.vendored) == (&module.name, &module.version, &module.code, &module.vendored)) {
            Some(known) => known.direct |= module.direct,
            None => found.push(module),
        }
    }
    Ok(found)
}

/// The folders in which Go downloads the modules of a build. A build with a vendor folder needs none, and it can
/// have modules that this computer cannot download.
pub(super) fn downloads(tree: &Path) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for build in builds(tree)? {
        if let (Some(owner), None) = (build.owner(), build.vendor()?) {
            found.push(owner.folder.clone());
        }
    }
    Ok(found)
}

fn builds(tree: &Path) -> Result<Vec<Build<'_>>> {
    let (mut found, mut told) = (Vec::new(), HashSet::new());
    for workspace in Manifest::all(tree, "go.work")? {
        let mut members = Vec::new();
        for used in &workspace.used {
            let folder = real(&workspace.folder.join(used));
            if told.insert(folder.clone()) {
                members.extend(Manifest::of(&folder, "go.mod")?);
            }
        }
        found.push(Build { tree, workspace: Some(workspace), members });
    }
    for alone in Manifest::all(tree, "go.mod")? {
        if !told.contains(&real(&alone.folder)) {
            found.push(Build { tree, workspace: None, members: vec![alone] });
        }
    }
    Ok(found)
}

/// A folder by its real place, or by its text if it is not there.
fn real(folder: &Path) -> PathBuf {
    folder.canonicalize().unwrap_or_else(|_| absolute(folder))
}

impl Build<'_> {
    /// The file beside which Go looks for the vendor folder.
    fn owner(&self) -> Option<&Manifest> {
        self.workspace.as_ref().or(self.members.first())
    }

    /// The vendor folder that the build uses, and the names of the modules in it.
    fn vendor(&self) -> Result<Option<(PathBuf, Vec<String>)>> {
        let Some(owner) = self.owner() else { return Ok(None) };
        Ok(vendored(owner, self.workspace.is_some())?.map(|names| (owner.folder.join("vendor"), names)))
    }

    fn modules(&self) -> Result<Vec<Module>> {
        // A build has one version of each module: the newest that one of its parts asks for.
        let mut chosen: BTreeMap<&str, (&str, bool)> = BTreeMap::new();
        for required in self.members.iter().flat_map(|member| &member.modules) {
            let (version, direct) = chosen.entry(&required.path).or_insert((&required.version, false));
            if order(&required.version, version) == Ordering::Greater {
                *version = &required.version;
            }
            *direct |= required.direct;
        }
        // A part of a workspace needs no version, as no other version than its folder counts.
        for name in self.members.iter().filter(|_| self.workspace.is_some()).filter_map(|member| member.module.as_deref()) {
            chosen.entry(name).or_insert(("v0.0.0", true));
        }
        let vendor = self.vendor()?;
        let copy = |name: &str| {
            let (vendor, names) = vendor.as_ref()?;
            let below = |other: &&String| other.strip_prefix(name).is_some_and(|rest| rest.starts_with('/'));
            let folder = vendor.join(name);
            folder.is_dir().then(|| Vendored { folder, others: names.iter().filter(below).map(|other| vendor.join(other)).collect() })
        };
        Ok(chosen
            .into_iter()
            .map(|(name, (version, direct))| Module { name: name.into(), version: version.into(), direct, code: self.code(name, version), vendored: copy(name) })
            .collect())
    }

    /// A line of `go.work` counts before those of the modules, and one for a version before one for all.
    fn code(&self, name: &str, version: &str) -> Code {
        if self.workspace.is_some()
            && let Some(member) = self.members.iter().find(|member| member.module.as_deref() == Some(name))
        {
            return self.folder(&member.folder);
        }
        match replaced(self.workspace.iter(), name, version).or_else(|| replaced(self.members.iter(), name, version)) {
            Some((from, Replaced { by: By::Folder(folder), .. })) => self.folder(&from.join(folder)),
            Some((_, Replaced { by: By::Module { path, version }, .. })) => Code::Cached { path: path.clone(), version: version.clone() },
            None => Code::Cached { path: name.into(), version: version.into() },
        }
    }

    fn folder(&self, folder: &Path) -> Code {
        let folder = real(folder);
        if folder.starts_with(self.tree) { Code::Own(folder) } else { Code::Outside(folder) }
    }
}

/// The line that replaces a version of a module, with the folder of its file.
fn replaced<'a>(manifests: impl Iterator<Item = &'a Manifest> + Clone, name: &str, version: &str) -> Option<(&'a Path, &'a Replaced)> {
    let lines = manifests.flat_map(|manifest| manifest.replaced.iter().map(|line| (manifest.folder.as_path(), line))).filter(|(_, line)| line.path == name);
    lines.clone().find(|(_, line)| line.version.as_deref() == Some(version)).or_else(|| lines.clone().find(|(_, line)| line.version.is_none()))
}

/// The order of two versions of modules: their numbers, and a pre-release before its release.
pub(super) fn order(one: &str, other: &str) -> Ordering {
    let split = |version: &str| {
        let version = version.split('+').next().unwrap_or_default();
        let (release, before) = version.split_once('-').map_or((version, None), |(release, before)| (release, Some(before)));
        (super::numbers(release), before.map(String::from))
    };
    let ((release, before), (other_release, other_before)) = (split(one), split(other));
    release.cmp(&other_release).then_with(|| match (before, other_before) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(one), Some(other)) => parts(&one).cmp(&parts(&other)),
    })
}

/// The parts of a pre-release. A number comes before a word, and a smaller number before a larger one.
fn parts(before: &str) -> Vec<(bool, u64, &str)> {
    before.split('.').map(|part| part.parse::<u64>().map_or((true, 0, part), |number| (false, number, ""))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    fn cached(path: &str, version: &str) -> Code {
        Code::Cached { path: path.into(), version: version.into() }
    }

    fn code(tree: &Path) -> Vec<(String, String, Code)> {
        modules(tree).unwrap().into_iter().map(|module| (module.name, module.version, module.code)).collect()
    }

    fn found(name: &str, version: &str, code: Code) -> (String, String, Code) {
        (name.into(), version.into(), code)
    }

    #[test]
    fn a_line_replace_gives_the_code_of_a_module() {
        let root = Folder::new("scratchcrew-go");
        root.file("fork/go.mod", "module a.org/fork\n");
        root.file("shop/own/go.mod", "module a.org/own\n");
        root.file(
            "shop/go.mod",
            "module a.org/shop\nrequire (\n a.org/fork v1.0.0\n a.org/own v1.0.0\n a.org/two v1.0.0\n a.org/three v1.0.0\n a.org/usual v1.0.0\n a.org/gone v1.0.0\n)\nreplace a.org/fork => ../fork\nreplace a.org/own => ./own\nreplace a.org/two => b.org/all v9.0.0\nreplace a.org/two v1.0.0 => b.org/two v2.0.0\nreplace a.org/three v3.0.0 => ../fork\nreplace a.org/gone => ../gone\n",
        );
        let at = root.0.canonicalize().unwrap();
        assert_eq!(
            code(&at.join("shop")),
            [
                found("a.org/fork", "v1.0.0", Code::Outside(at.join("fork"))),
                found("a.org/gone", "v1.0.0", Code::Outside(at.join("gone"))),
                found("a.org/own", "v1.0.0", Code::Own(at.join("shop/own"))),
                found("a.org/three", "v1.0.0", cached("a.org/three", "v1.0.0")),
                found("a.org/two", "v1.0.0", cached("b.org/two", "v2.0.0")),
                found("a.org/usual", "v1.0.0", cached("a.org/usual", "v1.0.0")),
            ]
        );
    }

    #[test]
    fn a_workspace_builds_its_modules_together() {
        let root = Folder::new("scratchcrew-go");
        root.file("tree/go.work", "go 1.23\nuse (\n ./app\n ./lib\n ../beside\n)\nreplace a.org/x => b.org/x v3.0.0\n");
        root.file("tree/app/go.mod", "module a.org/app\nrequire (\n a.org/lib v1.0.0\n a.org/x v1.0.0\n a.org/y v1.9.0\n)\nreplace a.org/x v1.0.0 => c.org/x v1.0.0\n");
        root.file("tree/lib/go.mod", "module a.org/lib\nrequire a.org/y v1.10.0-rc.1 // indirect\nreplace a.org/y => c.org/y v1.0.0\n");
        root.file("beside/go.mod", "module a.org/beside\n");
        root.file("tree/other/go.mod", "module a.org/other\nrequire a.org/lib v1.0.0\n");
        let at = root.0.canonicalize().unwrap();
        assert_eq!(
            code(&at.join("tree")),
            [
                found("a.org/app", "v0.0.0", Code::Own(at.join("tree/app"))),
                found("a.org/beside", "v0.0.0", Code::Outside(at.join("beside"))),
                found("a.org/lib", "v1.0.0", Code::Own(at.join("tree/lib"))),
                found("a.org/x", "v1.0.0", cached("b.org/x", "v3.0.0")),
                found("a.org/y", "v1.10.0-rc.1", cached("c.org/y", "v1.0.0")),
                found("a.org/lib", "v1.0.0", cached("a.org/lib", "v1.0.0")),
            ],
            "the last one is a module outside of the workspace, which builds alone"
        );
    }

    #[test]
    fn a_vendor_folder_has_the_code_of_its_build() {
        let root = Folder::new("scratchcrew-go");
        let list = "# a.org/m v1.0.0\n## explicit\na.org/m\n# a.org/m/sub v1.0.0\na.org/m/sub\n# a.org/m => ../fork\n";
        let manifest = |language: &str| format!("module a.org/shop\ngo {language}\nrequire (\n a.org/m v1.0.0\n a.org/m/sub v1.0.0\n a.org/tool v1.0.0\n)\n");
        root.file("vendor/modules.txt", list);
        root.file("vendor/a.org/m/sub/sub.go", "");
        let at = root.0.canonicalize().unwrap();
        let copies = || modules(&at).unwrap().into_iter().map(|module| module.vendored).collect::<Vec<_>>();
        root.file("go.mod", &manifest("1.23"));
        let (m, sub) = (at.join("vendor/a.org/m"), at.join("vendor/a.org/m/sub"));
        assert_eq!(copies(), [Some(Vendored { folder: m, others: vec![sub.clone()] }), Some(Vendored { folder: sub, others: Vec::new() }), None]);
        root.file("go.mod", &manifest("1.13"));
        assert_eq!(copies(), [None, None, None], "an old Go needs an option to use it");
        root.file("go.mod", &manifest("1.23"));
        root.file("vendor/modules.txt", &format!("## workspace\n{list}"));
        assert_eq!(copies(), [None, None, None], "the folder of a workspace is not that of a module");
        assert_eq!(downloads(&at).unwrap(), std::slice::from_ref(&at));
        root.file("go.work", "go 1.23\nuse .\n");
        assert_eq!((copies().iter().flatten().count(), downloads(&at).unwrap()), (2, Vec::new()), "Go needs no download");
    }

    #[test]
    fn versions_have_the_order_of_go() {
        let sorted = [
            "v0.0.0-20190101000000-aaaaaaaaaaaa",
            "v0.9.0",
            "v1.0.0-alpha",
            "v1.0.0-alpha.1",
            "v1.0.0-alpha.beta",
            "v1.0.0-rc.2",
            "v1.0.0-rc.10",
            "v1.0.0",
            "v1.2.0",
            "v1.10.0",
            "v2.0.0+incompatible",
        ];
        for pair in sorted.windows(2) {
            assert_eq!(order(pair[0], pair[1]), Ordering::Less, "{pair:?}");
        }
    }
}
