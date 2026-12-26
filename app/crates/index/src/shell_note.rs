//! The note after a command of a worker that only reads or searches files: the `after_tool` hook
//! `scratchcrew hook shell-reads`. It owns one rule: a command that is one call of a program that
//! shows a file or searches files gets a note that names the file tool for that job. The file tools
//! give lines with their numbers and have a limit of their own, and a command has neither.
//!
//! A command that filters the output of another command, writes a file or runs more than one program
//! gets no note: only a file tool can replace a plain read or search. Library code that a command
//! reads by hand has its own note (`index::notes`).

use std::path::Path;

use anyhow::Result;

use crate::index::notes::{Answer, Input, command_of, reads_by_hand};

/// What a plain command does with files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Shows a file or a part of it.
    Read,
    /// Searches files for a pattern.
    Search,
}

impl Kind {
    /// The part of `worker/prompts/notes.md` with the note.
    fn part(self) -> &'static str {
        match self {
            Kind::Read => "shell-read",
            Kind::Search => "shell-search",
        }
    }
}

/// The programs that show a file.
const READERS: [&str; 5] = ["cat", "nl", "head", "tail", "less"];
/// The programs that search files.
const SEARCHERS: [&str; 4] = ["grep", "egrep", "fgrep", "rg"];
/// The signs of a command that is more than one call of one program, or that writes: a pipe, a list
/// of commands, a redirection, a command in a command, and a second line.
const MORE: [&str; 8] = ["|", ";", "&", ">", "<", "$(", "`", "\n"];

/// What the command does, with its program, if it is one plain read or search of files. A `cd` in
/// front of it does not count, and neither does a program without a file to read.
fn plain(command: &str) -> Option<(Kind, &str)> {
    let command = command.trim();
    // `cd FOLDER && program ...` is still one program.
    let command = match command.strip_prefix("cd ").and_then(|rest| rest.split_once("&&")) {
        Some((folder, rest)) if !folder.trim().contains(char::is_whitespace) => rest.trim(),
        _ => command,
    };
    if MORE.iter().any(|sign| command.contains(sign)) {
        return None;
    }
    let mut words = command.split_whitespace();
    let program = words.next()?;
    let arguments: Vec<&str> = words.collect();
    // A program without an argument that is no option reads its input, not a file.
    let names_a_file = arguments.iter().any(|word| !word.starts_with('-'));
    let kind = match program {
        _ if READERS.contains(&program) => Kind::Read,
        // `sed -n` prints chosen lines. Without it, sed changes a text.
        "sed" if arguments.first() == Some(&"-n") && !arguments.iter().any(|word| word.starts_with("-i")) => Kind::Read,
        _ if SEARCHERS.contains(&program) => Kind::Search,
        _ => return None,
    };
    names_a_file.then_some((kind, program))
}

/// The note for one tool call, or None.
pub fn after_tool(worker_dir: &Path, input: &Input) -> Result<Option<Answer>> {
    if !input.ran || input.tool != "bash" {
        return Ok(None);
    }
    let command = command_of(&input.arguments);
    if reads_by_hand(&command) {
        return Ok(None);
    }
    let Some((kind, program)) = plain(&command) else { return Ok(None) };
    let texts = scratchcrew_base::prompts::Parts::load(worker_dir, "notes.md")?;
    Ok(Some(Answer { note: texts.get(kind.part(), &[("PROGRAM", program)]) }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_one_plain_read_or_search_of_files_is_a_job_for_a_file_tool() {
        for (command, expected) in [
            ("cat src/a.rs", Some((Kind::Read, "cat"))),
            ("nl -ba src/a.rs", Some((Kind::Read, "nl"))),
            ("head -n 40 src/a.rs", Some((Kind::Read, "head"))),
            ("tail -20 build.log", Some((Kind::Read, "tail"))),
            ("sed -n '10,40p' src/a.rs", Some((Kind::Read, "sed"))),
            ("cd app && cat src/a.rs", Some((Kind::Read, "cat"))),
            ("  cat   src/a.rs  ", Some((Kind::Read, "cat"))),
            ("grep -rn 'fn main' src", Some((Kind::Search, "grep"))),
            ("rg --files-with-matches Config app", Some((Kind::Search, "rg"))),
            ("cd app && grep -n Config src/lib.rs", Some((Kind::Search, "grep"))),
            // More than one program, or the output of another command.
            ("./gradlew test | grep FAILED", None),
            ("cat src/a.rs | head -5", None),
            ("cat src/a.rs && cat src/b.rs", None),
            ("cat src/a.rs; ls", None),
            ("grep -c x $(git ls-files)", None),
            ("cat src/a.rs\ncat src/b.rs", None),
            // A command that writes.
            ("cat > src/a.rs", None),
            ("cat src/a.rs > copy.rs", None),
            ("sed -i 's/a/b/' src/a.rs", None),
            ("sed 's/a/b/' src/a.rs", None),
            ("sed -n -i '1p' src/a.rs", None),
            // No file to read, or another program.
            ("cat", None),
            ("grep -n", None),
            ("ls -la src", None),
            ("git grep -n Config", None),
            ("catalog src/a.rs", None),
            ("cd my folder && cat a.rs", None),
            ("", None),
        ] {
            assert_eq!(plain(command), expected, "{command:?}");
        }
    }

    #[test]
    fn the_note_names_the_file_tool_and_the_program_of_the_command() {
        let worker_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker");
        let call = |tool: &str, command: &str, ran: bool| Input {
            session_id: "s".into(),
            tool: tool.into(),
            arguments: json!({"command": command}),
            result: "one\n".into(),
            is_error: false,
            ran,
        };
        let note = |input: Input| after_tool(&worker_dir, &input).unwrap().map(|answer| answer.note);
        let read = note(call("bash", "sed -n '1,20p' src/a.rs", true)).unwrap();
        assert!(read.contains("`read`") && read.contains("`sed`") && !read.contains('{'), "{read}");
        let search = note(call("bash", "grep -rn Config src", true)).unwrap();
        assert!(search.contains("`grep` tool") && search.contains("`context`") && !search.contains('{'), "{search}");
        assert_eq!(note(call("bash", "./gradlew test | grep FAILED", true)), None, "a filter of an output is a job for a command");
        assert_eq!(note(call("bash", "cat src/a.rs", false)), None, "a call that did not run brought nothing");
        assert_eq!(note(call("read", "cat src/a.rs", true)), None, "only a command");
    }
}
