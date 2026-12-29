//! Signature files of compiled Java classes, for a library that publishes no sources. `javap` of the
//! JDK reads the classes.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use super::declarations;
use crate::{files, registry, set, tool};

/// The key for the signatures of `archive`. Like each key of files, it is a list. The form of the files is in it, so
/// that the index sees a change of the form, and it is the name of no file.
pub(crate) fn key(archive: &Path) -> String {
    serde_json::json!([archive.display().to_string(), declarations::FORM]).to_string()
}

/// The archive in a key.
pub(crate) fn archive(key: &str) -> Result<PathBuf> {
    let parts: Vec<PathBuf> = serde_json::from_str(key).context("the key names no archive")?;
    parts.into_iter().next().context("the key names no archive")
}

fn javap() -> String {
    set("JAVA_HOME").map_or("javap".into(), |home| Path::new(&home).join("bin/javap").display().to_string())
}

/// True if this computer can write signatures.
pub(crate) fn possible() -> bool {
    tool::which(&javap()).is_some()
}

/// The classes of an archive, such as `org/demo/Core$Part`.
fn classes(archive: &Path) -> Result<Vec<String>> {
    Ok(registry::zip_names(archive)?
        .iter()
        .filter_map(|n| n.strip_suffix(".class"))
        .filter(|n| !n.starts_with("META-INF/") && !n.ends_with("module-info"))
        .map(String::from)
        .collect())
}

/// True for a class without a name of its own, such as `Core$1`.
fn is_nameless(class: &str) -> bool {
    class.split('$').skip(1).any(|part| part.starts_with(|c: char| c.is_ascii_digit()))
}

/// Write one file for each class, with its public and protected members. `archive` is a compiled
/// archive, or the "lib" folder of Gradle or Maven.
pub(crate) fn write(archive: &Path, target: &Path) -> Result<()> {
    let (path, mut names) = if archive.is_dir() {
        let of = |tool: &str| {
            [archive.to_path_buf(), archive.join("plugins")]
                .iter()
                .flat_map(|f| files::entries(f, |n| n.starts_with(&format!("{tool}-")) && n.ends_with(".jar")))
                .collect::<Vec<PathBuf>>()
        };
        let gradle = of("gradle");
        let (jars, package) = if gradle.is_empty() { (of("maven"), "org/apache/maven/") } else { (gradle, "org/gradle/") };
        let mut names = BTreeSet::new();
        for jar in &jars {
            names.extend(classes(jar)?.into_iter().filter(|n| n.starts_with(package) && !n.contains("/internal/")));
        }
        (std::env::join_paths(&jars).context("a path of an archive has a colon")?, names.into_iter().collect())
    } else {
        (archive.as_os_str().to_os_string(), classes(archive)?)
    };
    names.retain(|n| !is_nameless(n));
    // One call for all classes would be longer than a command line can be.
    for batch in names.chunks(200) {
        let done = tool::run(Command::new(javap()).args(["-protected", "-classpath"]).arg(&path).args(batch.iter().map(|n| n.replace('/', "."))))?;
        if !done.status.success() {
            bail!("javap failed: {}", tool::lines(&done).iter().take(8).cloned().collect::<Vec<_>>().join("\n"));
        }
        for (file, text) in declarations::files(&String::from_utf8_lossy(&done.stdout)) {
            let file = target.join(file);
            let folder = file.parent().unwrap_or(target);
            std::fs::create_dir_all(folder).with_context(|| format!("cannot make the folder {}", folder.display()))?;
            std::fs::write(&file, text).with_context(|| format!("cannot write {}", file.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_names_its_archive_and_the_form_of_the_files() {
        assert_eq!(archive(&key(Path::new("/a/b c.jar"))).unwrap(), Path::new("/a/b c.jar"));
        assert!(archive("/a/b.jar").is_err());
    }

    #[test]
    fn a_nameless_class_is_left_out() {
        assert!(is_nameless("a/B$1") && is_nameless("a/B$1Local") && !is_nameless("a/B$Part") && !is_nameless("a/B"));
    }
}
