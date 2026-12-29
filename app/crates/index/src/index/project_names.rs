//! The names in the files of a project. This module owns the rule that a name in a build file or a lock file is a
//! name of the project. It reads these files as text and knows no format, so a name counts also in a form that no
//! provider reads, in a broken file and in one of another language. A file that cannot be read can hold each name.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use scratchcrew_base::git;
use scratchcrew_sandbox::sandbox::absolute;

use super::build_files::all_build_files;
use super::provider::BuildFiles;
use super::written_names::{bare, ends_before, fold, joined, unescaped};

/// The folder or the file by which git knows a work tree.
const GIT: &str = ".git";
/// The most bytes of one file that the search reads. Lock files of large projects have some megabytes.
const MOST_BYTES: u64 = 64 * 1024 * 1024;

/// What a person or an agent can do about a name that no registry gets.
pub const HELP: &str = "If the project uses the library, install its dependencies, or run in the repository: scratchcrew index --build. If the library is public, index its source repository, which sends its name to no registry: scratchcrew index --source https://HOST/OWNER/REPOSITORY@TAG";

/// The files that hold a name, and those that can hold it.
#[derive(Debug, Default, PartialEq)]
pub struct Stands {
    pub holders: Vec<Holder>,
}

/// A file that holds a name, or that cannot be read.
#[derive(Debug, Clone, PartialEq)]
pub struct Holder {
    /// Its path below the work tree.
    pub file: String,
    /// The build file that a pattern names: the file itself, or the one that leads to it.
    pub of: String,
    /// Why nobody knows whether it holds the name.
    pub unread: Option<String>,
}

/// The build files and lock files of a work tree, and the files that they name. Each is read once, for all names.
pub struct Texts(Vec<Read>);

struct Read {
    file: String,
    of: String,
    text: Result<Text, String>,
}

impl Texts {
    pub fn of(tree: &Path, patterns: &[BuildFiles]) -> Texts {
        let endings: BTreeSet<String> = patterns.iter().filter_map(|pattern| ending(&pattern.name)).filter(|ending| !ending.contains('*')).collect();
        let (known, unknown) = files(tree, patterns);
        let mut read: Vec<Read> = unknown.into_iter().collect();
        let mut seen: BTreeSet<PathBuf> = known.keys().cloned().collect();
        let mut todo: Vec<(PathBuf, String)> = known.into_iter().rev().collect();
        while let Some((path, of)) = todo.pop() {
            let file = path.strip_prefix(tree).unwrap_or(&path).display().to_string();
            // The index of git can name a file that is not there.
            let Some(text) = Text::read(&path).transpose() else { continue };
            for next in text.iter().flat_map(|text| text.names_files(&path, tree, &endings)) {
                if !seen.insert(next.clone()) {
                    continue;
                }
                match next.starts_with(tree) {
                    true => todo.push((next, of.clone())),
                    false => read.push(Read { file: next.display().to_string(), of: of.clone(), text: Err("it is outside of the repository".into()) }),
                }
            }
            read.push(Read { file, of, text });
        }
        Texts(read)
    }

    /// Notes a file that can hold any name, as nobody can read it.
    pub fn lack(&mut self, file: String, why: String) {
        self.0.push(Read { file, of: String::new(), text: Err(why) });
    }

    /// The files that hold `name`, and those that nobody can read.
    pub fn holding(&self, name: &str) -> Stands {
        let wanted = Wanted::new(name);
        let holds = |read: &&Read| match &read.text {
            Ok(text) => wanted.is_in(text) || wanted.is_in(&Text::of(places(&read.file).as_bytes())),
            Err(_) => true,
        };
        let holder = |read: &Read| Holder { file: read.file.clone(), of: read.of.clone(), unread: read.text.as_ref().err().cloned() };
        Stands { holders: self.0.iter().filter(holds).map(holder).collect() }
    }
}

impl Stands {
    /// Why no public registry gets the name. None if no file holds it.
    pub fn reason(&self, name: &str) -> Option<String> {
        let first = self.holders.iter().find(|holder| holder.unread.is_none()).or(self.holders.first())?;
        let place = match &first.unread {
            None => format!("{} names {name}, and nothing on this computer says that it came from the public registry", first.file),
            Some(why) => format!("{} can name {name}, but nobody can read the file: {why}", first.file),
        };
        Some(place)
    }
}

/// The build files of a work tree with the paths below it. The second part is the index of git, if git fails: then
/// nobody knows its files.
fn files(tree: &Path, patterns: &[BuildFiles]) -> (BTreeMap<PathBuf, String>, Option<Read>) {
    let of_git = if tree.join(GIT).exists() { git::tracked(tree) } else { Ok(Vec::new()) };
    let unknown = of_git.as_ref().err().map(|e| Read { file: GIT.into(), of: GIT.into(), text: Err(format!("{e:#}")) });
    let below = |path: PathBuf| (path.clone(), path.strip_prefix(tree).unwrap_or(&path).to_string_lossy().into_owned());
    (all_build_files(tree, patterns, &of_git.unwrap_or_default()).into_iter().map(below).collect(), unknown)
}

/// The names of the folders and of the file without its ending, each on a line of its own. A module of a project and
/// a package that it takes from a folder often have no other name.
fn places(file: &str) -> String {
    let file = file.rsplit_once('.').filter(|(start, _)| !start.is_empty() && !start.ends_with('/')).map_or(file, |(start, _)| start);
    file.replace('/', "\n")
}

fn ending(file: &str) -> Option<String> {
    file.rsplit_once('.').map(|(_, ending)| ending.to_lowercase())
}

/// The text of a file, as far as it holds names.
struct Text {
    /// The file as it is, and its other readings: see [`readings`].
    plain: Vec<String>,
    /// The same texts after [`fold`].
    folded: Vec<String>,
    /// A file that is no text can write its names without a mark between them.
    is_binary: bool,
}

impl Text {
    /// None if the file does not exist. The error says why nobody can read it.
    fn read(path: &Path) -> Result<Option<Text>, String> {
        let about = match std::fs::metadata(path) {
            Ok(about) => about,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && std::fs::symlink_metadata(path).is_err() => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        if !about.is_file() {
            return Err("it is no plain file".into());
        }
        if about.len() > MOST_BYTES {
            return Err("it is too large".into());
        }
        Ok(Some(Text::of(&std::fs::read(path).map_err(|e| e.to_string())?)))
    }

    /// The names of libraries are ASCII, so UTF-16 without its zero bytes shows them.
    fn of(bytes: &[u8]) -> Text {
        let zeros = |first: usize| bytes.iter().skip(first).step_by(2).filter(|byte| **byte == 0).count();
        let is_wide = bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) || zeros(0).max(zeros(1)) * 3 > bytes.len();
        let is_binary = !is_wide && bytes.contains(&0);
        let bytes: Vec<u8> = bytes.iter().copied().filter(|byte| *byte != 0).collect();
        let plain = readings(String::from_utf8_lossy(&bytes).into_owned());
        Text { folded: plain.iter().map(|plain| fold(plain)).collect(), plain, is_binary }
    }

    /// The files that this one names and that have an ending of build files, such as `-r base.txt`,
    /// `apply from: "$rootDir/shared.gradle"` or `<Import Project="..\shared.props" />`.
    fn names_files(&self, path: &Path, tree: &Path, endings: &BTreeSet<String>) -> BTreeSet<PathBuf> {
        let is_end = |c: char| c.is_whitespace() || "\"'`<>()[]{},;=:|".contains(c);
        let named = self.plain.iter().flat_map(|plain| plain.split(is_end)).filter(|word| word.len() < 256 && ending(word).is_some_and(|ending| endings.contains(&ending)));
        let folder = path.parent().unwrap_or(tree);
        let mut found = BTreeSet::new();
        for word in named {
            let word = word.replace('\\', "/");
            // A variable at the start, such as `$rootDir`, is usually the folder of the project or of the file.
            let word = if word.starts_with('$') { word.split_once('/').map_or("", |(_, rest)| rest) } else { &word };
            let word = word.trim_start_matches('/');
            // The option of pip can stand without a space before the file.
            let words = [Some(word), word.strip_prefix("-r"), word.strip_prefix("-c")];
            let paths = words.into_iter().flatten().filter(|word| !word.is_empty()).flat_map(|word| [folder, tree].map(|folder| absolute(&folder.join(word))));
            found.extend(paths.filter(|path| path.is_file()));
        }
        found
    }
}

/// A text as it is, after its escapes, and with the words that code puts together. A backslash can also be a part of a
/// path, and two words in quotes can be two names, so all of them count.
fn readings(text: String) -> Vec<String> {
    let plain = unescaped(&text);
    let whole = joined(plain.as_ref().unwrap_or(&text));
    [Some(text), plain, whole].into_iter().flatten().collect()
}

/// The forms in which a file can write a name that a caller wants.
#[derive(Debug, Default)]
struct Wanted {
    /// Each list is one way to write the name: the file must hold all its words.
    words: Vec<Vec<String>>,
    /// The names of a module or of a package with a scope, whose parts stand together in each file.
    paths: Vec<String>,
}

impl Wanted {
    fn new(name: &str) -> Wanted {
        let mut wanted = Wanted::default();
        for name in readings(name.trim().into()) {
            wanted.add(&name);
        }
        wanted.words.retain(|words| words.iter().all(|word| !word.is_empty()));
        wanted
    }

    fn add(&mut self, name: &str) {
        let is_end = |(at, c): &(usize, char)| *at > 0 && (c.is_whitespace() || "=<>~!^[#;@".contains(*c));
        let end = name.char_indices().find(is_end).map_or(name.len(), |(at, _)| at);
        let name = name.get(..end).unwrap_or_default();
        let is_version = |part: &str| part.starts_with(|c: char| c.is_ascii_digit());
        if let Some((group, rest)) = name.split_once(':') {
            // The group can stand in another line, in a variable or in another file.
            let artifact = rest.split(':').next().filter(|artifact| !artifact.is_empty() && !is_version(artifact)).unwrap_or(group);
            self.words.extend(bare(artifact).into_iter().map(|artifact| vec![mark_free(artifact)]));
            return;
        }
        let name = name.rsplit_once('/').filter(|(_, last)| is_version(last)).map_or(name, |(name, _)| name).trim_matches('/');
        if let Some((folders, last)) = name.rsplit_once('/') {
            self.paths.extend(bare(last).into_iter().map(|last| mark_free(&format!("{folders}/{last}"))));
            return;
        }
        for name in bare(name) {
            // `group.artifact`, whose parts can stand apart.
            let parts = name.match_indices('.').filter_map(|(at, _)| Some(vec![mark_free(name.get(..at)?), mark_free(name.get(at + 1..)?)]));
            self.words.extend(std::iter::once(vec![mark_free(name)]).chain(parts));
        }
    }

    fn is_in(&self, text: &Text) -> bool {
        let is_binary = text.is_binary;
        text.folded.iter().any(|text| {
            let has = |word: &String| if is_binary { text.contains(word.as_str()) } else { ends(text, word).next().is_some() };
            let leads_to = |path: &String| if is_binary { has(path) } else { holds_path(text, path) };
            self.words.iter().any(|words| words.iter().all(has)) || self.paths.iter().any(leads_to)
        })
    }
}

fn mark_free(name: &str) -> String {
    fold(name).trim_matches('-').to_string()
}

/// What follows each place where the word stands alone in a folded text.
fn ends<'a>(text: &'a str, word: &'a str) -> impl Iterator<Item = &'a str> {
    let is_part = |c: char| c.is_ascii_alphanumeric();
    text.match_indices(word).filter_map(move |(at, _)| {
        let (before, after) = (text.get(..at)?, text.get(at + word.len()..)?);
        let mut last = before.chars().rev();
        let starts = match (last.next(), last.next()) {
            (Some('-'), before) => !before.is_some_and(is_part),
            // The scope of a package is no name of a package.
            (Some('@'), before) => before.is_some_and(is_part),
            (last, _) => !last.is_some_and(is_part),
        };
        (starts && ends_before(after)).then_some(after)
    })
}

/// True if a text names the path, a path below it, or a library that the path leads into: a caller can name a
/// package of a module, or a module with another major version.
fn holds_path(text: &str, path: &str) -> bool {
    let is_major = |part: &str| part.strip_prefix('v').is_some_and(|major| !major.is_empty() && major.chars().all(|c| c.is_ascii_digit()));
    let path = path.rsplit_once('/').filter(|(_, last)| is_major(last)).map_or(path, |(path, _)| path);
    if ends(text, path).next().is_some() {
        return true;
    }
    // One part alone is a host or an owner, but a scope alone stands for all its packages.
    let least = if path.starts_with('@') { 1 } else { 2 };
    let above = path.match_indices('/').filter_map(|(at, _)| path.get(..at)).filter(|above| above.split('/').count() >= least);
    let is_whole = |after: &str| after.strip_prefix('/').is_none_or(|rest| is_major(rest.split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or_default()));
    above.into_iter().any(|above| ends(text, above).any(is_whole))
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    fn is_in(text: &str, name: &str) -> bool {
        Wanted::new(name).is_in(&Text::of(text.as_bytes()))
    }

    #[test]
    fn a_name_counts_in_each_form_that_a_build_tool_accepts() {
        for (text, name) in [
            ("implementation(\"com.acme\", \"secret\", \"1.0\")", "com.acme:secret"),
            ("implementation(\"com.acme\", \"secret\", \"1.0\")", "com.acme.secret"),
            ("<groupId>${own}</groupId>\n<artifactId>secret</artifactId>", "com.acme:secret:1.0"),
            ("api 'com.acme:secret:1.0'", "com.acme.secret"),
            ("acme--secret==1.0", "acme-secret"),
            ("acme-secret>=1", "Acme_.Secret==2"),
            ("acme-secret[extra] ; python_version > '3'", "acme-secret"),
            ("https://host.example/acme_secret-1.0-py3-none-any.whl", "acme-secret"),
            ("git+ssh://git@host.example/team/acme-secret.git@v1", "acme-secret"),
            ("\"ui\": \"npm:@acme/secret@1.0.0\"", "@acme/secret"),
            ("https://host.example/@acme%2fsecret/-/secret-1.0.0.tgz", "@acme/secret"),
            ("\"acme\\/secret\"", "acme/secret"),
            ("@acme:registry=https://host.example", "@acme/other@2"),
            ("require(github.com/acme/secret v1.2.3)", "github.com/acme/secret/v2"),
            ("github.com/acme/secret/v3 v3.0.0", "github.com/acme/secret/v2/part"),
            ("github.com/acme/secret v1.2.3 h1:x", "github.com/Acme/secret@v1.2.3/part"),
            ("github.com/acme/secret/part v1.2.3", "github.com/acme/secret"),
            ("<PackageReference Update=\"Acme.Secret\" />", "acme.secret/1.0"),
            ("acme-secret = \"1\"", "acme-secret-1.0"),
            ("\"requests\\nacme-secret\\n\".split()", "acme-secret"),
            ("'requests\\tacme_secret'", "acme-secret"),
            ("{\"acme\\u002dsecret\": \"1\"}", "acme-secret"),
            ("acme%2Dsecret @ https://host.example", "acme-secret"),
            ("<a>acme&#45;secret</a>", "acme-secret"),
            ("acme-\\\n  secret", "acme-secret"),
            ("C:\\acme-secret\\bin", "acme-secret"),
            ("acme-secret", "acme\\u002dsecret"),
            ("<PackageReference Include=\"Acme.Secret\" />", "Acme.Secret.1.0.0"),
            ("<PackageReference Include=\"Acme.Secret\" />", "acme.secret.1.0.0.nupkg"),
            ("<PackageReference Include=\"Acme.Secret\" />", "Acme.Secret.dll"),
            ("api 'com.acme:secret:1.0'", "com.acme:secret-1.0.jar"),
            ("\"@acme/secret\": \"1\"", "@acme/secret-1.0.0.tgz"),
            ("https://host.example/acme-secret-latest.tgz", "acme-secret"),
            ("https://host.example/@acme/secret-next.tgz", "@acme/secret"),
        ] {
            assert!(is_in(text, name), "{name} in {text}");
        }
        for (text, name) in [
            ("\"react-dom\": \"18\"", "react"),
            ("\"preact\": \"18\"", "react"),
            ("\"@acme/react\": \"18\"", "@types/react"),
            ("\"@react/core\": \"18\"", "react"),
            ("golang.org/x/net v0.1.0", "golang.org/x/text/language"),
            ("https://github.com/acme/secret", "github.com/other/secret"),
            ("com.acme:secrets:1.0", "com.acme:secret"),
            ("flags = --secret-key", "secret"),
        ] {
            assert!(!is_in(text, name), "{name} in {text}");
        }
    }

    #[test]
    fn a_file_counts_in_any_encoding_and_without_a_parser() {
        let wide = |text: &str, mark: &[u8]| mark.iter().copied().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect::<Vec<u8>>();
        for (bytes, why) in [
            (wide("acme-secret==1\r\n", &[0xff, 0xfe]), "UTF-16 with a mark"),
            (wide("acme-secret==1\r\n", &[]), "UTF-16 without a mark"),
            (b"{\"dependencies\": {\"acme-secret\": \"1\",}".to_vec(), "broken JSON"),
            (b"<<<<<<< ours\nacme-secret = \"1\"\n=======\n".to_vec(), "a merge that nobody ended"),
            (b"\x01\x00\x07lodashacme-secretreact\x00".to_vec(), "a binary lock file"),
            (b"\xe9\xffacme-secret\xff".to_vec(), "another encoding"),
        ] {
            assert!(Wanted::new("acme-secret").is_in(&Text::of(&bytes)), "{why}");
        }
    }

    #[test]
    fn a_file_that_a_build_file_names_belongs_to_it() {
        let root = Folder::new("scratchcrew-names");
        let tree = root.join("tree");
        for (file, text) in [
            ("tree/requirements.txt", "-r deps/prod.txt\n-c ../shared.txt\n"),
            ("tree/deps/prod.txt", "-rmore.txt\n"),
            ("tree/deps/more.txt", "acme-secret\n"),
            ("tree/notes.txt", "acme-other\n"),
            ("tree/a/b/c/d/e/f/requirements.txt", "acme-deep\n"),
            ("shared.txt", "x\n"),
        ] {
            root.file(file, text);
        }
        let patterns = [BuildFiles::named("requirements*.txt"), BuildFiles::named("*.lock")];
        let stands = |name: &str| Texts::of(&tree, &patterns).holding(name).holders;
        let outside = |found: &Holder| found.unread.as_deref() == Some("it is outside of the repository");
        assert!(stands("acme-secret").iter().any(|found| found.file == "deps/more.txt" && found.of == "requirements.txt" && found.unread.is_none()));
        assert!(stands("acme-other").iter().all(outside), "no build file names the notes");
        assert!(stands("acme-other").iter().any(outside));
        std::fs::remove_file(root.join("shared.txt")).unwrap();
        assert_eq!(stands("acme-other"), []);
        scratchcrew_testing::git(&tree, &["init", "-q"]).unwrap();
        assert_eq!(stands("acme-deep").len(), 1, "git knows the files of each folder");
        root.file("tree/libs/Acme.Folder/requirements.txt", "");
        root.file("tree/acme-file.lock", "");
        assert_eq!(["com.acme:acme.folder", "acme-file", "other"].map(|name| stands(name).len()), [1, 1, 0], "the name of a folder and of a file");
    }

    #[test]
    fn a_file_that_nobody_can_read_can_hold_each_name() {
        let root = Folder::new("scratchcrew-names");
        root.file("other.txt", "x");
        std::os::unix::fs::symlink("/dev/null", root.join("a.lock")).unwrap();
        std::os::unix::fs::symlink(root.join("absent"), root.join("b.lock")).unwrap();
        let stands = Texts::of(&root.0, &[BuildFiles::named("*.lock")]).holding("acme-secret");
        assert_eq!(stands.holders.iter().map(|holder| (holder.file.as_str(), holder.unread.is_some())).collect::<Vec<_>>(), [("a.lock", true), ("b.lock", true)]);
        assert!(stands.reason("acme-secret").unwrap().starts_with("a.lock can name acme-secret"));
    }
}
