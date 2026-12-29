//! The packages whose names a package gives out as its own, such as `vue` with the names of `@vue/runtime-dom`. This
//! module owns the rule: the main entry decides, with the files of the package that it leads to. A type that only
//! uses a name of another package does not pass it on.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use super::types;
use crate::files;

/// The most files of one package that count.
const MOST: usize = 400;

/// `export * from 'x'`, `export * as X from 'x'` and `export { X } from 'x'`.
static EXPORT_FROM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\bexport\s*(?:type\s*)?(?:\*(?:\s*as\s+[\w$]+)?|\{[^}]*\})\s*from\s*["']([^"']+)["']"#).expect("the pattern is valid"));
/// The names of an import, and where they come from.
static IMPORT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\bimport\s*([^;"'()=]*?)\s*from\s*["']([^"']+)["']"#).expect("the pattern is valid"));
/// The names of an export without a place, or its only name.
static EXPORT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bexport\s*(?:(?:type\s*)?\{([^}]*)\}|(?:default|=)\s*([\w$]+)\s*(?:;|\n|$))").expect("the pattern is valid"));
/// The same in the form of CommonJS, as people and compilers write it.
static REQUIRED: LazyLock<Regex> = LazyLock::new(|| {
    let whole = r#"\bmodule\.exports\s*=\s*require\(\s*["']([^"']+)["']\s*\)\s*(?:;|\n|$)"#;
    let copied = r#"\b__(?:exportStar|reExport)\([^()]*\brequire\(\s*["']([^"']+)["']\s*\)"#;
    Regex::new(&format!("{whole}|{copied}")).expect("the pattern is valid")
});

/// Those of `used` whose names the package in `folder` passes on. None if the package has no entry to read.
pub(super) fn of(folder: &Path, used: &BTreeSet<&String>) -> Option<Vec<String>> {
    let mut todo: Vec<PathBuf> = vec![types::main_file(folder)?];
    let (mut seen, mut found) = (HashSet::new(), BTreeSet::new());
    while let Some(file) = todo.pop() {
        if seen.len() == MOST || !seen.insert(file.clone()) {
            continue;
        }
        let Ok(text) = files::text(&file) else { continue };
        for place in places(&without_comments(&text)) {
            if place.starts_with('.') {
                todo.extend(file.parent().and_then(|folder| types::file_at(&folder.join(&place))));
            } else {
                found.extend(used.iter().find(|name| place.strip_prefix(name.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))).map(|name| name.to_string()));
            }
        }
    }
    Some(found.into_iter().collect())
}

/// The places from which a file takes names that it exports.
fn places(text: &str) -> BTreeSet<String> {
    let mut imported: BTreeMap<&str, &str> = BTreeMap::new();
    for found in IMPORT.captures_iter(text) {
        let (Some(names), Some(place)) = (found.get(1), found.get(2)) else { continue };
        imported.extend(own_names(names.as_str()).map(|name| (name, place.as_str())));
    }
    // An export with a place names nothing of this file.
    let own = EXPORT_FROM.replace_all(text, "");
    let exported = EXPORT.captures_iter(&own).filter_map(|found| Some(found.get(1).or(found.get(2))?.as_str().to_string())).collect::<Vec<_>>();
    let listed = exported.iter().flat_map(|names| names.split(',')).filter_map(|name| imported.get(name.trim().trim_start_matches("type ").split_whitespace().next()?).copied());
    let direct = EXPORT_FROM.captures_iter(text).filter_map(|found| found.get(1));
    let required = REQUIRED.captures_iter(text).filter_map(|found| found.get(1).or(found.get(2)));
    direct.chain(required).map(|place| place.as_str()).chain(listed).map(String::from).collect()
}

/// The names that an import gives to its file, such as `B`, `c` and `D` for `B, { a as c, type D }`.
fn own_names(names: &str) -> impl Iterator<Item = &str> {
    names.split([',', '{', '}']).filter_map(|name| name.split_whitespace().next_back())
}

/// The text without its comments. A comment often shows an import as an example.
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['/', '"', '\'', '`']) {
        let (before, from) = rest.split_at(at);
        out.push_str(before);
        let length = if from.starts_with("/*") {
            from.find("*/").map_or(from.len(), |end| end + 2)
        } else if from.starts_with("//") {
            from.find('\n').unwrap_or(from.len())
        } else {
            let length = if from.starts_with('/') { 1 } else { quoted(from) };
            out.push_str(from.get(..length).unwrap_or(from));
            length
        };
        rest = from.get(length..).unwrap_or_default();
    }
    out + rest
}

/// The length of the text in quotes at the start. A quote that does not close in its line is none.
fn quoted(text: &str) -> usize {
    let Some(quote) = text.chars().next() else { return 0 };
    let mut is_escaped = false;
    for (at, c) in text.char_indices().skip(1) {
        match c {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            '\n' if quote != '`' => return 1,
            _ if c == quote => return at + 1,
            _ => {}
        }
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    fn passed_on(manifest: &str, more: &[(&str, &str)]) -> Option<Vec<String>> {
        let at = Folder::new("scratchcrew-passed-on");
        at.file("package.json", manifest);
        for (name, text) in more {
            at.file(name, text);
        }
        let used: Vec<String> = ["one", "@scope/two", "three"].map(String::from).to_vec();
        of(&at.0, &used.iter().collect())
    }

    #[test]
    fn a_package_passes_on_what_its_main_entry_exports() {
        for (text, wanted) in [
            ("export * from 'one';\nexport declare function own(): void;", vec!["one"]),
            ("export * as Two from \"@scope/two\"; export type { A } from 'three/sub'", vec!["@scope/two", "three"]),
            ("import * as two from '@scope/two';\nimport { a as b, type C } from 'one';\nexport { two as Two, own };", vec!["@scope/two"]),
            ("import { a as b } from 'one';\nexport { own, b as c };", vec!["one"]),
            ("import One from 'one'\nexport default One", vec!["one"]),
            ("module.exports = require('one')", vec!["one"]),
            ("__exportStar(require(\"one\"), exports);\n__reExport(own_exports, require('three'), module.exports);", vec!["one", "three"]),
            // It uses these names and gives none of them out.
            ("import * as React from 'one';\nexport interface Props { a: React.Node }\nexport declare const Own: React.FC<Props>;", vec![]),
            ("/** @example\n * export * from 'one'; */\n// export * from 'three'\nexport const own = 'export * from \\'one\\'';", vec![]),
            ("const one = require('one'); module.exports = function own() { return one() }", vec![]),
            ("export * from 'onelike'; export * from 'node:fs';", vec![]),
        ] {
            assert_eq!(passed_on(r#"{"types": "main.d.ts"}"#, &[("main.d.ts", text)]).unwrap(), wanted, "{text}");
        }
    }

    /// The forms of well-known packages. The names of `used` stand for the packages that each of them uses.
    #[test]
    fn a_package_brings_what_it_gives_out_and_not_what_it_uses() {
        let dialog = "import * as one from 'one';\nimport * as React from 'three';\ndeclare const createDialogScope: one.CreateScope;\ninterface DialogProps { open?: boolean }\ndeclare const Dialog: React.FC<DialogProps>;\nexport { type DialogProps, Dialog, createDialogScope };";
        let toolkit = "import { UnknownAction } from 'one';\nexport * from 'one';\nimport { Selector } from '@scope/two';\nexport { createSelector } from '@scope/two';\nimport { ThunkAction } from 'three';\nexport declare function configureStore(): ThunkAction;";
        for (package, manifest, files, wanted) in [
            // Only types of its own: `@radix-ui/react-dialog`.
            (
                "dialog",
                r#"{"types": "./dist/index.d.ts", "exports": {".": {"import": {"types": "./dist/index.d.mts", "default": "./dist/index.mjs"}}}}"#,
                vec![("dist/index.d.mts", dialog)],
                vec![],
            ),
            // Its code uses a runtime: `date-fns`.
            (
                "dates",
                r#"{"main": "index.js", "typings": "typings.d.ts"}"#,
                vec![("typings.d.ts", "declare module 'dates' { export function add(): Date }"), ("index.js", "var _x = require('one/helpers/interop'); exports.add = add;")],
                vec![],
            ),
            // One function of its own, and all names of another package: `vue`.
            (
                "view",
                r#"{"types": "dist/view.d.ts", "exports": {".": {"import": {"types": "./dist/view.d.mts"}}}}"#,
                vec![("dist/view.d.mts", "import { Options } from 'one';\nexport * from '@scope/two';\nexport declare function compile(options: Options): void;")],
                vec!["@scope/two"],
            ),
            // Nothing of its own: `radix-ui` with types, and `d3` without.
            (
                "parts",
                r#"{"exports": {".": {"import": "./dist/index.mjs"}}}"#,
                vec![("dist/index.d.mts", "export * as One from 'one';\nexport * as Two from '@scope/two';"), ("dist/index.mjs", "")],
                vec!["@scope/two", "one"],
            ),
            (
                "charts",
                r#"{"exports": {"umd": "./dist/charts.js", "default": "./src/index.js"}}"#,
                vec![("src/index.js", "export * from \"one\";\nexport * from \"three\";"), ("dist/charts.js", "")],
                vec!["one", "three"],
            ),
            // Much of its own, and names of two of its three packages: `@reduxjs/toolkit`.
            ("toolkit", r#"{"types": "dist/index.d.ts"}"#, vec![("dist/index.d.ts", toolkit)], vec!["@scope/two", "one"]),
        ] {
            assert_eq!(passed_on(manifest, &files).unwrap(), wanted, "{package}");
        }
    }

    #[test]
    fn the_rule_follows_the_files_of_the_package() {
        let files = [
            ("dist/index.mjs", "export * from './parts/a.mjs'; export * from './gone'"),
            ("dist/parts/a.mjs", "export * from '../index.mjs'; export * from 'one'"),
            ("dist/other.mjs", "export * from 'three'"),
        ];
        assert_eq!(passed_on(r#"{"exports": {".": {"import": "./dist/index.mjs"}, "./other": "./dist/other.mjs"}}"#, &files).unwrap(), ["one"]);
        assert_eq!(passed_on(r#"{"main": "dist"}"#, &[("dist/index.js", "module.exports = require('one');")]).unwrap(), ["one"]);
        assert_eq!(passed_on("{}", &[("readme.md", "")]), None);
    }
}
