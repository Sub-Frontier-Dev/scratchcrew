//! The plan changes in the answers of the planner: the tasks that the part `Plan change:` of an
//! answer names, and the note that brings a change to a worker that runs. `ask` owns the answers
//! file and its entries. `scratchcrew hook answers` runs the note as an `after_tool` hook.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

use anyhow::{Context, Result};
use regex::Regex;

use scratchcrew_base::run_dir::RunDir;
use scratchcrew_index::index::notes::Answer;

/// The longest range of tasks that two numbers can name, such as `Tasks 3-13`. A longer one is a
/// slip, and only its two ends count.
const LONGEST_RANGE: u64 = 100;

/// The label at the start of a line. A question that quotes the label has it behind a `>`.
static LABEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?mi)^[ \t*_`-]*plan change[*_`]*\s*:").expect("a valid pattern"));
/// A line that starts the next part of an answer, or one that scratchcrew adds below a report.
static NEXT_PART: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?mi)^[ \t*_`-]*(?:not done|not checked|answer|status|scratchcrew-usage|full error output)\b").expect("a valid pattern"));
/// `Task 4`, `Tasks 4 and 7`, `tasks 3-13`, `Task #2`, `Task 14/15`: the word, then numbers with marks between them.
static NAMED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\btasks?\s+#?(\d+(?:(?:[-–]|\s*(?:,|/|&)\s*|\s*,?\s+(?:and|or|then|to|through)\s+)#?\d+)*)").expect("a valid pattern"));
static PIECE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(\d+)|(-|–|to|through)").expect("a valid pattern"));
/// The fixed form of one line of a plan change: `- Task N: TEXT` or `- Files of Task N: PATHS`.
static FIXED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?mi)^[ \t]*[-*][ \t*_`]*(?:files of )?task #?(\d+)[*_`]*[ \t]*:").expect("a valid pattern"));
/// Who asked, in the heading of an entry of the answers file: the task and the role.
static ASKER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*## Answer \d+ \(task (\d+), ([^)]+)\)").expect("a valid pattern"));

/// The part `Plan change:` of one answer: from behind its last label to the next part of the
/// answer. None for an answer without the part, and for one that says `none`.
pub fn change_of(answer: &str) -> Option<&str> {
    let rest = answer.get(LABEL.find_iter(answer).last()?.end()..)?;
    let rest = NEXT_PART.find(rest).and_then(|next| rest.get(..next.start())).unwrap_or(rest).trim();
    let first = rest.trim_start_matches(['*', '`', '_', ' ']).to_lowercase();
    (!rest.is_empty() && !first.starts_with("none")).then_some(rest)
}

/// The tasks that the plan change of one answer names, however it names them: each number behind
/// the word task counts, also in a list and in a range. It can name a task that does not change,
/// as in `Task 8 needs no change`. That costs a worker of that task one note that it can ignore.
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

/// The tasks that the plan change of one answer names in the fixed form, one line for each. A
/// change of a task that is merged costs a whole round of work, so only this form counts for it.
pub fn fixed_tasks_of(answer: &str) -> BTreeSet<u64> {
    change_of(answer).into_iter().flat_map(|change| FIXED.captures_iter(change)).filter_map(|line| line[1].parse().ok()).collect()
}

/// True if a worker of `role` of task `task` asked the question of this entry of the answers file.
fn asked_by(entry: &str, task: u64, role: &str) -> bool {
    ASKER.captures(entry).is_some_and(|who| who[1].parse() == Ok(task) && who[2].trim() == role)
}

fn read_seen(run: &RunDir) -> Option<usize> {
    std::fs::read_to_string(run.answers_seen()).ok()?.trim().parse().ok()
}

fn write_seen(run: &RunDir, count: usize) -> Result<()> {
    scratchcrew_base::shared_files::write_whole(&run.answers_seen(), count.to_string().as_bytes()).with_context(|| format!("cannot write {}", run.answers_seen().display()))
}

/// A worker starts with the first `count` answers of the plan in its input.
pub fn start(run: &RunDir, count: usize) -> Result<()> {
    write_seen(run, count)
}

/// The note after a tool call of a worker of `role` of task `task`: the answers of the planner
/// that came since its last look and that change its task. None if there is none. The answer to
/// a question of its own role comes as the result of the tool, so not again here. A worker
/// without a count of seen answers starts to count now, so it never gets the answers of the
/// whole run at once.
pub fn after_tool(run: &RunDir, worker_dir: &Path, answers: &Path, (task, role): (u64, &str)) -> Result<Option<Answer>> {
    let Ok(text) = std::fs::read_to_string(answers) else { return Ok(None) };
    let count = crate::ask::count(&text);
    let _held = scratchcrew_base::flock::Held::wait(scratchcrew_base::flock::open(&run.answers_seen_lock())?).context("cannot take the lock of the seen answers")?;
    let Some(seen) = read_seen(run) else {
        write_seen(run, count)?;
        return Ok(None);
    };
    if count <= seen {
        return Ok(None);
    }
    let new = crate::ask::bodies_after(&text, seen).into_iter().filter(|entry| tasks_of(entry).contains(&task) && !asked_by(entry, task, role));
    let new: Vec<&str> = new.map(str::trim).collect();
    // The note first: a note that cannot be made comes at the next call.
    let note = if new.is_empty() { None } else { Some(Answer { note: scratchcrew_base::prompts::note(worker_dir, "plan-change", &new.join("\n\n"))? }) };
    write_seen(run, count)?;
    Ok(note)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(change: &str) -> String {
        format!(
            "## Answer 3 (task 99, coder)\n\nQuestion:\n\n> The earlier answer said: Plan change: Task 77 moves.\n\nStatus: done\n\nAnswer: Choose (a) for Task 98.\n\nPlan change: {change}\n\nNot done: none\nNot checked: whether Task 97 builds\nscratchcrew-usage: role=planner"
        )
    }

    fn tasks(change: &str) -> Vec<u64> {
        tasks_of(&answer(change)).into_iter().collect()
    }

    #[test]
    fn the_tasks_of_a_plan_change_are_read_in_each_way_that_a_planner_names_them() {
        // The free forms that planners write, and the fixed form that the prompt asks for.
        assert_eq!(tasks("Tasks 4 and 7 may edit Orders.kt despite their file lists. Task 8 needs no change. No Check change."), [4, 7, 8]);
        assert_eq!(tasks("Task 1's build gains the one dependency above; Task 3 keeps its way."), [1, 3]);
        assert_eq!(tasks("\n- Task 5: the client takes the header from the config.\n- Files of Task 12: src/A.kt, src/B.kt"), [5, 12]);
        assert_eq!(tasks("tasks 3-5, 9 and 11 read the new name. Task 14/15 keep theirs. Tasks 20 to 22 wait."), [3, 4, 5, 9, 11, 14, 15, 20, 21, 22]);
        assert_eq!(tasks("Tasks 3–5 or 8, then 10. Task #2 too."), [2, 3, 4, 5, 8, 10]);
        assert_eq!(tasks("Task 5 – 12 lines of its ticket change."), [5], "a dash with spaces is no range");
        assert_eq!(tasks("**none**"), [] as [u64; 0]);
        assert_eq!(tasks("None. Task 3 stays as it is."), [] as [u64; 0], "a change that says none names no task");
        assert_eq!(tasks("the conventions gain one line"), [] as [u64; 0], "a change of no task");
        assert_eq!(tasks("Tasks 9-3 and 1-900"), [1, 3, 9, 900], "a range that is no range counts by its ends");
        // Only the part itself counts: not the answer, a quoted label of the question, or the lines after it.
        assert_eq!(tasks_of("Answer: Task 4 does it.").len(), 0);
        assert_eq!(tasks_of("> Plan change: Task 5 moves.\n\nAnswer: no.").len(), 0, "a label that the question quotes");
        assert_eq!(tasks_of("Plan change: none\n\nlater\n\n**Plan change:** Task 2 moves.").into_iter().collect::<Vec<_>>(), [2], "the last part counts");
    }

    #[test]
    fn a_merged_task_counts_only_in_the_fixed_form_of_a_plan_change() {
        let fixed = |change: &str| fixed_tasks_of(&answer(change)).into_iter().collect::<Vec<u64>>();
        assert_eq!(fixed("\n- Task 5: the client takes the header from the config.\n- Files of Task 12: src/A.kt\n* **Task 7**: one more case"), [5, 7, 12]);
        assert_eq!(fixed("Tasks 4 and 7 may edit Orders.kt. Task 8 needs no change."), [] as [u64; 0], "free text names no task for sure");
        assert_eq!(fixed("\n- No change for Task 4.\n- Task 6 keeps its check"), [] as [u64; 0]);
        assert_eq!(fixed("none"), [] as [u64; 0]);
    }

    #[test]
    fn a_running_worker_gets_each_new_answer_that_changes_its_task_once() {
        let root = scratchcrew_testing::Folder::new("plan-change");
        let (run, worker_dir, answers) = (RunDir(root.0.join("run")), Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker"), root.0.join("plan.answers.md"));
        std::fs::create_dir_all(&run.0).unwrap();
        let entry = |n: usize, task: u64, role: &str, change: &str| {
            crate::ask::entry(n, role, Some(&task.to_string()), "Which?", &format!("Status: done\n\nAnswer: (a).\n\nPlan change: {change}"))
        };
        let first = entry(1, 2, "coder", "Task 7 uses the new name.");
        std::fs::write(&answers, &first).unwrap();
        let coder = (7, "coder");
        // The worker of task 7 started with answer 1 in its input.
        start(&run, 1).unwrap();
        assert_eq!(after_tool(&run, &worker_dir, &answers, coder).unwrap(), None);
        // It asked a question behind the one of another worker, so two answers came, the second its own.
        let more = [entry(2, 4, "coder", "Tasks 4 and 7 may edit Store.kt."), entry(3, 7, "coder", "Task 7 keeps its check."), entry(4, 5, "coder", "Task 9 waits.")].concat();
        std::fs::write(&answers, [first.clone(), more.clone()].concat()).unwrap();
        let note = after_tool(&run, &worker_dir, &answers, coder).unwrap().expect("answer 2 changes task 7").note;
        assert!(note.contains("## Answer 2 (task 4, coder)") && note.contains("Tasks 4 and 7 may edit Store.kt."), "{note}");
        assert!(!note.contains("Answer 1 ") && !note.contains("Answer 3 ") && !note.contains("Answer 4 "), "its own answer came as the result of the tool: {note}");
        assert_eq!(after_tool(&run, &worker_dir, &answers, coder).unwrap(), None, "each answer comes once");
        // A reviewer of the same task did not ask, so it gets the answer to the coder too.
        let reviewer = RunDir(root.0.join("reviewer"));
        std::fs::create_dir_all(&reviewer.0).unwrap();
        start(&reviewer, 1).unwrap();
        let note = after_tool(&reviewer, &worker_dir, &answers, (7, "task-reviewer")).unwrap().unwrap().note;
        assert!(note.contains("Answer 2 ") && note.contains("Answer 3 "), "{note}");
        // A worker without a count starts now, and a missing file is no error.
        let other = RunDir(root.0.join("other"));
        std::fs::create_dir_all(&other.0).unwrap();
        assert_eq!(after_tool(&other, &worker_dir, &answers, coder).unwrap(), None);
        assert_eq!(read_seen(&other), Some(4));
        assert_eq!(after_tool(&run, &worker_dir, &root.0.join("none.md"), coder).unwrap(), None);
        // A note that cannot be made is not counted as seen.
        std::fs::write(&answers, [first, more, entry(5, 4, "coder", "Task 7 reads the flag.")].concat()).unwrap();
        assert!(after_tool(&run, &root.0.join("no-worker-dir"), &answers, coder).is_err());
        assert!(after_tool(&run, &worker_dir, &answers, coder).unwrap().is_some_and(|a| a.note.contains("Answer 5 ")));
    }
}
