//! The skeleton of a plan: one table row for each task, with its role, size, files, checklist
//! lines and dependencies, before the planner writes any ticket. This module reads a skeleton and
//! measures it against fixed targets. The targets come from the checklist and from the size of a
//! ticket, never from a number of workers. The shape itself comes from `plan::graph`. The module
//! also owns the form of a plan by the size of its checklist: one part, or several (`Form`).

use crate::texts::Texts;
use std::collections::{BTreeMap, BTreeSet};

use crate::plan::graph::{Graph, Node};
use crate::plan::{self, PlanRole, PlanTask, Size, checklist_names};
use scratchcrew_base::code_marks;

/// The columns of the table, in the order that the prompt asks for. The table is read by the
/// names of its header row, so another order works too.
pub const COLUMNS: [&str; 7] = ["Task", "Title", "Role", "Size", "Files it creates or changes", "Checklist lines", "Depends on"];
pub const MOST_LINES: usize = 5;
/// Workers busy on average that a large plan reaches: all tasks by the tasks of the longest chain.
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

    pub fn line(&self, texts: &Texts) -> String {
        let (lines, most) = (self.lines, MOST_LINES);
        match (self.form, &self.split) {
            (Form::OnePart, _) => texts.say("skeleton-one-part-the-checklist-has", &[("LINES", &lines), ("MOST", &most)]),
            (Form::SeveralParts, None) if lines == 0 => texts.say("skeleton-several-parts-the-checklist-names", &[]),
            (Form::SeveralParts, None) => texts.say("skeleton-several-parts-the-checklist-has", &[("LINES", &lines), ("MOST", &most)]),
            (Form::SeveralParts, Some(why)) => texts.say("skeleton-several-parts-the-checklist-has-2", &[("LINES", &lines), ("WHY", &why)]),
        }
    }
}

/// Why a plan written in the form of one part needs the form of several: it has more than one
/// task. None for a plan of one task, also for a plan without a task, which the plan check sends
/// back.
pub fn split_needed(tasks: &[PlanTask], texts: &Texts) -> Option<String> {
    (tasks.len() > 1).then(|| texts.say("skeleton-it-has-tasks", &[("VALUE", &tasks.len())]))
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
    pub(crate) size: Option<Size>,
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
            size: cell(&row, &at, 3).split(|c: char| !c.is_ascii_alphabetic()).find(|w| !w.is_empty()).and_then(Size::of),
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
            size: t.size.or_else(|| t.plan_role().map(PlanRole::size)),
            files: t.changed_files().into_iter().map(String::from).collect(),
            lines: t.lines.iter().cloned().collect(),
            depends: t.depends.clone(),
        })
        .collect()
}

fn graph_of(rows: &[Row]) -> Graph {
    Graph::new(rows.iter().map(|r| Node { number: r.number, depends: r.depends.clone(), files: r.files.clone() }).collect())
}

#[derive(Debug, Clone, PartialEq)]
pub struct Drift {
    /// None for a target that the skeleton met and the plan misses.
    pub task: Option<u64>,
    pub text: String,
    /// The missed target only makes the run faster.
    pub speed: bool,
}

impl Drift {
    fn of(task: u64, text: String) -> Drift {
        Drift { task: Some(task), text, speed: false }
    }

    /// A plan that misses a target of its skeleton is not the plan that was measured, so this
    /// drift is an error. A task that moved within the targets is a warning.
    pub fn misses_target(&self) -> bool {
        self.task.is_none()
    }
}

/// The targets that the rows `before` met and the rows `after` miss. A plan keeps the targets that
/// it met at each later step: in its tickets, and in a revision after a review.
pub fn lost_targets(before: &[Row], after: &[Row], checklist: &str, parts: Option<&Parts>, texts: &Texts) -> Vec<Drift> {
    let (before, after) = (measure(before, checklist, parts, texts), measure(after, checklist, parts, texts));
    before.iter().zip(&after).filter(|(b, a)| b.met && !a.met).map(|(_, a)| Drift { task: None, text: format!("{} (target: {})", a.what, a.target), speed: a.speed }).collect()
}

/// How the written plan left its skeleton: targets that the skeleton met and the plan misses, and
/// dependencies that the skeleton did not have. Empty if the plan keeps the shape.
pub fn drift(skeleton: &[Row], plan: &[Row], checklist: &str, parts: Option<&Parts>, texts: &Texts) -> Vec<Drift> {
    let mut out = lost_targets(skeleton, plan, checklist, parts, texts);
    let planned: BTreeMap<u64, &Row> = skeleton.iter().map(|r| (r.number, r)).collect();
    // The task of the skeleton that each checklist line belongs to, so that a moved line names its home.
    let home: BTreeMap<&str, u64> = skeleton.iter().flat_map(|r| r.lines.iter().map(move |l| (l.as_str(), r.number))).collect();
    let words = |items: Vec<String>| items.join(", ");
    for row in plan {
        let Some(was) = planned.get(&row.number) else {
            out.push(Drift::of(row.number, texts.say("skeleton-task-is-not-in-the", &[("NUMBER", &row.number)])));
            continue;
        };
        let added: Vec<String> = row.depends.iter().filter(|d| !was.depends.contains(d)).map(u64::to_string).collect();
        if !added.is_empty() {
            out.push(Drift::of(row.number, texts.say("skeleton-task-now-depends-on-which", &[("NUMBER", &row.number), ("ADDED", &added.join(", "))])));
        }
        let lost: Vec<String> = was.lines.difference(&row.lines).cloned().collect();
        if !lost.is_empty() {
            out.push(Drift::of(row.number, texts.say("skeleton-task-lost-which-the-skeleton", &[("NUMBER", &row.number), ("LOST", &words(lost))])));
        }
        let took: Vec<String> = row
            .lines
            .difference(&was.lines)
            .map(|l| match home.get(l.as_str()) {
                Some(n) => texts.say("skeleton-of-task", &[("L", &l), ("N", &n)]),
                None => l.clone(),
            })
            .collect();
        if !took.is_empty() {
            out.push(Drift::of(row.number, texts.say("skeleton-task-took-which-the-skeleton", &[("NUMBER", &row.number), ("TOOK", &words(took))])));
        }
        let files: Vec<String> = row.files.difference(&was.files).map(|f| format!("`{f}`")).collect();
        if !files.is_empty() {
            out.push(Drift::of(row.number, texts.say("skeleton-task-now-changes-which-the", &[("NUMBER", &row.number), ("FILES", &words(files))])));
        }
    }
    let kept: BTreeSet<u64> = plan.iter().map(|r| r.number).collect();
    for missing in skeleton.iter().filter(|r| !kept.contains(&r.number)) {
        out.push(Drift::of(missing.number, texts.say("skeleton-task-of-the-skeleton-is", &[("NUMBER", &missing.number)])));
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct Measure {
    pub met: bool,
    pub what: String,
    pub target: String,
    /// The target only makes the run faster: how many tasks run beside each other. A must fix of a
    /// plan review wins over such a target. The longest chain is none, as the plan check holds each
    /// plan to its limit.
    pub speed: bool,
}

impl Measure {
    fn for_speed(mut self) -> Measure {
        self.speed = true;
        self
    }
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

    /// The parts after a correction of the skeleton. A planner that is told that its plan has too
    /// many tasks for its parts can list more parts in place of fewer tasks, so the count of the
    /// first skeleton stays the most.
    pub fn corrected(first: Option<Parts>, again: Option<Parts>) -> Option<Parts> {
        match (first, again) {
            (Some(first), Some(again)) if again.count > first.count => Some(first),
            (first, again) => again.or(first),
        }
    }
}

const PARTS: &str = "Independent parts:";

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
pub(crate) fn proves(file: &str) -> bool {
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
pub fn parts(text: &str, texts: &Texts) -> Option<Parts> {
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
            joined.push(texts.say("skeleton-and-share", &[("EARLIER", &earlier), ("LATER", &later), ("FILE", &file)]));
            let (Some(&from), Some(&to)) = (group.get(b), group.get(a)) else { continue };
            group.iter_mut().filter(|g| **g == from).for_each(|g| *g = to);
        }
    }
    Some(Parts { count: group.iter().collect::<BTreeSet<_>>().len(), joined, proofs, splits: 0 })
}

pub fn measure(rows: &[Row], checklist: &str, parts: Option<&Parts>, texts: &Texts) -> Vec<Measure> {
    if rows.is_empty() {
        return vec![measured(false, texts.say("skeleton-no-table-of-tasks", &[]), texts.say("skeleton-one-row-for-each-task", &[]))];
    }
    let graph = graph_of(rows);
    let all_lines: BTreeSet<String> = checklist_names(checklist).into_iter().collect();
    let by_lines = all_lines.len().div_ceil(MOST_LINES).max(1);
    // A change has only so many parts that can be built apart, however many lines its checklist has.
    let want_width_of = parts.map_or(by_lines, |p| by_lines.min(p.count));
    let chain = graph.chain().len();
    let busy = rows.len() as f64 / chain.max(1) as f64;
    let want_busy = BUSY.min(want_width_of as f64 / 2.0).max(1.0);
    let mut out = rows_and_roots(rows, texts);
    out.extend(shape(rows, &graph, want_width_of, texts));
    out.extend(limits(rows, &graph, &all_lines, texts));
    out.push(
        measured(
            busy >= want_busy,
            texts.say("skeleton-tasks-on-a-longest-chain", &[("ROWS", &rows.len()), ("CHAIN", &chain), ("BUSY", &format!("{busy:.1}"))]),
            format!("at least {want_busy:.1}"),
        )
        .for_speed(),
    );
    out.extend(parts.map(|parts| count_of_tasks(rows.len(), parts, texts)));
    out
}

fn measured(met: bool, what: String, target: String) -> Measure {
    Measure { met, what, target, speed: false }
}

fn numbers_of(rows: &[Row], keep: impl Fn(&Row) -> bool) -> Vec<u64> {
    rows.iter().filter(|r| keep(r)).map(|r| r.number).collect()
}

/// Each row has its size and its role, and one task is the base.
fn rows_and_roots(rows: &[Row], texts: &Texts) -> Vec<Measure> {
    // One base; other tasks without a dependency must be spikes, small senior tasks.
    let roots = numbers_of(rows, |r| r.depends.is_empty());
    let not_spikes: Vec<u64> = rows
        .iter()
        .filter(|r| r.depends.is_empty() && Some(r.number) != roots.first().copied())
        .filter(|r| !(r.senior() && r.size.is_some_and(|size| size <= plan::SPIKE_SIZE)))
        .map(|r| r.number)
        .collect();
    let no_size = numbers_of(rows, |r| r.size.is_none());
    let no_role = numbers_of(rows, |r| r.role.is_none());
    vec![
        measured(
            no_size.is_empty() && no_role.is_empty(),
            texts.say("skeleton-rows-without-a-size-of", &[("NO_SIZE", &list(&no_size)), ("NO_ROLE", &list(&no_role))]),
            "none".into(),
        ),
        measured(
            !roots.is_empty() && not_spikes.is_empty(),
            texts.say("skeleton-tasks-without-a-dependency", &[("ROOTS", &list(&roots))]),
            texts.say("skeleton-one-base-and-besides-it", &[("SPIKE_SIZE", &plan::SPIKE_SIZE.letter())]),
        ),
    ]
}

/// The longest chain, the widest level and the share of coder tasks.
fn shape(rows: &[Row], graph: &Graph, want_width_of: usize, texts: &Texts) -> Vec<Measure> {
    let chain = graph.chain();
    let levels: Vec<String> = graph.widths().values().map(usize::to_string).collect();
    let coders = rows.iter().filter(|r| !r.senior()).count();
    let seniors = rows.len() - coders;
    let want_coders = if rows.len() <= SMALL_PLAN_TASKS { 0 } else { want_width_of };
    let want_width = want_width_of.min(rows.len().saturating_sub(2).max(1));
    let most_seniors = (rows.len() / 5).max(3);
    vec![
        measured(
            chain.len() <= graph.most_chain(),
            texts.say("skeleton-longest-chain-tasks-each-of", &[("CHAIN", &chain.len()), ("CHAIN2", &list(&chain))]),
            texts.say("skeleton-at-most-tasks", &[("MOST_CHAIN", &graph.most_chain())]),
        ),
        measured(
            graph.width() >= want_width,
            texts.say("skeleton-widest-level-tasks-levels", &[("WIDTH", &graph.width()), ("LEVELS", &levels.join(", "))]),
            texts.say("skeleton-at-least-one-coder-task", &[("WANT_WIDTH", &want_width), ("MOST_LINES", &MOST_LINES)]),
        )
        .for_speed(),
        measured(
            coders >= want_coders && seniors <= most_seniors,
            texts.say("skeleton-coder-tasks-senior-tasks", &[("CODERS", &coders), ("SENIORS", &seniors)]),
            texts.say("skeleton-at-least-coder-tasks-at", &[("WANT_CODERS", &want_coders), ("MOST_SENIORS", &most_seniors)]),
        ),
    ]
}

/// What one task may hold, and what all tasks together must hold.
fn limits(rows: &[Row], graph: &Graph, all_lines: &BTreeSet<String>, texts: &Texts) -> Vec<Measure> {
    let clashes: Vec<String> = graph.clashes().into_iter().take(5).map(|(a, b, f)| texts.say("skeleton-tasks-and", &[("A", &a), ("B", &b), ("F", &f)])).collect();
    let covered: BTreeSet<String> = rows.iter().flat_map(|r| r.lines.iter().cloned()).collect();
    let uncovered: Vec<&str> = all_lines.difference(&covered).take(12).map(String::as_str).collect();
    let big = numbers_of(rows, |r| !r.senior() && r.files.len() > plan::MOST_CODER_FILES);
    let heavy = numbers_of(rows, |r| !r.senior() && r.lines.len() > MOST_LINES);
    let large = numbers_of(rows, |r| r.size.zip(r.role).is_some_and(|(size, role)| size > role.size()));
    let none_or = |items: &[String]| if items.is_empty() { "none".to_string() } else { items.join("; ") };
    vec![
        measured(big.is_empty(), texts.say("skeleton-coder-tasks-with-more-than", &[("MOST_CODER_FILES", &plan::MOST_CODER_FILES), ("BIG", &list(&big))]), "none".into()),
        measured(heavy.is_empty(), texts.say("skeleton-coder-tasks-with-more-than-2", &[("MOST_LINES", &MOST_LINES), ("HEAVY", &list(&heavy))]), "none".into()),
        measured(clashes.is_empty(), texts.say("skeleton-tasks-that-can-run-at", &[("CLASHES", &none_or(&clashes))]), "none".into()),
        measured(
            uncovered.is_empty(),
            texts.say("skeleton-checklist-lines-in-no-task", &[("UNCOVERED", &if uncovered.is_empty() { "none".into() } else { uncovered.join(", ") })]),
            "none".into(),
        ),
        measured(
            large.is_empty(),
            texts.say("skeleton-tasks-larger-than-a-ticket", &[("LARGE", &list(&large))]),
            texts.say("skeleton-none-a-senior-task-has", &[("SIZE", &PlanRole::Senior.size().letter()), ("SIZE2", &PlanRole::Coder.size().letter())]),
        ),
    ]
}

/// The most tasks for the independent parts of the change.
fn count_of_tasks(tasks: usize, parts: &Parts, texts: &Texts) -> Measure {
    let count = parts.count;
    let shared = most_shared_tasks(count);
    let most = count + shared + parts.splits;
    let split = if parts.splits == 0 { String::new() } else { texts.say("skeleton-and-more-for-the-tasks", &[("SPLITS", &parts.splits)]) };
    let joined = if parts.joined.is_empty() { String::new() } else { format!(" {}", texts.say("skeleton-so-they-count-as-one", &[("JOINED", &parts.joined.join("; "))])) };
    let proofs = if parts.proofs.is_empty() { String::new() } else { format!(" {}", texts.say("skeleton-hold-only-tests-or-documents", &[("PROOFS", &parts.proofs.join(", "))])) };
    measured(
        tasks <= most,
        texts.say("skeleton-tasks-for-independent-parts", &[("TASKS", &tasks), ("COUNT", &count), ("JOINED", &joined), ("PROOFS", &proofs)]),
        texts.say("skeleton-at-most-one-task-for", &[("MOST", &most), ("SHARED", &shared), ("SPLIT", &split)]),
    )
}

pub fn report(measures: &[Measure], texts: &Texts) -> String {
    measures.iter().map(|m| texts.say("skeleton-target", &[("MET", &if m.met { "met" } else { "not met" }), ("WHAT", &m.what), ("TARGET", &m.target)]) + "\n").collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::texts::tests::shipped;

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
        assert_eq!(
            choice("- C1 a\n- C2 b\n").line(&shipped()),
            "one part: the checklist has 2 lines, and one coder task holds up to 5. One step of the planner wrote a plan of one task."
        );
        assert_eq!(choice(LIST).line(&shipped()), "several parts: the checklist has 6 lines, more than the 5 of one coder task. The planner wrote the skeleton first.");
        assert!(choice("").line(&shipped()).contains("names no line"));
        let split = choice("- C1 a\n").split("it has 3 tasks".into());
        assert_eq!(split.form, Form::SeveralParts);
        assert_eq!(
            split.line(&shipped()),
            "several parts: the checklist has 1 lines, which one coder task holds, but the plan of one task did not fit: it has 3 tasks. The planner then wrote the skeleton."
        );
    }

    #[test]
    fn only_more_than_one_task_needs_the_form_of_several_parts() {
        let plan = |tasks: &[&str]| {
            let text: String = tasks.iter().enumerate().map(|(i, role)| format!("## Task {}: T\n\nRole: {role}\nGoal: g (C1).\nDepends on: none\n\n", i + 1)).collect();
            crate::plan::parse_plan(&text)
        };
        assert_eq!(split_needed(&plan(&["coder, size M"]), &shipped()), None);
        assert_eq!(split_needed(&plan(&["senior, size L"]), &shipped()), None);
        assert_eq!(split_needed(&plan(&[]), &shipped()), None, "the plan check sends a plan without a task back");
        assert_eq!(split_needed(&plan(&["coder, size S", "coder, size S"]), &shipped()).as_deref(), Some("it has 2 tasks"));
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
        let listed = |items: &str| parts(&format!("Independent parts: see below\n{items}"), &shipped()).unwrap();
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
    fn only_the_targets_of_the_shape_serve_the_speed_of_the_run() {
        let rows = |depends: [&str; 3]| {
            parse(&table(&[
                "1 | Base | senior | L | `a` | C1 | none",
                &format!("2 | A | coder | M | `b` | C2, C3, C4, C5, C6 | {}", depends[0]),
                &format!("3 | B | coder | M | `c` | C7, C8, C9, C10, C11 | {}", depends[1]),
                &format!("4 | C | coder | M | `d` | C12, C13, C14, C15 | {}", depends[2]),
            ]))
        };
        let checklist: String = (1..=15).map(|n| format!("- C{n}: a line\n")).collect();
        let lost = |after: [&str; 3]| lost_targets(&rows(["1", "1", "1"]), &rows(after), &checklist, Some(&Parts::of(3)), &shipped());
        let chain = lost(["1", "2", "3"]);
        assert_eq!(chain.len(), 2, "the widest level and the busy workers: {chain:?}");
        assert!(chain.iter().all(|l| l.speed), "a chain in place of three tasks beside each other: {chain:?}");
        let second_root = lost(["1", "1", "none"]);
        assert!(!second_root.is_empty() && second_root.iter().all(|l| !l.speed), "a second task without a dependency: {second_root:?}");
        let speed: Vec<String> = measure(&rows(["1", "1", "1"]), &checklist, Some(&Parts::of(3)), &shipped()).into_iter().filter(|m| m.speed).map(|m| m.what).collect();
        assert_eq!(speed.len(), 2, "the plan check holds the longest chain to its limit in each plan: {speed:?}");
        assert!(speed[0].starts_with("widest level") && speed[1].contains("busy"), "{speed:?}");
    }

    #[test]
    fn reviews_raise_the_splits_of_the_parts_at_most_to_their_count() {
        let split = Parts::of(2).with_splits(1).with_splits(1);
        assert_eq!(split.splits, 2);
        assert_eq!(split.with_splits(3).splits, 2, "at most as many splits as parts");
        assert_eq!(Parts::of(1).with_splits(4).splits, 1);
    }

    #[test]
    fn a_table_is_read_in_the_forms_that_planners_write() {
        let text = table(&[
            "**1** | Base | **senior** | **L** | `build.gradle.kts`, `src/A.kt` | C1 | none",
            "T2 | Part | coder | small (one file) | src/B.kt, src/BTest.kt | C2, C3 | 1",
        ]);
        let rows = parse(&text);
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].number, rows[0].role, rows[0].size, rows[0].files.len()), (1, Some(PlanRole::Senior), Some(Size::Large), 2));
        assert_eq!((rows[1].number, rows[1].role, rows[1].size, rows[1].depends.clone()), (2, Some(PlanRole::Coder), Some(Size::Small), vec![1]));
        assert!(rows[1].files.contains("src/BTest.kt") && rows[1].lines.contains("C3"));
        assert!(parse("| Title | Role |\n|---|---|\n| a | coder |\n").is_empty(), "a table without a Task column is no skeleton");
        let swapped =
            "| Task | Role | Title | Depends on | Size | Checklist lines | Files it creates or changes |\n|---|---|---|---|---|---|---|\n| 2 | coder | Part | 1 | m | C2 | `b` |\n";
        let rows = parse(swapped);
        assert_eq!((rows[0].role, rows[0].size, rows[0].depends.clone()), (Some(PlanRole::Coder), Some(Size::Medium), vec![1]));
        assert!(rows[0].files.contains("b"));
    }

    #[test]
    fn a_cell_without_a_size_or_a_role_is_a_target_that_is_not_met() {
        let rows = parse(&table(&["1 | Base | senior | 45 | `a` | C1 | none", "2 | P | tester | M | `b` | C2 | 1"]));
        assert_eq!(rows[0].size, None);
        let first = &measure(&rows, LIST, None, &shipped())[0];
        assert!(!first.met && first.what.contains("S, M or L: 1") && first.what.contains("role: 2"), "{first:?}");
    }

    #[test]
    fn a_narrow_skeleton_fails_its_targets_and_a_wide_one_meets_them() {
        let narrow = table(&[
            "1 | Base | senior | L | `a` | C1 | none",
            "2 | All | coder | M | `b`, `c`, `d`, `e` | C2, C3, C4, C5, C6, C7 | 1",
            "3 | Docs | coder | L | `b` | C2 | 1",
            "4 | Join | senior | L | `f` | C1 | 2, 3",
        ]);
        let failed: Vec<String> = measure(&parse(&narrow), LIST, None, &shipped()).into_iter().filter(|m| !m.met).map(|m| m.what).collect();
        assert!(failed.iter().any(|f| f.contains("more than 3 files: 2")), "{failed:?}");
        assert!(failed.iter().any(|f| f.contains("more than 5 checklist lines: 2")), "{failed:?}");
        assert!(failed.iter().any(|f| f.contains("tasks 2 and 3: b")), "{failed:?}");
        assert!(failed.iter().any(|f| f.contains("larger than a ticket of their role: 3")), "{failed:?}");
        let wide = table(&[
            "1 | Base | senior | L | `a` | C1 | none",
            "2 | P1 | coder | M | `b` | C2, C3 | 1",
            "3 | P2 | coder | M | `c` | C4 | 1",
            "4 | P3 | coder | M | `d` | C5, C6 | 1",
            "5 | Join | senior | L | `e` | C1 | 2, 3, 4",
        ]);
        let measures = measure(&parse(&wide), LIST, None, &shipped());
        assert!(measures.iter().all(|m| m.met), "{}", report(&measures, &shipped()));
        assert!(
            report(&measures, &shipped()).contains("- met: longest chain: 3 tasks, each of which waits for the one before: 1, 2, 5 (target: at most 4 tasks)"),
            "{}",
            report(&measures, &shipped())
        );
    }

    #[test]
    fn a_plan_that_leaves_its_skeleton_is_named() {
        let skeleton = parse(&table(&[
            "1 | Base | senior | L | `a` | C1 | none",
            "2 | P1 | coder | M | `b` | C2, C3 | 1",
            "3 | P2 | coder | M | `c` | C4 | 1",
            "4 | P3 | coder | M | `d` | C5, C6 | 1",
            "5 | Join | senior | L | `e` | C1 | 2, 3, 4",
        ]));
        assert!(drift(&skeleton, &skeleton, LIST, None, &shipped()).is_empty(), "the same shape");
        let mut chained = skeleton.clone();
        chained[2].depends = vec![1, 2];
        chained[3].depends = vec![1, 3];
        let found = drift(&skeleton, &chained, LIST, None, &shipped());
        assert!(found.contains(&Drift::of(3, "task 3 now depends on 2, which the skeleton did not have".into())), "{found:?}");
        assert!(found.iter().any(|d| d.task.is_none() && d.text.starts_with("widest level: 1 tasks")), "{found:?}");
        let mut moved = skeleton.clone();
        moved[1].lines.remove("C3");
        moved[2].lines.insert("C3".into());
        moved[2].files.insert("x".into());
        moved.pop();
        let found = drift(&skeleton, &moved, LIST, None, &shipped());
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
            let rows = parse(&table(&["1 | Base | senior | L | `a` | C1 | none", second, "3 | P | coder | M | `b` | C2 | 1, 2"]));
            measure(&rows, LIST, None, &shipped()).into_iter().find(|m| m.what.starts_with("tasks without a dependency")).unwrap().met
        };
        assert!(with("2 | Spike | senior | M | `notes.md` | C3 | none"));
        assert!(!with("2 | Second base | senior | L | `c` | C3 | none"));
        assert!(!with("2 | Part | coder | M | `c` | C3 | none"));
    }

    #[test]
    fn a_text_without_a_table_fails() {
        let measures = measure(&parse("Status: done\n\nI need more research first."), LIST, None, &shipped());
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
            assert_eq!(super::parts(text, &shipped()).map(|p| p.count), parts, "{text}");
        }
    }

    #[test]
    fn the_parts_of_a_change_bound_the_width_and_the_number_of_tasks() {
        // 30 checklist lines ask for a width of 6, but the change has 2 parts.
        let lines: String = (1..=30).map(|n| format!("- C{n} x\n")).collect();
        let all: Vec<String> = (1..=30).map(|n| format!("C{n}")).collect();
        let narrow = table(&[
            &format!("1 | Base | senior | M | `a` | {} | none", all[..10].join(", ")),
            &format!("2 | One | senior | M | `b` | {} | 1", all[10..20].join(", ")),
            &format!("3 | Two | senior | M | `c` | {} | 1", all[20..].join(", ")),
        ]);
        let unmet =
            |parts: Option<usize>| measure(&parse(&narrow), &lines, parts.map(Parts::of).as_ref(), &shipped()).into_iter().filter(|m| !m.met).map(|m| m.what).collect::<Vec<_>>();
        assert!(unmet(None).iter().any(|w| w.contains("workers are busy on average")), "without the parts, the checklist sets how many are busy: {:?}", unmet(None));
        assert!(unmet(Some(2)).is_empty(), "{:?}", unmet(Some(2)));
        // More tasks than the parts and the shared tasks is a miss, at the bound it is met.
        let rows = |n: usize| {
            let mut rows = vec!["1 | Base | senior | M | `a` | C1 | none".to_string()];
            rows.extend((2..=n).map(|i| format!("{i} | Part | coder | M | `f{i}` | C{i} | 1")));
            table(&rows.iter().map(String::as_str).collect::<Vec<_>>())
        };
        let tasks = |n: usize| measure(&parse(&rows(n)), &lines, Some(&Parts::of(2)), &shipped()).into_iter().find(|m| m.what.starts_with("tasks: ")).unwrap().met;
        assert!(tasks(4), "2 parts and 2 shared tasks");
        assert!(!tasks(5), "one more");
        assert_eq!([1, 3, 5, 8, 15, 26].map(most_shared_tasks), [2, 2, 2, 4, 7, 13], "the shared tasks grow with the parts");
        assert!(measure(&parse(&rows(7)), &lines, None, &shipped()).iter().all(|m| !m.what.starts_with("tasks: ")), "no bound without the line");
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
        let found = super::parts(text, &shipped()).unwrap();
        assert_eq!(found.count, 3, "client, setup with its test, and latest");
        assert_eq!(found.proofs, ["dialect tests", "record", "go tests", "python tests"]);
        let rows = parse(&table(&["1 | Base | senior | M | `a` | C1 | none", "2 | P | coder | M | `b` | C2 | 1"]));
        let said = measure(&rows, LIST, Some(&found), &shipped()).into_iter().find(|m| m.what.starts_with("tasks: ")).unwrap().what;
        assert!(said.contains("for 3 independent parts (dialect tests, record, go tests, python tests hold only tests or documents"), "{said}");
        assert_eq!(super::parts("Independent parts:\n- tests: `src/test/a/ATest.kt`\n", &shipped()).unwrap().count, 1, "a change of tests alone is one part");
        assert_eq!(super::parts("Independent parts:\n- contest: `src/contest/Latest.kt`\n", &shipped()).unwrap().proofs, Vec::<String>::new(), "a name that only holds the word");
    }

    #[test]
    fn code_that_tests_stand_on_is_a_part_when_the_tests_of_the_change_have_names() {
        let listed = |parts: &str, table: &str| super::parts(&format!("{table}\nIndependent parts:\n- client: `src/main/a/Client.kt`\n{parts}"), &shipped()).unwrap();
        let named = "| 1 | Base | senior | M | `src/test/a/ClientTest.kt` | C1 | none |";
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
        let found = super::parts(text, &shipped()).unwrap();
        assert_eq!(found.count, 2, "history, update and setup hang together through two files");
        assert_eq!(found.joined, ["history and update share `Service.kt`", "update and setup share `Dto.kt`"]);
        let rows = parse(&table(&["1 | Base | senior | M | `a` | C1 | none", "2 | P | coder | M | `b` | C2 | 1"]));
        let said = measure(&rows, LIST, Some(&found), &shipped()).into_iter().find(|m| m.what.starts_with("tasks: ")).unwrap().what;
        assert_eq!(said, "tasks: 2, for 2 independent parts (history and update share `Service.kt`; update and setup share `Dto.kt`, so they count as one)");
        assert_eq!(super::parts("Independent parts:\n- a: `x`\n- b: `y`\n- c: `z`\n", &shipped()).unwrap(), Parts::of(3), "parts with files of their own stay apart");
    }

    #[test]
    fn a_task_larger_than_a_ticket_of_its_role_misses_a_target() {
        let large = |row: &str| {
            let rows = parse(&table(&["1 | Base | senior | L | `a` | C1 | none", row]));
            !measure(&rows, LIST, None, &shipped()).into_iter().find(|m| m.what.starts_with("tasks larger")).unwrap().met
        };
        assert!(!large("2 | P | coder | M | `b` | C2 | 1"));
        assert!(!large("2 | P | coder | S | `b` | C2 | 1"));
        assert!(large("2 | P | coder | L | `b` | C2 | 1"));
        assert!(large("2 | P | frontend | large | `b` | C2 | 1"));
        assert!(!large("2 | P | senior | L | `b` | C2 | 1"));
    }

    #[test]
    fn a_task_without_a_dependency_beside_the_base_is_a_spike_of_a_senior_up_to_the_size_m() {
        let roots = |row: &str| {
            let rows = parse(&table(&["1 | Base | senior | L | `a` | C1 | none", row, "3 | P | coder | M | `c` | C3 | 1, 2"]));
            measure(&rows, LIST, None, &shipped()).into_iter().find(|m| m.what.starts_with("tasks without a dependency")).unwrap().met
        };
        assert!(roots("2 | Spike | senior | S | `b` | C2 | none"));
        assert!(roots("2 | Spike | senior | M | `b` | C2 | none"));
        assert!(!roots("2 | Spike | senior | L | `b` | C2 | none"));
        assert!(!roots("2 | Spike | coder | S | `b` | C2 | none"));
    }

    #[test]
    fn a_chain_of_more_than_four_tasks_misses_a_target_in_a_plan_of_few_tasks() {
        let chain = |tasks: u64| {
            let rows: Vec<String> =
                (1..=tasks).map(|n| format!("{n} | P | coder | S | `f{n}` | C{n} | {}", if n == 1 { "none".to_string() } else { (n - 1).to_string() })).collect();
            let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
            measure(&parse(&table(&rows)), LIST, None, &shipped()).into_iter().find(|m| m.what.starts_with("longest chain")).unwrap()
        };
        assert!(chain(4).met);
        let long = chain(5);
        assert_eq!(
            (long.met, long.what.as_str(), long.target.as_str()),
            (false, "longest chain: 5 tasks, each of which waits for the one before: 1, 2, 3, 4, 5", "at most 4 tasks")
        );
    }

    #[test]
    fn only_a_missed_target_of_the_skeleton_is_a_drift_that_misses_a_target() {
        let skeleton = parse(&table(&["1 | Base | senior | L | `a` | C1 | none", "2 | P1 | coder | M | `b` | C2 | 1", "3 | P2 | coder | M | `c` | C3 | 1"]));
        let mut grown = skeleton.clone();
        grown.extend(parse(&table(&["4 | P3 | coder | M | `d` | C4 | 1", "5 | P4 | coder | M | `e` | C5 | 1"])));
        let found = drift(&skeleton, &grown, LIST, Some(&Parts::of(2)), &shipped());
        let misses: Vec<&str> = found.iter().filter(|d| d.misses_target()).map(|d| d.text.as_str()).collect();
        assert_eq!(misses, ["tasks: 5, for 2 independent parts (target: at most 4: one task for each part, and at most 2 that serve all parts)"]);
        assert!(found.iter().any(|d| !d.misses_target() && d.text == "task 4 is not in the skeleton"), "{found:?}");
        let mut moved = skeleton.clone();
        moved[1].files.insert("x".into());
        assert!(drift(&skeleton, &moved, LIST, Some(&Parts::of(2)), &shipped()).iter().all(|d| !d.misses_target()), "a file more keeps the targets");
    }
}
