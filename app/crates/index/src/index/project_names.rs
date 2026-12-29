//! The names in the files of a project. This module owns the rule that a name in a build file or a lock file is a
//! name of the project. It reads these files as text and knows no format, so a name counts also in a form that no
//! provider reads, in a broken file and in one of another language. A file that cannot be read can hold each name.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use scratchcrew_base::git::{self, Kind};
use scratchcrew_sandbox::sandbox::absolute;

use super::build_files::{all_build_files, linked_build_files};
use super::linked_folders::Links;
use super::made_from::all;
use super::provider::BuildFiles;
use super::written_names::{bare, ends_before, fold, joined, starts_after, unescaped};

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
    /// `reads` are the other files and folders of the work tree that decide a list: see `Library::reads`.
    pub fn of(tree: &Path, patterns: &[BuildFiles], reads: &BTreeSet<PathBuf>) -> Texts {
        let mut project = Project { tree, patterns, links: Links::default(), todo: Vec::new(), seen: BTreeSet::new(), read: Vec::new() };
        project.add(all(tree, reads));
        project.enter(tree);
        while !project.todo.is_empty() {
            project.read_all();
            project.follow_links();
        }
        Texts(project.read)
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

/// The search for the files of a project.
struct Project<'a> {
    tree: &'a Path,
    patterns: &'a [BuildFiles],
    links: Links,
    /// The files to read, each with the build file that leads to it.
    todo: Vec<(PathBuf, String)>,
    seen: BTreeSet<PathBuf>,
    read: Vec<Read>,
}

impl Project<'_> {
    fn below(&self, path: &Path) -> String {
        path.strip_prefix(self.tree).unwrap_or(path).display().to_string()
    }

    fn add(&mut self, files: impl IntoIterator<Item = PathBuf>) {
        let new: Vec<PathBuf> = files.into_iter().filter(|file| self.seen.insert(file.clone())).collect();
        // The last one is read first.
        for file in new.into_iter().rev() {
            let of = self.below(&file);
            self.todo.push((file, of));
        }
    }

    /// Adds the build files of a repository, and of those in it. If git fails, nobody knows its files.
    fn enter(&mut self, repository: &Path) {
        let of_git = if repository.join(GIT).exists() { git::listed(repository) } else { Ok(Vec::new()) };
        let of_git = of_git.unwrap_or_else(|e| {
            let file = self.below(&repository.join(GIT));
            self.read.push(Read { of: file.clone(), file, text: Err(format!("{e:#}")) });
            Vec::new()
        });
        let (files, links) = all_build_files(repository, self.patterns, &of_git);
        self.links.add(links);
        self.add(files);
        for inside in of_git.iter().filter(|file| file.kind == Kind::Repository) {
            self.enter(&repository.join(&inside.path));
        }
    }

    /// Reads the files, and those that they name.
    fn read_all(&mut self) {
        let endings: BTreeSet<String> = self.patterns.iter().filter_map(|pattern| ending(&pattern.name)).filter(|ending| !ending.contains('*')).collect();
        while let Some((path, of)) = self.todo.pop() {
            let file = self.below(&path);
            // The index of git can name a file that is not there.
            let Some(text) = Text::read(&path).transpose() else { continue };
            for next in text.iter().flat_map(|text| text.names_files(&path, self.tree, &endings)) {
                if !self.seen.insert(next.clone()) {
                    continue;
                }
                match next.starts_with(self.tree) {
                    true => self.todo.push((next, of.clone())),
                    false => self.read.push(Read { file: next.display().to_string(), of: of.clone(), text: Err("it is outside of the repository".into()) }),
                }
            }
            self.read.push(Read { file, of, text });
        }
    }

    fn follow_links(&mut self) {
        let folder = |read: &Read| self.tree.join(&read.file).parent().map(Path::to_path_buf).unwrap_or_default();
        let texts: Vec<(PathBuf, &str)> = self.read.iter().filter_map(|read| Some((folder(read), read.text.as_ref().ok()?.plain.first()?.as_str()))).collect();
        for link in self.links.named(self.tree, texts.iter().map(|(folder, text)| (folder.as_path(), *text))) {
            let (files, links) = linked_build_files(&link, self.patterns);
            self.links.add(links);
            self.add(files);
        }
    }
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
    text.match_indices(word).filter_map(move |(at, _)| {
        let (before, after) = (text.get(..at)?, text.get(at + word.len()..)?);
        (starts_after(before) && ends_before(after)).then_some(after)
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
            ("LIBS += -lacme-secret", "acme-secret"),
            ("target_link_libraries(x /opt/libacme-secret.a)", "acme-secret"),
            ("add_links('x', 'acme-secret')", "libacme-secret.so.1"),
        ] {
            assert!(is_in(text, name), "{name} in {text}");
        }
        for (text, name) in [
            ("\"react-dom\": \"18\"", "react"),
            ("\"preact\": \"18\"", "react"),
            ("\"mylibreact\": \"18\"", "react"),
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
        let stands = |name: &str| Texts::of(&tree, &patterns, &BTreeSet::new()).holding(name).holders;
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

    /// Each folder that a build file can lie in, whatever Git and the walk through the folders think of it.
    #[test]
    fn a_build_file_counts_in_each_folder_that_belongs_to_the_project() {
        let root = Folder::new("scratchcrew-names");
        let tree = root.join("tree");
        for (file, name) in [
            ("tree/build/new/requirements.txt", "acme-new"),
            ("tree/.ci/requirements.txt", "acme-hidden"),
            ("tree/dist/requirements.txt", "acme-tracked"),
            ("tree/ignored/requirements.txt", "acme-kept"),
            ("tree/.tools/inner/bin/requirements.txt", "acme-inner"),
            ("shared/one/requirements.txt", "acme-linked"),
            ("shared/one/more/requirements.txt", "acme-below"),
            ("other/requirements.txt", "acme-unnamed"),
            ("tree/build/data/list.txt", "acme-read"),
            ("tree/build/old/requirements.txt", "acme-output"),
        ] {
            root.file(file, &format!("{name}==1\n"));
        }
        root.file("tree/all.lock", "members = ['packages/*']\n");
        root.file("tree/.gitignore", "/build/old\n");
        for (to, link) in [("shared", "tree/packages"), ("other", "tree/data"), ("shared", "shared/one/again")] {
            std::os::unix::fs::symlink(root.join(to), root.join(link)).unwrap();
        }
        let patterns = [BuildFiles::named("requirements*.txt"), BuildFiles::named("*.lock")];
        let missing = |reads: &[&str]| {
            let texts = Texts::of(&tree, &patterns, &reads.iter().map(PathBuf::from).collect());
            let names = ["new", "hidden", "tracked", "kept", "inner", "linked", "below", "unnamed", "read", "output"];
            names.into_iter().filter(|name| texts.holding(&format!("acme-{name}")).holders.is_empty()).collect::<Vec<_>>()
        };
        for repository in [&tree, &tree.join(".tools/inner")] {
            scratchcrew_testing::git(repository, &["init", "-q"]).unwrap();
        }
        assert_eq!(missing(&[]), ["unnamed", "read", "output"]);
        scratchcrew_testing::git(&tree, &["add", "dist"]).unwrap();
        assert_eq!(missing(&["build/data", "build/absent.txt"]), ["unnamed", "output"]);
    }

    #[test]
    fn a_folder_that_nobody_can_read_holds_no_name() {
        let root = Folder::new("scratchcrew-names");
        scratchcrew_testing::git(&root.0, &["init", "-q"]).unwrap();
        for folder in ["none", "enter", "list"] {
            root.file(&format!("{folder}/deep/a.lock"), "acme-deep");
            root.file(&format!("{folder}/a.lock"), "acme-secret");
        }
        root.file("own.lock", "acme-own");
        scratchcrew_testing::git(&root.0, &["add", "."]).unwrap();
        let rights = |of_folders: [u32; 3]| {
            for (folder, mode) in ["none", "enter", "list"].into_iter().zip(of_folders) {
                std::fs::set_permissions(root.join(folder), std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
            }
        };
        rights([0o000, 0o100, 0o400]);
        let is_administrator = std::fs::read_dir(root.join("none")).is_ok();
        let patterns = [BuildFiles::named("*.lock")];
        let texts = Texts::of(&root.0, &patterns, &["none", "list", "enter/deep"].map(PathBuf::from).into());
        let closed = super::super::build_files::closed(&root.0, &patterns);
        rights([0o700; 3]);
        assert_eq!(texts.holding("acme-own").holders.len(), 1);
        if !is_administrator {
            assert_eq!(texts.holding("acme-secret").holders, []);
            assert_eq!(closed, ["enter", "list", "none"].map(|folder| root.join(folder)));
        }
    }

    #[test]
    fn a_file_that_nobody_can_read_can_hold_each_name() {
        let root = Folder::new("scratchcrew-names");
        root.file("other.txt", "x");
        std::os::unix::fs::symlink("/dev/null", root.join("a.lock")).unwrap();
        std::os::unix::fs::symlink(root.join("absent"), root.join("b.lock")).unwrap();
        let stands = Texts::of(&root.0, &[BuildFiles::named("*.lock")], &BTreeSet::new()).holding("acme-secret");
        assert_eq!(stands.holders.iter().map(|holder| (holder.file.as_str(), holder.unread.is_some())).collect::<Vec<_>>(), [("a.lock", true), ("b.lock", true)]);
        assert!(stands.reason("acme-secret").unwrap().starts_with("a.lock can name acme-secret"));
    }
}
