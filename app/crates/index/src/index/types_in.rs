//! The names in the files of a library that the index does not hold. The lookup asks which library can define a name
//! before it indexes one, so a file that only has the name must not count as one that defines it.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use scratchcrew_base::closed_folders;

use super::provider::Library;
use super::{copy, word};

/// The most bytes of one library that a look reads.
const MOST_READ: u64 = 64 * 1024 * 1024;

/// What the files of a library say about a name.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Found {
    /// It has a type of this name, or a line that declares the name.
    pub is_declared: bool,
    /// How often its files have the name.
    pub places: usize,
    /// The look saw all files, so a name without a place is not there.
    pub is_whole: bool,
}

/// Looks for the name in the files that the index would take from a library. In an archive, a type is in a file of its
/// own name in some languages. A library of .NET has a table of its types. To count the places in an archive takes
/// long, so only `with_archives` does it.
pub(super) fn look(library: &Library, tree: &Path, name: &str, with_archives: bool) -> Found {
    let files: Vec<PathBuf> = files(library).into_iter().map(|file| tree.join(file)).collect();
    let mut found = Found { is_whole: !files.is_empty() && files.iter().all(|file| file.exists() && !closed_folders::is_closed(file)), ..Found::default() };
    if name.is_empty() {
        return found;
    }
    let mut left = MOST_READ;
    for file in &files {
        if file.is_dir() {
            in_folder(library, file, name, &mut left, &mut found);
        } else if file.is_file() {
            let is_archived = in_archive(library, file, name);
            found.is_declared |= is_archived.unwrap_or_else(|| in_file(file, name));
            if with_archives {
                found.places += in_entries(library, file, name).unwrap_or_else(|| count(&read(file), name));
            }
        }
    }
    found.is_whole &= left > 0;
    found
}

fn in_folder(library: &Library, folder: &Path, name: &str, left: &mut u64, found: &mut Found) {
    for file in copy::files_of(library, folder) {
        let bytes = read(&file);
        *left = left.saturating_sub(bytes.len() as u64);
        let places = count(&bytes, name);
        found.places += places;
        found.is_declared |= places > 0 && word::declares(&file, &String::from_utf8_lossy(&bytes), name);
        if *left == 0 {
            return;
        }
    }
}

/// A provider names one file or folder, or a list of files in JSON.
fn files(library: &Library) -> Vec<PathBuf> {
    match (&library.source, &library.fetch) {
        (Some(source), _) => vec![source.clone()],
        (None, Some(fetch)) => serde_json::from_str(fetch).unwrap_or_else(|_| vec![PathBuf::from(fetch)]),
        (None, None) => Vec::new(),
    }
}

/// Whether an archive has a file of this name with code, or None for a file that is no archive.
fn in_archive(library: &Library, file: &Path, name: &str) -> Option<bool> {
    let zip = zip::ZipArchive::new(std::fs::File::open(file).ok()?).ok()?;
    let is_type = |leaf: &str| leaf.split_once('.').is_some_and(|(stem, _)| stem == name) && (leaf.ends_with(".class") || copy::wanted_name(library, leaf));
    Some(zip.file_names().filter_map(Result::ok).any(|entry| entry.rsplit('/').next().is_some_and(is_type)))
}

fn read(file: &Path) -> Vec<u8> {
    let mut bytes = Vec::new();
    let read = std::fs::File::open(file).and_then(|open| std::io::Read::read_to_end(&mut std::io::Read::take(open, MOST_READ), &mut bytes));
    if read.is_err() { Vec::new() } else { bytes }
}

fn in_file(file: &Path, name: &str) -> bool {
    let bytes = read(file);
    match dotnet_types(&bytes) {
        Some(types) => types.contains(name),
        None => count(&bytes, name) > 0,
    }
}

/// How often the text has the name as a whole word: no letter, digit or `_` right before or after it.
fn count(text: &[u8], name: &str) -> usize {
    let word = |b: Option<&u8>| b.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
    let is_whole = |at: usize| !word(at.checked_sub(1).and_then(|before| text.get(before))) && !word(text.get(at + name.len()));
    memchr::memmem::find_iter(text, name).filter(|at| is_whole(*at)).count()
}

/// How often the files with code in an archive have the name, or None for a file that is no archive.
fn in_entries(library: &Library, file: &Path, name: &str) -> Option<usize> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(file).ok()?).ok()?;
    let (mut left, mut total) = (MOST_READ, 0);
    for at in 0..zip.len() {
        let Ok(entry) = zip.by_index(at) else { continue };
        let Ok(leaf) = entry.name().map(|name| name.rsplit('/').next().unwrap_or_default().to_string()) else { continue };
        if !entry.is_file() || !(leaf.ends_with(".class") || copy::wanted_name(library, &leaf)) {
            continue;
        }
        let mut bytes = Vec::new();
        if std::io::Read::read_to_end(&mut std::io::Read::take(entry, left), &mut bytes).is_ok() {
            left = left.saturating_sub(bytes.len() as u64);
            total += count(&bytes, name);
        }
    }
    Some(total)
}

/// The types that a compiled file of .NET defines, or None for another file. The standard ECMA-335 gives the form of
/// these tables in part II, chapter 24. The names of the types stand among all other names of the file, such as the
/// ones that it uses, and only the table tells them apart.
fn dotnet_types(bytes: &[u8]) -> Option<HashSet<&str>> {
    let root = bytes.get(memchr::memmem::find(bytes, b"BSJB")?..)?;
    let (tables, strings) = (stream(root, b"#~\0")?, stream(root, b"#Strings\0")?);
    let sizes = *tables.get(6)?;
    let text = if sizes & 1 > 0 { 4 } else { 2 };
    let guid = if sizes & 2 > 0 { 4 } else { 2 };
    let valid = u64::from_le_bytes(tables.get(8..16)?.try_into().ok()?);
    let (mut rows, mut at) = ([0usize; 64], 24);
    for (table, count) in rows.iter_mut().enumerate() {
        if valid >> table & 1 > 0 {
            *count = number(tables, at, 4)?;
            at += 4;
        }
    }
    let [module, uses, types, _, fields, _, methods, ..] = rows;
    let of = |table: usize| rows.get(table).copied().unwrap_or_default();
    // An index into one of several tables keeps some bits for the choice of the table.
    let index = |tables: &[usize], bits: u32| if tables.iter().any(|count| *count >= 1 << (16 - bits)) { 4 } else { 2 };
    let first = at + module * (2 + text + 3 * guid) + uses * (index(&[module, of(0x1a), of(0x23), uses], 2) + 2 * text);
    let row = 4 + 2 * text + index(&[types, uses, of(0x1b)], 2) + index(&[fields], 0) + index(&[methods], 0);
    let name = |at: usize| {
        let name = strings.get(number(tables, first + at * row + 4, text)?..)?;
        let name = std::str::from_utf8(name.split(|byte| *byte == 0).next()?).ok()?;
        // A type with parameters has their number at its end.
        Some(name.split('`').next().unwrap_or(name))
    };
    Some((0..types).filter_map(name).collect())
}

fn number(bytes: &[u8], at: usize, size: usize) -> Option<usize> {
    Some(bytes.get(at..at + size)?.iter().rev().fold(0, |sum, byte| sum << 8 | usize::from(*byte)))
}

/// One part of the tables of a file of .NET.
fn stream<'a>(root: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    let mut at = 16 + number(root, 12, 4)?;
    let count = number(root, at + 2, 2)?;
    at += 4;
    for _ in 0..count {
        let (start, size) = (number(root, at, 4)?, number(root, at + 4, 4)?);
        let rest = root.get(at + 8..)?;
        if rest.starts_with(name) {
            return root.get(start..start.checked_add(size)?);
        }
        let length = rest.iter().position(|byte| *byte == 0)? + 1;
        at += 8 + length.next_multiple_of(4);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::names;
    use super::*;
    use scratchcrew_testing::Folder;

    fn has_type(library: &Library, name: &str) -> bool {
        look(library, Path::new(""), name, false).is_declared
    }

    /// The tables of a file of .NET that defines these types and uses these other ones.
    fn dotnet(types: &[&str], uses: &[&str]) -> Vec<u8> {
        let mut strings = vec![0u8];
        let mut place = |name: &str| {
            let at = u16::try_from(strings.len()).unwrap();
            strings.extend(name.bytes().chain([0]));
            at.to_le_bytes()
        };
        let mut tables = vec![0, 0, 0, 0, 2, 0, 0, 1];
        tables.extend(0b111u64.to_le_bytes());
        tables.extend([0; 8]);
        for rows in [1, uses.len(), types.len()] {
            tables.extend(u32::try_from(rows).unwrap().to_le_bytes());
        }
        tables.extend([0; 10]);
        for name in uses {
            tables.extend([[0, 0], place(name), place("Some.Space")].concat());
        }
        for name in types {
            tables.extend([vec![0; 4], place(name).to_vec(), place("Own.Space").to_vec(), vec![0; 6]].concat());
        }
        let mut file = b"MZ\0\0BSJB\x01\0\x01\0\0\0\0\0\x04\0\0\0v4.0\0\0\x02\0".to_vec();
        let first = 24 + 12 + 20;
        let word = |number: usize| u32::try_from(number).unwrap().to_le_bytes();
        for (name, start, size) in [(&b"#~\0\0"[..], first, tables.len()), (b"#Strings\0\0\0\0", first + tables.len(), strings.len())] {
            file.extend([&word(start)[..], &word(size), name].concat());
        }
        [file, tables, strings].concat()
    }

    #[test]
    fn only_the_names_of_types_count() {
        let dir = Folder::new("scratchcrew-types");
        let dll = dir.join("Polly.Core.dll");
        std::fs::write(&dll, dotnet(&["<Module>", "ResiliencePipelineBuilder", "RetryStrategyOptions`1"], &["Attribute", "netstandard"])).unwrap();
        let jar = dir.join("lib.jar");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&jar).unwrap());
        for name in ["io/demo/Widget.class", "io/demo/Gadget.java", "META-INF/spring.factories", "META-INF/LICENSE.txt"] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        }
        zip.finish().unwrap();
        let library = Library { fetch: Some(serde_json::to_string(&[&dll, &jar]).unwrap()), include: vec![".java".into()], ..Library::default() };
        for name in ["ResiliencePipelineBuilder", "RetryStrategyOptions", "Widget", "Gadget"] {
            assert!(has_type(&library, name), "{name}");
        }
        for name in ["Resilience", "Attribute", "netstandard", "Own", "Polly", "spring", "LICENSE", "demo", ""] {
            assert!(!has_type(&library, name), "{name}");
        }
        assert!(has_type(&Library { fetch: Some(jar.display().to_string()), ..Library::default() }, "Widget"));
        // A file that ends too early.
        for length in 0..200 {
            let cut: Vec<u8> = dotnet(&["Some"], &[]).into_iter().take(length).collect();
            assert!(dotnet_types(&cut).is_none_or(|types| !types.contains("Other")));
        }
    }

    #[test]
    fn a_folder_tells_a_declaration_from_other_places_of_the_name() {
        let dir = Folder::new("scratchcrew-types");
        dir.file("lib/a.x", "def find_by; find_by_id; end\nfind_by(1)\nother.call_it(2)");
        dir.file("lib/b.txt", "find_by\ndef left_out");
        dir.file("lib/c.md", "def told");
        let library = Library { source: Some("lib".into()), include: vec![".x".into(), ".md".into()], ..Library::default() };
        let of = |name: &str| {
            let found = look(&library, &dir.0, name, false);
            assert!(found.is_whole, "{name}");
            (found.is_declared, found.places)
        };
        assert_eq!((of("find_by"), of("call_it"), of("told")), ((true, 2), (false, 1), (false, 1)));
        assert_eq!((of("find"), of("left_out"), of("")), ((false, 0), (false, 0), (false, 0)));
    }

    #[test]
    fn a_folder_of_each_language_tells_what_it_declares() {
        for (file, code, declared, used) in [
            ("binc.go", "type (\n\tBincHandle struct {\n)\nfunc (h *BincHandle) Name() string { return other(h) }", ["BincHandle", "Name"], "other"),
            ("json.go", "type Handle struct {\n\tkeys Keys\n}\nvar Default Handle = open()", ["Handle", "Default"], "open"),
            ("lib/pool.rb", "class Pool\n  LIMIT = 3\n  def self.open(url)\n    connect(url)", ["LIMIT", "open"], "connect"),
            ("lib/row.rb", "class Row\n  def save!(now)\n    done(now)\n  end\n  def ==(other)\n    other.id\n", [names::stem("save!"), names::stem("==")], "done"),
            ("vec.hpp", "struct Vec {\n  Vec operator+(const Vec& other) const;\n  void swap(Vec& other) { cut(1); }", [names::stem("operator+"), "swap"], "cut"),
            ("src/lib.rs", "pub struct Leaf<T> {\n}\nimpl Leaf {\n    pub fn grow(&self) { cut(1); }", ["Leaf", "grow"], "cut"),
            ("src/Client.php", "final class Client extends Base\n{\n    public function send($a) { $this->log($a); }", ["Client", "send"], "log"),
            ("core.py", "class Engine:\n    async def begin(self):\n        self.close()", ["Engine", "begin"], "close"),
            ("init.lua", "function M.trim(s)\n  return strip(s)\nend\nlocal pattern = 1", ["trim", "pattern"], "strip"),
            ("index.d.ts", "export declare function debounce(a: number): void;\nexport interface Options {\n  wait: Delay", ["debounce", "Options"], "Delay"),
        ] {
            let dir = Folder::new("scratchcrew-types");
            dir.file(file, code);
            let library = Library { source: Some(dir.0.clone()), include: vec![file.split_once('.').map(|(_, end)| format!(".{end}")).unwrap()], ..Library::default() };
            for name in declared {
                assert!(has_type(&library, name), "{file}: {name}");
            }
            let found = look(&library, &dir.0, used, false);
            assert_eq!((found.is_declared, found.places), (false, 1), "{file}: {used}");
        }
    }

    #[test]
    fn a_library_without_its_files_proves_nothing() {
        let dir = Folder::new("scratchcrew-types");
        for library in [Library::default(), Library { source: Some(dir.join("gone")), ..Library::default() }] {
            assert_eq!(look(&library, &dir.0, "name", true), Found::default());
        }
    }
}
