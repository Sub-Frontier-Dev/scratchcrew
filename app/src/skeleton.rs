//! The skeleton of a plan: one table row for each task, with its role, minutes, files, checklist
//! lines and dependencies, before the planner writes any ticket. This module reads a skeleton and
//! measures it against fixed targets. The targets come from the checklist and from the size of a
//! ticket, never from a number of workers. The shape itself comes from `plan::graph`. The module
//! also owns the form of a plan by the size of its checklist: one part, or several (`Form`).

use std::collections::{BTreeMap, BTreeSet};

use crate::code_marks;
use crate::plan::graph::{Graph, Node};
use crate::plan::{self, PlanRole, PlanTask, checklist_names};

/// The columns of the table, in the order that the prompt asks for. The table is read by the
/// names of its header row, so another order works too.
pub const COLUMNS: [&str; 7] = ["Task", "Title", "Role", "Minutes", "Files it creates or changes", "Checklist lines", "Depends on"];
/// The longest path by the minutes of the tasks: the base, a level or two of parts, and a join.
pub const MOST_PATH_MINUTES: u32 = 150;
pub const MOST_LINES: usize = 5;
/// Workers busy on average that a large plan reaches: the work of all tasks by the longest path.
pub const BUSY: f64 = 3.5;
/// The fewest tasks beside the parts that any plan may have: a base and a join.
pub const FEWEST_SHARED_TASKS: usize = 2;
/// A plan of at most this many tasks is small: each task writes the tests and the documents of its
/// own change, so the plan needs no task for the acceptance tests or the user documentation alone.
pub const SMALL_PLAN_TASKS: usize = 8;

/// The form of a plan for a goal. A goal whose whole checklist fits one coder task (`MOST_LINES`)
/// is one part: one step of the planner writes a plan of one task. A larger goal gets the skeleton
/// first. `plan make` chooses the form, and `plan_check` checks a plan of one part by its own rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    OnePart,
    SeveralParts,
}

/// The form that `plan make` chose, and why. The line of it goes below the plan, beside its shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub form: Form,
    /// The lines of the checklist.
    pub lines: usize,
    /// Why a plan of one part did not fit, so that the planner wrote the skeleton after it.
    pub split: Option<String>,
}

impl Choice {
    pub fn of(checklist: &str) -> Choice {
        let lines = checklist_names(checklist).into_iter().collect::<BTreeSet<String>>().len();
        // A checklist without lines tells nothing of the size, so it gets the full form.
        let form = if (1..=MOST_LINES).contains(&lines) { Form::OnePart } else { Form::SeveralParts };
        Choice { form, lines, split: None }
    }

    /// The plan of one part did not fit for the reason `why`, so the plan has several parts.
    pub fn split(self, why: String) -> Choice {
        Choice { form: Form::SeveralParts, split: Some(why), ..self }
    }

    pub fn line(&self) -> String {
        let (lines, most) = (self.lines, MOST_LINES);
        match (self.form, &self.split) {
            (Form::OnePart, _) => {
                format!("one part: the checklist has {lines} lines, and one coder task holds up to {most}. One step of the planner wrote a plan of one task.")
            }
            (Form::SeveralParts, None) if lines == 0 => {
                "several parts: the checklist names no line, so it does not show the size of the goal. The planner wrote the skeleton first.".into()
            }
            (Form::SeveralParts, None) => {
                format!("several parts: the checklist has {lines} lines, more than the {most} of one coder task. The planner wrote the skeleton first.")
            }
            (Form::SeveralParts, Some(why)) => format!(
                "several parts: the checklist has {lines} lines, which one coder task holds, but the plan of one task did not fit: {why}. The planner then wrote the skeleton."
            ),
        }
    }
}

/// Why a plan written in the form of one part needs the form of several: it has more than one task,
/// or its task needs more than the timebox of a senior. Only a split meets either. None for a plan
/// that fits one task, also for a plan without a task, which the plan check sends back.
pub fn split_needed(tasks: &[PlanTask]) -> Option<String> {
    if tasks.len() > 1 {
        return Some(format!("it has {} tasks", tasks.len()));
    }
    let task = tasks.first()?;
    (task.timebox() > plan::SENIOR_MINUTES).then(|| format!("task {} needs {} minutes, more than the {} of a senior task", task.number, task.timebox(), plan::SENIOR_MINUTES))
}

/// The tasks that serve all parts, such as a base, acceptance tests, a join, an end and documents.
/// A large plan needs more of them than a small one, so the bound grows with the parts.
pub fn most_shared_tasks(parts: usize) -> usize {
    (parts / 2).max(FEWEST_SHARED_TASKS)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub(crate) number: u64,
    pub(crate) title: String,
    pub(crate) role: Option<PlanRole>,
    pub(crate) minutes: Option<u32>,
    pub(crate) files: BTreeSet<String>,
    pub(crate) lines: BTreeSet<String>,
    pub(crate) depends: Vec<u64>,
}

impl Row {
    fn senior(&self) -> bool {
        self.role == Some(PlanRole::Senior)
    }
}

fn cells(line: &str) -> Vec<String> {
    line.trim().trim_matches('|').split('|').map(|c| c.trim().trim_matches('*').trim().to_string()).collect()
}

fn numbers(text: &str) -> Vec<u64> {
    text.split(|c: char| !c.is_ascii_digit()).filter_map(|w| w.parse().ok()).collect()
}

/// The rows of the skeleton table in a text. The header row names the columns; a table without a
/// `Task` column is no skeleton.
pub fn parse(text: &str) -> Vec<Row> {
    let lines: Vec<&str> = text.lines().filter(|l| l.trim_start().starts_with('|')).collect();
    let [first_column, ..] = COLUMNS;
    let heads = lines.iter().map(|l| cells(l)).enumerate();
    let Some((head_at, head)) = heads.into_iter().find(|(_, cells)| cells.iter().any(|c| c.eq_ignore_ascii_case(first_column))) else { return Vec::new() };
    let column = |name: &str| head.iter().position(|c| c.to_lowercase().starts_with(&name.to_lowercase()));
    // A column is found by the first word of its name, so "Files" also finds "Files it changes".
    let at: Vec<Option<usize>> = COLUMNS.iter().map(|n| column(n.split(' ').next().unwrap_or(n))).collect();
    fn cell<'a>(row: &'a [String], at: &[Option<usize>], which: usize) -> &'a str {
        at.get(which).copied().flatten().and_then(|i| row.get(i)).map(String::as_str).unwrap_or_default()
    }
    let mut rows = Vec::new();
    for line in lines.iter().skip(head_at + 1) {
        let row = cells(line);
        let Ok(number) = cell(&row, &at, 0).trim_start_matches('T').parse::<u64>() else { continue };
        let files_cell = cell(&row, &at, 4);
        let mut files: BTreeSet<String> = code_marks::spans(files_cell).into_iter().map(String::from).collect();
        if files.is_empty() {
            files = files_cell.split(',').map(str::trim).filter(|f| !f.is_empty() && *f != "-").map(String::from).collect();
        }
        rows.push(Row {
            number,
            title: cell(&row, &at, 1).to_string(),
            role: PlanRole::of(&plan::role_of(cell(&row, &at, 2))),
            minutes: numbers(cell(&row, &at, 3)).first().and_then(|m| u32::try_from(*m).ok()),
            files,
            lines: checklist_names(cell(&row, &at, 5)).into_iter().collect(),
            depends: numbers(cell(&row, &at, 6)).into_iter().filter(|d| *d < number).collect(),
        });
    }
    rows
}

pub fn rows_of_plan(tasks: &[PlanTask]) -> Vec<Row> {
    tasks
        .iter()
        .map(|t| Row {
            number: t.number,
            title: t.title.clone(),
            role: t.plan_role(),
            minutes: Some(t.timebox()),
            files: t.changed_files().into_iter().map(String::from).collect(),
            lines: t.lines.iter().cloned().collect(),
            depends: t.depends.clone(),
        })
        .collect()
}

fn graph_of(rows: &[Row]) -> Graph {
    Graph::new(
        rows.iter()
            .map(|r| Node {
                number: r.number,
                minutes: r.minutes.unwrap_or_else(|| r.role.unwrap_or(PlanRole::Coder).minutes()),
                depends: r.depends.clone(),
                files: r.files.clone(),
            })
            .collect(),
    )
}

#[derive(Debug, Clone, PartialEq)]
pub struct Drift {
    /// None for a target that the skeleton met and the plan misses.
    pub task: Option<u64>,
    pub text: String,
}

impl Drift {
    fn of(task: u64, text: String) -> Drift {
        Drift { task: Some(task), text }
    }

    /// A plan that misses a target of its skeleton is not the plan that was measured, so this
    /// drift is an error. A task that moved within the targets is a warning.
    pub fn misses_target(&self) -> bool {
        self.task.is_none()
    }
}

/// The targets that the rows `before` met and the rows `after` miss. A plan keeps the targets that
/// it met at each later step: in its tickets, and in a revision after a review.
pub fn lost_targets(before: &[Row], after: &[Row], checklist: &str, parts: Option<&Parts>) -> Vec<Drift> {
    let (before, after) = (measure(before, checklist, parts), measure(after, checklist, parts));
    before.iter().zip(&after).filter(|(b, a)| b.met && !a.met).map(|(_, a)| Drift { task: None, text: format!("{} (target: {})", a.what, a.target) }).collect()
}

/// How the written plan left its skeleton: targets that the skeleton met and the plan misses, and
/// dependencies that the skeleton did not have. Empty if the plan keeps the shape.
pub fn drift(skeleton: &[Row], plan: &[Row], checklist: &str, parts: Option<&Parts>) -> Vec<Drift> {
    let mut out = lost_targets(skeleton, plan, checklist, parts);
    let planned: BTreeMap<u64, &Row> = skeleton.iter().map(|r| (r.number, r)).collect();
    // The task of the skeleton that each checklist line belongs to, so that a moved line names its home.
    let home: BTreeMap<&str, u64> = skeleton.iter().flat_map(|r| r.lines.iter().map(move |l| (l.as_str(), r.number))).collect();
    let words = |items: Vec<String>| items.join(", ");
    for row in plan {
        let Some(was) = planned.get(&row.number) else {
            out.push(Drift::of(row.number, format!("task {} is not in the skeleton", row.number)));
            continue;
        };
        let added: Vec<String> = row.depends.iter().filter(|d| !was.depends.contains(d)).map(u64::to_string).collect();
        if !added.is_empty() {
            out.push(Drift::of(row.number, format!("task {} now depends on {}, which the skeleton did not have", row.number, added.join(", "))));
        }
        let lost: Vec<String> = was.lines.difference(&row.lines).cloned().collect();
        if !lost.is_empty() {
            out.push(Drift::of(row.number, format!("task {} lost {}, which the skeleton gave it", row.number, words(lost))));
        }
        let took: Vec<String> = row
            .lines
            .difference(&was.lines)
            .map(|l| match home.get(l.as_str()) {
                Some(n) => format!("{l} (of task {n})"),
                None => l.clone(),
            })
            .collect();
        if !took.is_empty() {
            out.push(Drift::of(row.number, format!("task {} took {}, which the skeleton gave no line to it", row.number, words(took))));
        }
        let files: Vec<String> = row.files.difference(&was.files).map(|f| format!("`{f}`")).collect();
        if !files.is_empty() {
            out.push(Drift::of(row.number, format!("task {} now changes {}, which the skeleton did not give it", row.number, words(files))));
        }
    }
    let kept: BTreeSet<u64> = plan.iter().map(|r| r.number).collect();
    for missing in skeleton.iter().filter(|r| !kept.contains(&r.number)) {
        out.push(Drift::of(missing.number, format!("task {} of the skeleton is missing", missing.number)));
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct Measure {
    pub met: bool,
    pub what: String,
    pub target: String,
}

fn list(numbers: &[u64]) -> String {
    if numbers.is_empty() { "none".to_string() } else { numbers.iter().map(u64::to_string).collect::<Vec<_>>().join(", ") }
}

/// The parts of a change that a worker can build apart from the others, as the skeleton names
/// them. Their number bounds the width of the plan, so that a small change gets a small plan.
#[derive(Debug, Clone, PartialEq)]
pub struct Parts {
    pub count: usize,
    /// The pairs of listed parts that share a file. Each pair counts as one part.
    pub joined: Vec<String>,
    /// The listed parts whose files are all tests or documents. They prove or describe a part, so
    /// they count as none.
    pub proofs: Vec<String>,
    /// The tasks that a review of the plan asked to split. Each allows one more task.
    pub splits: usize,
}

impl Parts {
    pub fn of(count: usize) -> Parts {
        Parts { count, joined: Vec::new(), proofs: Vec::new(), splits: 0 }
    }

    /// The same parts with one more task for each task that a review asked to split. Over all
    /// reviews of a plan, the splits are at most as many as its parts, so that a plan cannot grow
    /// without end by its reviews.
    pub fn with_splits(mut self, more: usize) -> Parts {
        self.splits = (self.splits + more).min(self.count.max(1));
        self
    }

    /// The line below a plan that keeps the number of its parts, so that a revision of the plan is
    /// held to the same bound as its skeleton.
    pub fn mark(&self) -> String {
        match self.splits {
            0 => format!("{PARTS_MARK}{} -->\n", self.count),
            splits => format!("{PARTS_MARK}{} splits {splits} -->\n", self.count),
        }
    }

    /// The parts after a correction of the skeleton. A planner that is told that its plan has too
    /// many tasks for its parts can list more parts in place of fewer tasks, so the count of the
    /// first skeleton stays the most.
    pub fn corrected(first: Option<Parts>, again: Option<Parts>) -> Option<Parts> {
        match (first, again) {
            (Some(first), Some(again)) if again.count > first.count => Some(first),
            (first, again) => again.or(first),
        }
    }

    pub fn of_plan(plan: &str) -> Option<Parts> {
        let mark = plan.lines().find_map(|l| l.trim().strip_prefix(PARTS_MARK)?.strip_suffix("-->"))?;
        let mut words = mark.split_whitespace();
        let count: usize = words.next()?.parse().ok().filter(|n| *n > 0)?;
        let splits = match (words.next(), words.next()) {
            (Some("splits"), Some(n)) => n.parse().ok()?,
            _ => 0,
        };
        Some(Parts::of(count).with_splits(splits))
    }

    pub fn is_mark(line: &str) -> bool {
        line.trim_start().starts_with(PARTS_MARK)
    }
}

const PARTS: &str = "Independent parts:";
const PARTS_MARK: &str = "<!-- scratchcrew-parts ";

pub(crate) fn list_item(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let rest = line.strip_prefix("- ").or_else(|| line.strip_prefix("* "));
    rest.or_else(|| line.split_once(". ").filter(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).map(|(_, rest)| rest))
}

/// The folders and the endings of file names that hold tests in the common layouts of projects.
const TEST_FOLDERS: [&str; 6] = ["test", "tests", "__tests__", "spec", "specs", "testdata"];
const TEST_ENDINGS: [&str; 7] = ["Test", "Tests", "IT", "_test", ".test", ".spec", "_spec"];
const DOCUMENT_TYPES: [&str; 3] = ["md", "rst", "adoc"];

/// True for a file whose name says that it is a test.
fn named_test(file: &str) -> bool {
    let stem = std::path::Path::new(file).file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    stem.starts_with("test_") || TEST_ENDINGS.iter().any(|ending| stem.ends_with(ending))
}

/// True for a file that proves or describes a change and holds none of its behavior: a test or a
/// document, by its folder, its name or its type.
fn proves(file: &str) -> bool {
    let path = std::path::Path::new(file);
    let document = path.extension().and_then(|e| e.to_str()).is_some_and(|e| DOCUMENT_TYPES.iter().any(|d| e.eq_ignore_ascii_case(d)));
    let in_tests = path.parent().is_some_and(|folder| folder.components().any(|c| c.as_os_str().to_str().is_some_and(|c| TEST_FOLDERS.contains(&c))));
    document || in_tests || named_test(file)
}

/// True for a part that only proves or describes the change. `tests_have_names` says that the
/// tests of this change are known by their names. Then a file in a test folder without such a
/// name is code that the tests stand on, such as a fake server or the setup of an environment. A
/// part with more such files than tests is work, and a test with a helper beside it is not. A
/// document says nothing about either.
fn only_proves(files: &BTreeSet<String>, tests_have_names: bool) -> bool {
    let document = |f: &String| std::path::Path::new(f).extension().and_then(|e| e.to_str()).is_some_and(|e| DOCUMENT_TYPES.iter().any(|d| e.eq_ignore_ascii_case(d)));
    let tests = files.iter().filter(|f| named_test(f)).count();
    let support = files.iter().filter(|f| !named_test(f) && !document(f)).count();
    !files.is_empty() && files.iter().all(|f| proves(f)) && !(tests_have_names && support > tests)
}

fn parts_value(line: &str) -> Option<&str> {
    line.trim().trim_start_matches(['-', '*', '#', ' ']).strip_prefix(PARTS)
}

/// True for the line that starts the list of the parts.
pub(crate) fn is_parts_line(line: &str) -> bool {
    parts_value(line).is_some()
}

/// The parts under the line `Independent parts:` of a skeleton: one list item for each part, with
/// its files in code marks. Parts that share a file are not apart, so they count as one, whatever
/// number the planner wrote. A line with a number alone, without a list, gives that number.
pub fn parts(text: &str) -> Option<Parts> {
    let lines: Vec<&str> = text.lines().collect();
    let (at, value) = lines.iter().enumerate().find_map(|(i, l)| Some((i, parts_value(l)?)))?;
    let items: Vec<(String, BTreeSet<String>)> = lines
        .iter()
        .skip(at + 1)
        .filter(|l| !l.trim().is_empty())
        .map_while(|l| list_item(l))
        .map(|item| (item.split([':', '`']).next().unwrap_or_default().trim().trim_matches('*').to_string(), code_marks::spans(item).into_iter().map(String::from).collect()))
        .collect();
    if items.is_empty() {
        let digits: String = value.trim().trim_start_matches('*').trim().chars().take_while(char::is_ascii_digit).collect();
        return digits.parse().ok().filter(|n| *n > 0).map(Parts::of);
    }
    // The table of the tasks names tests too, also when no part does.
    let tests_have_names = code_marks::spans(text).into_iter().any(named_test);
    let (proofs, items): (Vec<_>, Vec<_>) = items.into_iter().partition(|(_, files)| only_proves(files, tests_have_names));
    let proofs: Vec<String> = proofs.into_iter().map(|(name, _)| name).collect();
    if items.is_empty() {
        return Some(Parts { count: 1, joined: Vec::new(), proofs, splits: 0 });
    }
    // The group of each part: parts that share a file get the group of the first of them.
    let mut group: Vec<usize> = (0..items.len()).collect();
    let mut joined = Vec::new();
    for (b, (later, later_files)) in items.iter().enumerate().skip(1) {
        for (a, (earlier, earlier_files)) in items.iter().enumerate().take(b) {
            let Some(file) = earlier_files.intersection(later_files).next() else { continue };
            joined.push(format!("{earlier} and {later} share `{file}`"));
            let (Some(&from), Some(&to)) = (group.get(b), group.get(a)) else { continue };
            group.iter_mut().filter(|g| **g == from).for_each(|g| *g = to);
        }
    }
    Some(Parts { count: group.iter().collect::<BTreeSet<_>>().len(), joined, proofs, splits: 0 })
}

pub fn measure(rows: &[Row], checklist: &str, parts: Option<&Parts>) -> Vec<Measure> {
    if rows.is_empty() {
        return vec![measured(false, "no table of tasks".into(), "one row for each task".into())];
    }
    let graph = graph_of(rows);
    let all_lines: BTreeSet<String> = checklist_names(checklist).into_iter().collect();
    let by_lines = all_lines.len().div_ceil(MOST_LINES).max(1);
    // A change has only so many parts that can be built apart, however many lines its checklist has.
    let want_width_of = parts.map_or(by_lines, |p| by_lines.min(p.count));
    let (_, path_minutes) = graph.longest_path();
    let busy = f64::from(graph.work()) / f64::from(path_minutes.max(1));
    let want_busy = BUSY.min(want_width_of as f64 / 2.0).max(1.0);
    let mut out = rows_and_roots(rows);
    out.extend(shape(rows, &graph, want_width_of));
    out.extend(limits(rows, &graph, &all_lines));
    out.push(measured(busy >= want_busy, format!("sum of all minutes: {} min, so {busy:.1} workers are busy on average", graph.work()), format!("at least {want_busy:.1}")));
    out.extend(parts.map(|parts| count_of_tasks(rows.len(), parts)));
    out
}

fn measured(met: bool, what: String, target: String) -> Measure {
    Measure { met, what, target }
}

fn numbers_of(rows: &[Row], keep: impl Fn(&Row) -> bool) -> Vec<u64> {
    rows.iter().filter(|r| keep(r)).map(|r| r.number).collect()
}

/// Each row has its minutes and its role, and one task is the base.
fn rows_and_roots(rows: &[Row]) -> Vec<Measure> {
    // One base; other tasks without a dependency must be spikes, short senior tasks.
    let roots = numbers_of(rows, |r| r.depends.is_empty());
    let not_spikes: Vec<u64> = rows
        .iter()
        .filter(|r| r.depends.is_empty() && Some(r.number) != roots.first().copied())
        .filter(|r| !(r.senior() && r.minutes.is_some_and(|m| m <= plan::SPIKE_MINUTES)))
        .map(|r| r.number)
        .collect();
    let no_minutes = numbers_of(rows, |r| r.minutes.is_none());
    let no_role = numbers_of(rows, |r| r.role.is_none());
    vec![
        measured(
            no_minutes.is_empty() && no_role.is_empty(),
            format!("rows without a number of minutes: {}; rows without a role: {}", list(&no_minutes), list(&no_role)),
            "none".into(),
        ),
        measured(
            !roots.is_empty() && not_spikes.is_empty(),
            format!("tasks without a dependency: {}", list(&roots)),
            format!("one base, and besides it only spikes of a senior of at most {} min", plan::SPIKE_MINUTES),
        ),
    ]
}

/// The longest path, the widest level and the share of coder tasks.
fn shape(rows: &[Row], graph: &Graph, want_width_of: usize) -> Vec<Measure> {
    let (path, path_minutes) = graph.longest_path();
    let levels: Vec<String> = graph.widths().values().map(usize::to_string).collect();
    let coders = rows.iter().filter(|r| !r.senior()).count();
    let seniors = rows.len() - coders;
    let want_coders = if rows.len() <= SMALL_PLAN_TASKS { 0 } else { want_width_of };
    let want_width = want_width_of.min(rows.len().saturating_sub(2).max(1));
    let most_seniors = (rows.len() / 5).max(3);
    vec![
        measured(path_minutes <= MOST_PATH_MINUTES, format!("longest path by your minutes: {path_minutes} min, tasks {}", list(&path)), format!("at most {MOST_PATH_MINUTES} min")),
        measured(
            graph.width() >= want_width,
            format!("widest level: {} tasks (levels {})", graph.width(), levels.join(", ")),
            format!("at least {want_width}, one coder task for every {MOST_LINES} checklist lines"),
        ),
        measured(
            coders >= want_coders && seniors <= most_seniors,
            format!("coder tasks: {coders}, senior tasks: {seniors}"),
            format!("at least {want_coders} coder tasks, at most {most_seniors} senior tasks"),
        ),
    ]
}

/// What one task may hold, and what all tasks together must hold.
fn limits(rows: &[Row], graph: &Graph, all_lines: &BTreeSet<String>) -> Vec<Measure> {
    let clashes: Vec<String> = graph.clashes().into_iter().take(5).map(|(a, b, f)| format!("tasks {a} and {b}: {f}")).collect();
    let covered: BTreeSet<String> = rows.iter().flat_map(|r| r.lines.iter().cloned()).collect();
    let uncovered: Vec<&str> = all_lines.difference(&covered).take(12).map(String::as_str).collect();
    let big = numbers_of(rows, |r| !r.senior() && r.files.len() > plan::MOST_CODER_FILES);
    let heavy = numbers_of(rows, |r| !r.senior() && r.lines.len() > MOST_LINES);
    let long = numbers_of(rows, |r| r.minutes.zip(r.role).is_some_and(|(m, role)| m > role.minutes()));
    let none_or = |items: &[String]| if items.is_empty() { "none".to_string() } else { items.join("; ") };
    vec![
        measured(big.is_empty(), format!("coder tasks with more than {} files: {}", plan::MOST_CODER_FILES, list(&big)), "none".into()),
        measured(heavy.is_empty(), format!("coder tasks with more than {MOST_LINES} checklist lines: {}", list(&heavy)), "none".into()),
        measured(clashes.is_empty(), format!("tasks that can run at the same time and change the same file: {}", none_or(&clashes)), "none".into()),
        measured(uncovered.is_empty(), format!("checklist lines in no task: {}", if uncovered.is_empty() { "none".into() } else { uncovered.join(", ") }), "none".into()),
        measured(
            long.is_empty(),
            format!("tasks longer than the timebox of their role: {}", list(&long)),
            format!("none: a senior task has at most {} min, another task at most {}", plan::SENIOR_MINUTES, plan::CODER_MINUTES),
        ),
    ]
}

/// The most tasks for the independent parts of the change.
fn count_of_tasks(tasks: usize, parts: &Parts) -> Measure {
    let count = parts.count;
    let shared = most_shared_tasks(count);
    let most = count + shared + parts.splits;
    let split = if parts.splits == 0 { String::new() } else { format!(", and {} more for the tasks that a review asked to split", parts.splits) };
    let joined = if parts.joined.is_empty() { String::new() } else { format!(" ({}, so they count as one)", parts.joined.join("; ")) };
    let proofs = if parts.proofs.is_empty() {
        String::new()
    } else {
        format!(" ({} hold only tests or documents, which belong to the part that they prove, so they count as none)", parts.proofs.join(", "))
    };
    measured(
        tasks <= most,
        format!("tasks: {tasks}, for {count} independent parts{joined}{proofs}"),
        format!("at most {most}: one task for each part, and at most {shared} that serve all parts{split}"),
    )
}

pub fn report(measures: &[Measure]) -> String {
    measures.iter().map(|m| format!("- {}: {} (target: {})\n", if m.met { "met" } else { "not met" }, m.what, m.target)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "- C1 a\n- C2 b\n- C3 c\n- C4 d\n- C5 e\n- C6 f\n";

    #[test]
    fn a_checklist_that_one_coder_task_holds_is_one_part_and_an_empty_or_a_longer_one_is_not() {
        let choice = |text: &str| Choice::of(text);
        for (text, form, lines) in [
            ("- C1 a\n", Form::OnePart, 1),
            ("- C1 a\n- C2 b\n- C3 c\n- C4 d\n- C5 e\n", Form::OnePart, 5),
            // A line named twice, as in a check that names its own line, counts once.
            ("- C1 a\n- C2 b, as C1 says\n", Form::OnePart, 2),
            (LIST, Form::SeveralParts, 6),
            ("", Form::SeveralParts, 0),
            ("The goal has no numbered lines.\n", Form::SeveralParts, 0),
        ] {
            assert_eq!((choice(text).form, choice(text).lines), (form, lines), "{text:?}");
        }
        assert_eq!(choice("- C1 a\n- C2 b\n").line(), "one part: the checklist has 2 lines, and one coder task holds up to 5. One step of the planner wrote a plan of one task.");
        assert_eq!(choice(LIST).line(), "several parts: the checklist has 6 lines, more than the 5 of one coder task. The planner wrote the skeleton first.");
        assert!(choice("").line().contains("names no line"));
        let split = choice("- C1 a\n").split("it has 3 tasks".into());
        assert_eq!(split.form, Form::SeveralParts);
        assert_eq!(
            split.line(),
            "several parts: the checklist has 1 lines, which one coder task holds, but the plan of one task did not fit: it has 3 tasks. The planner then wrote the skeleton."
        );
    }

    #[test]
    fn only_more_tasks_or_a_task_longer_than_a_senior_needs_the_form_of_several_parts() {
        let plan = |tasks: &[&str]| {
            let text: String = tasks.iter().enumerate().map(|(i, role)| format!("## Task {}: T\n\nRole: {role}\nGoal: g (C1).\nDepends on: none\n\n", i + 1)).collect();
            crate::plan::parse_plan(&text)
        };
        assert_eq!(split_needed(&plan(&["coder, about 25 minutes"])), None);
        assert_eq!(split_needed(&plan(&["senior, about 45 minutes"])), None);
        assert_eq!(split_needed(&plan(&[])), None, "the plan check sends a plan without a task back");
        assert_eq!(split_needed(&plan(&["coder, about 20 minutes", "coder, about 20 minutes"])).as_deref(), Some("it has 2 tasks"));
        assert_eq!(split_needed(&plan(&["senior, about 90 minutes"])).as_deref(), Some("task 1 needs 90 minutes, more than the 45 of a senior task"));
    }

    fn table(rows: &[&str]) -> String {
        let mut text = format!("Status: done\n\n| {} |\n|---|---|---|---|---|---|---|\n", COLUMNS.join(" | "));
        for row in rows {
            text += &format!("| {row} |\n");
        }
        text
    }

    #[test]
    fn code_that_the_tests_stand_on_is_work_and_a_test_is_not() {
        let listed = |items: &str| parts(&format!("Independent parts: see below\n{items}")).unwrap();
        // Tests with names: the setup of an environment in the test folder is a part of its own.
        let named = listed(
            "- client: `src/main/Client.kt`, `src/test/ClientTest.kt`\n- local environment: `src/test/containers/Server.kt`, `src/test/setup/Setup.kt`, `src/test/setup/SetupTest.kt`\n- parity tests: `src/test/ParityTest.kt`, `src/test/Fake.kt`\n- record: `docs/api.md`\n",
        );
        assert_eq!((named.count, named.proofs), (2, vec!["parity tests".to_string(), "record".to_string()]));
        // No file has the name of a test: the folder says what a test is, and such a part counts as none.
        let by_folder = listed("- client: `src/client.rs`\n- cases: `tests/client.rs`, `tests/common/mod.rs`\n");
        assert_eq!((by_folder.count, by_folder.proofs), (1, vec!["cases".to_string()]));
        let python = listed("- client: `app/client.py`\n- cases: `tests/test_client.py`\n- fake server: `tests/fake_server.py`\n");
        assert_eq!((python.count, python.proofs), (2, vec!["cases".to_string()]));
    }

    #[test]
    fn the_mark_of_the_parts_keeps_the_splits_that_reviews_asked_for() {
        assert_eq!(Parts::of(2).mark(), "<!-- scratchcrew-parts 2 -->\n");
        let split = Parts::of(2).with_splits(1).with_splits(1);
        assert_eq!(split.mark(), "<!-- scratchcrew-parts 2 splits 2 -->\n");
        assert_eq!(split.clone().with_splits(3).splits, 2, "at most as many splits as parts");
        assert_eq!(Parts::of(1).with_splits(4).splits, 1);
        assert_eq!(Parts::of_plan(&format!("## Task 1: A\n{}", split.mark())), Some(split));
        assert_eq!(Parts::of_plan("<!-- scratchcrew-parts 3 -->"), Some(Parts::of(3)));
        for wrong in ["<!-- scratchcrew-parts 0 -->", "<!-- scratchcrew-parts 2 splits x -->", "<!-- scratchcrew-parts -->"] {
            assert_eq!(Parts::of_plan(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_table_is_read_in_the_forms_that_planners_write() {
        let text =
            table(&["**1** | Base | **senior** | about 45 | `build.gradle.kts`, `src/A.kt` | C1 | none", "T2 | Part | coder | 20 min | src/B.kt, src/BTest.kt | C2, C3 | 1"]);
        let rows = parse(&text);
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].number, rows[0].role, rows[0].minutes, rows[0].files.len()), (1, Some(PlanRole::Senior), Some(45), 2));
        assert_eq!((rows[1].number, rows[1].role, rows[1].minutes, rows[1].depends.clone()), (2, Some(PlanRole::Coder), Some(20), vec![1]));
        assert!(rows[1].files.contains("src/BTest.kt") && rows[1].lines.contains("C3"));
        assert!(parse("| Title | Role |\n|---|---|\n| a | coder |\n").is_empty(), "a table without a Task column is no skeleton");
        let swapped = "| Task | Role | Title | Depends on | Minutes | Checklist lines | Files it creates or changes |\n|---|---|---|---|---|---|---|\n| 2 | coder | Part | 1 | 20 | C2 | `b` |\n";
        let rows = parse(swapped);
        assert_eq!((rows[0].role, rows[0].minutes, rows[0].depends.clone()), (Some(PlanRole::Coder), Some(20), vec![1]));
        assert!(rows[0].files.contains("b"));
    }

    #[test]
    fn a_cell_without_a_number_or_a_role_is_a_target_that_is_not_met() {
        let rows = parse(&table(&["1 | Base | senior | soon | `a` | C1 | none", "2 | P | tester | 20 | `b` | C2 | 1"]));
        assert_eq!(rows[0].minutes, None);
        let first = &measure(&rows, LIST, None)[0];
        assert!(!first.met && first.what.contains("minutes: 1") && first.what.contains("role: 2"), "{first:?}");
    }

    #[test]
    fn a_narrow_skeleton_fails_its_targets_and_a_wide_one_meets_them() {
        let narrow = table(&[
            "1 | Base | senior | 45 | `a` | C1 | none",
            "2 | All | coder | 30 | `b`, `c`, `d`, `e` | C2, C3, C4, C5, C6, C7 | 1",
            "3 | Docs | coder | 20 | `b` | C2 | 1",
            "4 | Join | senior | 60 | `f` | C1 | 2, 3",
        ]);
        let failed: Vec<String> = measure(&parse(&narrow), LIST, None).into_iter().filter(|m| !m.met).map(|m| m.what).collect();
        assert!(failed.iter().any(|f| f.contains("more than 3 files: 2")), "{failed:?}");
        assert!(failed.iter().any(|f| f.contains("more than 5 checklist lines: 2")), "{failed:?}");
        assert!(failed.iter().any(|f| f.contains("tasks 2 and 3: b")), "{failed:?}");
        assert!(failed.iter().any(|f| f.contains("longer than the timebox of their role: 4")), "{failed:?}");
        let wide = table(&[
            "1 | Base | senior | 40 | `a` | C1 | none",
            "2 | P1 | coder | 20 | `b` | C2, C3 | 1",
            "3 | P2 | coder | 20 | `c` | C4 | 1",
            "4 | P3 | coder | 20 | `d` | C5, C6 | 1",
            "5 | Join | senior | 40 | `e` | C1 | 2, 3, 4",
        ]);
        let measures = measure(&parse(&wide), LIST, None);
        assert!(measures.iter().all(|m| m.met), "{}", report(&measures));
        assert!(report(&measures).contains("- met: longest path by your minutes: 100 min, tasks 1, "), "{}", report(&measures));
    }

    #[test]
    fn a_plan_that_leaves_its_skeleton_is_named() {
        let skeleton = parse(&table(&[
            "1 | Base | senior | 40 | `a` | C1 | none",
            "2 | P1 | coder | 20 | `b` | C2, C3 | 1",
            "3 | P2 | coder | 20 | `c` | C4 | 1",
            "4 | P3 | coder | 20 | `d` | C5, C6 | 1",
            "5 | Join | senior | 40 | `e` | C1 | 2, 3, 4",
        ]));
        assert!(drift(&skeleton, &skeleton, LIST, None).is_empty(), "the same shape");
        let mut chained = skeleton.clone();
        chained[2].depends = vec![1, 2];
        chained[3].depends = vec![1, 3];
        let found = drift(&skeleton, &chained, LIST, None);
        assert!(found.contains(&Drift::of(3, "task 3 now depends on 2, which the skeleton did not have".into())), "{found:?}");
        assert!(found.iter().any(|d| d.task.is_none() && d.text.starts_with("widest level: 1 tasks")), "{found:?}");
        let mut moved = skeleton.clone();
        moved[1].lines.remove("C3");
        moved[2].lines.insert("C3".into());
        moved[2].files.insert("x".into());
        moved.pop();
        let found = drift(&skeleton, &moved, LIST, None);
        for (task, said) in [
            (2, "task 2 lost C3, which the skeleton gave it"),
            (3, "task 3 took C3 (of task 2), which the skeleton gave no line to it"),
            (3, "task 3 now changes `x`, which the skeleton did not give it"),
            (5, "task 5 of the skeleton is missing"),
        ] {
            assert!(found.contains(&Drift::of(task, said.into())), "{said}: {found:?}");
        }
    }

    #[test]
    fn a_spike_beside_the_base_is_allowed_and_a_second_base_is_not() {
        let with = |second: &str| {
            let rows = parse(&table(&["1 | Base | senior | 40 | `a` | C1 | none", second, "3 | P | coder | 20 | `b` | C2 | 1, 2"]));
            measure(&rows, LIST, None).into_iter().find(|m| m.what.starts_with("tasks without a dependency")).unwrap().met
        };
        assert!(with("2 | Spike | senior | 25 | `notes.md` | C3 | none"));
        assert!(!with("2 | Second base | senior | 45 | `c` | C3 | none"));
        assert!(!with("2 | Part | coder | 20 | `c` | C3 | none"));
    }

    #[test]
    fn a_text_without_a_table_fails() {
        let measures = measure(&parse("Status: done\n\nI need more research first."), LIST, None);
        assert_eq!(measures.len(), 1);
        assert!(!measures[0].met);
    }

    #[test]
    fn the_line_of_the_parts_is_read_in_the_forms_that_planners_write() {
        for (text, parts) in [
            ("Independent parts: 3\n", Some(3)),
            ("- Independent parts: 2 (the client, the setup)\n", Some(2)),
            ("**Independent parts:** 12\n", Some(12)),
            ("* Independent parts: **4**\n", Some(4)),
            ("Independent parts: 5\n\nThe client and the setup.\n\n| Task |\n", Some(5)),
            ("Independent parts:\n- client: `a.kt`, `b.kt`\n- setup: `c.kt`\n\n| Task |\n|---|\n| 1 |\n", Some(2)),
            ("## Independent parts: 4\n\n1. **client**: `a.kt`\n2. setup: `c.kt`\n3. docs, no file yet\n", Some(3)),
            ("Independent parts: 0\n", None),
            ("Independent parts: few\n", None),
            ("no such line\n", None),
        ] {
            assert_eq!(super::parts(text).map(|p| p.count), parts, "{text}");
        }
    }

    #[test]
    fn the_parts_of_a_change_bound_the_width_and_the_number_of_tasks() {
        // 30 checklist lines ask for a width of 6, but the change has 2 parts.
        let lines: String = (1..=30).map(|n| format!("- C{n} x\n")).collect();
        let all: Vec<String> = (1..=30).map(|n| format!("C{n}")).collect();
        let narrow = table(&[
            &format!("1 | Base | senior | 30 | `a` | {} | none", all[..10].join(", ")),
            &format!("2 | One | senior | 30 | `b` | {} | 1", all[10..20].join(", ")),
            &format!("3 | Two | senior | 30 | `c` | {} | 1", all[20..].join(", ")),
        ]);
        let unmet = |parts: Option<usize>| measure(&parse(&narrow), &lines, parts.map(Parts::of).as_ref()).into_iter().filter(|m| !m.met).map(|m| m.what).collect::<Vec<_>>();
        assert!(unmet(None).iter().any(|w| w.starts_with("sum of all minutes")), "without the parts, the checklist sets how many are busy: {:?}", unmet(None));
        assert!(unmet(Some(2)).is_empty(), "{:?}", unmet(Some(2)));
        // More tasks than the parts and the shared tasks is a miss, at the bound it is met.
        let rows = |n: usize| {
            let mut rows = vec!["1 | Base | senior | 30 | `a` | C1 | none".to_string()];
            rows.extend((2..=n).map(|i| format!("{i} | Part | coder | 20 | `f{i}` | C{i} | 1")));
            table(&rows.iter().map(String::as_str).collect::<Vec<_>>())
        };
        let tasks = |n: usize| measure(&parse(&rows(n)), &lines, Some(&Parts::of(2))).into_iter().find(|m| m.what.starts_with("tasks: ")).unwrap().met;
        assert!(tasks(4), "2 parts and 2 shared tasks");
        assert!(!tasks(5), "one more");
        assert_eq!([1, 3, 5, 8, 15, 26].map(most_shared_tasks), [2, 2, 2, 4, 7, 13], "the shared tasks grow with the parts");
        assert!(measure(&parse(&rows(7)), &lines, None).iter().all(|m| !m.what.starts_with("tasks: ")), "no bound without the line");
    }

    #[test]
    fn a_correction_of_the_skeleton_cannot_list_more_parts_than_the_first_skeleton() {
        let cases =
            [(Some(2), Some(10), Some(2)), (Some(4), Some(3), Some(3)), (Some(2), None, Some(2)), (None, Some(5), Some(5)), (None, None, None), (Some(3), Some(3), Some(3))];
        for (first, again, expected) in cases {
            let found = Parts::corrected(first.map(Parts::of), again.map(Parts::of)).map(|p| p.count);
            assert_eq!(found, expected, "{first:?} then {again:?}");
        }
    }

    #[test]
    fn a_part_of_tests_or_documents_alone_counts_as_none() {
        let text = "Independent parts:\n- client: `src/main/kotlin/a/Client.kt`\n- dialect tests: `src/test/kotlin/a/ClientTest.kt`, `src/test/kotlin/a/Fake.kt`\n- record: `docs/api.md`, `README.md`\n\
            - go tests: `pkg/a/client_test.go`\n- python tests: `test_client.py`\n- setup: `src/main/kotlin/a/Setup.kt`, `src/test/kotlin/a/SetupTest.kt`\n- latest: `src/main/kotlin/a/Latest.kt`\n";
        let found = super::parts(text).unwrap();
        assert_eq!(found.count, 3, "client, setup with its test, and latest");
        assert_eq!(found.proofs, ["dialect tests", "record", "go tests", "python tests"]);
        let rows = parse(&table(&["1 | Base | senior | 30 | `a` | C1 | none", "2 | P | coder | 20 | `b` | C2 | 1"]));
        let said = measure(&rows, LIST, Some(&found)).into_iter().find(|m| m.what.starts_with("tasks: ")).unwrap().what;
        assert!(said.contains("for 3 independent parts (dialect tests, record, go tests, python tests hold only tests or documents"), "{said}");
        assert_eq!(super::parts("Independent parts:\n- tests: `src/test/a/ATest.kt`\n").unwrap().count, 1, "a change of tests alone is one part");
        assert_eq!(super::parts("Independent parts:\n- contest: `src/contest/Latest.kt`\n").unwrap().proofs, Vec::<String>::new(), "a name that only holds the word");
    }

    #[test]
    fn code_that_tests_stand_on_is_a_part_when_the_tests_of_the_change_have_names() {
        let listed = |parts: &str, table: &str| super::parts(&format!("{table}\nIndependent parts:\n- client: `src/main/a/Client.kt`\n{parts}")).unwrap();
        let named = "| 1 | Base | senior | 30 | `src/test/a/ClientTest.kt` | C1 | none |";
        for (part, work, why) in [
            (
                "- env: `src/test/a/Container.kt`, `src/test/a/Setup.kt`, `src/test/a/Env.kt`, `docs/dev.md`",
                true,
                "setup code with a document, and the tests are named only in the table",
            ),
            (
                "- env: `src/test/a/Container.kt`, `src/test/a/Env.kt`, `src/test/a/ContainerTest.kt`, `docs/dev.md`",
                true,
                "more setup files than tests, and a document does not count",
            ),
            ("- fake: `src/test/a/Fake.kt`", true, "a fake server alone"),
            ("- proofs: `src/test/a/Fake.kt`, `src/test/a/ATest.kt`, `src/test/a/BTest.kt`, `src/test/a/CTest.kt`", false, "tests with one helper beside them"),
            ("- proofs: `src/test/a/Fake.kt`, `src/test/a/ATest.kt`", false, "one test with its helper"),
            ("- record: `docs/dev.md`", false, "a document alone"),
        ] {
            assert_eq!(listed(part, named).count, if work { 2 } else { 1 }, "{why}");
        }
        assert_eq!(listed("- cases: `tests/cases.rs`, `tests/more.rs`", "").count, 1, "without a named test, a file in a test folder can be a test");
    }

    #[test]
    fn parts_that_share_a_file_count_as_one() {
        let text = "Independent parts: 4\n- detection: `Client.kt`, `Detector.kt`\n- history: `Service.kt`\n- update: `Service.kt`, `Dto.kt`\n- setup: `Setup.kt`, `Dto.kt`\n";
        let found = super::parts(text).unwrap();
        assert_eq!(found.count, 2, "history, update and setup hang together through two files");
        assert_eq!(found.joined, ["history and update share `Service.kt`", "update and setup share `Dto.kt`"]);
        let rows = parse(&table(&["1 | Base | senior | 30 | `a` | C1 | none", "2 | P | coder | 20 | `b` | C2 | 1"]));
        let said = measure(&rows, LIST, Some(&found)).into_iter().find(|m| m.what.starts_with("tasks: ")).unwrap().what;
        assert_eq!(said, "tasks: 2, for 2 independent parts (history and update share `Service.kt`; update and setup share `Dto.kt`, so they count as one)");
        assert_eq!(super::parts("Independent parts:\n- a: `x`\n- b: `y`\n- c: `z`\n").unwrap(), Parts::of(3), "parts with files of their own stay apart");
    }

    #[test]
    fn a_task_over_the_timebox_of_its_role_misses_a_target() {
        let long = |row: &str| {
            let rows = parse(&table(&["1 | Base | senior | 40 | `a` | C1 | none", row]));
            !measure(&rows, LIST, None).into_iter().find(|m| m.what.starts_with("tasks longer")).unwrap().met
        };
        assert!(!long("2 | P | coder | 30 | `b` | C2 | 1"));
        assert!(long("2 | P | coder | 31 | `b` | C2 | 1"));
        assert!(long("2 | P | frontend | 45 | `b` | C2 | 1"));
        assert!(!long("2 | P | senior | 45 | `b` | C2 | 1"));
        assert!(long("2 | P | senior | 46 | `b` | C2 | 1"));
    }

    #[test]
    fn only_a_missed_target_of_the_skeleton_is_a_drift_that_misses_a_target() {
        let skeleton = parse(&table(&["1 | Base | senior | 40 | `a` | C1 | none", "2 | P1 | coder | 20 | `b` | C2 | 1", "3 | P2 | coder | 20 | `c` | C3 | 1"]));
        let mut grown = skeleton.clone();
        grown.extend(parse(&table(&["4 | P3 | coder | 20 | `d` | C4 | 1", "5 | P4 | coder | 20 | `e` | C5 | 1"])));
        let found = drift(&skeleton, &grown, LIST, Some(&Parts::of(2)));
        let misses: Vec<&str> = found.iter().filter(|d| d.misses_target()).map(|d| d.text.as_str()).collect();
        assert_eq!(misses, ["tasks: 5, for 2 independent parts (target: at most 4: one task for each part, and at most 2 that serve all parts)"]);
        assert!(found.iter().any(|d| !d.misses_target() && d.text == "task 4 is not in the skeleton"), "{found:?}");
        let mut moved = skeleton.clone();
        moved[1].files.insert("x".into());
        assert!(drift(&skeleton, &moved, LIST, Some(&Parts::of(2))).iter().all(|d| !d.misses_target()), "a file more keeps the targets");
    }
}
