//! The crates whose names a crate gives out as its own, such as `clap` with the names of `clap_builder`. The root file
//! of a crate says so with `pub use`.

use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use toml::Table;

use crate::files;

/// Those of the crates `used` whose names the crate in `folder` passes on. None if it has no root file to read.
pub(super) fn of(folder: &Path, used: &[&str]) -> Option<Vec<String>> {
    let manifest: Table = files::text(&folder.join("Cargo.toml")).ok()?.parse().ok()?;
    let root = manifest.get("lib").and_then(|lib| lib.get("path")?.as_str()).unwrap_or("src/lib.rs");
    let text = files::text(&folder.join(root)).ok()?;
    Some(used.iter().filter(|name| passes_on(&text, name)).map(|name| name.to_string()).collect())
}

fn passes_on(text: &str, package: &str) -> bool {
    static PUBLIC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\s*pub\s+(?:use\s+(?:::)?|extern\s+crate\s+)(\w+)\s*(?:::|;|\bas\b)").expect("the pattern is valid"));
    let name = package.replace('-', "_");
    PUBLIC.captures_iter(text).any(|found| found.get(1).is_some_and(|found| found.as_str() == name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn a_crate_passes_on_what_its_root_uses_in_public() {
        let at = Folder::new("scratchcrew-passed-on");
        let used = ["one-core", "two", "three", "four"];
        assert_eq!(of(&at.0, &used), None);
        at.file("Cargo.toml", "[package]\nname = \"x\"\n");
        at.file(
            "src/lib.rs",
            "pub use one_core::*;\n    pub use ::two::{A, B};\npub extern crate three as other;\nuse four::C;\n// pub use four::C;\npub(crate) use four::D;\npub use fourth::E;\n",
        );
        assert_eq!(of(&at.0, &used).unwrap(), ["one-core", "two", "three"]);
        at.file("Cargo.toml", "[package]\nname = \"x\"\n[lib]\npath = \"root.rs\"\n");
        at.file("root.rs", "pub use four;\npub fn own() {}\n");
        assert_eq!(of(&at.0, &used).unwrap(), ["four"]);
    }
}
