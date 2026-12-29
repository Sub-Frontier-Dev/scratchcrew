//! The archives of a server that refused one file. Maven then stops before it gets any archive, and a run without
//! that server gets none of its archives. So one more call asks for the archives alone. It asks each library only of
//! the server that gave its pom file, so no server gets a name that it did not know.

use std::collections::BTreeSet;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use super::build::Coordinate;
use super::maven::Sources;
use super::silent::{Silent, host_of, only_from, server_of};

const START: &str = "<project><modelVersion>4.0.0</modelVersion><groupId>scratchcrew</groupId><version>1</version>";

/// The folder of the pom files. An address in them can hold a login, and Maven finds that login nowhere else.
pub(super) struct Archives(PathBuf);

impl Archives {
    /// Removes what a call left that did not end.
    pub(super) fn start(state: &Path) -> Result<Archives> {
        let archives = Archives(state.join("archives"));
        archives.clear()?;
        Ok(archives)
    }

    fn clear(&self) -> Result<()> {
        match std::fs::remove_dir_all(&self.0) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).with_context(|| format!("cannot remove {}", self.0.display())),
            _ => Ok(()),
        }
    }

    /// Calls `run` with the options for the web and with a pom file for the `lost` libraries whose pom file came from
    /// a server that refused another file. `pom_of` gives that file. Without such a library it calls nothing.
    pub(super) fn get(
        &self,
        project: &Path,
        silent: &Silent,
        repositories: &Sources,
        lost: &[(Coordinate, PathBuf)],
        run: impl FnOnce(&[String], &str) -> Result<()>,
    ) -> Result<()> {
        let of = |(at, pom): &(Coordinate, PathBuf)| Some((at.clone(), repositories.giver(pom).filter(|(_, address)| silent.has_refused(address))?));
        let wanted: Vec<(Coordinate, (&str, &str))> = lost.iter().filter_map(of).collect();
        // The settings of the user choose a mirror by the names in the project, which the pom file does not have. Maven
        // could then ask another mirror.
        if wanted.is_empty() || repositories.are_mirrored() || has_own_options(project) {
            return Ok(());
        }
        let servers: BTreeSet<String> = wanted.iter().filter_map(|(_, (_, address))| server_of(address)).collect();
        let done = self.write(&wanted).and_then(|pom| run(&only_from(servers.iter().map(|server| host_of(server)).collect()), &pom.display().to_string()));
        self.clear()?;
        done
    }

    /// A pom file of its own for each library, as Maven gives up on all libraries of a project if it cannot read one.
    fn write(&self, wanted: &[(Coordinate, (&str, &str))]) -> Result<PathBuf> {
        std::fs::DirBuilder::new().mode(0o700).create(&self.0).with_context(|| format!("cannot make the folder {}", self.0.display()))?;
        let mut modules = String::new();
        for (number, (at, server)) in wanted.iter().enumerate() {
            std::fs::write(self.0.join(format!("{number}.xml")), pom(number, at, *server)).context("cannot write a pom file")?;
            modules += &format!("<module>{number}.xml</module>");
        }
        let file = self.0.join("pom.xml");
        std::fs::write(&file, format!("{START}<artifactId>all</artifactId><packaging>pom</packaging><modules>{modules}</modules></project>")).context("cannot write a pom file")?;
        Ok(file)
    }
}

/// Maven reads the options of a project, such as its settings file, only for a pom file inside it. Without them the call
/// could ask another server, so there is no call. The wrapper alone is no option.
fn has_own_options(project: &Path) -> bool {
    project.ancestors().any(|folder| match std::fs::read_dir(folder.join(".mvn")) {
        Ok(mut entries) => entries.any(|entry| entry.map_or(true, |entry| entry.file_name() != "wrapper")),
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    })
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn pom(number: usize, at: &Coordinate, (name, address): (&str, &str)) -> String {
    let [group, artifact, version] = [&at.group, &at.artifact, &at.version].map(|part| escaped(part));
    let of = |classifier: &str| {
        format!(
            "<dependency><groupId>{group}</groupId><artifactId>{artifact}</artifactId><version>{version}</version>{classifier}\
            <exclusions><exclusion><groupId>*</groupId><artifactId>*</artifactId></exclusion></exclusions></dependency>"
        )
    };
    let dependencies = of("") + &of("<classifier>sources</classifier>");
    let mut repositories = format!("<repository><id>{}</id><url>{}</url></repository>", escaped(name), escaped(address));
    // Each project has Maven Central if it does not turn it off.
    if name != "central" {
        let off = "<enabled>false</enabled>";
        repositories += &format!("<repository><id>central</id><url>https://repo.maven.apache.org/maven2</url><releases>{off}</releases><snapshots>{off}</snapshots></repository>");
    }
    format!("{START}<artifactId>a{number}</artifactId><repositories>{repositories}</repositories><dependencies>{dependencies}</dependencies></project>")
}
