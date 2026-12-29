//! What a build of Gradle or Maven reads besides its build files. The code of a plugin that the project builds for
//! itself can name libraries and versions in any language: in `buildSrc`, or in a build that the settings
//! include under a free name.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::Result;

use super::Tool;
use crate::{files, reads, xml};

/// What the build file of a plugin applies. Other included builds are parts of the project, such as a library
/// that is built from its sources, and their code decides nothing.
const PLUGINS: [&str; 3] = ["java-gradle-plugin", "groovy-gradle-plugin", "kotlin-dsl"];
/// The files with fixed places that choose the JDK, the version of the build tool or its options.
const SETTINGS: [&str; 2] = [".sdkmanrc", ".java-version"];
const OF_GRADLE: &str = "gradle/wrapper/gradle-wrapper.properties";
const OF_MAVEN: [&str; 4] = [".mvn/maven.config", ".mvn/jvm.config", ".mvn/extensions.xml", ".mvn/wrapper/maven-wrapper.properties"];

pub(super) fn reads(root: &Path, build_files: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let Some(tool) = Tool::of(root) else { return Ok(Vec::new()) };
    let settings = SETTINGS.iter().map(|name| root.join(name));
    Ok(match tool {
        Tool::Gradle => {
            let named = reads::named(root, build_files, &reads::anywhere, &reads::is_data);
            settings.chain([root.join(OF_GRADLE)]).chain(named).chain(code_of_plugins(root)).collect()
        }
        Tool::Maven => settings.chain(OF_MAVEN.iter().map(|name| root.join(name))).chain(reads::named(root, build_files, &other_poms, &|_| true)).collect(),
    })
}

/// A parent or a module of Maven can name its file, which then has a free name.
fn other_poms(_: &Path, text: &str) -> String {
    let file = xml::parse(text);
    let named = file.iter().flat_map(|file| xml::named(file.root_element(), &["relativePath", "module"]));
    named.filter_map(|node| node.text()).collect::<Vec<_>>().join("\n")
}

/// The folders with the code of the plugins that the project builds for itself.
fn code_of_plugins(root: &Path) -> BTreeSet<PathBuf> {
    let (mut seen, mut code) = (BTreeSet::new(), BTreeSet::new());
    let mut builds = vec![(root.to_path_buf(), false)];
    while let Some((build, is_plugin)) = builds.pop() {
        if !seen.insert(build.clone()) {
            continue;
        }
        // Gradle builds this folder as soon as it is there.
        let own = build.join("buildSrc");
        if build == root || own.is_dir() {
            builds.push((own, true));
        }
        builds.extend(included(&build).into_iter().filter_map(|(folder, is_plugin)| Some((reads::inside(root, &folder)?, is_plugin))));
        let parts: Vec<PathBuf> = files::entries(&build, |name| !name.starts_with('.')).into_iter().filter(|part| part.is_dir() && !scripts(part).is_empty()).collect();
        let folders = || [&build].into_iter().chain(&parts);
        if is_plugin || build != root && folders().any(|part| applies_plugin(part)) {
            code.extend(folders().map(|part| part.join("src")));
        }
    }
    code
}

fn scripts(folder: &Path) -> Vec<String> {
    ["build.gradle", "build.gradle.kts"].iter().filter_map(|name| files::text(&folder.join(name)).ok()).collect()
}

fn applies_plugin(folder: &Path) -> bool {
    scripts(folder).iter().any(|text| PLUGINS.iter().any(|plugin| text.contains(plugin)))
}

/// The builds that the settings of `build` include, and whether they include them for their plugins.
fn included(build: &Path) -> Vec<(PathBuf, bool)> {
    let mut found = Vec::new();
    for name in ["settings.gradle", "settings.gradle.kts"] {
        let Ok(text) = files::text(&build.join(name)) else { continue };
        let of_plugins = text.find("pluginManagement").and_then(|start| Some(start..start + block(text.get(start..)?)?));
        for (at, call) in text.match_indices("includeBuild") {
            let argument =
                text.get(at + call.len()..).and_then(|rest| rest.trim_start_matches([' ', '(']).strip_prefix(['"', '\''])).and_then(|rest| rest.split(['"', '\'']).next());
            let Some(folder) = argument else { continue };
            let folder = folder.trim_start_matches("./").trim_end_matches('/');
            found.push((build.join(folder), of_plugins.as_ref().is_some_and(|block| block.contains(&at))));
        }
    }
    found
}

/// The length of a text up to the end of its first block in braces.
fn block(text: &str) -> Option<usize> {
    let mut depth = 0;
    for (at, letter) in text.char_indices() {
        match letter {
            '{' => depth += 1,
            '}' if depth == 1 => return Some(at),
            '}' => depth -= 1,
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn the_code_of_each_plugin_of_the_project_counts_and_that_of_its_parts_does_not() {
        let root = Folder::new("scratchcrew-plugins");
        for (file, text) in [
            (
                "settings.gradle.kts",
                "pluginManagement {\n  repositories { google() }\n  includeBuild(\"build-logic\")\n  includeBuild(\"../out\")\n  includeBuild(\"lib/../more\")\n}\nincludeBuild(\"tooling/own\")\nincludeBuild(\"../elsewhere\")\nincludeBuild(\"lib\")\ninclude(\":app\")\n",
            ),
            ("build.gradle.kts", "plugins { id(\"x\") }"),
            ("app/build.gradle.kts", ""),
            ("build-logic/settings.gradle.kts", ""),
            ("build-logic/convention/build.gradle.kts", "plugins { `kotlin-dsl` }"),
            ("tooling/own/build.gradle", "plugins { id 'java-gradle-plugin' }"),
            ("lib/build.gradle", "plugins { id 'java' }"),
            ("lib/buildSrc/src/main/java/Deps.java", ""),
        ] {
            root.file(file, text);
        }
        let expected: BTreeSet<PathBuf> =
            ["buildSrc/src", "lib/buildSrc/src", "build-logic/src", "build-logic/convention/src", "tooling/own/src", "more/src"].iter().map(|path| root.join(path)).collect();
        assert_eq!(code_of_plugins(&root.0), expected);
    }
}
