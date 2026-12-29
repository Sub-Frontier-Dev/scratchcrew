//! The Java that a build tool runs on. The build of the project can use another one, which a toolchain of Gradle
//! names. The Java of the user comes first, as the project builds with it outside of scratchcrew too.

use super::Tool;
use super::toolchain::{installed, java_homes, major, pinned_java, release, wrapper_version};
use crate::{files, set, tool};
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Java {
    /// The one that the build tool finds by itself.
    Own,
    At(PathBuf),
}

/// What a build asks of the Java that runs its build tool.
#[derive(Debug, Clone, Copy)]
struct Need {
    /// The build tool or the build does not run on an older one.
    lowest: Option<u64>,
    /// The one that the project names, if the build tool runs on it.
    best: Option<u64>,
}

impl Need {
    fn of(of: Tool, folder: &Path) -> Result<Need> {
        let version = wrapper_version(folder, of)?.or_else(|| installed(of.name(), "current").map(|home| files::name(&home)));
        Ok(Need::new(of, version.as_deref().and_then(major), pinned_java(folder)?))
    }

    /// `version`: the major version of the build tool. `named`: the Java that the project names.
    fn new(of: Tool, version: Option<u64>, named: Option<u64>) -> Need {
        let of_tool = match of {
            Tool::Gradle => version.is_some_and(|version| version >= 9),
            Tool::Maven => version.is_some_and(|version| version >= 4),
        };
        let of_tool = of_tool.then_some(17);
        match of {
            // Gradle compiles with a Java that it finds by itself.
            Tool::Gradle => Need { lowest: of_tool, best: named.max(of_tool) },
            Tool::Maven => Need { lowest: named.max(of_tool), best: named.max(of_tool) },
        }
    }

    fn is_met(self, version: u64) -> bool {
        self.lowest.is_none_or(|lowest| version >= lowest)
    }

    /// The Java versions for a build, the first one first. `own`: the one that the build tool finds by itself.
    /// `others`: those of this computer.
    fn choose(self, own: Option<u64>, others: &[(u64, PathBuf)]) -> Vec<Java> {
        let fits = || others.iter().filter(|(version, _)| self.is_met(*version));
        let near = |best: u64| fits().filter(|(version, _)| *version >= best).min_by_key(|(version, _)| *version);
        let other = self.best.and_then(near).or_else(|| fits().next());
        let own = own.filter(|version| self.is_met(*version));
        let other = other.filter(|(version, _)| own != Some(*version)).filter(|_| own.is_none() || self.best.is_some());
        own.map(|_| Java::Own).into_iter().chain(other.map(|(_, home)| Java::At(home.clone()))).collect()
    }
}

/// The Java versions for a build in `folder`, the first one first.
pub(super) fn for_build(of: Tool, folder: &Path) -> Result<Vec<Java>> {
    let found = Need::of(of, folder)?.choose(own(folder), &others()?);
    // Without a fitting Java, the build tool says best what it lacks.
    Ok(if found.is_empty() { vec![Java::Own] } else { found })
}

/// The version of the Java that a build in `folder` needs and this computer lacks.
pub(super) fn lacking(of: Tool, folder: &Path) -> Result<Option<u64>> {
    let need = Need::of(of, folder)?;
    Ok(need.best.filter(|_| others().is_ok_and(|others| need.choose(own(folder), &others).is_empty())))
}

/// The version of the Java that a build tool finds in `folder`. A version manager can choose another one for each folder.
fn own(folder: &Path) -> Option<u64> {
    let program = set("JAVA_HOME").map_or("java".into(), |home| Path::new(&home).join("bin/java"));
    let done = tool::run(Command::new(program).args(["-XshowSettings:properties", "-version"]).current_dir(folder)).ok()?;
    tool::lines(&done).iter().find_map(|line| major(line.trim().strip_prefix("java.specification.version = ")?))
}

/// A program of a JDK: from the Java of the user, else from the newest JDK of this computer. A JDK that SDKMAN
/// installed for the build is neither in JAVA_HOME nor on PATH.
pub(super) fn program(name: &str) -> Option<PathBuf> {
    let of = |home: &Path| Some(home.join("bin").join(name)).filter(|program| program.is_file());
    let own = set("JAVA_HOME").and_then(|home| of(Path::new(&home))).or_else(|| tool::which(name));
    own.or_else(|| others().ok()?.into_iter().filter_map(|(version, home)| Some((version, of(&home)?))).max_by_key(|(version, _)| *version).map(|(_, program)| program))
}

/// The current one of SDKMAN comes first.
fn others() -> Result<Vec<(u64, PathBuf)>> {
    let homes = installed("java", "current").into_iter().chain(java_homes()?);
    Ok(homes.filter_map(|home| Some((major(&release(&home)?)?, home))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_gets_a_java_that_can_run_it_and_the_own_one_comes_first() {
        let home = |version: u64| PathBuf::from(format!("/jdk/{version}"));
        let at = |version: u64| Java::At(home(version));
        let cases = [
            ("the installed one, without an own one", Tool::Gradle, Some(9), Some(17), None, vec![17], vec![at(17)]),
            ("the one that the project names", Tool::Gradle, Some(8), Some(17), None, vec![25, 17, 8], vec![at(17)]),
            ("Gradle 9 runs on no Java 11", Tool::Gradle, Some(9), Some(17), Some(11), vec![17], vec![at(17)]),
            ("nor on the Java 11 that the project names", Tool::Gradle, Some(9), Some(11), Some(11), vec![11, 21], vec![at(21)]),
            ("a plugin can ask for more than Gradle", Tool::Gradle, Some(8), Some(17), Some(11), vec![17], vec![Java::Own, at(17)]),
            ("an old Gradle does not run on each new Java", Tool::Gradle, Some(8), Some(17), Some(25), vec![25, 17], vec![Java::Own, at(17)]),
            ("Gradle can lack a version of the wrapper", Tool::Gradle, None, Some(17), Some(17), vec![17], vec![Java::Own]),
            ("Gradle finds the toolchain by itself", Tool::Gradle, Some(8), Some(21), None, vec![17], vec![at(17)]),
            ("Maven compiles with its own Java", Tool::Maven, Some(3), Some(17), Some(11), vec![11, 17], vec![at(17)]),
            ("Maven compiles for an older Java too", Tool::Maven, Some(3), Some(11), Some(21), vec![21], vec![Java::Own]),
            ("nobody names a Java", Tool::Maven, Some(3), None, Some(11), vec![21], vec![Java::Own]),
            ("nobody names a Java, and there is no own one", Tool::Maven, Some(3), None, None, vec![21, 11], vec![at(21)]),
            ("no Java fits", Tool::Maven, Some(3), Some(21), Some(11), vec![17], vec![]),
        ];
        for (what, of, version, named, own, others, wanted) in cases {
            let others: Vec<(u64, PathBuf)> = others.into_iter().map(|version| (version, home(version))).collect();
            assert_eq!(Need::new(of, version, named).choose(own, &others), wanted, "{what}");
        }
    }
}
