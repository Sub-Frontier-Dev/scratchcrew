//! The archives of a server that refused one file. Maven then stops before it gets any archive, and a run without
//! that server gets none of its archives. So one more call asks for the archives alone.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};

use super::build::{Coordinate, hosts};
use super::maven::Sources;
use super::silent::Silent;

/// The folder of the pom files below the state folder of the provider.
const FOLDER: &str = "archives";

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// A pom file of its own for each library, as Maven gives up on all libraries of a project if it cannot read one.
fn pom(repositories: &str, number: usize, at: &Coordinate) -> String {
    let [group, artifact, version] = [&at.group, &at.artifact, &at.version].map(|part| escaped(part));
    let of = |classifier: &str| {
        format!(
            "<dependency><groupId>{group}</groupId><artifactId>{artifact}</artifactId><version>{version}</version>{classifier}\
            <exclusions><exclusion><groupId>*</groupId><artifactId>*</artifactId></exclusion></exclusions></dependency>"
        )
    };
    let dependencies = of("") + &of("<classifier>sources</classifier>");
    format!(
        "<project><modelVersion>4.0.0</modelVersion><groupId>scratchcrew</groupId><artifactId>a{number}</artifactId><version>1</version>\
        <repositories>{repositories}</repositories><dependencies>{dependencies}</dependencies></project>"
    )
}

/// If a server refused a file, calls `run` with the options for the web and with a pom file whose modules need only
/// these libraries. An address of a repository can hold a login,
/// so the files go away afterwards.
pub(super) fn get(state: &Path, silent: &Silent, repositories: &Sources, wanted: Vec<Coordinate>, run: impl FnOnce(&[String], &str) -> Result<()>) -> Result<()> {
    let Some(web) = silent.options_with_refusing(&hosts(repositories)).filter(|_| !wanted.is_empty()) else { return Ok(()) };
    let by_name: BTreeMap<&str, &str> = repositories.named().collect();
    let repositories: String = by_name.iter().map(|(name, address)| format!("<repository><id>{}</id><url>{}</url></repository>", escaped(name), escaped(address))).collect();
    let folder = state.join(FOLDER);
    let write = || -> Result<()> {
        std::fs::create_dir_all(&folder)?;
        let mut modules = String::new();
        for (number, at) in wanted.iter().enumerate() {
            std::fs::write(folder.join(format!("{number}.xml")), pom(&repositories, number, at))?;
            modules += &format!("<module>{number}.xml</module>");
        }
        let all = "<project><modelVersion>4.0.0</modelVersion><groupId>scratchcrew</groupId><artifactId>all</artifactId><version>1</version>";
        Ok(std::fs::write(folder.join("pom.xml"), format!("{all}<packaging>pom</packaging><modules>{modules}</modules></project>"))?)
    };
    let done = write().and_then(|()| run(&web, &folder.join("pom.xml").display().to_string()));
    std::fs::remove_dir_all(&folder).with_context(|| format!("cannot remove {}", folder.display()))?;
    done
}
