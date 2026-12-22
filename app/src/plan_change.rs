//! The plan changes in the answers of the planner: the tasks that the part `Plan change:` of an
//! answer names, and the note that brings a change to a worker that runs. `ask` owns the answers
//! file and its entries. `scratchcrew hook answers` runs the note as an `after_tool` hook.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

use anyhow::{Context, Result};
use regex::Regex;

use crate::index::notes::Answer;
use crate::run_dir::RunDir;

/// The longest range of tasks that two numbers can name, such as `Tasks 3-13`. A longer one is a
/// slip, and only its two ends count.
const LONGEST_RANGE: u64 = 100;

static LABEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)plan change\s*:").expect("a valid pattern"));
/// `Task 4`, `Tasks 4 and 7`, `tasks 3-13`, `Task 14/15`: the word, then numbers with marks between them.
static NAMED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\btasks?\s+(\d+(?:\s*(?:,|/|&|-|–|and|or|to|through)\s*(?:(?:and|or)\s+)?\d+)*)").expect("a valid pattern"));
static PIECE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(\d+)|(-|–|to|through)").expect("a valid pattern"));

/// The part `Plan change:` of one answer, from behind its label to the end of the answer. None
/// for an answer without the part, and for one that says `none`.
pub fn change_of(answer: &str) -> Option<&str> {
    let rest = answer[LABEL.find_iter(answer).last()?.end()..].trim();
    let first = rest.trim_start_matches(['*', '`', '_', ' ']).to_lowercase();
    (!rest.is_empty() && !first.starts_with("none")).then_some(rest)
}

/// The tasks that the plan change of one answer names. An answer names them in its own words, so
/// each number behind the word task counts, also in a list and in a range.
pub fn tasks_of(answer: &str) -> BTreeSet<u64> {
    let mut tasks = BTreeSet::new();
    for list in change_of(answer).into_iter().flat_map(|change| NAMED.captures_iter(change)) {
        let (mut last, mut range) = (None, false);
        for piece in PIECE.captures_iter(&list[1]) {
            let Some(number) = piece.get(1).and_then(|n| n.as_str().parse::<u64>().ok()) else {
                range = true;
                continue;
            };
            match last.filter(|from| range && *from < number && number - from <= LONGEST_RANGE) {
                Some(from) => tasks.extend(from..=number),
                None => drop(tasks.insert(number)),
            }
            (last, range) = (Some(number), false);
        }
    }
    tasks
}

fn read_seen(run: &RunDir) -> Option<usize> {
    std::fs::read_to_string(run.answers_seen()).ok()?.trim().parse().ok()
}

fn write_seen(run: &RunDir, count: usize) -> Result<()> {
    crate::shared_files::write_whole(&run.answers_seen(), count.to_string().as_bytes()).with_context(|| format!("cannot write {}", run.answers_seen().display()))
}

/// A worker starts with the first `count` answers of the plan in its input.
pub fn start(run: &RunDir, count: usize) -> Result<()> {
    write_seen(run, count)
}

/// The worker got answer `number` as the result of its own question. If it saw all answers before
/// it, it has seen this one too.
pub fn saw_own(run: &RunDir, number: usize) -> Result<()> {
    let _held = crate::flock::Held::wait(crate::flock::open(&run.answers_seen_lock())?).context("cannot take the lock of the seen answers")?;
    if read_seen(run).is_some_and(|seen| seen + 1 == number) {
        write_seen(run, number)?;
    }
    Ok(())
}

/// The note after a tool call of a worker of task `task`: the answers of the planner that came
/// since its last look and that change its task. None if there is none. A worker without a count
/// of seen answers starts to count now, so it never gets the answers of the whole run at once.
pub fn after_tool(run: &RunDir, worker_dir: &Path, answers: &Path, task: u64) -> Result<Option<Answer>> {
    let Ok(text) = std::fs::read_to_string(answers) else { return Ok(None) };
    let count = crate::ask::count(&text);
    let _held = crate::flock::Held::wait(crate::flock::open(&run.answers_seen_lock())?).context("cannot take the lock of the seen answers")?;
    let Some(seen) = read_seen(run) else {
        write_seen(run, count)?;
        return Ok(None);
    };
    if count <= seen {
        return Ok(None);
    }
    write_seen(run, count)?;
    let new: Vec<&str> = crate::ask::bodies_after(&text, seen).into_iter().filter(|body| tasks_of(body).contains(&task)).map(str::trim).collect();
    if new.is_empty() {
        return Ok(None);
    }
    Ok(Some(Answer { note: crate::prompts::note(worker_dir, "plan-change", &new.join("\n\n"))? }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tasks(change: &str) -> Vec<u64> {
        tasks_of(&format!("Status: done\n\nAnswer: Choose (a) for Task 99.\n\nPlan change: {change}")).into_iter().collect()
    }

    #[test]
    fn the_tasks_of_a_plan_change_are_read_in_each_way_that_a_planner_names_them() {
        // The free forms that planners write, and the fixed form that the prompt asks for.
        assert_eq!(tasks("Tasks 4 and 7 may edit Orders.kt despite their file lists. Task 8 needs no change. No Check change."), [4, 7, 8]);
        assert_eq!(tasks("Task 1's build gains the one dependency above; Task 3 keeps its way."), [1, 3]);
        assert_eq!(tasks("\n- Task 5: the client takes the header from the config.\n- Files of Task 12: src/A.kt, src/B.kt"), [5, 12]);
        assert_eq!(tasks("tasks 3-5, 9 and 11 read the new name. Task 14/15 keep theirs. Tasks 20 to 22 wait."), [3, 4, 5, 9, 11, 14, 15, 20, 21, 22]);
        assert_eq!(tasks("Tasks 3–5 or 8."), [3, 4, 5, 8]);
        assert_eq!(tasks("**none**"), [] as [u64; 0]);
        assert_eq!(tasks("None. Task 3 stays as it is."), [] as [u64; 0], "a change that says none names no task");
        assert_eq!(tasks("the conventions gain one line"), [] as [u64; 0], "a change of no task");
        assert_eq!(tasks("Tasks 9-3 and 1-900"), [1, 3, 9, 900], "a range that is no range counts by its ends");
        assert_eq!(tasks_of("Answer: Task 4 does it.").len(), 0, "the answer part alone changes no plan");
        assert_eq!(tasks_of("Plan change: none\n\nlater\n\nPlan change: Task 2 moves.").into_iter().collect::<Vec<_>>(), [2], "the last part counts");
    }

    #[test]
    fn a_running_worker_gets_each_new_answer_that_changes_its_task_once() {
        let root = crate::testing::Folder::new("plan-change");
        let (run, worker_dir, answers) = (RunDir(root.0.join("run")), Path::new(env!("CARGO_MANIFEST_DIR")).join("../worker"), root.0.join("plan.answers.md"));
        std::fs::create_dir_all(&run.0).unwrap();
        let entry =
            |n: usize, task: u64, change: &str| crate::ask::entry(n, "coder", Some(&task.to_string()), "Which?", &format!("Status: done\n\nAnswer: (a).\n\nPlan change: {change}"));
        std::fs::write(&answers, entry(1, 2, "Task 7 uses the new name.")).unwrap();
        // The worker of task 7 started with answer 1 in its input.
        start(&run, 1).unwrap();
        assert_eq!(after_tool(&run, &worker_dir, &answers, 7).unwrap(), None);
        let more = [entry(2, 3, "none"), entry(3, 4, "Tasks 4 and 7 may edit Store.kt."), entry(4, 5, "Task 9 waits.")].concat();
        std::fs::write(&answers, [entry(1, 2, "Task 7 uses the new name."), more].concat()).unwrap();
        let note = after_tool(&run, &worker_dir, &answers, 7).unwrap().expect("answer 3 changes task 7").note;
        assert!(note.contains("## Answer 3 (task 4, coder)") && note.contains("Tasks 4 and 7 may edit Store.kt."), "{note}");
        assert!(!note.contains("Answer 1") && !note.contains("Answer 2") && !note.contains("Answer 4"), "{note}");
        assert_eq!(after_tool(&run, &worker_dir, &answers, 7).unwrap(), None, "each answer comes once");
        // Its own question: the answer came back as the result of the tool.
        let own = entry(5, 7, "Task 7 keeps its check.");
        std::fs::write(&answers, [std::fs::read_to_string(&answers).unwrap(), own].concat()).unwrap();
        saw_own(&run, 5).unwrap();
        assert_eq!(after_tool(&run, &worker_dir, &answers, 7).unwrap(), None);
        // A worker without a count starts now, and a missing file is no error.
        let other = RunDir(root.0.join("other"));
        std::fs::create_dir_all(&other.0).unwrap();
        assert_eq!(after_tool(&other, &worker_dir, &answers, 7).unwrap(), None);
        assert_eq!(read_seen(&other), Some(5));
        assert_eq!(after_tool(&run, &worker_dir, &root.0.join("none.md"), 7).unwrap(), None);
    }
}
