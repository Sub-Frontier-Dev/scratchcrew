//! The check of the form of a plan, `scratchcrew plan check PLAN [CHECKLIST]`. It reads the plan with the
//! same parser as `scratchcrew run`, so the check and the run agree on each field. It reads only the
//! Markdown, so it works for any language and framework.
//!
//! An error means that the plan is not fit to run. A warning is advice, such as a ticket that is
//! too large. The lines of the checklist and the escapes of their proofs are in checklist.rs.

use std::collections::{BTreeMap, BTreeSet};

pub mod checklist;

use crate::plan::{self, Heading, PlanRole, PlanTask, checklist_names, parse_plan};
use scratchcrew_base::code_marks::{self, Command};

pub const ERRORS: i32 = scratchcrew_base::exit::NO;

/// What to write in place of a command in code marks that `code_marks::command` cannot read whole.
pub(crate) const UNCLEAR_MARKS: &str = "is not clear: it has more than one pair of code marks, or a backtick without its pair. \
     Write the whole command in one pair of code marks. If the command holds a backtick, open and close the marks with two \
     backticks and a space, as in `` grep -F '`name`' notes.md ``.";

const CODER: [&str; 8] = ["Role", "Goal", "Read first", "Use", "Change", "Steps", "Acceptance criteria", "Depends on"];
const SENIOR: [&str; 6] = ["Role", "Goal", "Read first", "Constraints", "Acceptance criteria", "Depends on"];

pub(crate) fn needed_fields(role: PlanRole) -> &'static [&'static str] {
    match role {
        PlanRole::Coder | PlanRole::Frontend => &CODER,
        PlanRole::Senior => &SENIOR,
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Findings {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub shape: String,
    /// The form of the plan that `scratchcrew plan make` chose, and why. Empty for another plan.
    pub form: String,
    /// The tasks whose tickets have an error, so that a correction can ask only for them.
    pub tickets: BTreeSet<u64>,
}

impl Findings {
    pub fn report(&self) -> (String, i32) {
        let mut out = String::new();
        for line in self.errors.iter().take(40) {
            out.push_str(&format!("- error: {line}\n"));
        }
        for line in self.warnings.iter().take(20) {
            out.push_str(&format!("- warning: {line}\n"));
        }
        out.push_str(&format!("- shape: {}\n", self.shape));
        if !self.form.is_empty() {
            out.push_str(&format!("- form: {}\n", self.form));
        }
        (out, if self.errors.is_empty() { 0 } else { ERRORS })
    }

    pub fn section(&self) -> String {
        format!("\n## {SECTION}\n\nA script found these in the form of the plan.\n\n{}", self.report().0)
    }
}

/// What `scratchcrew plan check` prints: the findings, or the section below a plan.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum Form {
    #[default]
    Report,
    Section,
}

fn numbered(line: &str) -> bool {
    let line = line.trim_start();
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    let Some(rest) = line.get(digits..).filter(|_| digits > 0) else { return false };
    let Some(rest) = rest.strip_prefix(['.', ')']) else { return false };
    rest.starts_with(char::is_whitespace) && !rest.trim_start().is_empty()
}

/// True if a check command passes only while a text search finds nothing: a negated search, an
/// empty output of a search, a search whose count must be zero, or a search whose hit fails the
/// check.
fn forbids_text(command: &str) -> bool {
    const SEARCHES: [&str; 4] = ["grep", "rg", "ag", "ack"];
    let words: Vec<&str> = command.split(|c: char| c.is_whitespace() || c == '(' || c == ')').filter(|w| !w.is_empty()).collect();
    let search = |w: &str| SEARCHES.contains(&w.trim_start_matches("$(").rsplit('/').next().unwrap_or(w));
    let negated = words.windows(2).any(|w| matches!(w, ["!", word] if search(word))) || words.windows(3).any(|w| matches!(w, ["!", "git", "grep"]));
    let searches = words.iter().any(|w| search(w)) || command.contains("git grep");
    let none_found = ["-eq 0", "== 0", "test -z", "[ -z", "[[ -z"].iter().any(|form| command.contains(form));
    let hit_fails = command.contains("then exit 1") || command.contains("&& exit 1") || command.contains("&& false");
    negated || (searches && (none_found || hit_fails))
}

const VALUES: &str = "Chosen values";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// A plan for a goal and its checklist, as `scratchcrew plan make` and `scratchcrew plan revise` write it.
    Goal,
    /// A plan for a goal of one part (`skeleton::Form`): the rules of a goal, but one task in place
    /// of a base. The task is the whole change, so no other task shares what it writes.
    OnePart,
    /// Any plan, such as the fix tasks of a review. It counts as a plan for a goal if it has a
    /// checklist and a task with the line `Base: yes`.
    Any,
}

pub fn check(text: &str, checklist: Option<&str>) -> Findings {
    check_for(text, checklist, Purpose::Any)
}

/// The purpose of a plan of `scratchcrew plan make`: one part if its checklist fits one coder task
/// and the plan has one task, else a goal of several parts.
pub fn goal_purpose(text: &str, checklist: Option<&str>) -> Purpose {
    let one_part = checklist.is_some_and(|c| crate::skeleton::Choice::of(c).form == crate::skeleton::Form::OnePart);
    if one_part && parse_plan(text).len() == 1 { Purpose::OnePart } else { Purpose::Goal }
}

/// Checks the plan text for its purpose. The checks of a plan for a goal hang on what makes it
/// one, not on a line that its planner can leave out: a plan of `scratchcrew plan make` without a base
/// is an error, not a plan of fixes.
pub fn check_for(text: &str, checklist: Option<&str>, purpose: Purpose) -> Findings {
    let tasks = parse_plan(text);
    let mut found = Findings::default();
    check_length(text, &mut found);
    if tasks.is_empty() {
        // A planner sometimes puts the whole plan into one code block, where no heading counts.
        let fenced = text.lines().any(|l| l.starts_with("## Task "));
        let error = if fenced {
            "The plan has `## Task N` headings only inside a code block (```). Write the plan as plain Markdown, without a code block around it."
        } else {
            "The plan has no section `## Task N`."
        };
        found.errors.push(error.into());
        found.shape = "no tasks.".into();
        return found;
    }
    let home = scratchcrew_base::paths::home().ok().map(|h| h.to_string_lossy().into_owned());
    let numbers_seen: Vec<u64> = tasks.iter().map(|t| t.number).collect();
    let twice: BTreeSet<u64> = numbers_seen.iter().copied().filter(|n| numbers_seen.iter().filter(|m| *m == n).count() > 1).collect();
    for n in twice {
        found.errors.push(format!("Task {n}: two sections have this number."));
    }
    check_reads(&tasks, &mut found);
    for task in &tasks {
        let before = found.errors.len();
        check_ticket(task, &numbers_seen, &mut found);
        check_paths(task, home.as_deref(), &mut found);
        check_proof(task, &mut found);
        if found.errors.len() > before {
            found.tickets.insert(task.number);
        }
    }
    check_shape(&tasks, &mut found);
    check_goal(text, checklist, &mut found);
    // A plan of fixes has no base, and a check without a checklist judges no goal.
    if checklist.is_some() && (purpose != Purpose::Any || tasks.iter().any(|t| t.base)) {
        match purpose {
            Purpose::OnePart => check_one_task(&tasks, &mut found),
            Purpose::Goal | Purpose::Any => check_base(&tasks, &mut found),
        }
        check_acceptance(&tasks, &mut found);
        check_documents(&tasks, &mut found);
        check_specification(text, &mut found);
        check_identity(text, &mut found);
        check_cases(text, &mut found);
        check_services(text, &mut found);
        check_schedule(&tasks, &mut found);
    }
    found
}

/// One absolute limit of the size of a plan, for every purpose. The other size rules judge single
/// tickets and the shape, and a plan can meet them all and still hold too much work for one run.
fn check_length(text: &str, found: &mut Findings) {
    let lines = text.lines().count();
    if lines > plan::MOST_PLAN_LINES {
        found.errors.push(format!(
            "The plan has {lines} lines, and a plan has at most {} lines. Split the work into iterations: plan a first part of the goal \
             that works on its own, run it, and plan the rest after it. Or split it into plans of their own that run one after another.",
            plan::MOST_PLAN_LINES
        ));
    }
}

fn check_base(tasks: &[PlanTask], found: &mut Findings) {
    if !tasks.iter().any(|t| t.base) {
        found.errors.push(
            "No task has the line `Base: yes`. Mark the base, the early task that writes what all later tasks share, with that \
             line, as the planning method says."
                .into(),
        );
    }
}

/// The rule of a plan of one part in place of the base: the plan has one task.
fn check_one_task(tasks: &[PlanTask], found: &mut Findings) {
    if tasks.len() != 1 {
        found.errors.push(format!(
            "The plan has {} tasks, and a plan for a goal of one part has one task: the whole change with its tests and the documents that it changes.",
            tasks.len()
        ));
    }
}

/// The time that a plan for a goal can take: every task waits for the base, and the run lasts at
/// least as long as its longest path. The skeleton of the plan has the same targets, and a plan
/// that keeps a miss of them is sent back.
fn check_schedule(tasks: &[PlanTask], found: &mut Findings) {
    for task in tasks.iter().filter(|t| t.base && t.timebox() > plan::SENIOR_MINUTES) {
        found.tickets.insert(task.number);
        found.errors.push(format!(
            "Task {} is the base, with a timebox of {} minutes. Every other task waits for it, so it fits in about {}. Keep in it \
             only what later tasks share, such as the build files, the configuration, the shared names and their stubs, and give \
             the rest to tasks that run beside the fan-out.",
            task.number,
            task.timebox(),
            plan::SENIOR_MINUTES
        ));
    }
    let (path, minutes) = plan::graph(tasks).longest_path();
    if minutes > crate::skeleton::MOST_PATH_MINUTES {
        let path: Vec<String> = path.iter().map(u64::to_string).collect();
        found.errors.push(format!(
            "The longest path by the timeboxes is about {minutes} minutes: tasks {}. Make it at most {} minutes. Cut a long task \
             on this path into parts that run at the same time, move what later tasks share into the base, and remove each \
             `Depends on` that is not real. A ticket without a timebox in its `Role` line, such as `Role: coder, about 20 \
             minutes.`, counts with the usual timebox of its role, so write the minutes of the skeleton there.",
            path.join(", "),
            crate::skeleton::MOST_PATH_MINUTES
        ));
    }
}

fn section_text<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    plan::sections(text).into_iter().find(|s| matches!(s.heading, Heading::Other(h) if h.eq_ignore_ascii_case(name))).map(|s| s.text)
}

/// The heading of the section with the rules of the project, and the name of its table of the
/// calls to other services.
const CONVENTIONS: &str = "Conventions";
const SERVICES: &str = "Services";

/// The table of the calls of the product to other services, with their headers and the fields of
/// their answers, each from the source of the service at the target version. A wire format from
/// memory is often one version off, and the tests then use fakes of the same wrong format.
fn check_services(text: &str, found: &mut Findings) {
    let conventions = section_text(text, CONVENTIONS).unwrap_or_default();
    let named = conventions.lines().any(|line| names_label(line, SERVICES));
    if !named {
        found.errors.push(format!(
            "The section `## {CONVENTIONS}` has no table `{SERVICES}`. List each call of the product to another service: the \
             method and the path, the headers with the way it authenticates, and each field of the answer that the plan reads, \
             each with the file and line of the source of that service at the target version. Write `{SERVICES}: none` if the \
             product calls no other service."
        ));
    }
}

/// True if a line starts with the label `name`, in any of the forms of `crate::label`, or if a row
/// of a table has a cell of at most three words that does.
fn names_label(line: &str, name: &str) -> bool {
    let label = |text: &str| crate::label::written(text, name.len()).is_some_and(|w| w.eq_ignore_ascii_case(name));
    label(line) || (line.trim_start().starts_with('|') && line.split('|').any(|cell| label(cell) && cell.split_whitespace().count() <= 3))
}

const DATA_MODEL: &str = "Data model";

/// The identity of each record of the data model: what makes one row one thing, and which event
/// starts a new row. A key chosen without it can merge two things into one row, and every test
/// that follows the plan then agrees with that key.
fn check_identity(text: &str, found: &mut Findings) {
    let Some(model) = section_text(text, DATA_MODEL) else { return };
    if !model.lines().any(|line| names_label(line, "Identity")) {
        found.errors.push(format!(
            "The section `## {DATA_MODEL}` has no line `Identity:`. For each table, name what makes one row one thing: the values \
             that all rows of the same thing share, and each event that starts a new row, with the sentence of the specification \
             that it rests on. Write `Identity: none` if the work stores no rows."
        ));
    }
}

/// The inputs of rule 12 of the standards (`worker/prompts/standards-plan.md`) that concern stored
/// data, by their names. A test checks that the rule has each of them.
const CASES: [&str; 6] = ["Shared value", "Repeat", "Final state", "Restart", "Existing data", "Shipped configuration"];

/// The cases of rule 12 for the records of the data model: what the product does with each input
/// that often breaks stored data, and the test that proves it. The plan review checks them.
fn check_cases(text: &str, found: &mut Findings) {
    let Some(model) = section_text(text, DATA_MODEL) else { return };
    let none = |line: &str| crate::label::value(line, "Identity").is_some_and(|v| v.trim_start().to_lowercase().starts_with("none"));
    let identities: Vec<&str> = model.lines().filter(|line| names_label(line, "Identity")).collect();
    if !identities.is_empty() && identities.iter().all(|line| none(line)) {
        return;
    }
    let listed = model.lines().any(|line| names_label(line, "Cases"));
    let missing: Vec<&str> = CASES.iter().copied().filter(|name| !model.lines().any(|line| names_label(line, name))).collect();
    if listed && missing.is_empty() {
        return;
    }
    let what = if listed { format!("Its list `Cases:` misses: {}.", missing.join(", ")) } else { "It has no list `Cases:`.".to_string() };
    found.errors.push(format!(
        "The section `## {DATA_MODEL}` does not name the cases of rule 12 of the standards. {what} Below the line `Identity:` of \
         each table, write a list `Cases:` with one line for each input: {}. Each line says what the product does in that case and \
         which task tests it, or `none` with the reason.",
        CASES.join(", ")
    ));
}

fn case_lines(text: &str) -> Vec<(&'static str, String)> {
    let Some(model) = section_text(text, DATA_MODEL) else { return Vec::new() };
    model.lines().filter_map(|line| CASES.iter().find(|name| names_label(line, name)).map(|name| (*name, line.split_whitespace().collect::<Vec<_>>().join(" ")))).collect()
}

fn names_finding(line: &str) -> bool {
    let lower = line.to_lowercase();
    lower.split("finding").skip(1).any(|behind| behind.trim_start().starts_with(|c: char| c.is_ascii_digit()))
}

/// The case lines that a revision changed, from the plan `before` to the plan `after`. A rule of a
/// case is a decision of the plan, and a revision that answers another finding can drop it unseen.
/// So a changed or lost line is an error, unless the new line names the finding that asks for it.
pub fn check_cases_kept(before: &str, after: &str) -> Findings {
    let (old, new) = (case_lines(before), case_lines(after));
    let mut found = Findings::default();
    for (name, line) in old.iter().filter(|o| !new.contains(o)) {
        let now: Vec<&String> = new.iter().filter(|(n, l)| n == name && !old.iter().any(|(_, o)| o == l)).map(|(_, l)| l).collect();
        if !now.is_empty() && now.iter().all(|l| names_finding(l)) {
            for l in now {
                found.warnings.push(format!(
                    "The revision changed the case `{name}` for a finding of the review. It was: \"{line}\". It is now: \"{l}\". Check the new rule against the specification."
                ));
            }
            continue;
        }
        let is = if now.is_empty() { "It is gone.".to_string() } else { format!("It is now: \"{}\".", now.iter().map(|l| l.as_str()).collect::<Vec<_>>().join("\" and \"")) };
        found.errors.push(format!(
            "The revision changed the case `{name}` of the data model, and no finding of the review asks for it. It was: \"{line}\". {is} \
             Keep the line as it was. If a finding of the review asks for the change, name it in the new line, as (finding N)."
        ));
    }
    found
}

fn named_paths(text: &str) -> BTreeSet<&str> {
    code_marks::spans(text)
        .into_iter()
        .filter(|w| !w.contains(char::is_whitespace) && !w.starts_with('-'))
        .filter(|w| {
            w.contains('/') || w.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && (1..=6).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()))
        })
        .collect()
}

/// The tasks whose work a text names as something to read: `Task 17's script` or `the file from
/// task 12`. A task named as a pattern, as in `same as Task 4`, is a ticket to copy, not its work.
fn named_tasks(text: &str) -> BTreeSet<u64> {
    let mut found = BTreeSet::new();
    for (at, word) in text.match_indices("ask ") {
        let (Some(before), Some(after)) = (text.get(..at), text.get(at + word.len()..)) else { continue };
        // The text in front of the word `Task`, which must start a word.
        let Some(before) = before.strip_suffix(['T', 't']).filter(|b| !b.ends_with(char::is_alphanumeric)) else { continue };
        let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
        let rest = after.trim_start_matches(|c: char| c.is_ascii_digit());
        let owned = rest.starts_with("'s") || rest.starts_with("\u{2019}s");
        let source = before.trim_end().to_lowercase().ends_with("from");
        if let (Ok(number), true) = (digits.parse(), owned || source) {
            found.insert(number);
        }
    }
    found
}

/// A ticket reads only what its own task or an earlier task of its chain writes. A file named in
/// `Read first` or `Use` that only a parallel or later task writes does not exist yet when the worker
/// starts, so the worker guesses it or writes it twice. The same holds for a task named there.
fn check_reads(tasks: &[PlanTask], found: &mut Findings) {
    let graph = plan::graph(tasks);
    let numbers: BTreeSet<u64> = tasks.iter().map(|t| t.number).collect();
    for task in tasks {
        let ancestors = graph.ancestors(task.number);
        let mut missing: BTreeMap<String, Vec<u64>> = BTreeMap::new();
        for field in ["Read first", "Use"] {
            let text = task.fields.get(field).map(String::as_str).unwrap_or_default();
            for path in named_paths(text) {
                let writers: Vec<u64> = tasks.iter().filter(|w| w.changed_files().contains(path)).map(|w| w.number).collect();
                if !writers.is_empty() && !writers.contains(&task.number) && !writers.iter().any(|w| ancestors.contains(w)) {
                    missing.insert(format!("`{path}`"), writers);
                }
            }
            for named in named_tasks(text) {
                if named != task.number && numbers.contains(&named) && !ancestors.contains(&named) {
                    missing.insert(format!("the work of task {named}"), vec![named]);
                }
            }
        }
        for (what, writers) in missing {
            let names: Vec<String> = writers.iter().map(u64::to_string).collect();
            found.tickets.insert(task.number);
            found.errors.push(format!(
                "Task {} reads {what}, which only task {} writes, and task {} does not depend on it. It does not exist when its worker \
                 starts. Add the task to `Depends on`, or let the ticket use a fake of it.",
                task.number,
                names.join(" or task "),
                task.number
            ));
        }
    }
}

/// The section that names the files of the specification. Every task gets it with its own
/// section, so that its worker reads the part that the task touches when a ticket leaves a doubt.
fn check_specification(text: &str, found: &mut Findings) {
    if section_text(text, plan::SPECIFICATION).is_none_or(|section| code_marks::spans(section).is_empty()) {
        found.errors.push(format!(
            "The plan has no section `## {0}` that names a file in code marks. Name each file of the specification there, \
             with its path in the repository or in the folder of the goal, such as `docs/spec.md`. Every task gets the section \
             `## {0}`, so that its worker can read the part of the specification that its task touches.",
            plan::SPECIFICATION
        ));
    }
}

/// The acceptance tests of a plan for a goal: at least one task writes them from the specification,
/// it depends only on the base, so that it sees no implementation, and a later task runs them. A
/// small plan needs no such task: each of its tasks tests its own change.
fn check_acceptance(tasks: &[PlanTask], found: &mut Findings) {
    let writers: Vec<&PlanTask> = tasks.iter().filter(|t| t.acceptance).collect();
    if writers.is_empty() && tasks.len() > crate::skeleton::SMALL_PLAN_TASKS {
        found.errors.push(
            "The plan has no task with the line `Acceptance tests: yes`. Add one, as the planning method says: it depends only on \
             the base, its worker writes acceptance tests from the specification alone, apart from the unit tests, and the end \
             task depends on it and runs them."
                .into(),
        );
    }
    let bases: BTreeSet<u64> = tasks.iter().filter(|t| t.base).map(|t| t.number).collect();
    for task in writers {
        let other: Vec<String> = task.depends_named.iter().filter(|n| !bases.contains(n)).map(u64::to_string).collect();
        if !other.is_empty() {
            found.tickets.insert(task.number);
            found.errors.push(format!(
                "Task {} has the line `Acceptance tests: yes`, but it depends on task {}. It depends only on the base, so that its \
                 tests come from the specification and not from an implementation.",
                task.number,
                other.join(", ")
            ));
        }
        if !tasks.iter().any(|t| t.depends.contains(&task.number)) {
            found.errors.push(format!("No task depends on task {}, so nothing runs its acceptance tests. Let the end task depend on it and run them in its `Check`.", task.number));
        }
    }
}

/// The user documentation of a plan for a goal: one task writes it. No specification has to ask
/// for it, because a product that nobody can start from its own document is not done. In a small
/// plan the task that changes a behavior also changes its document.
fn check_documents(tasks: &[PlanTask], found: &mut Findings) {
    if tasks.len() > crate::skeleton::SMALL_PLAN_TASKS && !tasks.iter().any(|t| t.documents) {
        found.errors.push(
            "The plan has no task with the line `User documentation: yes`. Add one, as the planning method says: after the end \
             task, its worker writes the document that a user reads first, with each setting and the commands that start each \
             thing that ships."
                .into(),
        );
    }
}

pub(crate) const REVIEW_FINDINGS: &str = "Review findings";
pub(crate) const REVIEW_COLUMNS: [&str; 3] = ["Finding", "Fixed in", "Test"];
pub(crate) const SECTION: &str = "Plan check";

/// Errors of a revision after a plan review: each must fix of `review` needs a row in the table of
/// `## Review findings`, with the task that fixes it and the test that proves the fix.
pub fn check_review(text: &str, review: &str) -> Vec<String> {
    let wanted = match crate::report::must_fix_numbers(review) {
        Ok(wanted) if wanted.is_empty() => return Vec::new(),
        Ok(wanted) => wanted,
        Err(error) => return vec![error.to_string()],
    };
    let tasks: Vec<u64> = parse_plan(text).iter().map(|t| t.number).collect();
    let mut rows: BTreeMap<u64, (Vec<u64>, String)> = BTreeMap::new();
    let mut inside = false;
    for line in text.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            inside = heading.trim().eq_ignore_ascii_case(REVIEW_FINDINGS);
            continue;
        }
        let cells: Vec<&str> = line.trim().trim_matches('|').split('|').map(str::trim).collect();
        let [number, fixed, how, ..] = cells.as_slice() else { continue };
        if !inside || !line.trim_start().starts_with('|') {
            continue;
        }
        let Some(finding) = plan::numbers(number).first().copied() else { continue };
        rows.insert(finding, (fixed_in(fixed), how.trim_matches(['`', '*', ' ']).to_string()));
    }
    let mut errors = Vec::new();
    for n in wanted {
        match rows.get(&n) {
            None => errors.push(format!(
                "Must fix {n} of the plan review has no row in `## {REVIEW_FINDINGS}`. Add a row: the finding, the task and step that fix it, and the test that proves the fix."
            )),
            Some((named, _)) if !named.iter().any(|t| tasks.contains(t)) => {
                errors.push(format!("Must fix {n} of the plan review: the row names no task of this plan. Name it as `Task N, step M`."))
            }
            Some((_, test)) if test.is_empty() || ["none", "-", "n/a"].contains(&test.to_lowercase().as_str()) => {
                errors.push(format!("Must fix {n} of the plan review: the row names no test. Name the test that proves the fix, in the task that fixes it."))
            }
            Some(_) => {}
        }
    }
    errors
}

/// The tasks of a cell of the column `Fixed in`: the numbers right after the word Task, as in
/// `Task 7, step 3` or `Tasks 11 and 12`, or the number of a cell that holds only a number. A step
/// or a line number names no task.
fn fixed_in(cell: &str) -> Vec<u64> {
    let bare = cell.trim_matches(|c: char| c.is_whitespace() || "`*_".contains(c));
    if let Ok(task) = bare.parse() {
        return vec![task];
    }
    let words: Vec<String> = cell.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect();
    let mut tasks = Vec::new();
    for (at, word) in words.iter().enumerate() {
        if word != "task" && word != "tasks" {
            continue;
        }
        let named = words.iter().skip(at + 1).filter(|w| *w != "and" && *w != "or").map_while(|w| w.parse::<u64>().ok());
        tasks.extend(named);
    }
    tasks
}

fn check_ticket(task: &PlanTask, numbers_seen: &[u64], found: &mut Findings) {
    let n = task.number;
    let field = |name: &str| task.fields.get(name).map(String::as_str).unwrap_or_default();
    let role = task.plan_role();
    let needs: &[&str] = match role {
        Some(role) => needed_fields(role),
        None => {
            found.errors.push(format!("Task {n}: no `Role:` line with {}.", plan::ROLES.join(", ")));
            &["Depends on"]
        }
    };
    for name in needs {
        // "Goal and problem" stands for the Goal field.
        let given = !field(name).is_empty() || (*name == "Goal" && !field("Goal and problem").is_empty());
        if !given {
            let who = role.map_or("ticket", PlanRole::name);
            found.errors.push(format!("Task {n}: no `{name}:` field, which a {who} ticket needs."));
        }
    }
    for d in &task.depends_named {
        if !numbers_seen.contains(d) {
            found.errors.push(format!("Task {n}: `Depends on` names task {d}, which does not exist."));
        } else if *d >= n {
            found.errors.push(format!("Task {n}: `Depends on` names task {d}, which is not an earlier task."));
        }
    }
    for d in &task.joins {
        if !task.depends_named.contains(d) {
            found.errors.push(format!("Task {n}: `Joins` names task {d}, which its `Depends on` does not name."));
        }
    }
    check_size(task, role, found);
    if task.fields.contains_key("Acceptance criteria") && !field("Acceptance criteria").lines().any(numbered) {
        found.errors.push(format!("Task {n}: the acceptance criteria are not numbered."));
    }
}

fn check_size(task: &PlanTask, role: Option<PlanRole>, found: &mut Findings) {
    let n = task.number;
    let field = |name: &str| task.fields.get(name).map(String::as_str).unwrap_or_default();
    let files = task.changed_files().len();
    match role {
        Some(PlanRole::Coder | PlanRole::Frontend) => {
            if files > plan::MOST_CODER_FILES {
                found.warnings.push(format!("Task {n}: changes {files} files. A coder ticket changes at most {}.", plan::MOST_CODER_FILES));
            }
            let steps = field("Steps").lines().filter(|l| numbered(l)).count();
            if steps > plan::MOST_STEPS {
                found.warnings.push(format!("Task {n}: has {steps} steps. A coder ticket has at most {}.", plan::MOST_STEPS));
            }
        }
        Some(PlanRole::Senior) if files > plan::MOST_SENIOR_FILES => {
            found.warnings.push(format!("Task {n}: a senior ticket that changes {files} files. Give its parts to coders, or cut it into a base and a spike."));
        }
        _ => {}
    }
    if let (Some(role), Some(minutes)) = (role, task.minutes)
        && minutes > role.minutes()
    {
        found.warnings.push(format!("Task {n}: a timebox of {minutes} minutes. A {} ticket fits in about {}. Cut it.", role.name(), role.minutes()));
    }
    match &task.check {
        Command::Missing if role.is_some() => {
            found.warnings.push(format!("Task {n}: no `Check:` line with a command in code marks, so `scratchcrew run` merges it on the report alone."));
        }
        Command::Unclear => found.errors.extend(unclear_check(task)),
        Command::Given(command) if masks_failure(command) => {
            found.tickets.insert(n);
            found.errors.push(format!(
                "Task {n}: the check {} has a fallback after `||` that always succeeds, so it passes also when the command \
                 before it fails. Let each command that proves the behavior fail when the behavior is wrong.",
                code_marks::wrap(command)
            ));
        }
        Command::Given(command) if forbids_text(command) => found.warnings.push(format!(
            "Task {n}: the check {} passes only while a text is absent. It also fails on a comment, a test or a default that the specification asks for, and the worker cannot change it. Check the behavior, or name the one file and the line.",
            code_marks::wrap(command)
        )),
        Command::Missing | Command::Given(_) => {}
    }
}

/// The error of a task whose `Check` line holds no command that can be read whole. `scratchcrew run`
/// refuses such a plan too, so that no check runs cut.
pub(crate) fn unclear_check(task: &PlanTask) -> Option<String> {
    let line = task.fields.get("Check").map(|value| value.replace('\n', " ")).unwrap_or_default();
    (task.check == Command::Unclear).then(|| format!("Task {}: the command of the line \"Check: {line}\" {UNCLEAR_MARKS}", task.number))
}

fn check_paths(task: &PlanTask, home: Option<&str>, found: &mut Findings) {
    let n = task.number;
    if let Some(hidden) = task.check.given().and_then(|command| hidden_in_a_check(command, home)) {
        found.errors.push(format!("Task {n}: {hidden}"));
    }
    // A file in the home folder or in /tmp is lost for later tasks. Another absolute path is one of
    // the system, such as a path inside a container that a test starts, and no file of the task.
    let files: Vec<&str> = task.changed_files().into_iter().filter(|f| f.starts_with("/tmp/") || !home_paths(f, home).is_empty()).collect();
    if !files.is_empty() {
        found.errors.push(format!(
            "Task {n}: it changes `{}`, outside the repository. A worker changes only the files of its work tree, and later tasks get only what is merged. Name each file by its path relative to the root of the repository, also a file of notes.",
            files.join("`, `")
        ));
    }
}

/// True if a part of a check cannot fail: a command with a fallback after `||` that always succeeds,
/// such as `|| true` or `|| exit 0`, whose result ends the check, ends a group or feeds an `&&`. A
/// fallback before `;` or a new line is the usual form of a cleanup and does not count.
fn masks_failure(command: &str) -> bool {
    command.match_indices("||").any(|(at, _)| {
        let rest = command.get(at + 2..).unwrap_or_default().trim_start();
        let first = rest.split_whitespace().next().unwrap_or_default().trim_end_matches([';', ')']);
        if !(matches!(first, "true" | "echo" | ":" | "printf") || rest.starts_with("exit 0")) {
            return false;
        }
        !matches!(rest.chars().find(|c| matches!(c, ';' | '\n' | '&' | ')')), Some(';' | '\n'))
    })
}

/// A warning for a check that only looks at files that its own task writes, such as `test -f` or
/// `grep` on a document: it passes for any text in the file, so it proves no behavior.
fn check_proof(task: &PlanTask, found: &mut Findings) {
    const LOOKS: [&str; 8] = ["test", "[", "grep", "ls", "cat", "head", "wc", "stat"];
    let Some(command) = task.check.given() else { return };
    let only_looks = command
        .split(['&', '|', ';'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .all(|part| part.split_whitespace().find(|w| !w.contains('=')).is_some_and(|program| LOOKS.contains(&program)));
    let own = task.changed_files().into_iter().any(|file| command.contains(file));
    if only_looks && own {
        found.warnings.push(format!(
            "Task {}: its check only looks at files that the task writes, so it passes for any text there and proves no behavior. Let the check run a test or a script that shows the behavior.",
            task.number
        ));
    }
}

/// Why a check command cannot work, if it names a file in the home folder: the sandbox of a check
/// hides that folder. Each source of a check command asks here: the plan and the options of
/// `scratchcrew run`.
pub fn hidden_in_a_check(command: &str, home: Option<&str>) -> Option<String> {
    let paths = home_paths(command, home);
    (!paths.is_empty()).then(|| {
        format!(
            "the check names `{}`, outside the repository. The check runs in the work tree of the task, inside the sandbox, where the home folder is hidden. Name each file by its path relative to the root of the repository.",
            paths.join("`, `")
        )
    })
}

fn home_paths(command: &str, home: Option<&str>) -> Vec<String> {
    let home = home.filter(|h| h.len() > 1).map(|h| h.trim_end_matches('/'));
    let mut paths: Vec<String> = Vec::new();
    for word in command.split(|c: char| c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')' | '<' | '>' | '"' | '\'' | '=' | ',')) {
        let in_home = word.starts_with("~/")
            || word.starts_with("$HOME")
            || word.starts_with("${HOME}")
            || home.is_some_and(|h| word == h || word.strip_prefix(h).is_some_and(|rest| rest.starts_with('/')));
        if in_home && !paths.iter().any(|p| p == word) {
            paths.push(word.to_string());
        }
    }
    paths
}

fn check_shape(tasks: &[PlanTask], found: &mut Findings) {
    let graph = plan::graph(tasks);
    let width = graph.width();
    let chain = graph.chain();
    let limit = 4.max(tasks.len().div_ceil(4));
    if chain.len() > limit {
        let names: Vec<String> = chain.iter().map(u64::to_string).collect();
        found.errors.push(format!(
            "The longest chain of `Depends on` has {} of {} tasks: {}. At most {width} tasks can run at the same time. \
             Make it at most {limit} long, so that most tasks run at the same time. Put the names, signatures, files and \
             settings that later tasks share into one early task. Then each later task depends only on that task and on \
             what it really reads. Remove each edge that is not real.",
            chain.len(),
            tasks.len(),
            names.join(" -> ")
        ));
    }
    // Two tasks that can run at the same time and change one file conflict at the merge.
    for (a, b, file) in graph.clashes() {
        found.tickets.extend([a, b]);
        found
            .errors
            .push(format!("Tasks {a} and {b} can run at the same time, and both change `{file}`. Give the file to one of them, or let the later task depend on the earlier one."));
    }
    let mut roles: BTreeMap<&str, usize> = BTreeMap::new();
    for task in tasks {
        *roles.entry(task.plan_role().map_or("unknown", PlanRole::name)).or_default() += 1;
    }
    let counts: Vec<String> = graph.widths().values().map(usize::to_string).collect();
    let roles: Vec<String> = roles.iter().map(|(k, v)| format!("{k} {v}")).collect();
    let (path, minutes) = graph.longest_path();
    let path: Vec<String> = path.iter().map(u64::to_string).collect();
    // The sum of all timeboxes against the longest path: a plan gets a short path cheaply with
    // fewer, bigger tasks, and then fewer workers run at once.
    let work = graph.work();
    found.shape = format!(
        "{} tasks in {} levels of {} tasks. Roles: {}. The longest path by the timeboxes is about {minutes} minutes: tasks {}. All timeboxes add up to about {work} minutes, so on average {:.1} workers are busy.",
        tasks.len(),
        counts.len(),
        counts.join(", "),
        roles.join(", "),
        path.join(", "),
        f64::from(work) / f64::from(minutes.max(1))
    );
}

fn check_goal(text: &str, checklist: Option<&str>, found: &mut Findings) {
    let Some(checklist) = checklist else { return };
    // The values that the plan chooses where the specification sets none. The orchestrator and the
    // plan review check each against the specification.
    if !text.lines().any(|l| l.strip_prefix("## ").is_some_and(|h| h.trim().eq_ignore_ascii_case(VALUES))) {
        found.errors.push(format!(
            "The plan has no section `## {VALUES}`. List each value that the plan chooses and the specification does not set, such as a threshold, a limit or a default, with the tasks that use it and the line it rests on. Write `none` if there is none."
        ));
    }
    found.errors.extend(crate::design::errors_of_plan(text));
    let named: BTreeSet<String> = text.lines().flat_map(checklist_names).collect();
    for line in checklist::entries(checklist).into_iter().map(|e| e.name) {
        if !named.contains(&line) {
            found.errors.push(format!("Checklist line {line} is named nowhere in the plan."));
        }
    }
}

#[cfg(test)]
mod tests;
