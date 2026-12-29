//! The files that the graph program could parse only in part. The program owns the list, which its
//! tool `index_status` gives. This module owns the question which answer of a graph tool needs a
//! note about such a file, and writes it. The server and the command line ask it for each answer that lists
//! definitions, text or callers.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use scratchcrew_base::prompts;
use serde::Deserialize;
use serde_json::json;

use super::cache::Copy;
use super::{AT_ONCE, Indexer, lookup, names};

/// The most files or projects that one note names.
const MOST_NAMED: usize = 3;
/// The most places with the text of a name whose files are compared with the list. The program gives no more at once.
const MOST_TEXT_HITS: usize = 500;
/// The most line ranges of one file in a note.
const MOST_RANGES: usize = 6;

#[derive(Debug, Default, Deserialize)]
struct Status {
    #[serde(default)]
    parse_partial: Gaps,
    /// The files that gave nothing at all.
    #[serde(default)]
    parse_unusable: Gaps,
    /// The folder of the files.
    #[serde(default)]
    root_path: PathBuf,
}

impl Status {
    fn gaps(self) -> Gaps {
        let mut all = Gaps { root: self.root_path, ..self.parse_partial };
        all.count += self.parse_unusable.count;
        all.files.extend(self.parse_unusable.files.into_iter().map(|gap| Gap { error_ranges: format!("1-{}", gap.range_end), ..gap }));
        all
    }
}

/// The partly parsed files of one project. The program lists at most some hundred of them, and
/// `count` is the number of all.
#[derive(Debug, Default, Deserialize, PartialEq)]
pub struct Gaps {
    #[serde(default)]
    files: Vec<Gap>,
    #[serde(default)]
    count: usize,
    #[serde(skip)]
    root: PathBuf,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
struct Gap {
    path: String,
    /// The lines that did not parse, such as `3-3,10-14`.
    #[serde(default)]
    error_ranges: String,
    /// The last line of a file that did not parse at all.
    #[serde(default)]
    range_end: usize,
}

impl Gap {
    /// The same file with only those of its lines that hold one of the `names`. None if there is no such line.
    fn with_names(&self, root: &Path, names: &[&str]) -> Option<Gap> {
        let text = std::fs::read(root.join(&self.path)).ok()?;
        let text = String::from_utf8_lossy(&text);
        let ranges: Vec<(usize, usize)> =
            self.error_ranges.split(',').filter_map(|range| range.split_once('-')).filter_map(|(first, last)| Some((first.parse().ok()?, last.parse().ok()?))).collect();
        let is_unread = |number: usize| ranges.iter().any(|(first, last)| (*first..=*last).contains(&number));
        let holding = text.lines().enumerate().map(|(at, line)| (at + 1, line)).filter(|(number, line)| is_unread(*number) && names.iter().any(|name| names::is_in(line, name)));
        let error_ranges = holding.map(|(number, _)| format!("{number}-{number}")).collect::<Vec<_>>().join(",");
        (!error_ranges.is_empty()).then(|| Gap { error_ranges, ..self.clone() })
    }
}

/// What an answer needs to say about partly parsed files, each in one line.
#[derive(Debug, PartialEq)]
pub enum Note {
    /// The files that the answer depends on, with their lines.
    Files(String),
    /// How many files of which projects, for an answer that lacks what was asked for.
    Counts(String),
}

/// What an answer is about, which says on which files it depends.
#[derive(Debug, Clone, Copy)]
pub enum Asked<'a> {
    /// The definitions of a name in all projects of a work tree or a repository, and those that have the name itself.
    Name { named: &'a [lookup::Place], tree: Option<&'a Path>, home: &'a Path },
    /// The definitions or the text that one project has, or nothing.
    Rows { project: &'a str, is_empty: bool },
    /// The callers of a function in one project.
    Callers { project: &'a str, function: &'a str },
}

/// True if `text` names the file `path`, whole or as the end of a longer path. `bad.rs` is not
/// named by `not_bad.rs` or by `bad.rs.orig`.
fn names_file(text: &str, path: &str) -> bool {
    let inside = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    !path.is_empty()
        && text.match_indices(path).any(|(at, _)| {
            let before = text.get(..at).and_then(|start| start.chars().next_back());
            let mut after = text.get(at + path.len()..).unwrap_or_default().chars();
            let (next, second) = (after.next(), after.next());
            let goes_on = next.is_some_and(|c| inside(c) || c == '/') || (next == Some('.') && second.is_some_and(char::is_alphanumeric));
            !before.is_some_and(|c| inside(c) || c == '.') && !goes_on
        })
}

/// The first line ranges of `ranges`, each as short as it can be: `3, 10-14` for `3-3,10-14`.
fn lines(ranges: &str) -> String {
    let short = |range: &str| range.split_once('-').filter(|(first, last)| first == last).map_or(range, |(first, _)| first).to_string();
    cut(ranges.split(',').map(short).collect(), MOST_RANGES, "places")
}

/// The first `most` of the `parts`, and how many others there are. One other needs no more room than its number.
fn cut(mut parts: Vec<String>, most: usize, what: &str) -> String {
    let more = if parts.len() > most + 1 { parts.len() - most } else { 0 };
    parts.truncate(parts.len() - more);
    let more = if more > 0 { format!(" and {more} more {what}") } else { String::new() };
    parts.join(", ") + &more
}

/// The note for the partly parsed files, with the lines that `shown` leaves of each.
fn of_files(projects: &[(String, Gaps)], shown: impl Fn(&str, &Path, &Gap) -> Option<Gap>) -> Option<Note> {
    let of = |project: &str| if projects.len() > 1 { format!(" of {project}") } else { String::new() };
    let all = projects.iter().flat_map(|(project, gaps)| gaps.files.iter().filter_map(|gap| shown(project, &gaps.root, gap)).map(move |gap| (project, gap)));
    let shown: Vec<String> = all.map(|(project, gap)| format!("{}{} (lines {})", gap.path, of(project), lines(&gap.error_ranges))).collect();
    (!shown.is_empty()).then(|| Note::Files(cut(shown, MOST_NAMED, "files")))
}

/// The note for an answer that found nothing, or not all. The projects with the most such files come first.
fn of_counts(mut projects: Vec<(String, Gaps)>) -> Option<Note> {
    projects.sort_by(|a, b| b.1.count.cmp(&a.1.count).then_with(|| a.0.cmp(&b.0)));
    let files = |count: usize| if count == 1 { "1 file".to_string() } else { format!("{count} files") };
    let shown: Vec<String> = projects.iter().map(|(project, gaps)| format!("{} of {project}", files(gaps.count))).collect();
    (!shown.is_empty()).then(|| Note::Counts(cut(shown, MOST_NAMED, "projects")))
}

impl Indexer {
    /// The partly parsed files of a project. No list is no reason to fail an answer, so an error
    /// gives an empty one.
    async fn gaps(&self, project: &str) -> Gaps {
        match self.graph("index_status", json!({"project": project, "diagnostics": "full"})).await {
            Ok(status) => {
                let mut gaps = Status::deserialize(&status).unwrap_or_default().gaps();
                // An agent reads the copy of this cache, and the graph can come from another one.
                if let Some(copy) = Copy::of_project(project) {
                    gaps.root = self.layout().copy(copy, project);
                }
                gaps
            }
            Err(e) => {
                eprintln!("scratchcrew: no list of the partly read files of {project}: {e:#}");
                Gaps::default()
            }
        }
    }

    /// The partly parsed files of each of the `projects` that has some.
    async fn gaps_of(self: &Arc<Self>, projects: impl IntoIterator<Item = String>) -> Vec<(String, Gaps)> {
        let limit = Arc::new(tokio::sync::Semaphore::new(AT_ONCE * 2));
        let mut running = tokio::task::JoinSet::new();
        for project in projects.into_iter().filter(|project| !project.is_empty()) {
            let (me, limit) = (self.clone(), limit.clone());
            running.spawn(async move {
                let _turn = limit.acquire().await;
                let gaps = me.gaps(&project).await;
                (project, gaps)
            });
        }
        let mut found = running.join_all().await;
        found.retain(|(_, gaps)| gaps.count > 0);
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found
    }

    /// The note for the answer `text`. An answer with definitions or text depends on the files that it names. One
    /// that lacks the name depends on each file that was searched. An answer with callers depends on every file that
    /// holds the name of the function as text, because a call in lines that did not parse is in no graph. If the
    /// answer is about one name, only the lines that hold it count.
    pub async fn gap_note(self: &Arc<Self>, asked: Asked<'_>, text: &str) -> Option<Note> {
        match asked {
            Asked::Name { named, tree, home } => {
                if named.is_empty() {
                    let searched = lookup::scopes(&self.lookup_catalogs(tree, home)).into_iter().map(|scope| scope.project);
                    return of_counts(self.gaps_of(searched).await);
                }
                let projects: BTreeSet<String> = named.iter().map(|place| place.project.clone()).collect();
                of_files(&self.gaps_of(projects).await, |project, root, gap| {
                    let names: Vec<&str> = named.iter().filter(|place| place.project == project && place.file == gap.path).map(|place| place.name.as_str()).collect();
                    gap.with_names(root, &names)
                })
            }
            Asked::Rows { project, is_empty } => {
                let gaps = self.gaps_of([project.to_string()]).await;
                if is_empty { of_counts(gaps) } else { of_files(&gaps, |_, _, gap| names_file(text, &gap.path).then(|| gap.clone())) }
            }
            Asked::Callers { project, function } => {
                let gaps = self.gaps_of([project.to_string()]).await;
                let is_whole = gaps.iter().all(|(_, gaps)| gaps.count == gaps.files.len());
                let name = lookup::plain_name(function).filter(|_| !gaps.is_empty())?;
                let input = json!({"project": project, "pattern": names::stem(&name), "limit": MOST_TEXT_HITS, "mode": "files"});
                let answer = self.graph("search_code", input).await.unwrap_or_default();
                let files = lookup::text_files(&answer).join("\n");
                let note = of_files(&gaps, |_, root, gap| gap.with_names(root, &[names::stem(&name)]).filter(|gap| names_file(&files, &gap.path)));
                // One of the files with the name can be one that a list lacks.
                let is_known = files.is_empty() || is_whole && !names::is_cut(&answer);
                note.or_else(|| if is_known { None } else { of_counts(gaps) })
            }
        }
    }

    /// The answer `text`, with the note of [`Indexer::gap_note`] if it needs one. `worker_dir` has the text of the notes.
    pub async fn with_gaps(self: &Arc<Self>, worker_dir: &Path, asked: Asked<'_>, text: String) -> String {
        let note = match self.gap_note(asked, &text).await {
            Some(Note::Files(files)) => prompts::note(worker_dir, "graph-gaps", &files),
            Some(Note::Counts(counts)) => prompts::note(worker_dir, "graph-gaps-counts", &counts),
            None => return text,
        };
        match note {
            Ok(note) => format!("{}\n\n{note}", text.trim_end()),
            Err(e) => {
                eprintln!("scratchcrew: {e:#}");
                text
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    /// A graph program with one project `p` whose file src/bad.rs did not parse in line 3, where the
    /// text `hidden` is. The project `clean` has no such file, and `broken` gives no status.
    const PROGRAM: &str = r#"#!/usr/bin/env python3
import json, os, sys
for line in sys.stdin:
    message = json.loads(line)
    if "id" not in message:
        continue
    if message["method"] == "initialize":
        result = {"protocolVersion": "2025-03-26"}
    elif message["method"] == "tools/list":
        result = {"tools": []}
    else:
        tool, asked = message["params"]["name"], message["params"]["arguments"]
        root = os.path.join(os.path.dirname(sys.argv[0]), asked["project"])
        partial = [{"path": "src/bad.rs", "error_ranges": "3-3"}] if asked["project"] in ("p", "lib-s") else []
        if tool == "index_status" and asked["project"] == "broken":
            result = {"isError": True, "content": [{"type": "text", "text": "no such project"}]}
        elif tool == "index_status":
            answer = {"root_path": root, "project": asked["project"], "parse_partial": {"files": partial, "count": len(partial)}} if asked.get("diagnostics") == "full" else {}
            result = {"content": [{"type": "text", "text": json.dumps(answer)}]}
        else:
            files = ["src/bad.rs", "src/fine.rs"] if asked["pattern"] == "hidden" else ["src/fine.rs"]
            answer = {"files": files, "has_more": asked["pattern"] == "common"}
            result = {"content": [{"type": "text", "text": json.dumps(answer)}]}
    print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
"#;

    fn bed() -> (Folder, Arc<Indexer>) {
        let dir = Folder::new("scratchcrew-gaps");
        let tool = dir.join("graph");
        scratchcrew_testing::script(&tool, PROGRAM).unwrap();
        for project in ["p", "cache/lib/lib-s"] {
            dir.file(&format!("{project}/src/bad.rs"), "fn after() {}\nfill\nhidden common fill Fill! refill\nafter\n");
        }
        let indexer = Arc::new(Indexer::plain(tool, dir.join("cache")));
        (dir, indexer)
    }

    #[tokio::test]
    async fn a_note_comes_for_the_files_of_an_answer_and_for_the_files_with_the_text_of_a_traced_name() {
        let (_dir, indexer) = bed();
        let line = || Some(Note::Files("src/bad.rs (lines 3)".into()));
        let rows = async |project: &str, text: &str| indexer.gap_note(Asked::Rows { project, is_empty: text.is_empty() }, text).await;
        assert_eq!(rows("p", "  p.src.bad.after Function src/bad.rs 5-5").await, line());
        assert_eq!(rows("p", "  p.src.fine.fine Function src/fine.rs 1-1").await, None);
        assert_eq!(rows("p", "").await, Some(Note::Counts("1 file of p".into())), "the name can be in the lines that did not parse");
        assert_eq!(rows("lib-s", "src/bad.rs").await, line(), "headers can fail to parse too");
        assert_eq!((rows("clean", "src/bad.rs").await, rows("clean", "").await), (None, None));
        assert_eq!((rows("broken", "src/bad.rs").await, rows("", "src/bad.rs").await), (None, None), "no list is no reason to fail");
        let callers = async |function: &str| indexer.gap_note(Asked::Callers { project: "p", function }, "callers: 2").await;
        assert_eq!(callers("p.src.fine.hidden").await, line(), "a call in the lines that did not parse");
        assert_eq!((callers("other").await, callers("hid").await), (None, None));
        assert_eq!(callers("common").await, Some(Note::Counts("1 file of p".into())), "not all files with the text are known");
    }

    /// A lookup reads all projects, and its note must say no more than what the answer depends on.
    #[tokio::test]
    async fn a_lookup_names_the_files_of_its_own_definitions_or_counts_those_of_each_project() {
        let (dir, indexer) = bed();
        let tree = dir.join("tree");
        std::fs::create_dir_all(&tree).unwrap();
        let entry = |project: &str| super::super::Entry { name: project.into(), project: Some(project.into()), ..Default::default() };
        let catalog = super::super::Catalog { root: tree.clone(), project: "p".into(), libraries: ["lib-s", "clean", "broken"].map(entry).into(), ..Default::default() };
        super::super::write_json(&indexer.list_file(&tree), &catalog).unwrap();
        let note = async |named: &[lookup::Place]| indexer.gap_note(Asked::Name { named, tree: Some(&tree), home: &tree }, "").await;
        let place = |name: &str, project: &str, file: &str| lookup::Place { project: project.into(), file: file.into(), name: name.into() };
        let found = place("fill", "p", "src/bad.rs");
        let line = Some(Note::Files("src/bad.rs (lines 3)".into()));
        assert_eq!(note(std::slice::from_ref(&found)).await, line);
        assert_eq!(note(&[place("Fill", "p", "src/bad.rs")]).await, line);
        for name in ["FILL", "after", "hid"] {
            assert_eq!(note(&[place(name, "p", "src/bad.rs")]).await, None, "no line that did not parse holds {name}");
        }
        assert_eq!(note(&[place("fill", "p", "src/fine.rs")]).await, None);
        assert_eq!(note(&[found, place("fill", "lib-s", "src/bad.rs")]).await, Some(Note::Files("src/bad.rs of lib-s (lines 3), src/bad.rs of p (lines 3)".into())));
        assert_eq!(note(&[]).await, Some(Note::Counts("1 file of lib-s, 1 file of p".into())));
    }

    fn gaps(files: &[(&str, &str)], count: usize) -> Gaps {
        Gaps { files: files.iter().map(|(path, ranges)| Gap { path: path.to_string(), error_ranges: ranges.to_string(), range_end: 0 }).collect(), count, root: PathBuf::new() }
    }

    #[test]
    fn a_file_is_named_whole_or_as_the_end_of_a_longer_path_and_not_inside_another_name() {
        let named = ["x Function src/bad.rs 5-5 0 1", "file_path: /home/a/work/src/bad.rs", "\"file\":\"src/bad.rs\"", "src/bad.rs:12: let x", "src/bad.rs", "see src/bad.rs."];
        for text in named {
            assert!(names_file(text, "src/bad.rs"), "{text}");
        }
        for text in ["src/bad.rs.orig", "src/bad.rsx", "my-src/bad.rs", "lib.src/bad.rs", "src/bad.rs/x", "src/bad_rs", ""] {
            assert!(!names_file(text, "src/bad.rs"), "{text}");
        }
        assert!(!names_file("anything", ""));
        assert!(names_file("ä src/bäd.rs ö", "src/bäd.rs"));
    }

    fn of_answer(projects: &[(String, Gaps)], answer: &str) -> Option<Note> {
        of_files(projects, |_, _, gap| names_file(answer, &gap.path).then(|| gap.clone()))
    }

    #[test]
    fn the_program_gives_its_list_in_the_status_of_a_project() {
        let status = json!({"project": "p", "parse_partial": {"files": [{"path": "src/bad.rs", "error_ranges": "3-3"}], "count": 1, "truncated": false}, "parse_unusable": {"files": [{"path": "a/data.h", "whole_file": true, "range_end": 87}], "count": 1}});
        let known = Status::deserialize(&status).unwrap().gaps();
        assert_eq!(of_answer(&[("p".into(), known)], "src/bad.rs a/data.h"), Some(Note::Files("src/bad.rs (lines 3), a/data.h (lines 1-87)".into())));
        assert_eq!(Status::deserialize(&json!({"project": "p", "nodes": 3})).unwrap().gaps(), Gaps::default());
    }

    #[test]
    fn a_note_is_one_line_also_for_many_files_and_projects() {
        let files: Vec<(String, String)> = (0..8).map(|n| (format!("src/f{n}.rs"), "1-2".to_string())).collect();
        let files: Vec<(&str, &str)> = files.iter().map(|(p, r)| (p.as_str(), r.as_str())).collect();
        let answer: String = files.iter().map(|(p, _)| format!("{p}\n")).collect();
        let one = [("p".to_string(), gaps(&files, 7674))];
        assert_eq!(of_answer(&one, &answer), Some(Note::Files("src/f0.rs (lines 1-2), src/f1.rs (lines 1-2), src/f2.rs (lines 1-2) and 5 more files".into())));
        assert_eq!(of_answer(&one, "src/fine.rs"), None, "a list that is not whole says nothing about another file");
        let cut = of_answer(&[("p".to_string(), gaps(&[("a.rs", "1-1,3-4,5-5,6-6,7-7,8-8,9-9,10-12")], 1))], "a.rs");
        assert_eq!(cut, Some(Note::Files("a.rs (lines 1, 3-4, 5, 6, 7, 8 and 2 more places)".into())));
        let many = [("a", 831), ("b", 7067), ("c", 1), ("d", 1), ("e", 1)].map(|(name, count)| (name.to_string(), gaps(&[], count)));
        assert_eq!(of_counts(many.into()), Some(Note::Counts("7067 files of b, 831 files of a, 1 file of c and 2 more projects".into())));
        assert_eq!(of_counts(Vec::new()), None);
    }
}
