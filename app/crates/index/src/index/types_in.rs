//! The names in the files of a library that the index does not hold. The lookup asks which library can define a name
//! before it indexes one, so a name in a file that defines no type must not count as one.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::copy;
use super::provider::Library;

/// The most bytes of one library that a look reads.
const MOST_READ: u64 = 64 * 1024 * 1024;

/// True if the sources or the compiled files of a library have a type of this name. In an archive, a type is in a file
/// of its own name in some languages. A library of .NET has a table of its types.
pub(super) fn has_type(library: &Library, name: &str) -> bool {
    !name.is_empty() && files(library).iter().filter(|file| file.is_file()).any(|file| in_archive(library, file, name).unwrap_or_else(|| in_file(file, name)))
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

/// How often the files that the index would take from a library have the name.
pub(super) fn words(library: &Library, tree: &Path, name: &str) -> usize {
    let mut left = MOST_READ;
    let mut total = 0;
    for path in files(library) {
        let path = tree.join(path);
        if path.is_dir() {
            for file in copy::files_of(library, &path) {
                let bytes = read(&file);
                left = left.saturating_sub(bytes.len() as u64);
                total += count(&bytes, name);
                if left == 0 {
                    break;
                }
            }
        } else {
            total += in_entries(library, &path, name).unwrap_or_else(|| count(&read(&path), name));
        }
    }
    total
}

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
    use super::*;
    use scratchcrew_testing::Folder;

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
    fn a_name_counts_as_a_whole_word_in_the_files_that_the_index_takes() {
        let dir = Folder::new("scratchcrew-types");
        dir.file("lib/a.x", "def find_by; find_by_id; end\nfind_by(1)");
        dir.file("lib/b.txt", "find_by");
        let library = Library { source: Some(dir.join("lib")), include: vec![".x".into()], ..Library::default() };
        assert_eq!((words(&library, &dir.0, "find_by"), words(&library, &dir.0, "find")), (2, 0));
        assert!(!has_type(&library, "find_by"));
    }
}
