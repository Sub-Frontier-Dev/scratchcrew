//! The lines of a checklist that the orchestrator writes: each line starts with its name, C and a
//! number, also in a list, a box or a table. A line may end with its proof after `Check:`, and that
//! proof must be able to fail on this computer (`escapes`).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::LazyLock;

use anyhow::{Result, bail};
use regex::Regex;

use crate::plan::checklist_names;

/// The forms of a proof that lets itself drop out on this computer: it holds only if a tool or the
/// machine allows it, and else the line counts as not checked. The forms name the machine or the
/// report, so that a behavior of the product with a condition, such as "the poster if available" or
/// "exits when it cannot reach the database", is no escape.
static ESCAPES: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"\b(if|when|where) possible\s*([),.;:]|$)",
        r"\bif\b[^.;()]{0,80}\b(available|installed|present|supported) (here|locally|on this (machine|computer|host|box))\b",
        r"\b(if|when|unless|only if) (this|the) (machine|computer|host|box|runner) (can|cannot|can't|supports|allows|has)\b",
        r"\b(when|if) it (cannot|can't|can not)\s*([),.;:]|$)",
        r"\botherwise (state|report|note|skip|mark|say|write)\b",
        r"\bas not checked\b|\bnot checked here\b",
    ]
    .iter()
    .map(|p| Regex::new(&format!("(?i){p}")).expect("a valid pattern"))
    .collect()
});

fn proof(line: &str) -> Option<&str> {
    let at = line.to_lowercase().find("check:")?;
    line.get(at + "check:".len()..)
}

pub fn escapes(checklist: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for entry in entries(checklist) {
        let Some(proof) = proof(&entry.line) else { continue };
        if let Some(hit) = ESCAPES.iter().find_map(|pattern| pattern.find(proof)) {
            found.push((entry.name, hit.as_str().trim_end_matches([')', ',', '.', ';', ':']).trim().to_string()));
        }
    }
    found
}

/// Fails with the note for the orchestrator when a line of `checklist` has an escape. The planner
/// cannot change the checklist, so this runs before a planner starts.
pub fn refuse_escapes(worker_dir: &Path, checklist: &str) -> Result<()> {
    let found = escapes(checklist);
    if found.is_empty() {
        return Ok(());
    }
    let lines: Vec<String> = found.iter().map(|(name, words)| format!("- {name}: \"{words}\"")).collect();
    bail!("{}", scratchcrew_base::prompts::note(worker_dir, "checklist-escapes", &lines.join("\n"))?.trim_end())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub line: String,
}

/// The lines of a checklist in the order of their numbers. A name that two lines start with gives
/// its first line.
pub fn entries(checklist: &str) -> Vec<Entry> {
    let mut found = BTreeMap::new();
    for line in checklist.lines() {
        let mut rest = line.trim_start();
        if let Some(after) = rest.strip_prefix(['-', '*']).filter(|a| a.starts_with(char::is_whitespace)) {
            rest = after.trim_start();
        }
        for mark in ["[ ]", "[x]", "[X]"] {
            if let Some(after) = rest.strip_prefix(mark).filter(|a| a.starts_with(char::is_whitespace)) {
                rest = after.trim_start();
            }
        }
        if let Some(after) = rest.strip_prefix('|') {
            rest = after.trim_start();
        }
        rest = rest.trim_start_matches('*');
        if let Some(first) = checklist_names(rest).into_iter().next().filter(|name| rest.starts_with(name.as_str())) {
            let number = first.trim_start_matches('C').parse::<u64>().unwrap_or(0);
            found.entry((number, first.clone())).or_insert_with(|| Entry { name: first, line: line.to_string() });
        }
    }
    found.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_checklist_line_starts_with_its_name_in_a_list_a_box_or_a_table() {
        let checklist = "# Checklist\n- C2 (§1) second. Check: `b`\n- [ ] C1 first\n| **C10** | tenth |\nSee C3 for more.\n- C1 again\n";
        let found = entries(checklist);
        let names: Vec<&str> = found.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["C1", "C2", "C10"], "in the order of the numbers, and a line that only names one is none");
        assert_eq!(found[0].line, "- [ ] C1 first", "the first line of a name");
        assert_eq!(found[1].line, "- C2 (§1) second. Check: `b`");
    }

    #[test]
    fn a_proof_that_can_drop_out_on_this_computer_is_an_escape_and_a_condition_of_the_product_is_none() {
        // Proofs that hold only if the machine allows it, and other forms of the same escape.
        let checklist = "\
- C30 (§4.2) Both arches. Check: the CI workflow builds each arch; arm64 is built and inspected locally only if this machine can (state in the report when it cannot).
- C31 (§4.2) No AVX2. Check: the build log shows the flag; the binary runs under an emulated CPU without AVX2 if such an emulator is available here (otherwise state it as not checked).
- C40 the scan. Check: run the scan against a real server where possible.
- C41 the GPU path. Check: `make gpu` if the host has a GPU.
- C42 the image. Check: build the image when it can't, say so.
- C1 (§2) the poster. Check: the answer holds the poster URL if available, and a test asserts it.
- C2 (§3) start. Check: a test asserts that the app exits with 1 when it cannot reach the database.
- C3 (§4) defaults. Check: `make test` shows that values are taken where possible values are listed.
- C4 (§5) the IDs. Check: a test asserts a 400 otherwise.
- C5 if possible, keep it small (no proof here)
";
        let found = escapes(checklist);
        let names: Vec<&str> = found.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["C30", "C31", "C40", "C41", "C42"], "{found:?}");
        assert_eq!(found[1].1, "if such an emulator is available here", "the words that let the proof drop out");
        assert_eq!(found[0].1, "only if this machine can");
    }
}
