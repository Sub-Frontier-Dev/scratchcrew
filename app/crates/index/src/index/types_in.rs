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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Look {
    /// `is_declared`: it has a type of this name, or a line that declares the name. `places`: how often it has the name.
    Holds {
        is_declared: bool,
        places: usize,
    },
    Lacks,
    /// The look did not see all of its code, such as one that the provider still downloads. So it can have the name.
    Unknown,
}

/// Looks for the name in the files that the index would take from a library. In an archive, a type is in a file of its
/// own name in some languages. A library of .NET has a table of its types. To count the places in an archive takes
/// long, so only `with_archives` does it.
pub(super) fn look(library: &Library, tree: &Path, name: &str, with_archives: bool) -> Look {
    look_up_to(MOST_READ, library, tree, name, with_archives)
}

fn look_up_to(most: u64, library: &Library, tree: &Path, name: &str, with_archives: bool) -> Look {
    if name.is_empty() {
        return Look::Lacks;
    }
    let files: Vec<PathBuf> = files(library).into_iter().map(|file| tree.join(file)).collect();
    let mut seen = Seen { is_declared: false, places: 0, is_whole: !files.is_empty(), left: most };
    for file in &files {
        if closed_folders::is_closed(file) {
            seen.is_whole = false;
        } else if file.is_dir() {
            seen.folder(library, file, name);
        } else {
            seen.file(library, file, name, with_archives);
        }
    }
    match seen {
        Seen { is_declared: true, places, .. } => Look::Holds { is_declared: true, places },
        Seen { is_whole: false, .. } => Look::Unknown,
        Seen { places: 0, .. } => Look::Lacks,
        Seen { places, .. } => Look::Holds { is_declared: false, places },
    }
}

/// What a look saw until now.
struct Seen {
    is_declared: bool,
    places: usize,
    /// False once something could not be read.
    is_whole: bool,
    /// The bytes that it may still read.
    left: u64,
}

impl Seen {
    fn read(&mut self, from: std::io::Result<impl std::io::Read>) -> Vec<u8> {
        let mut bytes = Vec::new();
        // One more byte tells a file that ends here from a longer one.
        let read = from.and_then(|from| std::io::Read::read_to_end(&mut std::io::Read::take(from, self.left + 1), &mut bytes));
        let size = bytes.len() as u64;
        self.is_whole &= read.is_ok() && size <= self.left;
        self.left = self.left.saturating_sub(size);
        bytes
    }

    fn folder(&mut self, library: &Library, folder: &Path, name: &str) {
        for file in copy::files_of(library, folder) {
            let bytes = self.read(std::fs::File::open(&file));
            let places = count(&bytes, name);
            self.places += places;
            self.is_declared |= places > 0 && word::declares(&file, &String::from_utf8_lossy(&bytes), name);
            if self.left == 0 && !self.is_whole {
                return;
            }
        }
    }

    fn file(&mut self, library: &Library, file: &Path, name: &str, with_archives: bool) {
        if let Some(zip) = std::fs::File::open(file).ok().and_then(|open| zip::ZipArchive::new(open).ok()) {
            return self.archive(zip, library, name, with_archives);
        }
        let bytes = self.read(std::fs::File::open(file));
        let places = count(&bytes, name);
        match dotnet_types(&bytes) {
            Some(types) => {
                self.is_declared |= types.contains(name);
                self.places += places;
            }
            None => {
                self.is_declared |= places > 0;
                // A damaged archive, or one of another kind, hides its names.
                self.is_whole &= !bytes.starts_with(b"PK") && std::str::from_utf8(&bytes).is_ok();
            }
        }
    }

    fn archive(&mut self, mut zip: zip::ZipArchive<std::fs::File>, library: &Library, name: &str, with_archives: bool) {
        for entry in zip.file_names() {
            let Ok(entry) = entry else {
                self.is_whole = false;
                continue;
            };
            let leaf = entry.rsplit('/').next().unwrap_or_default();
            self.is_declared |= has_code(library, leaf) && leaf.split_once('.').is_some_and(|(stem, _)| stem == name);
        }
        for at in 0..if with_archives { zip.len() } else { 0 } {
            let Ok(entry) = zip.by_index(at) else {
                self.is_whole = false;
                continue;
            };
            let is_code = entry.name().is_ok_and(|name| has_code(library, name.rsplit('/').next().unwrap_or_default()));
            if entry.is_file() && is_code {
                let bytes = self.read(Ok(entry));
                self.places += count(&bytes, name);
            }
        }
    }
}

/// True for a file of an archive that the index would take.
fn has_code(library: &Library, leaf: &str) -> bool {
    leaf.ends_with(".class") || copy::wanted_name(library, leaf)
}

/// A provider names one file or folder, or a list of files in JSON. Another key names no file, and only the provider can
/// read it.
fn files(library: &Library) -> Vec<PathBuf> {
    match (&library.source, &library.fetch) {
        (Some(source), _) => vec![source.clone()],
        (None, Some(fetch)) => serde_json::from_str(fetch).unwrap_or_else(|_| vec![PathBuf::from(fetch)]),
        (None, None) => Vec::new(),
    }
}

/// How often the text has the name as a whole word: no letter, digit or `_` right before or after it.
fn count(text: &[u8], name: &str) -> usize {
    let word = |b: Option<&u8>| b.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
    let is_whole = |at: usize| !word(at.checked_sub(1).and_then(|before| text.get(before))) && !word(text.get(at + name.len()));
    memchr::memmem::find_iter(text, name).filter(|at| is_whole(*at)).count()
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
        matches!(look(library, Path::new(""), name, false), Look::Holds { is_declared: true, .. })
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
        let of = |name: &str| match look(&library, &dir.0, name, false) {
            Look::Holds { is_declared, places } => (is_declared, places),
            Look::Lacks => (false, 0),
            Look::Unknown => panic!("{name}"),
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
            assert_eq!(look(&library, &dir.0, used, false), Look::Holds { is_declared: false, places: 1 }, "{file}: {used}");
        }
    }

    #[test]
    fn a_library_without_its_files_proves_nothing() {
        let dir = Folder::new("scratchcrew-types");
        for library in [Library::default(), Library { source: Some(dir.join("gone")), ..Library::default() }] {
            assert_eq!(look(&library, &dir.0, "name", true), Look::Unknown);
        }
    }

    #[test]
    fn a_library_that_the_look_cannot_read_whole_can_have_the_name() {
        let dir = Folder::new("scratchcrew-types");
        dir.file("code/a.x", "class Other");
        dir.file("text.x", "class Other");
        dir.file("broken.jar", "PK\u{3}\u{4} class Other");
        std::fs::write(dir.join("packed.tgz"), [0x1f, 0x8b, 8, 0, 0xff, 0xfe]).unwrap();
        let fetch = |key: &str| Library { fetch: Some(key.into()), ..Library::default() };
        let code = Library { source: Some(dir.join("code")), include: vec![".x".into()], ..Library::default() };
        for with_archives in [false, true] {
            let seen = |library: &Library, most: u64| look_up_to(most, library, &dir.0, "Deep", with_archives);
            for key in [r#"{"archive":"/cache/deep.zip"}"#, "deep@1.0", "[]", "broken.jar", "packed.tgz", r#"["text.x","gone.x"]"#] {
                assert_eq!(seen(&fetch(key), MOST_READ), Look::Unknown, "{key}");
            }
            for library in [&code, &fetch("text.x"), &fetch(r#"["text.x"]"#)] {
                assert_eq!((seen(library, 11), seen(library, 10)), (Look::Lacks, Look::Unknown), "the text has 11 bytes");
            }
        }
    }
}
