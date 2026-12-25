//! The files that the graph program could parse only in part. The program owns the list, which its
//! tool `index_status` gives. This module owns the question which answer of a graph tool needs a
//! note about such a file. `server.rs` asks it for each answer that lists definitions, text or callers.

use serde::Deserialize;
use serde_json::json;

use super::{Indexer, lookup};

/// The most files that one note names.
const MOST_NAMED: usize = 5;
/// The most projects of one answer that are asked for their list.
const MOST_PROJECTS: usize = 8;
/// The most files with the text of a name that are compared with the list.
const MOST_TEXT_FILES: usize = 50;
/// The end of the name of a project of signature files. A provider writes them as declarations without
/// bodies, which no grammar takes as a whole file, so the program lists almost each of them. Their
/// declarations are in the graph all the same, and a note on each answer would teach a worker to skip it.
const SIGNATURES: &str = "-signatures";
/// The most characters of the line ranges of one file in a note.
const MOST_RANGES: usize = 60;

#[derive(Debug, Default, Deserialize)]
struct Status {
    #[serde(default)]
    parse_partial: Gaps,
}

/// The partly parsed files of one project. The program lists at most some hundred of them, and
/// `count` is the number of all.
#[derive(Debug, Default, Deserialize, PartialEq)]
pub struct Gaps {
    #[serde(default)]
    files: Vec<Gap>,
    #[serde(default)]
    count: usize,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
struct Gap {
    path: String,
    /// The lines that did not parse, such as `3-3,10-14`.
    #[serde(default)]
    error_ranges: String,
}

/// What an answer needs to say about partly parsed files.
#[derive(Debug, PartialEq)]
pub enum Note {
    /// One line for each such file that the answer depends on.
    Files(String),
    /// The program did not list all such files of a project. This many exist.
    Unlisted(usize),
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

/// The note for one answer. `text` holds the paths that the answer depends on: the answer itself,
/// or the files with the text of the name whose callers were asked for.
fn decide(projects: &[(String, Gaps)], text: &str) -> Option<Note> {
    let mut lines = Vec::new();
    for (project, gaps) in projects {
        for gap in gaps.files.iter().filter(|g| names_file(text, &g.path)) {
            let ranges: String = gap.error_ranges.chars().take(MOST_RANGES).collect();
            let more = if ranges.len() < gap.error_ranges.len() { " and more" } else { "" };
            let of = if projects.len() > 1 { format!(" of {project}") } else { String::new() };
            lines.push(format!("  {}{of}, lines {ranges}{more}", gap.path));
        }
    }
    if lines.is_empty() {
        let unlisted: usize = projects.iter().filter(|(_, g)| g.count > g.files.len()).map(|(_, g)| g.count).sum();
        return (unlisted > 0).then_some(Note::Unlisted(unlisted));
    }
    let more = lines.len().saturating_sub(MOST_NAMED);
    lines.truncate(MOST_NAMED);
    if more > 0 {
        lines.push(format!("  and {more} more files"));
    }
    Some(Note::Files(lines.join("\n")))
}

impl Indexer {
    /// The partly parsed files of a project. No list is no reason to fail an answer, so an error
    /// gives an empty one.
    async fn gaps(&self, project: &str) -> Gaps {
        match self.graph("index_status", json!({"project": project, "diagnostics": "full"})).await {
            Ok(status) => Status::deserialize(&status).map(|s| s.parse_partial).unwrap_or_default(),
            Err(e) => {
                eprintln!("scratchcrew: no list of the partly read files of {project}: {e:#}");
                Gaps::default()
            }
        }
    }

    /// The note for an answer of a graph tool about `projects`. An answer with definitions or text
    /// depends on the files that it names. An answer with the callers of `callers_of` depends on
    /// every file that holds this name as text, because a call in lines that did not parse is
    /// in no graph.
    pub async fn gap_note(&self, projects: &[&str], callers_of: Option<&str>, answer: &str) -> Option<Note> {
        let mut asked: Vec<&str> = projects.iter().copied().filter(|p| !p.is_empty() && !p.ends_with(SIGNATURES) && (projects.len() == 1 || answer.contains(p))).collect();
        asked.truncate(MOST_PROJECTS);
        let mut found = Vec::new();
        for project in asked {
            let gaps = self.gaps(project).await;
            if gaps.count > 0 {
                found.push((project.to_string(), gaps));
            }
        }
        if found.is_empty() {
            return None;
        }
        let Some(name) = callers_of else { return decide(&found, answer) };
        let name = lookup::plain_name(name)?;
        let mut files = Vec::new();
        for (project, _) in &found {
            let input = json!({"project": project, "pattern": name, "limit": MOST_TEXT_FILES, "mode": "files"});
            files.extend(lookup::text_files(&self.graph("search_code", input).await.unwrap_or_default()));
        }
        decide(&found, &files.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A graph program with one project `p` whose file src/bad.rs did not parse in line 3, where the
    /// text `hidden` is. The project `clean` has no such file, and `broken` gives no status.
    const PROGRAM: &str = r#"#!/usr/bin/env python3
import json, sys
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
        partial = [{"path": "src/bad.rs", "error_ranges": "3-3"}] if asked["project"] in ("p", "p-signatures") else []
        if tool == "index_status" and asked["project"] == "broken":
            result = {"isError": True, "content": [{"type": "text", "text": "no such project"}]}
        elif tool == "index_status":
            answer = {"project": asked["project"], "parse_partial": {"files": partial, "count": len(partial)}} if asked.get("diagnostics") == "full" else {}
            result = {"content": [{"type": "text", "text": json.dumps(answer)}]}
        else:
            files = ["src/bad.rs", "src/fine.rs"] if asked["pattern"] == "hidden" else ["src/fine.rs"]
            result = {"content": [{"type": "text", "text": json.dumps({"files": files})}]}
    print(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}), flush=True)
"#;

    #[tokio::test]
    async fn a_note_comes_for_the_files_of_an_answer_and_for_the_files_with_the_text_of_a_traced_name() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-gaps-{}", scratchcrew_base::paths::random_hex(6)));
        let tool = dir.join("graph");
        scratchcrew_testing::script(&tool, PROGRAM).unwrap();
        let indexer = Indexer {
            tool,
            cache: dir.join("cache"),
            providers: Default::default(),
            background: None,
            answer_within: None,
            graph: Default::default(),
            providers_for_workers: false,
            sandbox: None,
            worktrees: None,
            caches: Default::default(),
            secrets: Vec::new(),
            online: Default::default(),
            docs: None,
        };
        let line = Some(Note::Files("  src/bad.rs, lines 3-3".into()));
        assert_eq!(indexer.gap_note(&["p"], None, "  p.src.bad.after Function src/bad.rs 5-5").await, line);
        assert_eq!(indexer.gap_note(&["p"], None, "  p.src.fine.fine Function src/fine.rs 1-1").await, None);
        assert_eq!(indexer.gap_note(&["p"], Some("p.src.fine.hidden"), "callers: 0").await, line, "a call in the lines that did not parse");
        assert_eq!(indexer.gap_note(&["p"], Some("other"), "callers: 2").await, None);
        assert_eq!(indexer.gap_note(&["clean"], None, "src/bad.rs").await, None);
        assert_eq!(indexer.gap_note(&["broken"], None, "src/bad.rs").await, None, "no list is no reason to fail");
        assert_eq!(indexer.gap_note(&[""], None, "src/bad.rs").await, None);
        assert_eq!(indexer.gap_note(&["p-signatures"], None, "src/bad.rs").await, None, "signature files never parse whole");
        // Of several projects, only those that the answer names are asked.
        assert_eq!(indexer.gap_note(&["clean", "p"], None, "x in clean: src/bad.rs").await, None);
        assert_eq!(indexer.gap_note(&["clean", "p"], None, "x in p: src/bad.rs").await, line);
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn gaps(files: &[(&str, &str)], count: usize) -> Gaps {
        Gaps { files: files.iter().map(|(path, ranges)| Gap { path: path.to_string(), error_ranges: ranges.to_string() }).collect(), count }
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

    #[test]
    fn the_program_gives_its_list_in_the_status_of_a_project() {
        let status = json!({"project": "p", "parse_partial": {"files": [{"path": "src/bad.rs", "error_ranges": "3-3"}], "count": 1, "truncated": false}, "parse_unusable": {"files": [], "count": 0}});
        assert_eq!(Status::deserialize(&status).unwrap().parse_partial, gaps(&[("src/bad.rs", "3-3")], 1));
        assert_eq!(Status::deserialize(&json!({"project": "p", "nodes": 3})).unwrap().parse_partial, Gaps::default());
    }

    #[test]
    fn an_answer_gets_a_line_for_each_partly_read_file_that_it_names() {
        let one = [("p".to_string(), gaps(&[("src/bad.rs", "3-3,9-12"), ("gradlew", "178-178")], 2))];
        assert_eq!(decide(&one, "  p.src.bad.after Function src/bad.rs 5-5 0 1"), Some(Note::Files("  src/bad.rs, lines 3-3,9-12".into())));
        assert_eq!(decide(&one, "  p.src.fine.fine Function src/fine.rs 1-1 0 0"), None);
        assert_eq!(decide(&one, ""), None);
        let two = [("p".to_string(), gaps(&[("src/bad.rs", "3-3")], 1)), ("lib-x".to_string(), gaps(&[("x/Y.java", "7-8")], 1))];
        assert_eq!(decide(&two, "src/bad.rs\nx/Y.java"), Some(Note::Files("  src/bad.rs of p, lines 3-3\n  x/Y.java of lib-x, lines 7-8".into())));
    }

    #[test]
    fn a_long_list_and_long_line_ranges_are_cut() {
        let files: Vec<(String, String)> = (0..8).map(|n| (format!("src/f{n}.rs"), "1-2".to_string())).collect();
        let files: Vec<(&str, &str)> = files.iter().map(|(p, r)| (p.as_str(), r.as_str())).collect();
        let answer: String = files.iter().map(|(p, _)| format!("{p}\n")).collect();
        let Some(Note::Files(lines)) = decide(&[("p".to_string(), gaps(&files, 8))], &answer) else { panic!("no note") };
        assert_eq!(lines.lines().count(), 6, "{lines}");
        assert!(lines.ends_with("  and 3 more files"), "{lines}");
        let long = "1-2,".repeat(40);
        let Some(Note::Files(line)) = decide(&[("p".to_string(), gaps(&[("a.rs", &long)], 1))], "a.rs") else { panic!("no note") };
        assert_eq!(line, format!("  a.rs, lines {} and more", long.get(..60).unwrap()));
    }

    #[test]
    fn a_project_whose_list_is_not_whole_gets_the_number_of_its_files() {
        let cut = [("lib".to_string(), gaps(&[("a/B.java", "1-1")], 7674))];
        assert_eq!(decide(&cut, "c/D.java"), Some(Note::Unlisted(7674)));
        assert_eq!(decide(&cut, "a/B.java"), Some(Note::Files("  a/B.java, lines 1-1".into())));
    }
}
