//! The JDK that a project asks for and the API of its build tool, from this computer or from SDKMAN.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;

use anyhow::Result;
use regex::Regex;

use super::build::Build;
use super::{Tool, build_files, java, safe, sources};
use crate::exact::of_signatures;
use crate::{files, numbers, registry, set, strings, tool, version_managers};
use scratchcrew_index::index::provider::Library;

fn sdkman() -> Option<PathBuf> {
    let own = || scratchcrew_base::paths::home().ok().map(|h| h.join(".sdkman"));
    set("SDKMAN_DIR").map(PathBuf::from).or_else(own).filter(|home| home.join("bin/sdkman-init.sh").is_file())
}

/// Run one SDKMAN command and give its output. "n": do not make a new installation the default.
fn sdk(home: &Path, arguments: &[&str]) -> Result<String> {
    let script = r#"source "$1/bin/sdkman-init.sh" >/dev/null && shift && printf 'n\n' | sdk "$@""#;
    let done = tool::run(Command::new("bash").args(["-c", script, "sdk"]).arg(home).args(arguments).env("PAGER", "cat"))?;
    Ok(tool::lines(&done).join("\n"))
}

/// The folder of one version that SDKMAN installed, or of the current one.
pub(super) fn installed(candidate: &str, name: &str) -> Option<PathBuf> {
    sdkman()?.join("candidates").join(candidate).join(name).canonicalize().ok().filter(|p| p.is_dir())
}

/// The names of Java in the files of version managers.
pub(super) const NAMES: &[&str] = &["java"];

/// The build tool that the version manager of the project has for the code in `folder`.
fn of_manager(of: Tool, folder: &Path) -> Option<PathBuf> {
    version_managers::chosen(folder, folder, &[of.name()])?.program(of.program())
}

/// A build tool without wrapper: from the version manager of the project, from PATH, else the current one of SDKMAN.
pub(crate) fn program_of(of: Tool, folder: &Path) -> PathBuf {
    if let Some(program) = of_manager(of, folder) {
        return program;
    }
    let name = of.program();
    if tool::which(name).is_some() {
        return name.into();
    }
    installed(of.name(), "current").map_or(name.into(), |home| home.join("bin").join(name))
}

/// Installs what a build in `folder` needs before it runs: the JDK that the project names, and its build tool
/// if neither a wrapper nor this computer has it.
pub(super) fn prepare(of: Tool, folder: &Path) -> Result<()> {
    standard_library(folder, None, true)?;
    if let (Some(lacking), Some(home)) = (java::lacking(of, folder)?, sdkman()) {
        install_java(&home, lacking)?;
    }
    if !has_program(of, folder) {
        distribution(of, folder, None, true)?;
    }
    Ok(())
}

fn has_program(of: Tool, folder: &Path) -> bool {
    super::build::wrapper(of, folder).is_some()
        || super::build::named_program(of).is_some()
        || of_manager(of, folder).is_some()
        || tool::which(of.program()).is_some()
        || installed(of.name(), "current").is_some()
}

/// What a build finds of its toolchain on this computer. A build that failed can work with another one.
pub(super) fn state(of: Tool, folder: &Path) -> Result<Vec<String>> {
    let homes = java_homes()?.into_iter().map(|home| home.display().to_string());
    Ok(homes.chain([has_program(of, folder).to_string()]).collect())
}

/// The version of a JDK.
pub(super) fn release(home: &Path) -> Option<String> {
    let text = files::text(&home.join("release")).ok()?;
    let version = text.lines().find_map(|l| l.strip_prefix("JAVA_VERSION=\"")?.split_once('"')).map(|(version, _)| version.to_string());
    version.filter(|v| safe(v))
}

/// The Java version of a release: 8 for `1.8.0_392`, 21 for `21.0.2`.
pub(super) fn major(version: &str) -> Option<u64> {
    match numbers(version)[..] {
        [1, second, ..] => Some(second),
        [first, ..] => Some(first),
        [] => None,
    }
}

/// The Java version in the choice of a version manager. The name of the maker can stand before it, as in
/// `openjdk64-17.0.1` or `temurin-21.0.5+11.0.LTS`. The builds of GraalVM can have a number of their own beside it,
/// as in `graalvm-22.3.1+java17`, `liberica-nik-openjdk17-21.3.3` or `22.3.1.r17-grl`.
fn major_of_choice(choice: &str) -> Option<u64> {
    static NAMED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:java|jdk|\.r)(\d+)").expect("the pattern is valid"));
    /// The names whose number is not that of Java.
    static OWN_NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:graalvm|mandrel|liberica-nik)-\d|-(?:grl|mandrel|nik)$").expect("the pattern is valid"));
    // The 64 in `openjdk64-17.0.1` is the size of an address.
    if let Some(named) = NAMED.captures_iter(choice).filter_map(|found| found.get(1)?.as_str().parse().ok()).find(|version| *version != 64) {
        return Some(named);
    }
    if OWN_NUMBER.is_match(choice) {
        return None;
    }
    let is_digit = |c: char| c.is_ascii_digit();
    let version = if choice.starts_with(is_digit) { choice } else { choice.split('-').skip(1).find(|part| part.starts_with(is_digit))? };
    major(version)
}

/// The Java version that the files of the project name.
pub(super) fn pinned_java(tree: &Path) -> Result<Option<u64>> {
    static BUILD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:JavaLanguageVersion\.of\(|jvmToolchain\()\s*(\d+)|<(?:maven\.compiler\.release|maven\.compiler\.source|java\.version|release)>\s*([\d.]+)\s*<")
            .expect("the pattern is valid")
    });
    if let Some(choice) = version_managers::chosen(tree, tree, NAMES)
        && let Some(version) = choice.version().and_then(major_of_choice)
    {
        return Ok(Some(version));
    }
    let text = |name: &str| Some(tree.join(name)).filter(|p| p.is_file()).map(|p| files::text(&p)).transpose();
    let of_sdkman = text(".sdkmanrc")?.and_then(|text| text.lines().find_map(|line| line.strip_prefix("java=")).map(String::from));
    let choices = [of_sdkman, text(".java-version")?];
    if let Some(version) = choices.iter().flatten().find_map(|choice| major_of_choice(choice.trim())) {
        return Ok(Some(version));
    }
    for path in build_files(tree)? {
        if let Some(found) = BUILD.captures(&files::text(&path)?) {
            return Ok(found.get(1).or(found.get(2)).and_then(|v| major(v.as_str())));
        }
    }
    Ok(None)
}

/// The JDKs of this computer. Those of SDKMAN come first.
pub(super) fn java_homes() -> Result<Vec<PathBuf>> {
    let all = |folder: PathBuf| files::entries(&folder, |_| true).into_iter().rev();
    let mut homes: Vec<PathBuf> = sdkman().into_iter().flat_map(|s| all(s.join("candidates/java"))).collect();
    homes.extend(set("JAVA_HOME").map(PathBuf::from));
    homes.extend(tool::which("javac").and_then(|p| p.canonicalize().ok()).and_then(|p| Some(p.parent()?.parent()?.to_path_buf())));
    homes.extend(version_managers::installs(NAMES)?.into_iter().flat_map(all));
    homes.extend(all(scratchcrew_base::paths::home()?.join(".gradle/jdks")).chain(all("/usr/lib/jvm".into())));
    homes.retain(|h| release(h).is_some());
    Ok(homes)
}

fn sources_of(home: &Path) -> Option<PathBuf> {
    [home.join("lib/src.zip"), home.join("src.zip")].into_iter().find(|p| p.is_file())
}

/// The newest Temurin JDK of one Java version in the list of SDKMAN.
fn newest_temurin(list: &str, wanted: u64) -> Option<&str> {
    let names = list.split(|c: char| !c.is_ascii_alphanumeric() && !"._+-".contains(c));
    names
        .filter(|n| {
            n.strip_suffix("-tem")
                .is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit()) && v.chars().all(|c| c.is_ascii_digit() || ".+".contains(c)) && major(v) == Some(wanted))
        })
        .max_by_key(|n| numbers(n))
}

/// False if SDKMAN has no Temurin JDK of this version.
fn install_java(sdkman: &Path, wanted: u64) -> Result<bool> {
    let list = sdk(sdkman, &["list", "java"])?;
    let Some(newest) = newest_temurin(&list, wanted) else { return Ok(false) };
    eprintln!("installing Java {newest} with SDKMAN");
    sdk(sdkman, &["install", "java", newest])?;
    Ok(true)
}

pub(crate) fn standard_library(tree: &Path, build: Option<&Build>, install: bool) -> Result<Library> {
    let standard = |version: String| Library { ecosystem: "jdk".into(), name: "std".into(), version, standard: true, direct: true, ..Default::default() };
    let choice = version_managers::chosen(tree, tree, NAMES);
    if let Some(unreadable @ version_managers::Choice::Unreadable(_)) = &choice {
        return Ok(Library { missing: Some(unreadable.missing("Java")), ..standard("unknown".into()) });
    }
    let chosen = choice.and_then(|choice| choice.program("javac")).and_then(|javac| Some(javac.parent()?.parent()?.to_path_buf()));
    let pinned = pinned_java(tree)?;
    let of_build = build.and_then(|b| b.jdk.clone()).and_then(|home| Some((major(&release(&home)?)?, home))).filter(|(have, _)| pinned.is_none_or(|p| p == *have));
    let wanted = pinned.or(of_build.as_ref().map(|(have, _)| *have));
    let fitting = || -> Result<Vec<PathBuf>> {
        let homes = chosen.iter().chain(of_build.iter().map(|(_, home)| home)).cloned().chain(java_homes()?);
        Ok(homes.filter(|h| wanted.is_none() || release(h).and_then(|r| major(&r)) == wanted).collect())
    };
    let mut fits = fitting()?;
    if let (true, Some(wanted), Some(home)) = (install, wanted, sdkman())
        && !fits.iter().any(|h| sources_of(h).is_some())
        && install_java(&home, wanted)?
    {
        fits = fitting()?;
    }
    if let Some((home, source)) = fits.iter().find_map(|h| Some((h, sources_of(h)?))) {
        // From Java 9 on, src.zip has a folder for each module, such as java.base.
        let modular = registry::zip_names(&source).is_ok_and(|names| names.iter().any(|n| n.starts_with("java.base/")));
        // Several installs of one Java version can differ in their release, and the build takes one of them.
        let is_same = || fits.iter().all(|other| release(other) == release(home));
        let is_named = of_build.is_some() || pinned.is_some() && (chosen.as_ref() == Some(home) || is_same());
        return Ok(sources(Library { source: Some(source), import_skip: usize::from(modular), guessed: !is_named, ..standard(release(home).unwrap_or_default()) }));
    }
    let advice = format!("run: sdk install java <{}.x-tem>, see: sdk list java", wanted.map_or("version".into(), |w| w.to_string()));
    let (version, why) = match (fits.first(), wanted) {
        (Some(home), _) => (release(home).unwrap_or_default(), format!("the JDK in {} has no src.zip", home.display())),
        (None, Some(wanted)) => (wanted.to_string(), format!("the project asks for Java {wanted}, which is not installed")),
        (None, None) => ("unknown".into(), "no JDK found".into()),
    };
    Ok(Library { missing: Some(why), download: Some(advice), ..standard(version) })
}

/// The version of the build tool that the wrapper of the project names.
pub(super) fn wrapper_version(tree: &Path, of: Tool) -> Result<Option<String>> {
    static GRADLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"gradle-([\w.-]+?)-(?:bin|all)\.zip").expect("the pattern is valid"));
    static MAVEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"apache-maven-([\w.-]+?)-bin\.").expect("the pattern is valid"));
    let (file, pattern) = match of {
        Tool::Gradle => ("gradle/wrapper/gradle-wrapper.properties", &GRADLE),
        Tool::Maven => (".mvn/wrapper/maven-wrapper.properties", &MAVEN),
    };
    let path = tree.join(file);
    let text = if path.is_file() { files::text(&path)? } else { return Ok(None) };
    Ok(pattern.captures(&text).map(|c| c[1].to_string()).filter(|v| safe(v)))
}

/// The folders where the wrapper of a build tool can keep one version.
fn unpacked(of: Tool, version: &str) -> Result<Vec<PathBuf>> {
    let home = scratchcrew_base::paths::home()?;
    let below = |folders: Vec<PathBuf>, wanted: &dyn Fn(&str) -> bool| folders.iter().flat_map(|f| files::entries(f, wanted)).collect::<Vec<_>>();
    Ok(match of {
        Tool::Gradle => {
            let stores = set("GRADLE_USER_HOME").map(PathBuf::from).into_iter().chain([home.join(".gradle")]).map(|s| s.join("wrapper/dists")).collect();
            let dists = below(stores, &|n| n.starts_with(&format!("gradle-{version}-")));
            below(below(dists, &|_| true), &|n| n == format!("gradle-{version}"))
        }
        Tool::Maven => below(below(vec![home.join(".m2/wrapper/dists")], &|n| n.starts_with(&format!("apache-maven-{version}"))), &|_| true),
    })
}

/// What the wrapper of the project downloads before it runs: the build tool in the version that it
/// names, such as `maven 3.9.6`, if this computer has not unpacked it. None if it has.
pub(super) fn wrapper_download(of: Tool, tree: &Path) -> Result<Option<String>> {
    Ok(match wrapper_version(tree, of)? {
        Some(version) if !unpacked(of, &version)?.is_empty() => None,
        Some(version) => Some(format!("{} {version}", of.name())),
        None => Some(of.name().to_string()),
    })
}

/// The API of Gradle or Maven itself, from the installed distribution. Build files use it, and it needs
/// no working build.
pub(crate) fn distribution(of: Tool, tree: &Path, build: Option<&Build>, install: bool) -> Result<Library> {
    let used = build.and_then(|b| b.gradle.as_ref()).filter(|_| of == Tool::Gradle);
    let current = || installed(of.name(), "current").map(|p| files::name(&p));
    let chosen = version_managers::chosen(tree, tree, &[of.name()]);
    let of_choice = || chosen.as_ref()?.version().map(String::from);
    let mut version = wrapper_version(tree, of)?.or_else(|| used.map(|u| u.version.clone())).or_else(&of_choice).or_else(current);
    let find = |version: &Option<String>| -> Result<Option<PathBuf>> {
        let Some(version) = version else { return Ok(None) };
        let of_manager = of_manager(of, tree).filter(|_| of_choice().as_ref() == Some(version)).and_then(|program| Some(program.parent()?.parent()?.to_path_buf()));
        let homes = used.filter(|u| u.version == *version).map(|u| u.home.clone()).into_iter().chain(of_manager).chain(unpacked(of, version)?).chain(installed(of.name(), version));
        let has_api = |h: &PathBuf| !files::entries(&h.join("lib"), |n| n.starts_with(&format!("{}-", of.name())) && n.ends_with(".jar")).is_empty();
        Ok(homes.into_iter().find(has_api))
    };
    let mut home = find(&version)?;
    if let (None, true, Some(sdkman)) = (&home, install, sdkman()) {
        eprintln!("installing {} {} with SDKMAN", of.name(), version.as_deref().unwrap_or_default());
        let mut arguments = vec!["install", of.name()];
        arguments.extend(version.as_deref());
        sdk(&sdkman, &arguments)?;
        version = version.or_else(current);
        home = find(&version)?;
    }
    let entry = |version: String| Library { ecosystem: of.name().into(), name: format!("{}-api", of.name()), version, direct: true, ..Default::default() };
    Ok(match (home, version) {
        (Some(home), Some(version)) => {
            let library = sources(entry(of_signatures(&version)));
            Library { include: strings(&[".java"]), fetch: Some(super::signatures::key(&home.join("lib"))), ..library }
        }
        (_, version) => {
            let download = format!("run: sdk install {} {}", of.name(), version.as_deref().unwrap_or_default());
            Library { missing: Some("not installed".into()), download: Some(download.trim().to_string()), ..entry(version.unwrap_or("unknown".into())) }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn java_8_has_two_names() {
        assert_eq!((major("1.8.0_392"), major("21.0.2"), major("17"), major("none")), (Some(8), Some(21), Some(17), None));
    }

    #[test]
    fn the_newest_temurin_of_a_version_wins() {
        let list = " Temurin | | 21.0.9 | tem | | 21.0.9-tem \n | 21.0.10 | tem | installed | 21.0.10-tem\n | 17.0.2-tem | 21.0.99-graal | 21.0.11-x-tem";
        assert_eq!(newest_temurin(list, 21), Some("21.0.10-tem"));
        assert_eq!(newest_temurin(list, 11), None);
    }

    #[test]
    fn the_files_of_version_managers_name_the_java_of_a_project() {
        for (file, text, java) in [
            (".sdkmanrc", "java=21.0.5-tem\n", 21),
            (".java-version", "17.0\n", 17),
            (".java-version", "openjdk64-11.0.2\n", 11),
            (".java-version", "1.8\n", 8),
            (".tool-versions", "java temurin-21.0.5+11.0.LTS\n", 21),
            ("mise.toml", "[tools]\njava = 'graalvm-community-23'\n", 23),
            ("mise.toml", "[tools]\njava = '25'\n", 25),
            // The build has a number of its own beside that of Java.
            (".tool-versions", "java graalvm-22.3.1+java17\n", 17),
            (".tool-versions", "java mandrel-23.0.4.1-Final+java17\n", 17),
            (".tool-versions", "java graalvm-19.3.0.2+java8\n", 8),
            (".java-version", "liberica-nik-openjdk17-21.3.3+2\n", 17),
            (".sdkmanrc", "java=22.3.1.r17-grl\n", 17),
            (".sdkmanrc", "java=17.0.9-graalce\n", 17),
            // The name does not tell the version of Java, so the build file does.
            (".sdkmanrc", "java=23.1.0.0-mandrel\n", 24),
            (".tool-versions", "java liberica-nik-21.1.0\n", 24),
            (".java-version", "graalvm-22.3.1\n", 24),
        ] {
            let at = Folder::new("scratchcrew-java");
            at.file("pom.xml", "<project><properties><java.version>24</java.version></properties></project>");
            assert_eq!(pinned_java(&at.0).unwrap(), Some(24));
            at.file(file, text);
            assert_eq!(pinned_java(&at.0).unwrap(), Some(java), "{file}: {text}");
        }
    }
}
