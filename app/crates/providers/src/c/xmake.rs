//! The packages of a project that xmake builds. xmake gives a package only after it installed it, so the
//! provider asks xmake for the names of all packages and for the headers of the installed ones.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde::de::IgnoredAny;

use super::build::{add_links, program};
use super::fetched::{Fetched, UNKNOWN};
use super::packages::Packages;
use super::{Project, packages, vcpkg};
use crate::lua::tokens::{Token, tokens};
use crate::{files, tool};
use scratchcrew_index::index::copy::{self, Reach};
use scratchcrew_sandbox::nuget::is_public_site;

pub(super) const FILE: &str = "xmake.lua";
/// The function with which a build file asks for packages.
const REQUIRES: &str = "add_requires";
/// The file that xmake writes beside each package that it installed.
const MANIFEST: &str = "manifest.txt";
/// The folder of xmake for the build, and the one for its settings of the project.
const BUILD: &str = "build";
const SETTINGS: &str = ".xmake";
const CONFIGURATION: &str = "xmake.conf";
/// In the build folder: the packages of other package managers, and what Conan tells xmake.
const OF_PROJECT: &str = ".packages";
const OF_CONAN: &str = ".conan";

/// Prints the packages that the project requires itself, as a list in one line, and then the answer of `xmake
/// require --info` with the packages that others need. That command alone leaves these out if it configures the
/// project again, and it does so for each file whose time xmake rounded down when it saved it.
const COMPLETE: &str = r#"import("core.base.json")
import("core.base.option")
import("core.project.config")
import("core.project.project")
import("private.action.require.info")
config.load()
local required = table.wrap(project.requires_str())
json.mark_as_array(required)
print(json.encode(required))
option.save()
option.set("format", "json")
info()
option.restore()"#;

/// One package of the answer of `xmake require --info`.
#[derive(Debug, Deserialize)]
struct Package {
    /// As the project writes it, such as `fmt 11.0.2` or `conan::expat/2.6.2`.
    require: String,
    #[serde(default)]
    version: Option<String>,
    /// The packages that it needs, in the form of `require`.
    #[serde(default)]
    deps: Texts,
    #[serde(default)]
    platforms: Texts,
    /// Only for a package that is installed or that the system has.
    #[serde(default)]
    fetchinfo: Option<Found>,
    installdir: PathBuf,
    /// The list of packages that has it. A package that the project defines itself is in none.
    #[serde(default)]
    repo: Option<Repository>,
}

#[derive(Debug, Deserialize)]
struct Repository {
    #[serde(default)]
    url: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Found {
    version: Texts,
    includedirs: Texts,
    sysincludedirs: Texts,
}

/// xmake writes a list with one text as a list or as that text, and an empty list as an object.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Texts {
    Many(Vec<String>),
    One(String),
    Other(IgnoredAny),
}

impl Default for Texts {
    fn default() -> Texts {
        Texts::Many(Vec::new())
    }
}

impl Texts {
    fn all(&self) -> &[String] {
        match self {
            Texts::Many(all) => all,
            Texts::One(one) => std::slice::from_ref(one),
            Texts::Other(_) => &[],
        }
    }
}

impl Package {
    fn name(&self) -> &str {
        name_in(&self.require)
    }

    fn version(&self) -> String {
        let of_other = || self.require.split_once("::")?.1.split_once('/').map(|(_, version)| version.split('@').next().unwrap_or(version));
        let found = self.fetchinfo.as_ref().and_then(|found| found.version.all().first()).map(String::as_str);
        let version = found.or_else(of_other).or(self.version.as_deref()).filter(|version| *version != "latest");
        version.map_or_else(|| UNKNOWN.to_string(), plain)
    }

    /// True if name and version say what the content is in each work tree. The project itself can change any other
    /// package, such as one from a list in a folder of the project.
    fn is_fixed(&self) -> bool {
        let is_public = match &self.repo {
            Some(repository) => is_public_site(&repository.url),
            None => self.require.contains("::"),
        };
        is_public && self.version() != UNKNOWN
    }

    /// True for a program that runs in the build, such as CMake. Its platforms have the mark `@`.
    fn is_program(&self) -> bool {
        let platforms = self.platforms.all();
        !platforms.is_empty() && platforms.iter().all(|platform| platform.starts_with('@'))
    }
}

/// The name in a requirement, without the package manager, the repository, the version and the features.
fn name_in(require: &str) -> &str {
    let name = require.rsplit_once("::").map_or(require, |(_, name)| name);
    let name = name.split([' ', '/', '[']).next().unwrap_or(name);
    name.rsplit('@').next().unwrap_or(name)
}

/// The texts in each call of `function` in a build file, whose tokens these are.
fn texts_of(tokens: &[(Token, usize)], function: &str) -> Vec<Vec<String>> {
    let calls = tokens.iter().enumerate().filter(|(_, (token, _))| matches!(token, Token::Name(name) if name == function));
    let texts = calls.map(|(at, _)| {
        let mut open = 0_usize;
        let mut found = Vec::new();
        // Lua needs no brackets around a single text or table.
        for (token, _) in tokens.iter().skip(at + 1) {
            match token {
                Token::Mark("(" | "{") => open += 1,
                Token::Mark(")" | "}") => open = open.saturating_sub(1),
                Token::Text(text) => found.push(text.clone()),
                Token::Name(_) | Token::Number(_) | Token::Mark(_) => {}
            }
            if open == 0 {
                break;
            }
        }
        found
    });
    texts.collect()
}

/// The packages that the build file `text` asks for. Without a run of xmake, a name that the file computes is not known.
pub(super) fn named(text: &str) -> Vec<String> {
    let tokens = tokens(text).unwrap_or_default();
    texts_of(&tokens, REQUIRES).iter().flatten().map(|require| name_in(require).to_string()).collect()
}

/// True if the build file `text` can ask for packages, also through a file that it includes and that has another
/// name, or through one that is no Lua. xmake then gives the reason in the next build.
pub(super) fn can_need(text: &str) -> bool {
    let Ok(tokens) = tokens(text) else { return true };
    let is_other = |path: &String| path.ends_with(".lua") && files::name(Path::new(path)) != FILE;
    tokens.iter().any(|(token, _)| matches!(token, Token::Name(name) if name == REQUIRES)) || texts_of(&tokens, "includes").iter().flatten().any(is_other)
}

/// The names of the packages that another one needs and that are not in the answer.
fn absent(answer: &[Package]) -> BTreeSet<String> {
    let needed = answer.iter().filter(|package| !package.is_program()).flat_map(|package| package.deps.all()).map(|require| name_in(require));
    needed.filter(|name| !answer.iter().any(|package| package.name() == *name)).map(String::from).collect()
}

/// A version without the `v` of its tag.
fn plain(version: &str) -> String {
    version.strip_prefix('v').filter(|rest| rest.starts_with(|first: char| first.is_ascii_digit())).unwrap_or(version).to_string()
}

/// xmake for one work tree.
struct Xmake<'a> {
    /// The folder of the project with the build file.
    folder: &'a Path,
    /// A folder of links to it, with settings and a build folder of its own.
    source: PathBuf,
    /// The folder of xmake for its package lists, which all work trees share.
    global: PathBuf,
    /// Where the user has the installed packages, and links to them. xmake notes each project that asks for a
    /// package beside it, and that note must not reach the folder of the user.
    of_user: PathBuf,
    linked: PathBuf,
}

/// The packages of the project in `folder`. `own` is the folder of the provider for the work tree, and `shared`
/// is the one for all. `below` is the path of the folder in the project.
pub(super) fn required(folder: &Path, own: &Path, shared: &Path, below: &Path, closed: bool) -> Result<Packages> {
    let own = own.join("xmake");
    let xmake = Xmake { folder, source: own.join("source"), global: shared.join("xmake"), of_user: of_user(shared)?, linked: own.join("packages") };
    xmake.prepare(closed)?;
    let place = if below.as_os_str().is_empty() { String::new() } else { format!(" -P '{}'", below.display()) };
    let command = format!("run once in the repository: xmake f -y{place}");
    let first = xmake.ask()?;
    // Without the list, each package counts as direct.
    let (answer, direct) = match first.is_empty() {
        true => (first, None),
        false => xmake.complete().map(|(answer, direct)| (answer, Some(direct))).inspect_err(|e| eprintln!("{e:#}")).unwrap_or((first, None)),
    };
    let (mut all, mut unlisted) = (Vec::new(), Vec::new());
    for package in &answer {
        let Some(library) = Some(package).filter(|package| !package.is_program()).and_then(|package| xmake.library(package)) else {
            unlisted.push(package.name().to_string());
            continue;
        };
        let is_direct = direct.as_ref().is_none_or(|names| names.contains(&package.require));
        let command = (library.missing.is_some() && package.fetchinfo.is_none()).then(|| command.clone());
        all.push(Fetched { direct: is_direct, is_fixed: package.is_fixed(), command, ..library });
    }
    for name in absent(&answer) {
        let missing = Some("another package needs it, and xmake says no more about it".into());
        all.push(Fetched { name, version: UNKNOWN.into(), is_package: true, missing, command: Some(command.clone()), ..Fetched::default() });
    }
    all.sort_by(|one, other| (&one.name, &one.version, !one.direct).cmp(&(&other.name, &other.version, !other.direct)));
    all.dedup_by(|one, other| (&one.name, &one.version) == (&other.name, &other.version));
    Ok(Packages { fetched: all, unlisted, ..Packages::default() })
}

/// xmake with an output that a program can read.
fn xmake() -> Result<Command> {
    let mut command = program("xmake")?;
    command.env("XMAKE_COLORTERM", "nocolor").env("XMAKE_THEME", "plain").env("XMAKE_STATS", "n");
    Ok(command)
}

/// The folder in which the user has the installed packages. A setting of xmake or a variable can name it.
fn of_user(shared: &Path) -> Result<PathBuf> {
    let done = tool::run(xmake()?.args(["lua", "core.package.package.installdir"]).current_dir(shared))?;
    let text = String::from_utf8_lossy(&done.stdout);
    let folder = text.lines().rev().find_map(|line| serde_json::from_str::<String>(line.trim()).ok());
    folder.map(PathBuf::from).with_context(|| format!("xmake does not name the folder of its packages: {}", tool::lines(&done).join(" ")))
}

impl Xmake<'_> {
    /// Makes the folders new, as a package or a file of the project can be gone.
    fn prepare(&self, closed: bool) -> Result<()> {
        for old in [&self.source, &self.linked] {
            if old.exists() {
                scratchcrew_base::shared_files::remove_tree(old)?;
            }
        }
        let build = self.source.join(BUILD);
        std::fs::create_dir_all(&build).with_context(|| format!("cannot make {}", build.display()))?;
        add_links(self.folder, &self.source, |path| ![BUILD, SETTINGS].contains(&files::name(path).as_str()))?;
        let of_project = self.folder.join(BUILD);
        add_links(&of_project, &build, |path| ![OF_PROJECT, OF_CONAN].contains(&files::name(path).as_str()))?;
        link_packages(&self.of_user, &self.linked)?;
        link_packages(&of_project.join(OF_PROJECT), &build.join(OF_PROJECT))?;
        // xmake writes into these two. Of its own folder, only the settings count.
        copy(&of_project.join(OF_CONAN), &build.join(OF_CONAN), &|_| true)?;
        copy(&self.folder.join(SETTINGS), &self.source.join(SETTINGS), &|name| name == CONFIGURATION)?;
        // The settings of the user, such as a mirror, are in one file beside the packages.
        let settings = self.global.join(SETTINGS);
        std::fs::create_dir_all(&settings).with_context(|| format!("cannot make {}", settings.display()))?;
        let own = settings.join(CONFIGURATION);
        // A copy of a file that nobody can write cannot be written again.
        scratchcrew_base::shared_files::remove_mark(&own)?;
        if let Some(path) = self.of_user.parent().map(|folder| folder.join(CONFIGURATION)).filter(|path| path.is_file()) {
            std::fs::copy(&path, &own).with_context(|| format!("cannot copy {}", path.display()))?;
        }
        if closed {
            checked(&self.run(&["g", "--network=private"])?)?;
        }
        Ok(())
    }

    fn run(&self, arguments: &[&str]) -> Result<Output> {
        let mut command = xmake()?;
        command.args(arguments).current_dir(&self.source).env("XMAKE_GLOBALDIR", &self.global).env("XMAKE_PKG_INSTALLDIR", &self.linked);
        command.env_remove("XMAKE_CONFIGDIR");
        tool::run(&mut command)
    }

    /// All packages, and the ones among them that the project requires itself. The settings of the project must be
    /// saved, as [`Xmake::ask`] does it.
    fn complete(&self) -> Result<(Vec<Package>, Vec<String>)> {
        let done = self.run(&["lua", "-c", COMPLETE])?;
        checked(&done)?;
        let text = String::from_utf8_lossy(&done.stdout);
        let direct = text.lines().find_map(|line| serde_json::from_str(line).ok()).context("xmake does not name the packages that the project requires")?;
        Ok((read(&text)?, direct))
    }

    /// The packages that the project requires. The answer can lack those that they need.
    fn ask(&self) -> Result<Vec<Package>> {
        let done = self.run(&["require", "-y", "--info", "--format=json"])?;
        checked(&done)?;
        read(&String::from_utf8_lossy(&done.stdout))
    }

    /// The package with its headers, or with the reason why there are none. Nothing if the system has it, because
    /// the provider finds it there as any other library of the system.
    fn library(&self, package: &Package) -> Option<Fetched> {
        let missing = |why: &str| Fetched { name: package.name().into(), version: package.version(), is_package: true, missing: Some(why.into()), ..Fetched::default() };
        let Some(found) = &package.fetchinfo else {
            return Some(package.is_fixed().then(|| self.in_another_form(package)).flatten().unwrap_or_else(|| missing("xmake did not install this package on this computer")));
        };
        let folders = [&found.sysincludedirs, &found.includedirs].into_iter().flat_map(Texts::all);
        let library = folders.filter_map(|folder| Path::new(folder).canonicalize().ok()).find_map(|folder| library_in(package, folder));
        library.or_else(|| package.installdir.join(MANIFEST).is_file().then(|| missing("the package that xmake installed has no headers")))
    }

    /// The headers of the same version that is installed with other settings, such as for debugging.
    fn in_another_form(&self, package: &Package) -> Option<Fetched> {
        let name = package.name();
        let place = self.of_user.join(name.get(..1)?.to_lowercase()).join(name).join(package.version.as_deref()?);
        let changed = |folder: &PathBuf| folder.metadata().and_then(|about| about.modified()).ok();
        files::entries(&place, |_| true).into_iter().filter(|folder| folder.join("include").is_dir()).max_by_key(changed).and_then(|folder| of_folder(&folder.join("include")))
    }
}

/// Copies the wanted files of the folder `from`, if there is one.
fn copy(from: &Path, to: &Path, wanted: &dyn Fn(&str) -> bool) -> Result<()> {
    if !from.is_dir() {
        return Ok(());
    }
    copy::plain(from, &files::find(from, &[], usize::MAX, wanted)?, to, &Reach::Within(from.to_path_buf())).map(|_| ())
}

fn checked(done: &Output) -> Result<()> {
    if !done.status.success() {
        let lines = tool::lines(done);
        bail!("xmake failed: {}", lines.get(lines.len().saturating_sub(4)..).unwrap_or_default().join("\n"));
    }
    Ok(())
}

/// The list in the output. Before it, xmake says what it does, and the build file can print too.
fn read(text: &str) -> Result<Vec<Package>> {
    let lines = std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at + 1)).filter_map(|at| text.get(at..));
    let starts = lines.filter(|rest| rest.strip_prefix('[').is_some_and(|rest| rest.trim_start().starts_with('{')));
    let mut problem = None;
    for start in starts {
        match serde_json::Deserializer::from_str(start).into_iter().next() {
            Some(Ok(packages)) => return Ok(packages),
            Some(Err(e)) => problem = Some(e),
            None => {}
        }
    }
    // A project without packages gives no list.
    problem.map_or_else(|| Ok(Vec::new()), |e| Err(e).context("cannot read the answer of xmake require"))
}

/// Links to the content of each package below `from`. It ends at the first manifest on each path, so that it
/// never makes a link inside of a package.
fn link_packages(from: &Path, to: &Path) -> Result<()> {
    if from.join(MANIFEST).is_file() {
        std::fs::create_dir_all(to).with_context(|| format!("cannot make {}", to.display()))?;
        return add_links(from, to, |path| files::name(path) != "references.txt");
    }
    let is_folder = |path: &&PathBuf| path.symlink_metadata().is_ok_and(|about| about.is_dir());
    files::entries(from, |_| true).iter().filter(is_folder).try_for_each(|folder| link_packages(folder, &to.join(files::name(folder))))
}

/// The library `package` whose headers are in `folder`, if a package manager made that folder.
fn library_in(package: &Package, folder: PathBuf) -> Option<Fetched> {
    if let Some(library) = of_folder(&folder) {
        return Some(library);
    }
    if packages::is_of_conan(&folder) {
        return Some(headers(package.name().into(), package.version(), folder));
    }
    // All ports of vcpkg share one folder of headers.
    vcpkg::installed(folder.ancestors().nth(2)?, &Project::default()).into_iter().find(|library| library.name.eq_ignore_ascii_case(package.name()))
}

fn headers(name: String, version: String, source: PathBuf) -> Fetched {
    Fetched { name, version, source, headers: true, is_package: true, ..Fetched::default() }
}

/// The folder of the package that xmake installed with the headers `includes`, which can lie deeper in it.
fn package_of(includes: &Path) -> Option<&Path> {
    includes.ancestors().skip(1).take(4).find(|folder| folder.join(MANIFEST).is_file())
}

/// The package of xmake whose folder of headers is `includes`. Its path ends in `NAME/VERSION/HASH`.
fn of_folder(includes: &Path) -> Option<Fetched> {
    let folder = package_of(includes)?;
    let version = folder.parent()?;
    let all = folder.join("include");
    let source = if includes.starts_with(&all) { all } else { includes.to_path_buf() };
    source.is_dir().then_some(headers(files::name(version.parent()?), plain(&files::name(version)), source))
}

/// True for a folder of headers of a package that xmake installed.
pub(super) fn is_package(includes: &Path) -> bool {
    package_of(includes).is_some()
}

/// The packages of xmake among the folders of headers of a build.
pub(super) fn installed(includes: &[PathBuf]) -> Vec<Fetched> {
    includes.iter().filter_map(|folder| of_folder(folder)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_requirement_names_one_package_in_each_form() {
        for (require, name, version) in [
            ("fmt 11.0.2", "fmt", "11.0"),
            ("fmt", "fmt", "11.0"),
            ("mine@fmt >=11", "fmt", "11.0"),
            ("conan::fmt/10.1@me/stable", "fmt", "10.1"),
            ("vcpkg::boost[core]", "boost", "11.0"),
        ] {
            let package: Package = serde_json::from_value(serde_json::json!({"require": require, "version": "v11.0", "installdir": "/a"})).unwrap();
            assert_eq!((package.name(), package.version().as_str()), (name, version), "{require}");
        }
    }

    #[test]
    fn only_a_call_in_the_code_asks_for_packages() {
        for (text, packages, asks) in [
            ("add_requires(\"fmt 11\", 'conan::zlib/1.3', {system = false})", &["fmt", "zlib"][..], true),
            ("add_requires 'fmt'\nset_languages('c11')", &["fmt"], true),
            ("add_requires(table.unpack({[[fmt]]}))\nset_kind('binary')", &["fmt"], true),
            ("local ask = add_requires\nask(name)", &[], true),
            ("-- add_requires('fmt')", &[], false),
            ("--[[ add_requires('fmt')\n]] target('a')", &[], false),
            ("--[==[ ]] add_requires('fmt')\n]==]", &[], false),
            ("--[[ add_requires('old') ]] add_requires('fmt')", &["fmt"], true),
            ("target('a') -- add_requires('old')\nadd_requires('fmt') -- 'new'", &["fmt"], true),
            ("print(\"add_requires('fmt')\")", &[], false),
            ("local text = [[ add_requires('fmt') ]]", &[], false),
            ("includes('packages.lua')", &[], true),
            ("includes('sub', \"lib/xmake.lua\")", &[], false),
            ("-- includes('packages.lua')", &[], false),
            ("includes('sub') print('packages.lua')", &[], false),
            ("add_requires('fmt", &[], true),
        ] {
            assert_eq!((named(text), can_need(text)), (packages.iter().map(|name| (*name).to_string()).collect(), asks), "{text}");
        }
    }

    #[test]
    fn the_answer_is_found_between_the_lines_that_the_build_file_prints() {
        let answer = r#"[
    {"require": "fmt", "installdir": "/a", "deps": {}, "platforms": "@linux", "fetchinfo": {"version": "1"}}
]"#;
        for text in [answer.to_string(), format!("checking ..\n[info] hello\n{answer}\nwarning: [x]\n")] {
            let packages = read(&text).unwrap();
            assert!(packages.len() == 1 && packages[0].is_program() && packages[0].version() == "1");
        }
        assert!(read("[info] hello\n").unwrap().is_empty());
        assert!(read("[\n    {\"name\": 1}\n]").is_err());
    }
}
