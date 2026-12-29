//! Whether the type files of a package describe its code. If they do, the index takes only them, because they
//! are short and complete. This module owns the rule. The proof comes from the package itself: its main entry in
//! `package.json` needs a type file that exists and leads somewhere. Many packages open internal files as further
//! entries and give them no types, so those count only if there is no main entry.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;
use serde_json::Value;

use crate::files;

/// The fields of a `package.json` that name the entries of the package and their types.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Entries {
    main: Option<Value>,
    types: Option<Value>,
    typings: Option<Value>,
    exports: Option<Value>,
    /// For each range of versions of TypeScript, the places of the type files for a path in the package.
    types_versions: Option<BTreeMap<String, BTreeMap<String, Vec<String>>>>,
}

/// What an entry of `exports` names under all of its conditions.
#[derive(Default)]
struct Targets<'a> {
    types: Vec<&'a str>,
    code: Vec<&'a str>,
}

impl<'a> Targets<'a> {
    fn add(&mut self, value: &'a Value, are_types: bool) {
        match value {
            Value::String(path) if are_types || is_types(path) => self.types.push(path),
            Value::String(path) if CODE.iter().any(|end| path.ends_with(end)) => self.code.push(path),
            Value::Array(all) => all.iter().for_each(|one| self.add(one, are_types)),
            // A condition for one version of TypeScript has the form `types@>=5`.
            Value::Object(conditions) => conditions.iter().for_each(|(name, value)| self.add(value, are_types || name == "types" || name.starts_with("types@"))),
            Value::String(_) | Value::Null | Value::Bool(_) | Value::Number(_) => {}
        }
    }
}

/// The ends of code files, each with the end of the type file beside it.
const BESIDE: [(&str, &str); 8] =
    [(".mjs", ".d.mts"), (".cjs", ".d.cts"), (".js", ".d.ts"), (".jsx", ".d.ts"), (".mts", ".d.mts"), (".cts", ".d.cts"), (".ts", ".d.ts"), (".tsx", ".d.ts")];
const CODE: [&str; 8] = [".mjs", ".cjs", ".js", ".jsx", ".mts", ".cts", ".ts", ".tsx"];

pub(super) fn is_types(path: &str) -> bool {
    [".d.ts", ".d.mts", ".d.cts"].iter().any(|end| path.ends_with(end))
}

/// The package in its folder.
struct Package<'a> {
    folder: &'a Path,
    entries: Entries,
}

/// True if the type files of the package in `folder` describe the code that it gives to other packages.
pub(super) fn describe_the_code(folder: &Path) -> bool {
    // A field of another form than npm writes hides the entries, so the usual places count.
    let entries: Entries = files::text(&folder.join("package.json")).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
    Package { folder, entries }.is_described()
}

/// The file of the main entry of the package in `folder`: its types if there are some, else its code.
pub(super) fn main_file(folder: &Path) -> Option<PathBuf> {
    let entries: Entries = files::text(&folder.join("package.json")).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
    let mut targets = Targets::default();
    match &entries.exports {
        Some(Value::Object(all)) if all.keys().any(|key| key.starts_with('.')) => all.get(".").into_iter().for_each(|value| targets.add(value, false)),
        Some(value) => targets.add(value, false),
        None => {}
    }
    let named = |field: &Option<Value>| field.as_ref().and_then(Value::as_str).map(String::from);
    let types = targets.types.into_iter().map(String::from).chain(named(&entries.types)).chain(named(&entries.typings));
    let code: Vec<String> = targets.code.into_iter().map(String::from).chain(named(&entries.main)).chain(["index".into()]).collect();
    let package = Package { folder, entries: Entries::default() };
    let of_types = types.chain(code.iter().cloned()).filter_map(|path| type_file(&package.at(&path)?)).find(|file| file.to_str().is_some_and(is_types));
    of_types.or_else(|| code.iter().find_map(|path| file_at(&package.at(path)?)))
}

/// The file for a path that a module names, with or without an end: its types, else its code.
pub(super) fn file_at(path: &Path) -> Option<PathBuf> {
    let text = path.to_str()?.trim_end_matches('/');
    let code = ["", ".js", ".mjs", ".cjs", ".jsx", "/index.js", "/index.mjs", "/index.cjs"].iter().map(|end| PathBuf::from(format!("{text}{end}")));
    type_file(path).or_else(|| code.into_iter().find(|file| file.is_file()))
}

impl Package<'_> {
    fn is_described(&self) -> bool {
        let of_exports = match &self.entries.exports {
            // The keys of `exports` are paths, or conditions of the only entry.
            Some(Value::Object(all)) if all.keys().any(|key| key.starts_with('.')) => all.iter().map(|(path, value)| (path.as_str(), value)).collect(),
            Some(value) => vec![(".", value)],
            None => Vec::new(),
        };
        let judged: Vec<(&str, bool)> = of_exports.into_iter().filter_map(|(path, value)| Some((path, self.entry(path, value)?))).collect();
        match judged.iter().find(|(path, _)| *path == ".") {
            Some((_, is_typed)) => *is_typed,
            None if judged.is_empty() => self.main(),
            None => judged.iter().filter(|(_, is_typed)| *is_typed).count() * 2 > judged.len(),
        }
    }

    /// Whether an entry of `exports` has types. None if it names no code, such as a style sheet, or if it only
    /// opens a folder, because then nothing says which files in it are for others.
    fn entry(&self, path: &str, value: &Value) -> Option<bool> {
        let mut targets = Targets::default();
        targets.add(value, false);
        if path.contains('*') {
            let folder = |target: &&str| target.split_once('*').and_then(|(before, _)| self.at(before)).is_some_and(|folder| folder.is_dir());
            return targets.types.iter().any(folder).then_some(true);
        }
        if targets.types.is_empty() && targets.code.is_empty() {
            return None;
        }
        let has_types = targets.types.iter().any(|file| self.leads(file)) || targets.code.iter().any(|file| self.has_types_beside(file));
        Some(has_types || if path == "." { self.main() } else { self.mapped(path) })
    }

    /// Whether the entry of a package without `exports` has types.
    fn main(&self) -> bool {
        let named = [&self.entries.types, &self.entries.typings].into_iter().flatten().filter_map(Value::as_str);
        let main = self.entries.main.as_ref().and_then(Value::as_str).filter(|main| !main.is_empty()).unwrap_or("index.js");
        named.into_iter().any(|file| self.leads(file) || self.mapped(file)) || self.has_types_beside(main) || self.mapped("index.d.ts")
    }

    fn has_types_beside(&self, code: &str) -> bool {
        let beside = BESIDE.iter().find_map(|(end, types)| Some(format!("{}{types}", code.strip_suffix(end)?)));
        beside.is_some_and(|file| self.leads(&file)) || self.leads(code)
    }

    /// Whether the field `typesVersions` gives a type file for this path in the package.
    fn mapped(&self, path: &str) -> bool {
        let path = path.trim_start_matches("./");
        self.entries.types_versions.iter().flat_map(BTreeMap::values).flatten().any(|(pattern, places)| {
            let middle = match pattern.split_once('*') {
                Some((before, after)) => path.strip_prefix(before).and_then(|rest| rest.strip_suffix(after)),
                None => (pattern == path).then_some(""),
            };
            middle.is_some_and(|middle| places.iter().any(|place| self.leads(&place.replacen('*', middle, 1))))
        })
    }

    /// The place of a path in the package. None outside of it.
    fn at(&self, path: &str) -> Option<PathBuf> {
        let path = Path::new(path);
        path.components().all(|part| matches!(part, Component::Normal(_) | Component::CurDir)).then(|| self.folder.join(path))
    }

    /// Whether a type file exists and does not only point at files without types.
    fn leads(&self, path: &str) -> bool {
        let Some(file) = self.at(path).and_then(|path| type_file(&path)) else { return false };
        // An unreadable file, for example a very large one, is no proof against the package.
        let Ok(text) = files::text(&file) else { return true };
        let mut others = POINTS_AT.captures_iter(&text).filter_map(|found| found.get(1)).map(|path| file.with_file_name(path.as_str())).peekable();
        others.peek().is_none() || others.any(|other| type_file(&other).is_some())
    }
}

/// The relative paths of the imports, the exports and the references of a type file. A path in the middle of a
/// line can be part of a comment.
static POINTS_AT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?m)^\s*(?:(?:import|export)\b[^;'"]*|///\s*<reference\s+path\s*=\s*)["'](\.{1,2}(?:/[^"']*)?)["']"#).expect("the pattern is valid"));

/// The type file that TypeScript takes for a path, with or without an end.
fn type_file(path: &Path) -> Option<PathBuf> {
    let text = path.to_str()?;
    // `./a.js` stands for the types beside it or for its source `a.ts`.
    let bare = BESIDE.iter().find_map(|(end, types)| {
        let stem = text.strip_suffix(end)?;
        Some([types, types.trim_start_matches(".d")].map(|end| format!("{stem}{end}")))
    });
    let ends = ["", ".d.ts", ".d.mts", ".d.cts", ".ts", ".tsx", "/index.d.ts", "/index.d.mts", "/index.d.cts"];
    let with_end = ends.iter().map(|end| format!("{}{end}", text.trim_end_matches('/')));
    let is_typed = |file: &PathBuf| file.is_file() && file.to_str().is_some_and(|name| [".ts", ".mts", ".cts", ".tsx"].iter().any(|end| name.ends_with(end)));
    bare.into_iter().flatten().chain(with_end).map(PathBuf::from).find(is_typed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exact::Exact;
    use scratchcrew_testing::Folder;
    use serde_json::json;

    fn is_described(manifest: Value, files: &[(&str, &str)]) -> bool {
        let folder = Folder::new("scratchcrew-node-types");
        for (path, text) in files {
            folder.file(path, text);
        }
        folder.file("package.json", &manifest.to_string());
        let includes = super::super::library("demo", Exact::plain("1"), &folder.0).include;
        includes == super::super::TYPES
    }

    const OWN: &str = "export declare function run(): void;";

    #[test]
    fn the_types_of_the_main_entry_describe_the_code() {
        let main = [("index.js", ""), ("index.d.ts", OWN)];
        for manifest in [
            json!({}),
            json!({"main": "index.js"}),
            json!({"types": "index.d.ts"}),
            json!({"typings": "./index.d.ts"}),
            json!({"types": "index"}),
            json!({"exports": "./index.js"}),
            json!({"typesVersions": 3}),
        ] {
            assert!(is_described(manifest.clone(), &main), "{manifest}");
        }
        let two = [
            ("a.mjs", ""),
            ("a.d.mts", OWN),
            ("b.cjs", ""),
            ("types/b.d.ts", "/** Example:\n * import x from './none' */\nexport {\n  run\n} from './deep.ts';"),
            ("of-source.d.ts", "import x from \"./kept.js\";\n"),
            ("kept.ts", OWN),
            ("types/deep.d.ts", OWN),
            ("style.css", ""),
        ];
        for manifest in [
            json!({"exports": {".": {"import": "./a.mjs"}, "./b": {"node": {"types": "./types/b.d.ts", "default": "./b.cjs"}}}}),
            json!({"exports": {".": {"types@>=5": "./a.d.mts", "import": "./a.mjs"}, "./style.css": "./style.css", "./package.json": "./package.json", "./dist/*": "./dist/*.js"}}),
            json!({"main": "a", "types": "of-source.d.ts"}),
            json!({"exports": {"./*": {"types": "./types/*.d.ts", "default": "./*.cjs"}}}),
            // An internal file that is open to others and has no types.
            json!({"exports": {".": {"types": "./a.d.mts", "import": "./a.mjs"}, "./internal/b": "./b.cjs", "./bin": "./b.cjs"}}),
            // No main entry, and types for two of three.
            json!({"exports": {"./a": "./a.mjs", "./b": {"types": "./types/b.d.ts", "default": "./b.cjs"}, "./c": "./b.cjs"}}),
            json!({"exports": {".": "./a.mjs", "./b": "./b.cjs"}, "typesVersions": {"*": {"b": ["types/b.d.ts"]}}}),
            json!({"main": "b.cjs", "types": "index.d.ts", "typesVersions": {">=4": {"*": ["none/*"]}, "*": {"index.d.ts": ["types/b.d.ts"]}}}),
        ] {
            assert!(is_described(manifest.clone(), &two), "{manifest}");
        }
    }

    #[test]
    fn a_type_file_that_says_nothing_about_an_entry_does_not_describe_the_code() {
        let files = [
            ("index.js", ""),
            ("build/run.js", ""),
            ("browser.d.ts", "import {Run} from './build/run';\ndeclare const run: ReturnType<typeof Run>;\nexport default run;"),
            ("a.d.ts", OWN),
        ];
        for manifest in [
            // It points only at a file without types.
            json!({"types": "./browser.d.ts"}),
            json!({"exports": {".": {"types": "./browser.d.ts", "import": "./index.js"}}}),
            // The file is missing, or outside of the package.
            json!({"types": "./gone.d.ts"}),
            json!({"types": "../a.d.ts"}),
            // No field names the type file, and it lies beside no entry.
            json!({"main": "index.js"}),
            // Another entry than the main one has types.
            json!({"exports": {".": "./index.js", "./a": {"types": "./a.d.ts", "import": "./build/run.js"}}}),
            // No main entry, and types for one of two.
            json!({"exports": {"./a": {"types": "./a.d.ts", "import": "./index.js"}, "./run": "./build/run.js"}, "typesVersions": {"*": {"run": ["gone.d.ts"]}}}),
        ] {
            assert!(!is_described(manifest.clone(), &files), "{manifest}");
        }
    }
}
