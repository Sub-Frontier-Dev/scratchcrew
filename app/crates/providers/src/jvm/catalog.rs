//! The libraries that a build can add by name: those that platforms manage, and those of the version
//! catalogs of Gradle.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::Result;
use regex::Regex;
use roxmltree::Node;
use toml::Value;

use super::build::Coordinate;
use super::{build_files, maven};
use crate::{files, xml};

/// The properties of a pom file, which fill the marks `${name}` of its versions.
struct Properties(BTreeMap<String, String>);

impl Properties {
    fn of(root: Node) -> Properties {
        let mut values: BTreeMap<String, String> =
            xml::all(root, "properties/*").iter().map(|p| (p.tag_name().name().to_string(), p.text().unwrap_or_default().trim().to_string())).collect();
        let own = [xml::text(root, "version"), xml::text(root, "parent/version")].into_iter().find(|v| !v.is_empty()).unwrap_or_default();
        values.insert("project.version".into(), own);
        let group = [xml::text(root, "groupId"), xml::text(root, "parent/groupId")].into_iter().find(|v| !v.is_empty()).unwrap_or_default();
        values.insert("project.groupId".into(), group);
        Properties(values)
    }

    /// A field of an element, with its marks filled. A mark without a value leaves a text that is no name.
    fn text(&self, node: Node, field: &str) -> String {
        let text = xml::text(node, field);
        text.split("${").enumerate().fold(String::new(), |filled, (at, part)| match part.split_once('}').filter(|_| at > 0) {
            Some((name, rest)) => filled + self.0.get(name).map_or("${", String::as_str) + rest,
            None => filled + part,
        })
    }

    /// The library of an element. None if one of its marks has no value.
    fn coordinate(&self, node: Node) -> Option<Coordinate> {
        Coordinate::new(&self.text(node, "groupId"), &self.text(node, "artifactId"), &self.text(node, "version"))
    }
}

/// The libraries that platform files manage. A file that is gone or broken manages nothing.
pub(crate) fn managed(poms: &BTreeSet<PathBuf>) -> BTreeSet<Coordinate> {
    let mut found = BTreeSet::new();
    for text in poms.iter().filter_map(|p| files::text(p).ok()) {
        if let Some(pom) = xml::parse(&text) {
            let properties = Properties::of(pom.root_element());
            found.extend(xml::all(pom.root_element(), "dependencyManagement/dependencies/dependency").into_iter().filter_map(|d| properties.coordinate(d)));
        }
    }
    found
}

/// The platform files that the pom files of a Maven project import or inherit from their parents, such
/// as the platform of Spring Boot.
pub(crate) fn imported(folder: &Path, store: &Path) -> Result<BTreeSet<PathBuf>> {
    let mut found = BTreeSet::new();
    let mut todo: Vec<PathBuf> = build_files(folder)?.into_iter().filter(|p| files::name(p) == "pom.xml").collect();
    while let Some(path) = todo.pop() {
        let Ok(text) = files::text(&path) else { continue };
        let Some(pom) = xml::parse(&text) else { continue };
        let (root, properties) = (pom.root_element(), Properties::of(pom.root_element()));
        let imports = xml::all(root, "dependencyManagement/dependencies/dependency").into_iter().filter(|d| xml::text(*d, "scope") == "import");
        for at in imports.chain(xml::all(root, "parent")).filter_map(|d| properties.coordinate(d)) {
            let pom = maven::path(store, &at, ".pom");
            if pom.is_file() && found.insert(pom.clone()) {
                todo.push(pom);
            }
        }
    }
    Ok(found)
}

/// The libraries and plugins of the version catalogs of a Gradle build. A plugin is its marker:
/// `id:id.gradle.plugin:version`.
pub(crate) fn libraries(tree: &Path) -> Result<BTreeSet<Coordinate>> {
    let catalogs = build_files(tree)?.into_iter().filter(|p| files::name(p).ends_with(".versions.toml"));
    Ok(catalogs.flat_map(|path| entries(&files::toml(&path))).collect())
}

/// The names of libraries and plugins that the build files hold, as `group:artifact` or as the id of a
/// plugin. A build file can be a program, so the text of it can name more than the build uses.
pub(crate) fn named(tree: &Path) -> Result<BTreeSet<String>> {
    static JOINED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"["']([\w.-]+):([\w.-]+)(?:[:@][^"'\s]*)?["']"#).expect("the pattern is valid"));
    static APART: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"group\s*[:=]\s*["']([\w.-]+)["']\s*,\s*name\s*[:=]\s*["']([\w.-]+)["']"#).expect("the pattern is valid"));
    static PLUGIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\bid\s*[(=]?\s*["']([\w-]+(?:\.[\w-]+)+)["']"#).expect("the pattern is valid"));
    let mut found = BTreeSet::new();
    for path in build_files(tree)? {
        let text = files::text(&path)?;
        if files::name(&path) != "pom.xml" {
            found.extend(JOINED.captures_iter(&text).chain(APART.captures_iter(&text)).map(|c| format!("{}:{}", &c[1], &c[2])));
            found.extend(PLUGIN.captures_iter(&text).map(|c| c[1].to_string()));
            continue;
        }
        let Some(pom) = xml::parse(&text) else { continue };
        let properties = Properties::of(pom.root_element());
        let elements = pom.descendants().filter(|node| ["dependency", "parent", "plugin", "extension"].contains(&node.tag_name().name()));
        found.extend(elements.map(|node| format!("{}:{}", properties.text(node, "groupId"), properties.text(node, "artifactId"))).filter(|name| !name.starts_with(':')));
    }
    Ok(found)
}

/// The libraries that the build files want for the project, for a build that cannot tell them. Only the build knows
/// some of the versions, and these have the version `unresolved`.
pub(crate) fn wanted(tree: &Path) -> Result<BTreeSet<Coordinate>> {
    static LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?m)^[^/\n]*?\(?\s*["']([\w.-]+):([\w.-]+)(?::([^"'@\s]*))?(?:@\w+)?["']"#).expect("the pattern is valid"));
    let mut found: BTreeSet<Coordinate> = libraries(tree)?.into_iter().filter(|at| !at.artifact.ends_with(".gradle.plugin")).collect();
    let mut add = |group: &str, artifact: &str, version: &str| {
        found.extend(Coordinate::new(group, artifact, version).or_else(|| Coordinate::new(group, artifact, "unresolved")));
    };
    let mut modules = BTreeSet::new();
    for path in build_files(tree)? {
        let (text, name) = (files::text(&path)?, files::name(&path));
        if name.ends_with(".gradle") || name.ends_with(".gradle.kts") {
            // Without a version, a text such as `key:value` is a library only if its first part is a group.
            let is_library = |at: &regex::Captures| at.get(3).is_some() || at[1].contains('.');
            LINE.captures_iter(&text).filter(is_library).for_each(|at| add(&at[1], &at[2], at.get(3).map_or("", |version| version.as_str())));
        } else if let Some(pom) = xml::parse(&text).filter(|_| name == "pom.xml") {
            let (root, properties) = (pom.root_element(), Properties::of(pom.root_element()));
            modules.insert((properties.text(root, "groupId"), properties.text(root, "artifactId")));
            for node in xml::all(root, "dependencies/dependency") {
                add(&properties.text(node, "groupId"), &properties.text(node, "artifactId"), &properties.text(node, "version"));
            }
        }
    }
    // A module can take its group from its parent file.
    found.retain(|at| !modules.iter().any(|(group, artifact)| *artifact == at.artifact && (group.is_empty() || *group == at.group)));
    Ok(found)
}

fn entries(catalog: &toml::Table) -> Vec<Coordinate> {
    let section = |name: &str| catalog.get(name).and_then(Value::as_table).into_iter().flat_map(toml::Table::values);
    // A version, a reference to [versions], or a table with "strictly" or "require".
    let version = |entry: &Value| -> Option<String> {
        let value = entry.get("version")?;
        let value = match value.get("ref").and_then(Value::as_str) {
            Some(name) => catalog.get("versions")?.get(name)?,
            None => value,
        };
        let rich = || ["strictly", "require", "prefer"].iter().find_map(|k| value.get(k));
        value.as_str().or_else(|| rich()?.as_str()).map(String::from)
    };
    let text = |entry: &Value, name: &str| entry.get(name).and_then(Value::as_str).map(String::from);
    let library = |entry: &Value| {
        let line = match entry.as_str() {
            Some(line) => line.to_string(),
            None => format!("{}:{}", text(entry, "module").or_else(|| Some(format!("{}:{}", text(entry, "group")?, text(entry, "name")?)))?, version(entry)?),
        };
        match line.split(':').collect::<Vec<_>>()[..] {
            [group, artifact, version] => Coordinate::new(group, artifact, version),
            _ => None,
        }
    };
    let plugin = |entry: &Value| {
        let (id, version) = match entry.as_str() {
            Some(line) => line.split_once(':').map(|(id, version)| (id.to_string(), version.to_string()))?,
            None => (text(entry, "id")?, version(entry)?),
        };
        Coordinate::new(&id, &format!("{id}.gradle.plugin"), &version)
    };
    section("libraries").filter_map(library).chain(section("plugins").filter_map(plugin)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_build_files_tell_what_a_project_wants_if_no_build_does() {
        let at = scratchcrew_testing::Folder::new("jvm-wanted");
        at.file("build.gradle", "// see 'a.b:comment:1'\ndependencies {\n  api 'io.demo:one:1.0@aar'\n  implementation(platform(\"io.demo:bom:$version\"))\n  run 'key:value'\n  x 'junit:junit:4.13'\n}\n");
        at.file("gradle/libs.versions.toml", "[libraries]\nnamed = \"io.demo:named:2.0\"\n[plugins]\np = \"io.plug:3\"\n");
        at.file("own/pom.xml", "<project><artifactId>own</artifactId></project>");
        let of = |artifact: &str, version: &str| format!("<dependency><groupId>io.demo</groupId><artifactId>{artifact}</artifactId><version>{version}</version></dependency>");
        at.file(
            "pom.xml",
            &format!(
                "<project><groupId>io.demo</groupId><artifactId>app</artifactId><version>5</version><dependencies>{}{}{}</dependencies></project>",
                of("own", "5"),
                of("two", "${project.version}"),
                of("three", "${absent}")
            ),
        );
        let found: Vec<String> = wanted(&at.0).unwrap().iter().map(Coordinate::to_string).collect();
        assert_eq!(found, ["io.demo:bom:unresolved", "io.demo:named:2.0", "io.demo:one:1.0", "io.demo:three:unresolved", "io.demo:two:5", "junit:junit:4.13"]);
    }

    #[test]
    fn each_form_of_a_catalog_entry_names_a_library() {
        let table = r#"
            [versions]
            one = "1.0"
            rich = { strictly = "2.0" }
            [libraries]
            line = "a:line:0.1"
            module = { module = "a:module", version.ref = "one" }
            parts = { group = "a", name = "parts", version.ref = "rich" }
            platform = { module = "a:no-version" }
            [plugins]
            demo = { id = "a.demo", version = "3.0" }
        "#;
        let found: Vec<String> = entries(&table.parse().unwrap()).iter().map(Coordinate::to_string).collect();
        assert_eq!(found.iter().collect::<BTreeSet<_>>(), ["a:line:0.1", "a:module:1.0", "a:parts:2.0", "a.demo:a.demo.gradle.plugin:3.0"].map(String::from).iter().collect());
    }

    #[test]
    fn a_property_fills_its_mark() {
        let pom = xml::parse("<project><version>9</version><properties><v>1.2</v></properties><a><groupId>g</groupId><artifactId>x-${v}</artifactId><version>${project.version}</version></a><b><groupId>g</groupId><artifactId>x</artifactId><version>${none}</version></b></project>").unwrap();
        let (root, properties) = (pom.root_element(), Properties::of(pom.root_element()));
        assert_eq!(properties.coordinate(xml::all(root, "a")[0]).unwrap().to_string(), "g:x-1.2:9");
        assert_eq!(properties.coordinate(xml::all(root, "b")[0]), None);
    }
}
