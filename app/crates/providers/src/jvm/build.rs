//! The libraries that Gradle or Maven resolves, and the answer of the last build. The provider keeps
//! it in the state folder of the repository, as a build can take minutes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Deserializer, Serialize};

use super::{Tool, build_files, catalog, maven, safe, toolchain};
use crate::{Place, files, registry, set, tool, xml};

/// The script that makes Gradle print its libraries, their archives and its JDK.
const SCRIPT: &str = include_str!("sources.gradle");
/// Raise it when a build gives more or other facts, so that an older answer is made anew.
const FORMAT: &str = "1";
/// How long a failed build counts for the same build files. Each start of a worker asks for the
/// build, and a build that fails by its build files fails each time in the same way. After this
/// time a failure with a cause outside of them, such as the network, gets a new try.
const FAILURE_HOLDS_SECS: u64 = 15 * 60;

/// The last build that failed: for which build files, when, and how.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Failure {
    stamp: String,
    /// Seconds since 1970.
    at: u64,
    text: String,
    /// It ran offline, as the way to the web was closed.
    #[serde(default)]
    offline: bool,
}

impl Failure {
    /// True if this failure still stands for the build files with `stamp` at the time `now`, while the
    /// way to the web is `closed` or not. An offline build fails the same way while the way stays
    /// closed, and once it is open, the build with downloads must get its try.
    fn holds(&self, stamp: &str, now: u64, closed: bool) -> bool {
        let lasts = if self.offline { closed } else { now >= self.at && now - self.at < FAILURE_HOLDS_SECS };
        self.stamp == stamp && lasts
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// The name of a library in a Maven repository.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct Coordinate {
    pub group: String,
    pub artifact: String,
    pub version: String,
}

impl std::fmt::Display for Coordinate {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}:{}:{}", self.group, self.artifact, self.version)
    }
}

impl Coordinate {
    /// None if a part cannot be a part of a path.
    pub(crate) fn new(group: &str, artifact: &str, version: &str) -> Option<Coordinate> {
        [group, artifact, version].iter().all(|f| safe(f)).then(|| Coordinate { group: group.into(), artifact: artifact.into(), version: version.into() })
    }

    /// From an element of a pom file with `groupId`, `artifactId` and `version`.
    pub(crate) fn of(node: roxmltree::Node) -> Option<Coordinate> {
        Coordinate::new(&xml::text(node, "groupId"), &xml::text(node, "artifactId"), &xml::text(node, "version"))
    }

    pub(crate) fn key(&self) -> (String, String) {
        (self.group.clone(), self.artifact.clone())
    }
}

/// One library of a build, with the archives that the build tool has.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Artifact {
    #[serde(flatten)]
    pub at: Coordinate,
    #[serde(default)]
    pub direct: bool,
    #[serde(default, deserialize_with = "not_empty")]
    pub sources: Option<PathBuf>,
    #[serde(default, deserialize_with = "not_empty")]
    pub binary: Option<PathBuf>,
}

fn not_empty<'a, D: Deserializer<'a>>(from: D) -> Result<Option<PathBuf>, D::Error> {
    Ok(Option::<PathBuf>::deserialize(from)?.filter(|p| !p.as_os_str().is_empty()))
}

/// The Gradle that ran a build.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Distribution {
    pub version: String,
    pub home: PathBuf,
}

/// What a build told.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Build {
    stamp: String,
    pub jdk: Option<PathBuf>,
    pub gradle: Option<Distribution>,
    pub libraries: Vec<Artifact>,
    /// The libraries that the platforms of the build manage.
    #[serde(deserialize_with = "managed")]
    pub managed: BTreeSet<Coordinate>,
}

/// An older scratchcrew wrote a library as `group:artifact:version`.
fn managed<'a, D: Deserializer<'a>>(from: D) -> Result<BTreeSet<Coordinate>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Either {
        Line(String),
        Fields(Coordinate),
    }
    let of = |entry: Either| match entry {
        Either::Line(line) => match line.split(':').collect::<Vec<_>>()[..] {
            [group, artifact, version] => Coordinate::new(group, artifact, version),
            _ => None,
        },
        Either::Fields(at) => Some(at),
    };
    Ok(Vec::<Either>::deserialize(from)?.into_iter().filter_map(of).collect())
}

/// A mark of the build files of a folder.
fn stamp(root: &Path) -> Result<String> {
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    digest.update(FORMAT.as_bytes());
    digest.update(SCRIPT.as_bytes());
    for path in build_files(root)? {
        digest.update(&std::fs::read(&path).with_context(|| format!("cannot read {}", path.display()))?);
    }
    Ok(registry::hex(digest.finish().as_ref()))
}

impl Build {
    fn file(at: &Place) -> PathBuf {
        at.state.join("resolved.json")
    }

    /// The last build of this repository.
    pub(crate) fn saved(at: &Place) -> Result<Option<Build>> {
        let file = Build::file(at);
        if !file.is_file() {
            return Ok(None);
        }
        serde_json::from_str(&files::text(&file)?).with_context(|| format!("cannot read {}. Delete it and build the index again", file.display())).map(Some)
    }

    /// True if the build files of `root` are those of this build.
    pub(crate) fn fits(&self, root: &Path) -> Result<bool> {
        Ok(self.stamp == stamp(root)?)
    }

    /// True if a new build would tell the same: same build files, and the archives are still there.
    pub(crate) fn is_current(&self, root: &Path) -> Result<bool> {
        Ok(self.fits(root)? && self.libraries.iter().flat_map(|l| l.sources.iter().chain(&l.binary)).all(|p| p.is_file()))
    }

    fn failure_file(at: &Place) -> PathBuf {
        at.state.join("build-failed.json")
    }

    /// How the last build of the build files of `folder` failed, if that failure still counts while
    /// the way to the web is `closed` or not. A file that cannot be read is no failure, so the build runs.
    pub(crate) fn failed(folder: &Path, at: &Place, closed: bool) -> Option<String> {
        let failure: Failure = serde_json::from_str(&std::fs::read_to_string(Build::failure_file(at)).ok()?).ok()?;
        failure.holds(&stamp(folder).ok()?, now(), closed).then_some(failure.text)
    }

    /// Keeps the failure `text` of a build of the build files of `folder`, which ran `offline` or
    /// not. Without it, the next call only runs the build again.
    pub(crate) fn keep_failure(folder: &Path, at: &Place, text: &str, offline: bool) {
        let kept = stamp(folder)
            .and_then(|stamp| Ok(serde_json::to_string(&Failure { stamp, at: now(), text: text.into(), offline })?))
            .and_then(|json| Ok(std::fs::write(Build::failure_file(at), json)?));
        if let Err(error) = kept {
            eprintln!("the failure of the build is not kept: {error:#}");
        }
    }

    /// Run the build tool in `folder` and keep the answer. `offline`: the build tool downloads
    /// nothing and takes only what its caches hold.
    pub(crate) fn run(tool: Tool, folder: &Path, at: &Place, offline: bool) -> Result<Build> {
        let stamp = stamp(folder)?;
        let made = match tool {
            Tool::Gradle => gradle(folder, &at.state, offline)?,
            Tool::Maven => maven(folder, &at.state, offline)?,
        };
        let build = Build { stamp, ..made };
        let file = Build::file(at);
        std::fs::write(&file, serde_json::to_string(&build).context("a path of a library is not UTF-8")?).with_context(|| format!("cannot write {}", file.display()))?;
        scratchcrew_base::shared_files::remove_mark(Build::failure_file(at))?;
        Ok(build)
    }
}

/// The wrapper of the project that a build in `folder` runs in place of the build tool, if any.
fn wrapper(tool: Tool, folder: &Path) -> Option<PathBuf> {
    let name = match tool {
        Tool::Gradle => "gradlew",
        Tool::Maven if set("SCRATCHCREW_MVN").is_none() => "mvnw",
        Tool::Maven => return None,
    };
    Some(folder.join(name)).filter(|w| w.is_file())
}

/// What a build in `folder` downloads before its build tool runs, such as `maven 3.9.6` for a wrapper
/// that has not unpacked its build tool yet. No offline mode of the build tool covers that.
pub(super) fn first_download(tool: Tool, folder: &Path) -> Result<Option<String>> {
    match wrapper(tool, folder) {
        Some(_) => toolchain::wrapper_download(tool, folder),
        None => Ok(None),
    }
}

/// Run the wrapper of the project, else `program`, and give what it prints.
fn tell(tool: Tool, folder: &Path, program: PathBuf, arguments: &[String]) -> Result<String> {
    let program = wrapper(tool, folder).unwrap_or(program);
    let done = tool::run(Command::new(&program).args(arguments).current_dir(folder))?;
    if !done.status.success() {
        let lines = tool::lines(&done);
        bail!("{} failed:\n{}", program.display(), lines.get(..lines.len().min(12)).unwrap_or_default().join("\n"));
    }
    Ok(String::from_utf8_lossy(&done.stdout).into_owned())
}

fn gradle(folder: &Path, state: &Path, offline: bool) -> Result<Build> {
    // Written anew for each build, as the sandbox shows the state folder and not this program.
    let script = state.join("sources.gradle");
    std::fs::write(&script, SCRIPT).with_context(|| format!("cannot write {}", script.display()))?;
    let program = set("SCRATCHCREW_GRADLE").map(PathBuf::from).unwrap_or_else(|| toolchain::program_of("gradle", Tool::Gradle));
    let mut arguments = ["--init-script", &script.display().to_string(), "scratchcrewSources", "--quiet", "--no-configuration-cache"].map(String::from).to_vec();
    if offline {
        arguments.push("--offline".into());
    }
    let text = tell(Tool::Gradle, folder, program, &arguments)?;
    let (build, platforms) = told_by_gradle(&text);
    Ok(Build { managed: catalog::managed(&platforms), ..build })
}

/// The answer of the script, and the pom files of the platforms.
fn told_by_gradle(text: &str) -> (Build, BTreeSet<PathBuf>) {
    let (mut build, mut platforms, mut libraries) = (Build::default(), BTreeSet::new(), BTreeMap::<Coordinate, Artifact>::new());
    for line in text.lines() {
        match line.split('\t').collect::<Vec<_>>()[..] {
            ["SCRATCHCREW-GRADLE", version, home] if safe(version) => build.gradle = Some(Distribution { version: version.into(), home: home.into() }),
            ["SCRATCHCREW-POM", file] => drop(platforms.insert(PathBuf::from(file))),
            ["SCRATCHCREW-JDK", home, ..] => build.jdk = Some(home.into()),
            // A plugin marker has no code. The library that it points to has its own line.
            ["SCRATCHCREW-LIB", group, artifact, version, direct, sources, binary] if !artifact.ends_with(".gradle.plugin") => {
                let Some(at) = Coordinate::new(group, artifact, version) else { continue };
                let library = libraries.entry(at.clone()).or_insert_with(|| Artifact { at, ..Default::default() });
                let file = |text: &str| (!text.is_empty()).then(|| PathBuf::from(text));
                library.direct |= direct == "direct";
                library.sources = library.sources.take().or_else(|| file(sources));
                library.binary = library.binary.take().or_else(|| file(binary));
            }
            _ => {}
        }
    }
    build.libraries = libraries.into_values().collect();
    (build, platforms)
}

fn maven(folder: &Path, state: &Path, offline: bool) -> Result<Build> {
    let program = set("SCRATCHCREW_MVN").map(PathBuf::from).unwrap_or_else(|| toolchain::program_of("mvn", Tool::Maven));
    let (every, direct) = (state.join("all.txt"), state.join("direct.txt"));
    for path in [&every, &direct] {
        if path.exists() {
            std::fs::remove_file(path).with_context(|| format!("cannot remove {}", path.display()))?;
        }
    }
    let goal = |file: &Path, first: &[&str], last: &[&str]| -> Vec<String> {
        let file = format!("-DoutputFile={}", file.display());
        let common = ["-B", "-q", "dependency:list", "-DappendOutput=true", &file];
        let offline: &[&str] = if offline { &["-o"] } else { &[] };
        offline.iter().chain(first).chain(&common).chain(last).map(|s| s.to_string()).collect()
    };
    tell(Tool::Maven, folder, program.clone(), &goal(&every, &["dependency:sources"], &[]))?;
    tell(Tool::Maven, folder, program, &goal(&direct, &[], &["-DexcludeTransitive=true"]))?;
    let (store, named) = (maven::store()?, listed(&direct)?);
    let of = |at: Coordinate| {
        let file = |end: &str| Some(maven::path(&store, &at, end)).filter(|p| p.is_file());
        Artifact { direct: named.contains(&at), sources: file("-sources.jar"), binary: file(".jar"), at }
    };
    Ok(Build { libraries: listed(&every)?.into_iter().map(of).collect(), managed: catalog::managed(&catalog::imported(folder, &store)?), ..Default::default() })
}

/// The libraries that Maven lists in a file. A build without libraries writes no file.
fn listed(path: &Path) -> Result<BTreeSet<Coordinate>> {
    let text = if path.is_file() { files::text(path)? } else { String::new() };
    Ok(text.lines().filter_map(listed_line).collect())
}

/// One line of Maven: `group:artifact:type[:classifier]:version[:scope]`, and maybe a note on the
/// module. `dependency:list` gives the scope, and `dependency:sources` gives none.
fn listed_line(line: &str) -> Option<Coordinate> {
    const SCOPES: [&str; 6] = ["compile", "provided", "runtime", "test", "system", "import"];
    let mut fields: Vec<&str> = line.split_whitespace().next()?.split(':').collect();
    fields.pop_if(|last| SCOPES.contains(last));
    match fields[..] {
        [group, artifact, _, version] | [group, artifact, _, _, version] => Coordinate::new(group, artifact, version),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_of_gradle_become_a_build() {
        let text = "noise\nSCRATCHCREW-GRADLE\t8.10\t/g\nSCRATCHCREW-JDK\t/jdk\nSCRATCHCREW-POM\t/p.pom\n\
            SCRATCHCREW-LIB\tio.demo\tcore\t1.0\ttransitive\t\t/core.jar\nSCRATCHCREW-LIB\tio.demo\tcore\t1.0\tdirect\t/core-sources.jar\t\n\
            SCRATCHCREW-LIB\tx\tx.gradle.plugin\t1\tdirect\t\t\nSCRATCHCREW-LIB\t..\tbad\t1\tdirect\t\t\n";
        let (build, platforms) = told_by_gradle(text);
        assert_eq!(build.gradle.unwrap().version, "8.10");
        assert_eq!((build.jdk, platforms.len(), build.libraries.len()), (Some("/jdk".into()), 1, 1));
        let core = &build.libraries[0];
        assert_eq!((core.direct, core.sources.clone(), core.binary.clone()), (true, Some("/core-sources.jar".into()), Some("/core.jar".into())));
    }

    #[test]
    fn the_answer_of_an_older_scratchcrew_is_still_read() {
        let old = r#"{"jdk":null,"gradle":null,"stamp":"s","managed":["a:b:1","broken"],"libraries":[{"group":"g","artifact":"a","version":"1","direct":true,"sources":"","binary":"/a.jar"}]}"#;
        let build: Build = serde_json::from_str(old).unwrap();
        assert_eq!((build.libraries[0].sources.clone(), build.libraries[0].binary.clone()), (None, Some("/a.jar".into())));
        assert_eq!(build.managed.iter().map(Coordinate::to_string).collect::<Vec<_>>(), ["a:b:1"]);
        let again: Build = serde_json::from_str(&serde_json::to_string(&build).unwrap()).unwrap();
        assert_eq!(again.managed, build.managed);
    }

    #[test]
    fn the_version_of_maven_stands_before_the_scope_or_at_the_end() {
        for line in ["   g:a:jar:1.0:compile", "g:a:jar:sources:1.0 -- module a [auto]", "g:a:jar:linux-x86_64:1.0:runtime", "g:a:pom:1.0"] {
            assert_eq!(listed_line(line).map(|at| at.to_string()).as_deref(), Some("g:a:1.0"), "{line}");
        }
        assert!(["", "The following files have been resolved:", "   none", "g:a"].iter().all(|line| listed_line(line).is_none()));
    }

    #[test]
    fn a_failed_build_counts_for_its_build_files_for_a_while_and_then_gets_a_new_try() {
        let failure = super::Failure { stamp: "a1".into(), at: 1_000, text: "the build script fails at line 3".into(), offline: false };
        for closed in [false, true] {
            assert!(failure.holds("a1", 1_000, closed) && failure.holds("a1", 1_000 + super::FAILURE_HOLDS_SECS - 1, closed));
            assert!(!failure.holds("a1", 1_000 + super::FAILURE_HOLDS_SECS, closed), "after the time, a cause outside the build files can be gone");
            assert!(!failure.holds("b2", 1_001, closed), "changed build files get a build at once");
            assert!(!failure.holds("a1", 999, closed), "a failure from the future is a wrong clock");
        }
        // The file of a failure: kept, read back for the same build files, and gone after a build.
        let root = scratchcrew_testing::Folder::new("jvm-failed");
        let (tree, state) = (root.0.join("tree"), root.0.join("state"));
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(tree.join("build.gradle.kts"), "plugins {}\n").unwrap();
        let at = crate::Place { tree: tree.clone(), state: state.clone(), cache: root.0.join("cache"), build_in: Some(tree.clone()) };
        assert_eq!(super::Build::failed(&tree, &at, false), None);
        super::Build::keep_failure(&tree, &at, "the build script fails at line 3", false);
        assert_eq!(super::Build::failed(&tree, &at, false).as_deref(), Some("the build script fails at line 3"));
        std::fs::write(tree.join("build.gradle.kts"), "plugins { java }\n").unwrap();
        assert_eq!(super::Build::failed(&tree, &at, false), None, "the build files changed");
        std::fs::write(super::Build::failure_file(&at), "no json").unwrap();
        assert_eq!(super::Build::failed(&tree, &at, false), None, "a file that cannot be read is no failure");
        // A file of an older version has no mark of an offline build.
        let old = r#"{"stamp":"a1","at":1000,"text":"the build failed"}"#;
        assert!(!serde_json::from_str::<super::Failure>(old).unwrap().offline);
    }

    #[test]
    fn an_offline_build_that_failed_counts_while_the_web_stays_closed_and_never_after() {
        let failure = super::Failure { stamp: "a1".into(), at: 1_000, text: "cannot access central in offline mode".into(), offline: true };
        for (stamp, now, closed, holds, why) in [
            ("a1", 1_001, true, true, "the way is still closed"),
            ("a1", 1_000 + 10 * super::FAILURE_HOLDS_SECS, true, true, "a long closed time"),
            ("a1", 1_001, false, false, "the way opened again: the build downloads now"),
            ("b2", 1_001, true, false, "changed build files can need no download"),
            ("a1", 999, true, true, "the clock does not count, only the way"),
        ] {
            assert_eq!(failure.holds(stamp, now, closed), holds, "{why}");
        }
    }
}
