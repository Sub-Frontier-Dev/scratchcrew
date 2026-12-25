//! The catalog of the code index of one repository: its libraries (`Entry`), their projects, and
//! the texts that the agents read in front of a task and after a new index.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

const MOST_LISTED: usize = 30;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    pub ecosystem: String,
    pub name: String,
    pub version: String,
    pub direct: bool,
    pub standard: bool,
    pub project: Option<String>,
    pub note: Option<String>,
    /// It came from a package registry on request, and the build does not use it.
    #[serde(default)]
    pub resolved: bool,
    /// How a name of this library is imported. See docs/providers.md.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub import_skip: usize,
    /// For a related library: the direct library that it sits next to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub near: Option<String>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Catalog {
    pub root: PathBuf,
    pub project: String,
    pub libraries: Vec<Entry>,
    #[serde(default)]
    pub problems: Vec<String>,
    /// Libraries that a platform of the build manages, with their versions.
    #[serde(default)]
    pub managed: Vec<String>,
    /// The git tree of the files that the graph of `project` was built from (`git::files_tree`).
    /// None if it is unknown, or if the folder had other files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<String>,
    /// The folder that the graph of `project` belongs to, if it is not `root`: the checkout of the
    /// repository, whose graph this work tree reads. `index::takeover` owns the rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lender: Option<PathBuf>,
    /// The project that this work tree read before it got a graph of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_project: Option<String>,
    /// The build files and the providers that the list of libraries was made from (`Indexer::list_key`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_files: Option<String>,
    /// The providers could run the build tool for the list of libraries.
    #[serde(default)]
    pub build_tool: bool,
    /// The way to the web was closed when the list of libraries was made.
    #[serde(default)]
    pub web_closed: bool,
    /// What became of the libraries that the caller asked for by name.
    #[serde(skip)]
    pub asked: Vec<super::asked::Asked>,
    /// Libraries next to the direct ones, which a job in the background indexes.
    #[serde(skip)]
    pub related: Vec<Entry>,
    /// The job for the related libraries has not finished.
    #[serde(skip)]
    pub related_pending: bool,
    #[serde(skip)]
    pub fresh: Vec<String>,
}

impl Catalog {
    pub fn change_text(&self) -> String {
        self.fresh_text() + &self.gaps_text()
    }

    fn fresh_text(&self) -> String {
        if self.fresh.is_empty() {
            return String::new();
        }
        format!("New library projects since the last index: {}. Look up their API there before you use them.\n", self.fresh.join(", "))
    }

    fn gaps_text(&self) -> String {
        let mut out = String::new();
        let missing: Vec<&Entry> = self.libraries.iter().filter(|e| e.direct && e.project.is_none()).collect();
        for entry in missing.iter().take(15) {
            out += &format!("Not indexed: {} {} ({})\n", entry.name, entry.version, entry.note.as_deref().unwrap_or("not built yet"));
        }
        if missing.len() > 15 {
            out += &format!("Not indexed: {} more libraries\n", missing.len() - 15);
        }
        for problem in &self.problems {
            out += &format!("Problem: {problem}\n");
        }
        out
    }

    pub fn text(&self) -> String {
        let mut out = format!("## Code index\n\nProject of this repository: {}\nFolder of this repository: {}\n", self.project, self.root.display());
        let ready: Vec<&str> = self.libraries.iter().filter_map(|e| e.project.as_deref()).collect();
        if !ready.is_empty() {
            out += &format!("Library projects: {}\n", ready.join(", "));
            out += "Look up every name from a library in these projects before you use it. Do not write it from memory.\n";
        }
        out += &self.fresh_text();
        let near: Vec<&str> = self.related.iter().filter_map(|e| e.project.as_deref()).collect();
        if !near.is_empty() {
            let shown = near.iter().take(MOST_LISTED).copied().collect::<Vec<_>>().join(", ");
            let more = near.len().saturating_sub(MOST_LISTED);
            let more = if more > 0 { format!(" and {more} more") } else { String::new() };
            out += &format!("Projects of related libraries (other modules of your libraries, and the libraries that they use): {shown}{more}\n");
        }
        if self.related_pending {
            out += "More related libraries are being indexed in the background.\n";
        }
        if !ready.is_empty() || !near.is_empty() {
            out += "If you do not know the project of a name, call code_lookup with the name. It searches all of these projects at once.\n";
        }
        out += &self.gaps_text();
        let other = self.libraries.iter().filter(|e| !e.direct && !e.resolved && e.project.is_none()).count();
        if other > 0 {
            out += &format!("{other} libraries that other libraries use are not indexed yet.\n");
        }
        if !self.managed.is_empty() {
            out += &format!(
                "The platforms of this build manage {} libraries. To find the name of a library that the build needs, run: scratchcrew artifacts WORD\n",
                self.managed.len()
            );
        }
        for asked in &self.asked {
            out += &asked.text();
        }
        out += "If you have the code_index tool of the web server, use it to index one more library or to build again. Give it the folder above and the library name. It also gets a library that the build does not use from its package registry.\n";
        out
    }
}
