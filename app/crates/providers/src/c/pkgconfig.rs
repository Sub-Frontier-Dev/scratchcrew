//! The files `NAME.pc` that a system library installs for pkg-config: its name, version and folders of
//! headers. The provider reads them itself, as pkg-config would add the options of all other libraries
//! that a library needs, and the folders of one library could not be told apart.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::{files, set, tool};

/// One file `NAME.pc`.
#[derive(Debug, Default, Clone, PartialEq)]
pub(super) struct Package {
    pub(super) name: String,
    pub(super) version: String,
    pub(super) url: Option<String>,
    /// The folders that the library adds to the search path. If it adds none, the folder where it says
    /// that its headers are.
    pub(super) includes: Vec<PathBuf>,
    /// The names of its compiled libraries, such as `z` for `-lz`.
    pub(super) links: Vec<String>,
}

/// The value with each `${name}` replaced. A name that the file does not define gives nothing.
fn expand(raw: &str, variables: &BTreeMap<String, String>) -> String {
    let (mut text, mut rest) = (String::new(), raw);
    while let Some((before, after)) = rest.split_once("${") {
        let Some((name, after)) = after.split_once('}') else { break };
        text.push_str(before);
        text.push_str(variables.get(name).map_or("", String::as_str));
        rest = after;
    }
    text + rest
}

fn parse(name: &str, folder: &Path, text: &str) -> Package {
    let mut variables = BTreeMap::from([("pcfiledir".to_string(), folder.display().to_string())]);
    let mut package = Package { name: name.into(), ..Default::default() };
    for line in text.replace("\\\n", " ").lines().map(|line| line.split_once('#').map_or(line, |(line, _)| line).trim()) {
        // The first mark says which kind of line it is. An option can hold the other one.
        let Some(at) = line.find([':', '=']) else { continue };
        let (field, value) = line.split_at(at);
        let is_variable = value.starts_with('=');
        let value = expand(value.get(1..).unwrap_or_default().trim(), &variables);
        if is_variable {
            variables.insert(field.trim().into(), value.trim_matches('"').into());
            continue;
        }
        let folder_of = |word: String| word.strip_prefix("-I").map(str::trim).filter(|folder| folder.starts_with('/')).map(PathBuf::from);
        match field.trim().to_lowercase().as_str() {
            "version" => package.version = value,
            "url" => package.url = Some(value).filter(|url| !url.is_empty()),
            "cflags" => package.includes = tool::words(&value).into_iter().filter_map(folder_of).collect(),
            "libs" => package.links = tool::words(&value).iter().filter_map(|word| word.strip_prefix("-l")).map(String::from).collect(),
            _ => {}
        }
    }
    if package.includes.is_empty() {
        package.includes.extend(variables.get("includedir").filter(|folder| folder.starts_with('/')).map(PathBuf::from));
    }
    package
}

/// The folders with these files for libraries whose headers lie in one of `includes`, such as
/// `/usr/include` or `/usr/include/x86_64-linux-gnu`, best first.
fn folders(includes: &[PathBuf], target: &str) -> Vec<PathBuf> {
    let listed = |variable: &str| set(variable).map(|value| std::env::split_paths(&value).collect::<Vec<_>>());
    let mut found = listed("PKG_CONFIG_PATH").unwrap_or_default();
    if let Some(only) = listed("PKG_CONFIG_LIBDIR") {
        found.extend(only);
        return found;
    }
    for include in includes {
        let of_target = include.ends_with(target);
        let include = if of_target { include.parent().unwrap_or(include) } else { include };
        let Some(prefix) = include.parent().filter(|_| include.ends_with("include")) else { continue };
        found.extend([format!("lib/{target}"), "lib64".into(), "lib".into(), "share".into()].map(|lib| prefix.join(lib).join("pkgconfig")));
    }
    found
}

/// The libraries of the system. The first file with a name counts, as for pkg-config.
pub(super) fn packages(includes: &[PathBuf], target: &str) -> Vec<Package> {
    let mut found: BTreeMap<String, Package> = BTreeMap::new();
    for folder in folders(includes, target) {
        for file in files::entries(&folder, |name| name.ends_with(".pc") && !name.ends_with("-uninstalled.pc")) {
            let name = files::name(&file).trim_end_matches(".pc").to_string();
            if found.contains_key(&name) {
                continue;
            }
            // Another library still counts if this file cannot be read.
            match files::text(&file) {
                Ok(text) => drop(found.insert(name.clone(), parse(&name, &folder, &text))),
                Err(e) => eprintln!("{e:#}"),
            }
        }
    }
    found.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(text: &str) -> Package {
        parse("shop", Path::new("/usr/lib/pkgconfig"), text)
    }

    #[test]
    fn the_fields_of_a_package_are_read_with_their_variables() {
        let text = "# made by hand\nprefix=/usr\nincludedir=${prefix}/include\nlibdir = ${prefix}/lib\n\nName: Shop\nURL: https://shop.example\nVersion: 2.1\nRequires: zlib\nLibs: -L${libdir} -lshop -lm\nCflags: -DX=1 -I${includedir}/shop-2 \\\n  \"-I${libdir}/shop 2/include\" -Irelative\nLibs.private: -lz\n";
        let found = package(text);
        assert_eq!((found.version.as_str(), found.url.as_deref()), ("2.1", Some("https://shop.example")));
        assert_eq!(found.includes, ["/usr/include/shop-2", "/usr/lib/shop 2/include"].map(PathBuf::from));
        assert_eq!(found.links, ["shop", "m"]);
    }

    #[test]
    fn a_package_without_options_names_its_folder_of_headers() {
        assert_eq!(package("includedir=/usr/include\nVersion: 1\nCflags:\n").includes, [PathBuf::from("/usr/include")]);
        assert_eq!(package("prefix=${pcfiledir}/../..\nincludedir=${prefix}/include\n").includes, [PathBuf::from("/usr/lib/pkgconfig/../../include")]);
        assert_eq!(package("Version: ${unknown}1\nCflags: -I${none}\nLibs: ${open\n"), Package { name: "shop".into(), version: "1".into(), ..Default::default() });
    }

    #[test]
    fn the_files_lie_beside_the_folder_of_headers() {
        let found = folders(&["/usr/include/mips-linux-gnu", "/opt/a/include", "/w/src"].map(PathBuf::from), "mips-linux-gnu");
        let expected = ["/usr/lib/mips-linux-gnu", "/usr/lib64", "/usr/lib", "/usr/share", "/opt/a/lib/mips-linux-gnu", "/opt/a/lib64", "/opt/a/lib", "/opt/a/share"];
        assert_eq!(found, expected.map(|folder| Path::new(folder).join("pkgconfig")));
    }
}
