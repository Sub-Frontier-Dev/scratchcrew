//! The files that hold a word that no definition of the graph has, such as a function that a header only declares.
//! The graph program gives the files in an order of its own, so this module asks for all of them and sorts them by
//! what helps: a line that declares the word, then one that sets it, one that uses it, and last a comment or an import.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::json;

use super::lookup::{Row, Scope, text_files};
use super::{AT_ONCE, Indexer};

/// The most files of one project that the graph program gives.
const MOST_FILES: usize = 2000;
/// The most files that an answer names.
const MOST_NAMED: usize = 5;
const LONGEST_LINE: usize = 160;
const LARGEST_FILE: u64 = 4 * 1024 * 1024;

/// Those of the `DEFINERS` that a function has.
const FUNCTIONS: [&str; 5] = ["def", "fn", "func", "fun", "function"];
/// Words that languages put in front of a name that is new there.
const DEFINERS: [&str; 29] = [
    "class",
    "interface",
    "struct",
    "enum",
    "union",
    "type",
    "trait",
    "protocol",
    "record",
    "object",
    "def",
    "fn",
    "func",
    "fun",
    "function",
    "sub",
    "module",
    "namespace",
    "const",
    "let",
    "var",
    "val",
    "define",
    "typedef",
    "macro",
    "alias",
    "local",
    "my",
    "our",
];
/// Those of the `DEFINERS` that also stand in front of the type of another name, as in `struct name other`.
const TYPE_USERS: [&str; 6] = ["class", "struct", "enum", "union", "const", "typedef"];
/// Words behind the name of a type that is new there.
const HEIRS: [&str; 7] = ["extends", "implements", "permits", "final", "where", "with", "derives"];
/// Parts of the names of functions that make what their first arguments name, such as `attr_reader :name`,
/// `define('NAME', 1)` and `Object.defineProperty(exports, "name", ...)`.
const MAKERS: [&str; 7] = ["attr", "define", "def_", "alias", "accessor", "delegate", "property"];
/// Words in front of a name that is used there.
const USERS: [&str; 18] = ["return", "else", "case", "goto", "new", "throw", "raise", "await", "yield", "in", "and", "or", "not", "if", "while", "delete", "sizeof", "do"];
const IMPORTS: [&str; 6] = ["import", "include", "use", "using", "from", "require"];
/// The ends of files that only tell about code.
const PROSE: [&str; 5] = [".md", ".txt", ".rst", ".adoc", ".html"];

/// What a line does with the word. The best one comes last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Role {
    Told,
    Used,
    Set,
    Declared,
    /// A function with its type in front of it, as in a header. The graph can lack it.
    Function,
}

/// A file with its best line for the word.
#[derive(Debug, Clone)]
struct Hit {
    /// The place of the project in the order of the lookup.
    at: usize,
    file: String,
    role: Role,
    /// The number and the text of the line. None if the file cannot be read.
    line: Option<(usize, String)>,
}

impl Hit {
    fn text(&self) -> String {
        match &self.line {
            Some((number, line)) => format!("{}:{number}: {line}", self.file),
            None => self.file.clone(),
        }
    }
}

/// The files that hold the word, the best ones first.
#[derive(Debug, Default)]
pub(super) struct Hits {
    hits: Vec<Hit>,
    projects: Vec<String>,
}

impl Hits {
    /// The lines for a name that only other names contain.
    pub(super) fn without_exact(&self, name: &str) -> String {
        if self.hits.is_empty() {
            return String::new();
        }
        format!("No definition has exactly the name \"{name}\". A header can declare it. These files hold the word:\n{}", self.text())
    }

    pub(super) fn text(&self) -> String {
        let shown = self.hits.iter().take(MOST_NAMED);
        let mut out: String = shown.map(|hit| format!("  {}: {}\n", self.projects.get(hit.at).map(String::as_str).unwrap_or_default(), hit.text())).collect();
        let more = self.hits.len().saturating_sub(MOST_NAMED);
        if more > 0 {
            let mut projects: Vec<usize> = self.hits.iter().map(|hit| hit.at).collect();
            projects.sort_unstable();
            projects.dedup();
            out += &format!("  and {more} more files, {} in {} projects\n", self.hits.len(), projects.len());
        }
        out
    }
}

/// The regular expression for the name as a whole word. A mark such as `$` is no letter of a word for it.
fn whole_word(name: &str) -> String {
    let edge = |c: Option<char>| if c.is_some_and(is_letter) { "\\b" } else { "" };
    format!("{}{}{}", edge(name.chars().next()), regex::escape(name), edge(name.chars().last()))
}

fn is_letter(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// True if the text in front of a name is a call of one of the `MAKERS`, and the name is in its first arguments, which
/// are symbols, texts or plain names.
fn is_made(before: &str) -> bool {
    let Some(start) = before.strip_suffix([':', '"', '\'']) else { return false };
    let is_part = |c: char| is_letter(c) || c == '.';
    let call = start.trim_start().split(|c| !is_part(c)).next().unwrap_or_default().to_lowercase();
    let arguments = start.trim_start().get(call.len()..).unwrap_or_default();
    // `defined('NAME')` only asks for it.
    let is_maker = MAKERS.iter().any(|maker| call.contains(maker)) && !["defined", "undef"].iter().any(|other| call.contains(other));
    is_maker && arguments.chars().all(|c| is_part(c) || c.is_whitespace() || ":\"',(?!".contains(c))
}

/// True for a type in a group, as in `name struct {`, which has the word for its kind behind the name.
fn is_group(before: &str, after: &str) -> bool {
    before.is_empty() && after.split_whitespace().next().is_some_and(|word| ["struct", "interface"].contains(&word))
}

/// True for a constant with its type behind it, as in `Limit int = 3` and `LIMIT: int = 3`. In languages with a `;` at the end, the first of
/// two words is the type.
fn is_typed_constant(before: &str, name: &str, after: &str) -> bool {
    let Some((kind, value)) = after.split_once('=') else { return false };
    let is_kind = !kind.trim().is_empty()
        && kind.starts_with(|c: char| c.is_whitespace() || c == ':')
        && kind.trim_start_matches(':').trim().chars().all(|c| is_letter(c) || ".*[]".contains(c));
    ["", "const"].contains(&before) && name.starts_with(char::is_uppercase) && is_kind && !value.starts_with(['=', '~', '>']) && !after.trim_end().ends_with([';', ','])
}

/// True if a word for a function and what the function belongs to stand in front of a name, as in `func (t *Type) name`,
/// `def self.name` and `fun Type.name`.
fn is_member(before: &str) -> bool {
    let mut words = before.char_indices().filter(|(at, c)| c.is_whitespace() && before.get(..*at).is_some_and(|start| FUNCTIONS.iter().any(|word| start.ends_with(word))));
    let Some((at, _)) = words.next_back() else { return false };
    let (start, owner) = before.split_at(at);
    let is_word = start.split(|c| !is_letter(c)).next_back().is_some_and(|word| FUNCTIONS.contains(&word));
    let owner = owner.trim();
    let is_receiver = owner.starts_with('(') && owner.find(')') == Some(owner.len() - 1);
    is_word && (is_receiver || owner.ends_with(['.', ':']) && owner.chars().all(|c| is_letter(c) || ".:<>?, ".contains(c)))
}

/// What a line of code does with the word. None if it does not hold it as a whole word.
fn role(line: &str, name: &str) -> Option<Role> {
    let first = line.split(|c: char| !is_letter(c)).find(|word| !word.is_empty()).unwrap_or_default();
    line.match_indices(name)
        .filter_map(|(at, _)| {
            let (before, after) = (line.get(..at)?, line.get(at + name.len()..)?);
            if before.ends_with(is_letter) || after.starts_with(is_letter) {
                return None;
            }
            if IMPORTS.contains(&first) && first != name {
                return Some(Role::Told);
            }
            let (before, next) = (before.trim_end(), after.trim_start().chars().next());
            let word = before.rsplit(|c: char| !is_letter(c)).next().unwrap_or_default();
            // `struct name *other` uses the name.
            // `struct name;` only says that there is one, but a public one is a type without fields.
            let is_empty = next == Some(';') && first != "pub" && ["class", "struct", "union", "enum"].contains(&word);
            let behind = after.split(|c| !is_letter(c)).find(|word| !word.is_empty()).filter(|_| next.is_some_and(is_letter)).unwrap_or_default();
            let is_type_of = matches!(next, Some('*' | '&')) || !behind.is_empty() && TYPE_USERS.contains(&word) && !HEIRS.contains(&behind);
            let is_definer = !is_empty && DEFINERS.contains(&word) && !is_type_of;
            // `#define one name(1)` uses the name.
            let has_type = first != "define" && !word.is_empty() && !USERS.contains(&word)
                || before.len() > 1 && before.ends_with(['*', '&', '>']) && !before.ends_with("->") && !before.contains('=');
            let is_function = after.trim_start().strip_prefix('=').is_some_and(|value| value.trim_start().starts_with("function"));
            Some(if is_definer || is_function || is_made(before) || is_group(before, after) || is_typed_constant(before, name, after) || is_member(before) {
                Role::Declared
            } else if has_type && next == Some('(') {
                Role::Function
            } else if before.is_empty() && matches!(next, Some(':' | '=' | '(' | ',')) {
                Role::Set
            } else {
                Role::Used
            })
        })
        .max()
}

/// The part of a line in front of its comments. `in_comment`: a comment of an earlier line is still open.
fn code_of<'a>(line: &'a str, in_comment: &mut bool) -> &'a str {
    if *in_comment {
        let Some((_, code)) = line.split_once("*/") else { return "" };
        *in_comment = false;
        return code;
    }
    let trimmed = line.trim_start();
    // C allows spaces between the sign and the word of `#define`. In other languages such a line is a comment.
    let is_macro = trimmed.strip_prefix("# ").is_some_and(|line| line.trim_start().starts_with("define "));
    if !is_macro && ["//", "* ", "--", "%", "\"\"\"", "# "].iter().any(|mark| trimmed.starts_with(mark)) {
        return "";
    }
    // A pattern of file names such as `src/*` opens no comment.
    let opens = |(at, _): &(usize, &str)| line.get(..*at).is_some_and(|before| before.is_empty() || before.ends_with(char::is_whitespace));
    if let Some((at, _)) = line.match_indices("/*").find(opens) {
        *in_comment = !line.get(at..).is_some_and(|comment| comment.contains("*/"));
        return line.get(..at).unwrap_or_default();
    }
    line.split_once(" //").map_or(line, |(code, _)| code)
}

fn is_prose(file: &str) -> bool {
    PROSE.iter().any(|end| file.to_lowercase().ends_with(end))
}

/// True if a line of this file declares the name. A file that only tells about code declares nothing.
pub(super) fn declares(file: &Path, text: &str, name: &str) -> bool {
    let is_new = |(role, _, line): (Role, usize, String)| role >= Role::Declared || role == Role::Set && is_constant(&line, name);
    !is_prose(&file.to_string_lossy()) && best_line(text, name, false).is_some_and(is_new)
}

/// True for a line that sets a name with a capital letter, as languages without a word for constants do.
fn is_constant(line: &str, name: &str) -> bool {
    let value = line.strip_prefix(name).and_then(|rest| rest.trim_start().strip_prefix('='));
    name.starts_with(char::is_uppercase) && value.is_some_and(|value| !value.starts_with(['=', '~', '>']))
}

/// The best line of a text for the word, with its number.
fn best_line(text: &str, name: &str, is_prose: bool) -> Option<(Role, usize, String)> {
    let (mut best, mut in_comment): (Option<(Role, usize, &str)>, bool) = (None, false);
    for (at, line) in text.lines().enumerate() {
        let code = if is_prose { "" } else { code_of(line, &mut in_comment) };
        let Some(role) = role(code, name).or_else(|| role(line, name).map(|_| Role::Told)) else { continue };
        if best.is_none_or(|(known, ..)| role > known) {
            best = Some((role, at + 1, line));
        }
        if role == Role::Function {
            break;
        }
    }
    let short = |line: &str| line.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(LONGEST_LINE).collect();
    best.map(|(role, number, line)| (role, number, short(line)))
}

/// Reads a file of a project. One that leaves its folder over a link is no file of it.
fn read(root: &Path, file: &str) -> Option<String> {
    let (root, path) = (root.canonicalize().ok()?, root.join(file).canonicalize().ok()?);
    let is_right = path.starts_with(&root) && path.metadata().is_ok_and(|about| about.is_file() && about.len() <= LARGEST_FILE);
    is_right.then(|| std::fs::read(&path).ok()).flatten().map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// Sorts the files by what they do with the word. `scopes` gives the order of the projects.
fn sorted(scopes: &[Scope], roots: &HashMap<String, PathBuf>, found: Vec<(usize, Vec<String>)>, name: &str) -> Hits {
    let mut hits = Vec::new();
    for (at, files) in found {
        let root = scopes.get(at).and_then(|scope| roots.get(&scope.project));
        for file in files {
            let is_prose = is_prose(&file);
            // The file can have changed since the graph program read it.
            let (role, line) = match root.and_then(|root| read(root, &file)).and_then(|text| best_line(&text, name, is_prose)) {
                Some((role, number, line)) => (role, Some((number, line))),
                None => (Role::Told, None),
            };
            hits.push(Hit { at, file, role, line });
        }
    }
    let is_own = |at: usize| scopes.get(at).is_some_and(|scope| scope.entry.is_none());
    // A short path is that of a public header or of a main module.
    hits.sort_by_key(|hit| (std::cmp::Reverse(hit.role), !is_own(hit.at), hit.at, hit.file.matches('/').count(), hit.file.len(), hit.file.clone()));
    Hits { hits, projects: scopes.iter().map(|scope| scope.project.clone()).collect() }
}

impl Indexer {
    /// The lines beside the definitions of an answer, of which `exact` have the name itself. Without one, a header can
    /// declare the name. With one, such as a macro of the project, a library can still declare a function of this
    /// name that the graph does not have.
    pub(super) async fn beside(self: &Arc<Self>, scopes: &[Scope], name: &str, exact: &[(&Scope, &Row)]) -> String {
        if exact.is_empty() {
            return self.word(scopes, name, false).await.without_exact(name);
        }
        let scopes: Vec<Scope> = scopes.iter().filter(|scope| scope.entry.as_ref().is_some_and(|entry| entry.signatures)).cloned().collect();
        let mut found = self.word(&scopes, name, false).await;
        let functions: Vec<_> = exact.iter().filter(|(_, row)| ["Function", "Method"].contains(&row.kind.as_str())).collect();
        let is_known = |hit: &Hit| functions.iter().any(|(scope, row)| row.file == hit.file && scopes.get(hit.at).is_some_and(|of_hit| of_hit.project == scope.project));
        found.hits.retain(|hit| hit.role == Role::Function && !is_known(hit));
        if found.hits.is_empty() { String::new() } else { format!("These files of libraries declare \"{name}\", and the graph does not have it:\n{}", found.text()) }
    }

    /// The files of these projects that hold the name, as a whole word or, if `part` is set, also inside of others.
    pub(super) async fn word(self: &Arc<Self>, scopes: &[Scope], name: &str, part: bool) -> Hits {
        let limit = Arc::new(tokio::sync::Semaphore::new(AT_ONCE * 2));
        let mut running = tokio::task::JoinSet::new();
        let pattern = if part { name.to_string() } else { whole_word(name) };
        for (at, scope) in scopes.iter().enumerate() {
            let (me, limit) = (self.clone(), limit.clone());
            let input = json!({"project": scope.project, "pattern": pattern, "regex": !part, "limit": MOST_FILES, "mode": "files"});
            running.spawn(async move {
                let _turn = limit.acquire().await;
                (at, text_files(&me.graph("search_code", input).await.unwrap_or_default()))
            });
        }
        let mut found = running.join_all().await;
        found.retain(|(_, files)| !files.is_empty());
        if found.is_empty() {
            return Hits::default();
        }
        found.sort_by_key(|(at, _)| *at);
        let roots = self.all_projects(false).await.unwrap_or_default().into_iter().map(|project| (project.name, project.root_path)).collect();
        let (scopes, name) = (scopes.to_vec(), name.to_string());
        tokio::task::spawn_blocking(move || sorted(&scopes, &roots, found, &name)).await.unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn a_line_tells_what_it_does_with_the_word() {
        for (line, name, wanted) in [
            ("extern void *malloc (size_t __size) __THROW;", "malloc", Role::Function),
            ("extern ssize_t send (int __fd, const void *__buf,", "send", Role::Function),
            ("#define malloc(size) je_malloc(size)", "malloc", Role::Declared),
            ("# define malloc(size) je_malloc(size)", "malloc", Role::Declared),
            ("#  define LIMIT 3", "LIMIT", Role::Declared),
            ("\t#   define LIMIT", "LIMIT", Role::Declared),
            ("  def find_or_create_by(attributes, &block)", "find_or_create_by", Role::Declared),
            ("export const useQuery = (", "useQuery", Role::Declared),
            ("local function trim(s)", "trim", Role::Declared),
            ("func (c *Client) Do(req *Request)", "Do", Role::Declared),
            ("func (c *Client) Do(req *Request)", "Request", Role::Used),
            ("func (c *Client) Do(req *Request)", "Client", Role::Used),
            ("  def self.connect(url)", "connect", Role::Declared),
            ("fun <T> List<T>.second(): T", "second", Role::Declared),
            ("function M:close(now)", "close", Role::Declared),
            ("fun first() = list.second(1)", "second", Role::Used),
            ("\tBincHandle struct {", "BincHandle", Role::Declared),
            ("  BincHandle structure", "BincHandle", Role::Used),
            ("type BincHandle struct {", "BincHandle", Role::Declared),
            ("var limit int = 3", "limit", Role::Declared),
            ("export class Pool extends Base {", "Pool", Role::Declared),
            ("  def draw shape", "draw", Role::Declared),
            ("struct stat buf;", "stat", Role::Used),
            ("const color_t red = 1;", "color_t", Role::Used),
            ("struct stat {", "stat", Role::Declared),
            ("    local type_name = x.name", "type_name", Role::Declared),
            ("    attr_reader :host, :verify_mode", "verify_mode", Role::Declared),
            ("  class_attribute(:_routes, instance_accessor: false)", "_routes", Role::Declared),
            ("define('MCRYPT_ENCRYPT', 0);", "MCRYPT_ENCRYPT", Role::Declared),
            ("Object.defineProperty(exports, \"useQuery\", { enumerable: true });", "useQuery", Role::Declared),
            ("  validates :verify_mode, presence: true", "verify_mode", Role::Used),
            ("defined('MCRYPT_ENCRYPT') || run('MCRYPT_ENCRYPT');", "MCRYPT_ENCRYPT", Role::Used),
            ("  EPOLLIN = 0x001,", "EPOLLIN", Role::Set),
            ("retry: 3", "retry", Role::Set),
            ("struct stat *buf;", "stat", Role::Used),
            ("struct stat;", "stat", Role::Used),
            ("pub struct Empty;", "Empty", Role::Declared),
            ("\tCompact   Options = 1 << 3", "Compact", Role::Declared),
            ("const Size int = 64", "Size", Role::Declared),
            ("LIMIT: t.Final = 3", "LIMIT", Role::Declared),
            ("M.load = function(file)", "load", Role::Declared),
            ("M.load = other", "load", Role::Used),
            ("  Widget one = make();", "Widget", Role::Used),
            ("#define one malloc(1)", "malloc", Role::Used),
            ("#  define one malloc(1)", "malloc", Role::Used),
            ("# define the malloc of the arena", "malloc", Role::Used),
            ("  p = malloc(10);", "malloc", Role::Used),
            ("  arena->malloc(10);", "malloc", Role::Used),
            ("static List<String> names(int most)", "names", Role::Function),
            ("  return malloc(10);", "malloc", Role::Used),
            ("  using ::malloc;", "malloc", Role::Told),
            ("import { malloc } from 'c';", "malloc", Role::Told),
        ] {
            assert_eq!(role(line, name), Some(wanted), "{line}");
        }
        assert_eq!(role("je_malloc(1); mallocs", "malloc"), None);
    }

    #[test]
    fn a_comment_declares_nothing() {
        let header = "/* Allocate with malloc (3) and\n   void *malloc (int) as before */\n#include <malloc.h>\nextern void *malloc (size_t size); /* see malloc (3) */\n";
        assert_eq!(best_line(header, "malloc", false), Some((Role::Function, 4, "extern void *malloc (size_t size); /* see malloc (3) */".into())));
        assert_eq!(best_line("glob('src/*')\ndef run(x)", "run", false).map(|(role, number, _)| (role, number)), Some((Role::Declared, 2)));
        assert_eq!(best_line("the function malloc (3)", "malloc", true).map(|(role, ..)| role), Some(Role::Told));
        assert_eq!(best_line("nothing", "malloc", false), None);
        assert_eq!(best_line(" * je_malloc\n * malloc\n", "malloc", false), Some((Role::Told, 2, "* malloc".into())));
    }

    #[test]
    fn the_file_that_declares_the_word_comes_first_whatever_the_order_was() {
        let at = Folder::new("scratchcrew-word");
        let mut files: Vec<String> = (0..30).map(|n| format!("bits/use{n}.h")).collect();
        for file in &files {
            at.file(&format!("lib/{file}"), "x = send(1);");
        }
        at.file("lib/sys/socket.h", "extern int send (int fd);");
        at.file("own/main.c", "send(1);");
        at.file("secret.h", "extern int send (int fd);");
        std::os::unix::fs::symlink(at.join("secret.h"), at.join("lib/link.h")).unwrap();
        files.extend(["sys/socket.h".into(), "link.h".into()]);
        let scope = |project: &str, is_library: bool| Scope { project: project.into(), rank: 0, entry: is_library.then(Default::default) };
        let roots = [("lib".to_string(), at.join("lib")), ("own".to_string(), at.join("own"))].into();
        let text = sorted(&[scope("lib", true), scope("own", false)], &roots, vec![(0, files), (1, vec!["main.c".into()])], "send").text();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[..2], ["  lib: sys/socket.h:1: extern int send (int fd);", "  own: main.c:1: send(1);"]);
        assert_eq!((lines.len(), lines[5]), (6, "  and 28 more files, 33 in 2 projects"));
        assert!(!text.contains("link.h"), "a link leads out of the project: {text}");
        assert_eq!(["open_2", "$scope", "_x"].map(whole_word), [r"\bopen_2\b", r"\$scope\b", r"\b_x\b"]);
    }
}
