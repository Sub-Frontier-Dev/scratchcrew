//! Java and Kotlin: the JDK that the project asks for, the API of Gradle or Maven itself, and the
//! libraries of the build. JDKs and build tools come from SDKMAN first. Only with a build folder it
//! runs the build tool, which downloads the sources archives, and installs a missing JDK or build
//! tool with SDKMAN. While the way to the web is closed, the build runs offline and SDKMAN installs
//! nothing. A library without sources gets signature files from its compiled archive.

mod archives;
mod build;
mod catalog;
mod content;
mod declarations;
mod filled;
mod java;
mod maven;
mod plugins;
mod signatures;
mod silent;
mod toolchain;

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};

use self::build::{Artifact, Build, Coordinate};
use self::maven::Repositories;
use super::exact::{Exact, of_signatures, released};
use super::last_build::Named;
use super::{Owners, Place, Provider, add_unlisted, at_version, files, is_word, registry, strings, version_managers, xml};
use scratchcrew_index::index::provider::{Library, Origin};

pub(crate) struct Jvm;

/// The kinds of a file that Gradle writes after an `@`, as in `group:artifact:1.0@aar`. Each other word there
/// is a version, because a version of Maven can have no digit.
const KINDS: [&str; 12] = ["aar", "jar", "klib", "pom", "module", "war", "ear", "zip", "tar.gz", "tar.bz2", "so", "exe"];
/// Editors build into `bin`, and copy the resources of the project there.
const SKIP: [&str; 6] = ["target", "node_modules", "build", "out", "bin", files::DEPS_OF_CMAKE];

fn safe(text: &str) -> bool {
    is_word(text, "._+-", "._+-")
}

/// The build files of a project, with the code and the other files that they use. They decide what a build gives.
fn build_files(root: &Path) -> Result<Vec<PathBuf>> {
    let mut found = with_known_names(root)?;
    for path in plugins::reads(root, &found)? {
        match path.is_dir() {
            true => found.extend(files::find(&path, &[], usize::MAX, &|_| true)?),
            false => found.extend(path.is_file().then_some(path)),
        }
    }
    Ok(found)
}

fn with_known_names(root: &Path) -> Result<Vec<PathBuf>> {
    let wanted = |n: &str| [".gradle", ".gradle.kts", ".versions.toml", ".lockfile"].iter().any(|end| n.ends_with(end)) || n == "pom.xml" || n == "gradle.properties";
    files::of_project(root, &SKIP, files::DEPTH, &wanted)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    Gradle,
    Maven,
}

impl Tool {
    fn of(root: &Path) -> Option<Tool> {
        if ["settings.gradle", "settings.gradle.kts", "build.gradle", "build.gradle.kts"].iter().any(|n| root.join(n).is_file()) {
            return Some(Tool::Gradle);
        }
        root.join("pom.xml").is_file().then_some(Tool::Maven)
    }

    /// Its name, also that of its candidate in SDKMAN.
    fn name(self) -> &'static str {
        match self {
            Tool::Gradle => "gradle",
            Tool::Maven => "maven",
        }
    }

    fn program(self) -> &'static str {
        match self {
            Tool::Gradle => "gradle",
            Tool::Maven => "mvn",
        }
    }
}

/// Java and Kotlin both take this form of an import. The folders of a file are its package.
fn sources(library: Library) -> Library {
    Library { include: strings(&SOURCES), import: Some("import {folder}.{name};".into()), ..library }
}

fn entry(at: &Coordinate) -> Library {
    let names = vec![format!("{}:{}", at.group, at.artifact)];
    sources(Library { ecosystem: "maven".into(), name: format!("{}.{}", at.group, at.artifact), names, version: at.version.clone(), ..Default::default() })
}

/// A library whose signatures come from its compiled archive, as it publishes no sources.
fn signed(library: Library, archive: &Path) -> Library {
    Library { version: of_signatures(&library.version), fetch: Some(signatures::key(archive)), signatures: true, ..library }
}

/// The reason of a library whose own reason the entry [`DEPENDENCIES`] has.
const SEE: &str = "the build did not get it. The entry \"dependencies\" says why";
/// The start of the reason if there is no build.
const FAILED: &str = "the build failed: ";
/// The name of the entry with a reason that holds for more than one library.
const DEPENDENCIES: &str = "dependencies";
/// The start of the reason if the build tool itself did not get a library.
const NOT_GOT: &str = "the build did not get it: ";

/// One library of the last build, for the work tree `tree`.
fn built(tree: &Path, artifact: &Artifact, direct: bool, near: Option<&str>) -> Result<Library> {
    let library = Library { direct, public: artifact.public, near: near.map(String::from), ..entry(&artifact.at) };
    if artifact.elsewhere {
        let Exact { version, of_tree, public } = Exact::marked(&artifact.at.version, None, "", tree);
        let missing = Some("only the build of another work tree named its archive, which lies beside that work tree".into());
        return Ok(Library { version, of_tree, public, missing, download: Some("run: scratchcrew index --build".into()), ..library });
    }
    if let Some(why) = &artifact.unresolved {
        let missing = Some(format!("{NOT_GOT}{why}"));
        return Ok(Library { missing, download: Some("run: scratchcrew index --build".into()), ..library });
    }
    let file = |p: &Option<PathBuf>| p.as_ref().map(|p| tree.join(p)).filter(|p| p.is_file());
    if let Some(source) = file(&artifact.sources) {
        if only_describes(&source) {
            return Ok(Library { without_code: true, missing: Some("its sources only describe a module".into()), ..library });
        }
        return Ok(Library { source: Some(source.clone()), ..content::versioned(library, &artifact.at, &source)? });
    }
    let binary = file(&artifact.binary);
    let library = binary.iter().try_fold(library, |library, binary| content::versioned(library, &artifact.at, binary))?;
    if let Some(binary) = binary.filter(|_| signatures::possible()) {
        return Ok(signed(library, &binary));
    }
    let (missing, download) = match artifact.binary {
        None => ("it has no archive, such as a platform or a library under a new name", None),
        Some(_) => ("no sources archive", Some("run: scratchcrew index --build".to_string())),
    };
    Ok(Library { without_code: artifact.binary.is_none(), missing: Some(missing.into()), download, ..library })
}

/// The ends of the files of code that the index reads.
const SOURCES: [&str; 2] = [".java", ".kt"];

/// True for an archive whose only files of code describe a module or a package. Such a library brings others, and it
/// has no type that a project could use.
fn only_describes(sources: &Path) -> bool {
    let names = registry::zip_names(sources).unwrap_or_default();
    let mut code = names.iter().filter(|name| SOURCES.iter().any(|end| name.ends_with(end))).peekable();
    code.peek().is_some() && code.all(|name| ["module-info.java", "package-info.java"].iter().any(|end| name.rsplit('/').next() == Some(end)))
}

/// The usual names of the other modules of a library, such as the parts of a framework extension. The
/// modules of its parent file come first.
const SIBLINGS: [&str; 10] = ["deployment", "spi", "api", "common", "core", "runtime", "deployment-spi", "runtime-spi", "processor", "annotations"];
const MOST_SIBLINGS: usize = 6;

/// The name that the modules of a library share, without an end such as `-runtime`.
fn base(artifact: &str) -> &str {
    SIBLINGS.iter().find_map(|end| artifact.strip_suffix(end)?.strip_suffix('-')).unwrap_or(artifact)
}

/// The names that other modules of a library can have. `pom` is the root of its pom file.
fn modules_beside(places: &mut Repositories, at: &Coordinate, pom: Option<roxmltree::Node>) -> Result<Vec<String>> {
    let parent = pom.and_then(|r| xml::all(r, "parent").first().copied()).and_then(Coordinate::of).filter(|p| p.group == at.group);
    let mut ends = parent.map(|p| maven::modules(places, &p)).transpose()?.unwrap_or_default();
    ends.extend(SIBLINGS.iter().map(|s| s.to_string()).filter(|s| !ends.contains(s)).collect::<Vec<_>>());
    let base = base(&at.artifact);
    Ok(std::iter::once(base.to_string()).chain(ends.iter().map(|end| format!("{base}-{end}"))).collect())
}

/// A module of the same group and version from the registry: its sources, else the signatures of its
/// compiled archive.
fn sibling(places: &mut Repositories, at: &Coordinate, near: &str) -> Result<Option<Library>> {
    if places.file(at, ".pom").is_none() {
        return Ok(None);
    }
    let library = Library { near: Some(near.into()), ..entry(at) };
    if let Some(source) = places.file(at, "-sources.jar") {
        return Ok(Some(Library { source: Some(source.clone()), ..content::downloaded(library, at, &source, places.gave_publicly(&source))? }));
    }
    let jar = places.file(at, ".jar").filter(|_| signatures::possible());
    jar.map(|jar| Ok(signed(content::downloaded(library, at, &jar, places.gave_publicly(&jar))?, &jar))).transpose()
}

/// A library from the first repository that has it. `hits` are the libraries of the last build with its name.
fn published(tree: &Path, places: &mut Repositories, wanted: &Coordinate, hits: &[Artifact]) -> Result<Library> {
    // A Kotlin multiplatform library can keep its Java code in a second artifact.
    let second = (!wanted.artifact.ends_with("-jvm")).then(|| Coordinate { artifact: format!("{}-jvm", wanted.artifact), ..wanted.clone() });
    if let Some(source) = places.file(wanted, "-sources.jar").or_else(|| second.as_ref().and_then(|s| places.file(s, "-sources.jar"))) {
        return Ok(Library { source: Some(source.clone()), ..content::downloaded(entry(wanted), wanted, &source, places.gave_publicly(&source))? });
    }
    // No sources archive: signatures of the compiled archive, as for `list`.
    let of_build = hits.iter().filter(|h| h.at == *wanted).find_map(|h| h.binary.as_ref()).map(|b| tree.join(b)).filter(|b| b.is_file());
    let jar = match of_build {
        Some(jar) => Some(jar),
        None => match second.as_ref().map(|s| places.compiled(s)).transpose()?.flatten() {
            Some(jar) => Some(jar),
            None => places.compiled(wanted)?,
        },
    };
    let jar = jar.with_context(|| format!("{wanted} has no sources archive and no compiled archive.{}", places.tried()))?;
    let is_public = places.gave_publicly(&jar) || hits.iter().any(|h| h.at == *wanted && h.public);
    let library = signed(content::downloaded(entry(wanted), wanted, &jar, is_public)?, &jar);
    if !signatures::possible() {
        let (missing, download) = (Some("no sources archive, and no javap to write signatures".into()), Some("install a JDK".into()));
        return Ok(Library { missing, download, fetch: None, signatures: false, ..library });
    }
    Ok(library)
}

/// The libraries of the last build, of its platforms and of its version catalogs that a name means:
/// `artifact`, `group.artifact` or `group:artifact`.
fn known(at: &Place, build: Option<&Build>, name: &str) -> Result<Vec<Artifact>> {
    let mut found: Vec<Artifact> = build.map(|b| b.libraries.clone()).unwrap_or_default();
    let of_catalog = if Tool::of(&at.tree).is_some() { catalog::libraries(&at.tree)? } else { BTreeSet::new() };
    let managed = build.map(|b| b.managed.clone()).unwrap_or_default();
    found.extend(managed.into_iter().chain(of_catalog).map(|at| Artifact { at, ..Default::default() }));
    found.retain(|a| a.at.is_meant_by(name));
    Ok(found)
}

/// The build of the repository for a call that may run the build tool in `folder`: the saved one
/// if it is current, else a new one. A build that fails must not hide the JDK and the build tool,
/// so the saved build stays, and the second value says why there is no new one. A build that
/// failed a moment ago for the same build files and the same toolchain is not run again. While the way to the web is
/// `closed`, the build runs offline, and a build that must download first does not run.
fn build_for(saved: Option<Build>, folder: &Path, at: &Place, closed: bool) -> Result<(Option<Build>, Option<String>)> {
    let Some(tool) = Tool::of(folder) else { return Ok((saved, None)) };
    if !at.at_once && matches!(&saved, Some(build) if build.is_current(folder, closed)?) {
        return Ok((saved, None));
    }
    let why = match (Build::failed(tool, folder, at, closed), closed.then(|| build::first_download(tool, folder)).transpose()?.flatten()) {
        (Some(kept), _) => format!("{FAILED}{kept}"),
        (None, Some(download)) => format!("the build did not run: it downloads {download} first, and the way to the web is closed"),
        (None, None) => match Build::run(tool, folder, at, closed) {
            Ok(made) => return Ok((Some(made), None)),
            Err(problem) => {
                format!("{FAILED}{}", Build::keep_failure(tool, folder, at, &problem, closed))
            }
        },
    };
    eprintln!("{why}");
    Ok((saved, Some(why)))
}

/// The entry with a reason that holds for the libraries of the project and not for one of them.
fn reason(why: String) -> Library {
    Library { ecosystem: "maven".into(), name: DEPENDENCIES.into(), version: "unresolved".into(), direct: true, missing: Some(why), ..Default::default() }
}

/// What the list says if this work tree has no build of its own: why, and each library that a failed build wanted and
/// that the build `other` of other build files does not have.
fn without_build(tool: Tool, at: &Place, other: Option<&Build>, failure: Option<String>) -> Result<Vec<Library>> {
    let last = Build::last_failure(tool, &at.tree, at);
    let Some(why) = failure.or_else(|| last.as_ref().map(|(why, _)| format!("{FAILED}{why}"))) else {
        let download = Some("run in the repository: scratchcrew index --build".to_string());
        return Ok(other.is_none().then(|| Library { download, ..reason("the build did not run".into()) }).into_iter().collect());
    };
    let wanted = match last {
        Some((_, wanted)) => wanted,
        None => catalog::wanted(&at.tree)?.into_iter().collect(),
    };
    let known: BTreeSet<(String, String)> = other.iter().flat_map(|build| &build.libraries).map(|library| library.at.key()).collect();
    let missing = wanted.iter().filter(|at| !known.contains(&at.key())).map(|at| Library { direct: true, missing: Some(SEE.into()), ..entry(at) });
    // Another work tree with the same build files can have a build that works, so it does not take over this list.
    Ok(std::iter::once(Library { of_tree: true, ..reason(why) }).chain(missing).collect())
}

/// True if the folder has a build tool or code of its own.
fn is_project(tree: &Path) -> Result<bool> {
    Ok(Tool::of(tree).is_some() || !files::of_project(tree, &SKIP, files::DEPTH, &|n| n.ends_with(".java") || n.ends_with(".kt"))?.is_empty())
}

impl Provider for Jvm {
    fn name(&self) -> &'static str {
        "jvm"
    }

    fn registry(&self) -> Option<&'static str> {
        Some("maven")
    }

    fn build_files(&self) -> &'static [&'static str] {
        &[
            "*.gradle",
            "*.gradle.kts",
            "*.versions.toml",
            "gradle.properties",
            "*.lockfile",
            "verification-metadata.xml",
            // The code of a build can name libraries too.
            "buildSrc/**/*.kt",
            "buildSrc/**/*.java",
            "buildSrc/**/*.groovy",
            "build-logic/**/*.kt",
            "build-logic/**/*.java",
            "build-logic/**/*.groovy",
            "pom.xml",
            ".mvn/extensions.xml",
            ".sdkmanrc",
            ".java-version",
        ]
    }

    fn reads(&self, tree: &Path) -> Result<Vec<PathBuf>> {
        let mut found = plugins::reads(tree, &with_known_names(tree)?)?;
        if is_project(tree)? {
            found.extend(version_managers::reads(tree, [tree]));
        }
        Ok(found)
    }

    fn build_files_not_in(&self) -> &'static [&'static str] {
        &SKIP
    }

    fn caches(&self) -> Result<Vec<PathBuf>> {
        let own = vec![maven::store()?, maven::gradle_store()?, scratchcrew_base::paths::home()?.join(".gradle/jdks")];
        Ok([own, version_managers::installs(toolchain::NAMES)?].concat())
    }

    fn list(&self, at: &Place) -> Result<Vec<Library>> {
        let tool = Tool::of(&at.tree);
        if !is_project(&at.tree)? {
            return Ok(Vec::new());
        }
        let closed = scratchcrew_web::reach::refusal_for_unnamed_site().is_some();
        // SDKMAN downloads each install, and it has no offline mode.
        let install = at.build_in.is_some() && !closed;
        if let (Some(folder), Some(tool), true) = (&at.build_in, tool, install) {
            toolchain::prepare(tool, folder)?;
        }
        let (build, failure) = match &at.build_in {
            Some(folder) => build_for(Build::saved(at)?, folder, at, closed)?,
            None => (Build::saved(at)?, None),
        };
        let mut found = vec![toolchain::standard_library(&at.tree, build.as_ref(), install)?];
        if let Some(tool) = tool {
            found.push(toolchain::distribution(tool, &at.tree, build.as_ref(), install)?);
        }
        let mut platforms = catalog::libraries(&at.tree)?;
        platforms.extend(build.iter().flat_map(|b| b.managed.iter().cloned()));
        if !platforms.is_empty() {
            let mut manages: Vec<String> = platforms.iter().map(Coordinate::to_string).collect();
            manages.sort();
            found.push(Library { ecosystem: "maven".into(), name: "platforms".into(), version: "managed".into(), manages, ..Default::default() });
        }
        if let Some(tool) = tool {
            found.extend(without_build(tool, at, build.as_ref(), failure)?);
        }
        let Some(build) = build else { return Ok(found) };
        let is_current = build.fits(&at.tree)?;
        // A multiplatform library keeps its Java code in a second artifact with "-jvm".
        let named: BTreeSet<Coordinate> = build.libraries.iter().filter(|l| l.direct).map(|l| Coordinate { artifact: format!("{}-jvm", l.at.artifact), ..l.at.clone() }).collect();
        let shared = build::main_reason(&build.libraries).filter(|(_, count)| *count > 1);
        found.extend(shared.map(|(why, count)| reason(format!("the build did not get {count} libraries: {why}"))));
        for library in &build.libraries {
            let is_shared = library.unresolved.as_deref().is_some_and(|why| shared.is_some_and(|(shared, _)| shared == why));
            let library = built(&at.tree, library, library.direct || named.contains(&library.at), None)?;
            found.push(if is_shared { Library { missing: Some(SEE.into()), ..library } } else { library });
        }
        let name_of = |at: &Coordinate| format!("{}:{}", at.group, at.artifact);
        let of_tool = build.modules.iter().chain(build.managed.difference(&build.public_managed));
        add_unlisted(self, &mut found, false, of_tool.map(name_of));
        if is_current && build.only_public {
            add_unlisted(self, &mut found, true, catalog::named(&at.tree)?);
        }
        Ok(found)
    }

    /// A script can take a version from a variable or a platform, so no version is named here.
    fn other_build(&self, at: &Place) -> Result<Option<Named>> {
        Ok(match Build::saved(at)? {
            Some(build) if !build.fits(&at.tree)? => Some(Named::new()),
            _ => None,
        })
    }

    /// From the last build: the libraries that the pom file of each owner names, and the other modules of each
    /// direct library in its group. This downloads pom files and archives, and runs no build tool.
    fn related(&self, at: &Place, owners: &Owners) -> Result<Vec<Library>> {
        let Some(build) = Build::saved(at)? else { return Ok(Vec::new()) };
        let (tree, mut places) = (at.tree.as_path(), Repositories::remembering(at)?);
        let find = |group: &str, artifact: &str| build.libraries.iter().find(|l| l.at.group == group && l.at.artifact == artifact);
        let mut told: BTreeSet<(String, String)> = build.libraries.iter().filter(|l| l.direct).map(|l| l.at.key()).collect();
        let mut found = Vec::new();
        for library in &build.libraries {
            let (group, near) = (&library.at.group, format!("{}.{}", library.at.group, library.at.artifact));
            if !owners.hold(&near, &library.at.version, library.direct) {
                continue;
            }
            places.about(library.public);
            let text = maven::pom(&mut places, &library.at)?.map(|p| files::text(&p)).transpose()?.unwrap_or_default();
            let pom = xml::parse(&text);
            let root = pom.as_ref().map(|d| d.root_element());
            let names = if owners.are_direct() && library.binary.is_some() { modules_beside(&mut places, &library.at, root)? } else { Vec::new() };
            let mut count = 0;
            for name in names {
                let at = Coordinate { artifact: name, ..library.at.clone() };
                if count >= MOST_SIBLINGS {
                    break;
                }
                if told.contains(&at.key()) || !safe(&at.artifact) {
                    continue;
                }
                let next = match find(group, &at.artifact) {
                    Some(known) => Some(built(tree, known, false, Some(&near))?),
                    None => sibling(&mut places, &at, &near)?,
                };
                if let Some(next) = next {
                    told.insert(at.key());
                    found.push(next);
                    count += 1;
                }
            }
            for dependency in root.into_iter().flat_map(|r| xml::all(r, "dependencies/dependency")) {
                let scope = xml::text(dependency, "scope");
                if !["", "compile", "runtime"].contains(&scope.as_str()) || xml::text(dependency, "optional") == "true" {
                    continue;
                }
                let used = (xml::text(dependency, "groupId").replace("${project.groupId}", group), xml::text(dependency, "artifactId"));
                if let Some(library) = find(&used.0, &used.1)
                    && told.insert(used)
                {
                    found.push(built(tree, library, false, Some(&near))?);
                }
            }
        }
        places.remember()?;
        Ok(found)
    }

    fn origin(&self, at: &Place, library: &Library) -> Result<Origin> {
        let version = released(&library.version);
        // Where the group ends is not part of the name of a library.
        let Some((group, artifact)) = library.names.iter().find_map(|n| n.split_once(':')) else { return Ok(Origin::default()) };
        let wanted = Coordinate { group: group.into(), artifact: artifact.into(), version: version.into() };
        let mut places = Repositories::of(at)?;
        let found = maven::origin(&mut places, &wanted)?;
        let archive = if library.signatures { places.file(&wanted, "-javadoc.jar") } else { None };
        Ok(Origin { archive, ..found })
    }

    fn is_public(&self, ecosystem: &str, name: &str, version: &str) -> Result<bool> {
        if ecosystem != "maven" || !safe(name) || !safe(version) {
            return Ok(false);
        }
        maven::is_public(name, version)
    }

    /// The name is `group:artifact[:version]`, which can have the kind of the file after an `@`.
    fn parts<'a>(&self, text: &'a str) -> (Cow<'a, str>, Option<&'a str>) {
        let (name, version) = at_version(text);
        let fields: Vec<&str> = name.split(':').collect();
        let version = version.filter(|v| !KINDS.contains(v));
        match fields[..] {
            [group, artifact, given, ..] => (format!("{group}:{artifact}").into(), version.or(Some(given))),
            _ => (name.into(), version),
        }
    }

    /// The sources archive of one library from a Maven repository. The name is `group:artifact`, or a short
    /// name that the last build or its platforms know, or the id of a Gradle plugin.
    fn resolve(&self, at: &Place, name: &str, version: Option<&str>) -> Result<Option<Library>> {
        let fields: Vec<&str> = name.split(':').collect();
        let version = version.map(released);
        if !fields.iter().take(2).all(|f| safe(f)) || version.is_some_and(|v| !safe(v)) {
            return Ok(None);
        }
        let build = Build::saved(at)?;
        let mut hits = known(at, build.as_ref(), name)?;
        // No repository is asked for a module of the project: its name is private. A platform of
        // the project can manage its modules, which makes them no libraries. A library of the
        // build can have the same name, and another version asks for a published library.
        let modules = || build.iter().flat_map(|b| &b.modules);
        hits.retain(|hit| !modules().any(|module| *module == hit.at));
        if hits.is_empty() && modules().any(|module| module.is_meant_by(name) && version.is_none_or(|v| v == module.version)) {
            bail!(
                "{name} is a module of this project. Its code is in the repository. For a published library with that name, give group:artifact:version with the published version."
            );
        }
        let mut places = Repositories::of(at)?;
        let mut version = version.map(String::from);
        let (group, artifact) = match (&fields[..], hits.first()) {
            ([group, artifact, ..], _) => (group.to_string(), artifact.to_string()),
            (_, Some(hit)) => hit.at.key(),
            _ => {
                let of_build = || known(at, build.as_ref(), &format!("{name}:{name}.gradle.plugin")).map(|k| k.first().map(|a| a.at.version.clone()));
                let target = if name.contains('.') { maven::plugin(&mut places, name, version.clone().map_or_else(of_build, |v| Ok(Some(v)))?)? } else { None };
                let Some(target) = target else {
                    let more = if name.contains('.') { format!(" The plugin portal has no plugin {name}.") } else { String::new() };
                    bail!("{name} is not a library of this build or of its platforms.{more} Give the full name group:artifact[:version].");
                };
                version = Some(target.version.clone());
                target.key()
            }
        };
        if version.is_none() {
            let same = hits.iter().find(|h| h.at.group == group && h.at.artifact == artifact);
            version = same.map(|h| h.at.version.clone()).or_else(|| places.newest(&group, &artifact));
        }
        let version = version.with_context(|| format!("no repository knows {group}:{artifact}.{}", places.tried()))?;
        let wanted = Coordinate { group, artifact, version };
        // No repository has an archive of this computer, or it has another one under this name.
        let own = hits.iter().filter(|h| h.at == wanted).map(|h| built(&at.tree, h, false, None)).collect::<Result<Vec<_>>>()?;
        match own.into_iter().find(|library| library.of_tree || library.source.is_some()) {
            Some(own) => Ok(Some(own)),
            None => published(&at.tree, &mut places, &wanted, &hits).map(Some).map_err(|failure| {
                let why = hits.iter().filter(|h| h.at == wanted).find_map(|h| h.unresolved.as_ref());
                if let Some(why) = why { anyhow!("{NOT_GOT}{why} {failure:#}") } else { failure }
            }),
        }
    }

    fn fetch(&self, key: &str, target: &Path) -> Result<()> {
        signatures::write(&signatures::archive(key)?, target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn sources_that_only_describe_a_module_are_no_code() {
        let at = Folder::new("scratchcrew-jvm");
        for (files, wanted) in [
            (&["META-INF/MANIFEST.MF", "module-info.java"][..], true),
            (&["META-INF/versions/9/module-info.java", "org/demo/package-info.java"], true),
            (&["module-info.java", "org/demo/Test.java"], false),
            (&["org/demo/Test.kt"], false),
            // The index says what it finds in these.
            (&["META-INF/LICENSE.md"], false),
        ] {
            let path = at.join("sources.jar");
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
            for file in files {
                zip.start_file(*file, zip::write::SimpleFileOptions::default()).unwrap();
            }
            zip.finish().unwrap();
            assert_eq!(only_describes(&path), wanted, "{files:?}");
        }
        assert!(!only_describes(&at.join("missing.jar")));
    }

    #[test]
    fn the_modules_of_a_library_share_a_base() {
        for (artifact, wanted) in [("demo-runtime", "demo"), ("demo-deployment-spi", "demo-deployment"), ("demo", "demo"), ("runtime", "runtime"), ("demo-x", "demo-x")] {
            assert_eq!(base(artifact), wanted);
        }
    }
}
