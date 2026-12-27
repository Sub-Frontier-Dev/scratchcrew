//! The check of the form of a plan, `scratchcrew plan check PLAN [CHECKLIST]`. It reads the plan with the
//! same parser as `scratchcrew run`, so the check and the run agree on each field. It reads only the
//! Markdown, so it works for any language and framework.
//!
//! An error means that the plan is not fit to run. A warning is advice, such as a ticket that is
//! too large. The lines of the checklist and the escapes of their proofs are in checklist.rs.

use crate::skeleton::Drift;
use crate::texts::Texts;
use std::collections::{BTreeMap, BTreeSet};

pub mod checklist;

use crate::plan::{self, PlanRole, PlanTask, checklist_names, parse_plan};
use scratchcrew_base::code_marks::{self, Command};

pub const ERRORS: i32 = scratchcrew_base::exit::NO;

/// What to write in place of a command in code marks that `code_marks::command` cannot read whole.
pub const UNCLEAR_MARKS: &str = "is not clear: it has more than one pair of code marks, or a backtick without its pair. \
     Write the whole command in one pair of code marks. If the command holds a backtick, open and close the marks with two \
     backticks and a space, as in `` grep -F '`name`' notes.md ``.";

const CODER: [&str; 8] = ["Role", "Goal", "Read first", "Use", "Change", "Steps", "Acceptance criteria", "Depends on"];
const SENIOR: [&str; 6] = ["Role", "Goal", "Read first", "Constraints", "Acceptance criteria", "Depends on"];

pub fn needed_fields(role: PlanRole) -> &'static [&'static str] {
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

    pub fn section(&self, texts: &Texts) -> String {
        format!("\n## {SECTION}\n\n{}\n\n{}", texts.say("check-a-script-found-these", &[]), self.report().0)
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

pub fn check(text: &str, checklist: Option<&str>, texts: &Texts) -> Findings {
    check_for(text, checklist, Purpose::Any, texts)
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
pub fn check_for(text: &str, checklist: Option<&str>, purpose: Purpose, texts: &Texts) -> Findings {
    let tasks = parse_plan(text);
    let mut found = Findings::default();
    check_length(text, &mut found, texts);
    if tasks.is_empty() {
        // A planner sometimes puts the whole plan into one code block, where no heading counts.
        let fenced = text.lines().any(|l| l.starts_with("## Task "));
        let error = if fenced { texts.say("check-the-plan-has-task-n", &[]) } else { texts.say("check-the-plan-has-no-section", &[]) };
        found.errors.push(error);
        found.shape = "no tasks.".into();
        return found;
    }
    let home = scratchcrew_base::paths::home().ok().map(|h| h.to_string_lossy().into_owned());
    let numbers_seen: Vec<u64> = tasks.iter().map(|t| t.number).collect();
    let twice: BTreeSet<u64> = numbers_seen.iter().copied().filter(|n| numbers_seen.iter().filter(|m| *m == n).count() > 1).collect();
    for n in twice {
        found.errors.push(texts.say("check-task-two-sections-have-this", &[("N", &n)]));
    }
    check_reads(&tasks, &mut found, texts);
    for task in &tasks {
        let before = found.errors.len();
        check_ticket(task, &numbers_seen, &mut found, texts);
        check_paths(task, home.as_deref(), &mut found, texts);
        check_proof(task, &mut found, texts);
        if found.errors.len() > before {
            found.tickets.insert(task.number);
        }
    }
    check_shape(&tasks, &mut found, texts);
    check_goal(text, checklist, &mut found, texts);
    // A plan of fixes has no base, and a check without a checklist judges no goal.
    if checklist.is_some() && (purpose != Purpose::Any || tasks.iter().any(|t| t.base)) {
        match purpose {
            Purpose::OnePart => check_one_task(&tasks, &mut found, texts),
            Purpose::Goal | Purpose::Any => check_base(&tasks, &mut found, texts),
        }
        check_acceptance(&tasks, &mut found, texts);
        check_documents(&tasks, &mut found, texts);
        check_specification(text, &mut found, texts);
        check_identity(text, &mut found, texts);
        check_cases(text, &mut found, texts);
        check_services(text, &mut found, texts);
    }
    found
}

/// One absolute limit of the size of a plan, for every purpose. The other size rules judge single
/// tickets and the shape, and a plan can meet them all and still hold too much work for one run.
fn check_length(text: &str, found: &mut Findings, texts: &Texts) {
    let lines = text.lines().count();
    if lines > plan::MOST_PLAN_LINES {
        found.errors.push(texts.say("check-the-plan-has-lines-and", &[("LINES", &lines), ("MOST_PLAN_LINES", &plan::MOST_PLAN_LINES)]));
    }
}

fn check_base(tasks: &[PlanTask], found: &mut Findings, texts: &Texts) {
    if !tasks.iter().any(|t| t.base) {
        found.errors.push(texts.say("check-no-task-has-the-line", &[]));
    }
}

/// The rule of a plan of one part in place of the base: the plan has one task.
fn check_one_task(tasks: &[PlanTask], found: &mut Findings, texts: &Texts) {
    if tasks.len() != 1 {
        found.errors.push(texts.say("check-the-plan-has-tasks-and", &[("VALUE", &tasks.len())]));
    }
}

fn section_text<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    plan::sections_named(text, name).next()
}

/// The heading of the section with the rules of the project, and the name of its table of the
/// calls to other services.
const CONVENTIONS: &str = "Conventions";
const SERVICES: &str = "Services";

/// The table of the calls of the product to other services, with their headers and the fields of
/// their answers, each from the source of the service at the target version. A wire format from
/// memory is often one version off, and the tests then use fakes of the same wrong format.
fn check_services(text: &str, found: &mut Findings, texts: &Texts) {
    let conventions = section_text(text, CONVENTIONS).unwrap_or_default();
    let named = conventions.lines().any(|line| names_label(line, SERVICES));
    if !named {
        found.errors.push(texts.say("check-the-section-has-no-table", &[("CONVENTIONS", &CONVENTIONS), ("SERVICES", &SERVICES)]));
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
fn check_identity(text: &str, found: &mut Findings, texts: &Texts) {
    let Some(model) = section_text(text, DATA_MODEL) else { return };
    if !model.lines().any(|line| names_label(line, "Identity")) {
        found.errors.push(texts.say("check-the-section-has-no-line", &[("DATA_MODEL", &DATA_MODEL)]));
    }
}

/// The inputs of rule 12 of the standards (`worker/prompts/standards-plan.md`) that concern stored
/// data, by their names. A test checks that the rule has each of them.
const CASES: [&str; 6] = ["Shared value", "Repeat", "Final state", "Restart", "Existing data", "Shipped configuration"];

/// The cases of rule 12 for the records of the data model: what the product does with each input
/// that often breaks stored data, and the test that proves it. The plan review checks them.
fn check_cases(text: &str, found: &mut Findings, texts: &Texts) {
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
    let what = if listed { texts.say("check-its-list-cases-misses", &[("MISSING", &missing.join(", "))]) } else { texts.say("check-it-has-no-list-cases", &[]) };
    found.errors.push(texts.say("check-the-section-does-not-name", &[("DATA_MODEL", &DATA_MODEL), ("WHAT", &what), ("CASES", &CASES.join(", "))]));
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
pub fn check_cases_kept(before: &str, after: &str, texts: &Texts) -> Findings {
    let (old, new) = (case_lines(before), case_lines(after));
    let mut found = Findings::default();
    for (name, line) in old.iter().filter(|o| !new.contains(o)) {
        let now: Vec<&String> = new.iter().filter(|(n, l)| n == name && !old.iter().any(|(_, o)| o == l)).map(|(_, l)| l).collect();
        if !now.is_empty() && now.iter().all(|l| names_finding(l)) {
            for l in now {
                found.warnings.push(texts.say("check-the-revision-changed-the-case", &[("NAME", &name), ("LINE", &line), ("L", &l)]));
            }
            continue;
        }
        let is =
            if now.is_empty() { "It is gone.".to_string() } else { texts.say("check-it-is-now", &[("_", &now.iter().map(|l| l.as_str()).collect::<Vec<_>>().join("\" and \""))]) };
        found.errors.push(texts.say("check-the-revision-changed-the-case-2", &[("NAME", &name), ("LINE", &line), ("IS", &is)]));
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
fn check_reads(tasks: &[PlanTask], found: &mut Findings, texts: &Texts) {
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
                    missing.insert(texts.say("check-the-work-of-task", &[("NAMED", &named)]), vec![named]);
                }
            }
        }
        for (what, writers) in missing {
            let names: Vec<String> = writers.iter().map(u64::to_string).collect();
            found.tickets.insert(task.number);
            found.errors.push(texts.say("check-task-reads-which-only-task", &[("NUMBER", &task.number), ("WHAT", &what), ("NAMES", &names.join(" or task "))]));
        }
    }
}

/// The section that names the files of the specification. Every task gets it with its own
/// section, so that its worker reads the part that the task touches when a ticket leaves a doubt.
fn check_specification(text: &str, found: &mut Findings, texts: &Texts) {
    if section_text(text, plan::SPECIFICATION).is_none_or(|section| code_marks::spans(section).is_empty()) {
        found.errors.push(texts.say("check-the-plan-has-no-section-2", &[("SPECIFICATION", &plan::SPECIFICATION)]));
    }
}

/// The acceptance tests of a plan for a goal: at least one task writes them from the specification,
/// it depends only on the base, so that it sees no implementation, and a later task runs them. In
/// a plan with joins that task is a join, because a join can fix a scenario. A small plan needs no
/// such task: each of its tasks tests its own change.
fn check_acceptance(tasks: &[PlanTask], found: &mut Findings, texts: &Texts) {
    let writers: Vec<&PlanTask> = tasks.iter().filter(|t| t.acceptance).collect();
    if writers.is_empty() && tasks.len() > crate::skeleton::SMALL_PLAN_TASKS {
        found.errors.push(texts.say("check-the-plan-has-no-task", &[]));
    }
    let bases: BTreeSet<u64> = tasks.iter().filter(|t| t.base).map(|t| t.number).collect();
    for task in writers {
        let other: Vec<String> = task.depends_named.iter().filter(|n| !bases.contains(n)).map(u64::to_string).collect();
        if !other.is_empty() {
            found.tickets.insert(task.number);
            found.errors.push(texts.say("check-task-has-the-line-acceptance", &[("NUMBER", &task.number), ("OTHER", &other.join(", "))]));
        }
        let joins: Vec<&PlanTask> = tasks.iter().filter(|t| !t.joins.is_empty()).collect();
        if !tasks.iter().any(|t| t.depends.contains(&task.number)) {
            found.errors.push(texts.say("check-no-task-depends-on-task", &[("NUMBER", &task.number)]));
        } else if let Some(last) = joins.last().filter(|_| !joins.iter().any(|join| join.depends.contains(&task.number))) {
            found.tickets.insert(last.number);
            found.errors.push(texts.say("check-no-join-depends-on-task", &[("NUMBER", &task.number)]));
        }
    }
}

/// The user documentation of a plan for a goal: one task writes it. No specification has to ask
/// for it, because a product that nobody can start from its own document is not done. In a small
/// plan the task that changes a behavior also changes its document.
fn check_documents(tasks: &[PlanTask], found: &mut Findings, texts: &Texts) {
    if tasks.len() > crate::skeleton::SMALL_PLAN_TASKS && !tasks.iter().any(|t| t.documents) {
        found.errors.push(texts.say("check-the-plan-has-no-task-2", &[]));
    }
}

pub const REVIEW_FINDINGS: &str = "Review findings";
pub const REVIEW_COLUMNS: [&str; 3] = ["Finding", "Fixed in", "Test"];
pub const SECTION: &str = "Plan check";

/// Errors of a revision after a plan review: each must fix of `review` needs a row in the table of
/// `## Review findings`, with the task that fixes it and the test that proves the fix.
pub fn check_review(text: &str, review: &str, texts: &Texts) -> Vec<String> {
    let wanted = match crate::report::must_fix_numbers(review) {
        Ok(wanted) if wanted.is_empty() => return Vec::new(),
        Ok(wanted) => wanted,
        Err(error) => return vec![error.to_string()],
    };
    let tasks: Vec<u64> = parse_plan(text).iter().map(|t| t.number).collect();
    let mut rows: BTreeMap<u64, (Vec<u64>, String)> = BTreeMap::new();
    for line in plan::sections_named(text, REVIEW_FINDINGS).flat_map(str::lines) {
        let cells: Vec<&str> = line.trim().trim_matches('|').split('|').map(str::trim).collect();
        let [number, fixed, how, ..] = cells.as_slice() else { continue };
        if !line.trim_start().starts_with('|') {
            continue;
        }
        let Some(finding) = plan::numbers(number).first().copied() else { continue };
        rows.insert(finding, (fixed_in(fixed), how.trim_matches(['`', '*', ' ']).to_string()));
    }
    let mut errors = Vec::new();
    for n in wanted {
        match rows.get(&n) {
            None => errors.push(texts.say("check-must-fix-of-the-plan", &[("N", &n), ("REVIEW_FINDINGS", &REVIEW_FINDINGS)])),
            Some((named, _)) if !named.iter().any(|t| tasks.contains(t)) => errors.push(texts.say("check-must-fix-of-the-plan-2", &[("N", &n)])),
            Some((_, test)) if test.is_empty() || ["none", "-", "n/a"].contains(&test.to_lowercase().as_str()) => {
                errors.push(texts.say("check-must-fix-of-the-plan-3", &[("N", &n)]))
            }
            Some(_) => {}
        }
    }
    errors
}

/// The start of the line below the table of `## Review findings` with which a revision gives up
/// a target for a must fix.
pub const GIVEN_UP: &str = "Target given up for finding";

/// A must fix of a plan review wins over a target that only makes the run faster. A revision that
/// names such a must fix in a line `Target given up for finding N: REASON` keeps its fix, and the
/// missed target is a warning. Gives the warnings and the targets that are still lost: each
/// target of another kind, and all of them if the plan names no must fix of the review. A line
/// that `before`, the plan of before the revision, holds already belongs to an earlier review,
/// whose numbers are not those of this one.
pub fn give_up(text: &str, before: &str, review: &str, lost: Vec<Drift>, texts: &Texts) -> (Vec<String>, Vec<Drift>) {
    let must = crate::report::must_fix_numbers(review).unwrap_or_default();
    let lines = |plan: &'_ str| -> Vec<String> {
        plan::sections_named(plan, REVIEW_FINDINGS).flat_map(str::lines).map(str::trim).filter(|line| line.starts_with(GIVEN_UP)).map(str::to_string).collect()
    };
    let old = lines(before);
    let named: Vec<u64> = lines(text)
        .iter()
        .filter(|line| !old.contains(line))
        .filter_map(|line| line.strip_prefix(GIVEN_UP)?.split_once(':'))
        .filter_map(|(number, _)| plan::numbers(number).first().copied())
        .filter(|n| must.contains(n))
        .collect();
    if named.is_empty() {
        return (Vec::new(), lost);
    }
    let findings = named.iter().map(u64::to_string).collect::<Vec<_>>().join(", ");
    let (given, kept): (Vec<Drift>, Vec<Drift>) = lost.into_iter().partition(|drift| drift.speed);
    (given.iter().map(|drift| texts.say("check-target-given-up", &[("TEXT", &drift.text), ("N", &findings)])).collect(), kept)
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

fn check_ticket(task: &PlanTask, numbers_seen: &[u64], found: &mut Findings, texts: &Texts) {
    let n = task.number;
    let field = |name: &str| task.fields.get(name).map(String::as_str).unwrap_or_default();
    let role = task.plan_role();
    let needs: &[&str] = match role {
        Some(role) => needed_fields(role),
        None => {
            found.errors.push(texts.say("check-task-no-role-line-with", &[("N", &n), ("ROLES", &plan::ROLES.join(", "))]));
            &["Depends on"]
        }
    };
    for name in needs {
        // "Goal and problem" stands for the Goal field.
        let given = !field(name).is_empty() || (*name == "Goal" && !field("Goal and problem").is_empty());
        if !given {
            let who = role.map_or("ticket", PlanRole::name);
            found.errors.push(texts.say("check-task-no-field-which-a", &[("N", &n), ("NAME", &name), ("WHO", &who)]));
        }
    }
    for d in &task.depends_named {
        if !numbers_seen.contains(d) {
            found.errors.push(texts.say("check-task-depends-on-names-task", &[("N", &n), ("D", &d)]));
        } else if *d >= n {
            found.errors.push(texts.say("check-task-depends-on-names-task-2", &[("N", &n), ("D", &d)]));
        }
    }
    for d in &task.joins {
        if !task.depends_named.contains(d) {
            found.errors.push(texts.say("check-task-joins-names-task-which", &[("N", &n), ("D", &d)]));
        }
    }
    check_size(task, role, found, texts);
    if task.fields.contains_key("Acceptance criteria") && !field("Acceptance criteria").lines().any(numbered) {
        found.errors.push(texts.say("check-task-the-acceptance-criteria-are", &[("N", &n)]));
    }
}

fn check_size(task: &PlanTask, role: Option<PlanRole>, found: &mut Findings, texts: &Texts) {
    let n = task.number;
    let field = |name: &str| task.fields.get(name).map(String::as_str).unwrap_or_default();
    let files = task.changed_files().len();
    match role {
        Some(PlanRole::Coder | PlanRole::Frontend) => {
            if files > plan::MOST_CODER_FILES {
                found.warnings.push(texts.say("check-task-changes-files-a-coder", &[("N", &n), ("FILES", &files), ("MOST_CODER_FILES", &plan::MOST_CODER_FILES)]));
            }
            let steps = field("Steps").lines().filter(|l| numbered(l)).count();
            if steps > plan::MOST_STEPS {
                found.warnings.push(texts.say("check-task-has-steps-a-coder", &[("N", &n), ("STEPS", &steps), ("MOST_STEPS", &plan::MOST_STEPS)]));
            }
        }
        Some(PlanRole::Senior) if files > plan::MOST_SENIOR_FILES => {
            found.warnings.push(texts.say("check-task-a-senior-ticket-that", &[("N", &n), ("FILES", &files)]));
        }
        _ => {}
    }
    if let (Some(role), Some(size)) = (role, task.size)
        && size > role.size()
    {
        found.warnings.push(texts.say("check-task-the-size-a-ticket", &[("N", &n), ("SIZE", &size.letter()), ("ROLE", &role.name()), ("SIZE2", &role.size().letter())]));
    }
    match &task.check {
        Command::Missing if role.is_some() => {
            found.warnings.push(texts.say("check-task-no-check-line-with", &[("N", &n)]));
        }
        Command::Unclear => found.errors.extend(unclear_check(task, texts)),
        Command::Given(command) if masks_failure(command) => {
            found.tickets.insert(n);
            found.errors.push(texts.say("check-task-the-check-has-a", &[("N", &n), ("COMMAND", &code_marks::wrap(command))]));
        }
        Command::Given(command) if forbids_text(command) => {
            found.warnings.push(texts.say("check-task-the-check-passes-only", &[("N", &n), ("COMMAND", &code_marks::wrap(command))]))
        }
        Command::Missing | Command::Given(_) => {}
    }
}

/// The error of a task whose `Check` line holds no command that can be read whole. `scratchcrew run`
/// refuses such a plan too, so that no check runs cut.
pub fn unclear_check(task: &PlanTask, texts: &Texts) -> Option<String> {
    let line = task.fields.get("Check").map(|value| value.replace('\n', " ")).unwrap_or_default();
    (task.check == Command::Unclear).then(|| texts.say("check-task-the-command-of-the", &[("NUMBER", &task.number), ("LINE", &line), ("UNCLEAR_MARKS", &UNCLEAR_MARKS)]))
}

fn check_paths(task: &PlanTask, home: Option<&str>, found: &mut Findings, texts: &Texts) {
    let n = task.number;
    if let Some(hidden) = task.check.given().and_then(|command| hidden_in_a_check(command, home, texts)) {
        found.errors.push(format!("Task {n}: {hidden}"));
    }
    // A file in the home folder or in /tmp is lost for later tasks. Another absolute path is one of
    // the system, such as a path inside a container that a test starts, and no file of the task.
    let files: Vec<&str> = task.changed_files().into_iter().filter(|f| f.starts_with("/tmp/") || !home_paths(f, home).is_empty()).collect();
    if !files.is_empty() {
        found.errors.push(texts.say("check-task-it-changes-outside-the", &[("N", &n), ("FILES", &files.join("`, `"))]));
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
/// `grep` on a document: it passes for any text in the file, so it proves no behavior. The task of
/// the user documentation is the exception: its worker runs nothing, and its document is its work.
fn check_proof(task: &PlanTask, found: &mut Findings, texts: &Texts) {
    const LOOKS: [&str; 8] = ["test", "[", "grep", "ls", "cat", "head", "wc", "stat"];
    if task.documents {
        return;
    }
    let Some(command) = task.check.given() else { return };
    let only_looks = command
        .split(['&', '|', ';'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .all(|part| part.split_whitespace().find(|w| !w.contains('=')).is_some_and(|program| LOOKS.contains(&program)));
    let own = task.changed_files().into_iter().any(|file| command.contains(file));
    if only_looks && own {
        found.warnings.push(texts.say("check-task-its-check-only-looks", &[("NUMBER", &task.number)]));
    }
}

/// Why a check command cannot work, if it names a file in the home folder: the sandbox of a check
/// hides that folder. Each source of a check command asks here: the plan and the options of
/// `scratchcrew run`.
pub fn hidden_in_a_check(command: &str, home: Option<&str>, texts: &Texts) -> Option<String> {
    let paths = home_paths(command, home);
    (!paths.is_empty()).then(|| texts.say("check-the-check-names-outside-the", &[("PATHS", &paths.join("`, `"))]))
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

fn check_shape(tasks: &[PlanTask], found: &mut Findings, texts: &Texts) {
    let graph = plan::graph(tasks);
    let width = graph.width();
    let chain = graph.chain();
    let limit = graph.most_chain();
    if chain.len() > limit {
        let names: Vec<String> = chain.iter().map(u64::to_string).collect();
        found.errors.push(
            texts.say(
                "check-the-longest-chain-of-depends",
                &[("CHAIN", &chain.len()), ("VALUE", &tasks.len()), ("NAMES", &names.join(" -> ")), ("WIDTH", &width), ("LIMIT", &limit)],
            ),
        );
    }
    // Two tasks that can run at the same time and change one file conflict at the merge.
    for (a, b, file) in graph.clashes() {
        found.tickets.extend([a, b]);
        found.errors.push(texts.say("check-tasks-and-can-run-at", &[("A", &a), ("B", &b), ("FILE", &file)]));
    }
    let mut roles: BTreeMap<&str, usize> = BTreeMap::new();
    for task in tasks {
        *roles.entry(task.plan_role().map_or("unknown", PlanRole::name)).or_default() += 1;
    }
    let counts: Vec<String> = graph.widths().values().map(usize::to_string).collect();
    let roles: Vec<String> = roles.iter().map(|(k, v)| format!("{k} {v}")).collect();
    // All tasks against the longest chain: a plan gets a short chain cheaply with fewer, bigger
    // tasks, and then fewer workers run at once.
    found.shape = texts.say(
        "check-tasks-in-levels-of-tasks",
        &[
            ("VALUE", &tasks.len()),
            ("COUNTS", &counts.len()),
            ("COUNTS2", &counts.join(", ")),
            ("ROLES", &roles.join(", ")),
            ("_", &chain.iter().map(u64::to_string).collect::<Vec<_>>().join(", ")),
            ("CHAIN", &format!("{:.1}", tasks.len() as f64 / chain.len().max(1) as f64)),
        ],
    );
}

fn check_goal(text: &str, checklist: Option<&str>, found: &mut Findings, texts: &Texts) {
    let Some(checklist) = checklist else { return };
    // The values that the plan chooses where the specification sets none. The orchestrator and the
    // plan review check each against the specification.
    if section_text(text, VALUES).is_none() {
        found.errors.push(texts.say("check-the-plan-has-no-section-3", &[("VALUES", &VALUES)]));
    }
    found.errors.extend(crate::design::errors_of_plan(text, texts));
    let named: BTreeSet<String> = text.lines().flat_map(checklist_names).collect();
    for line in checklist::entries(checklist).into_iter().map(|e| e.name) {
        if !named.contains(&line) {
            found.errors.push(texts.say("check-checklist-line-is-named-nowhere", &[("LINE", &line)]));
        }
    }
}

#[cfg(test)]
mod tests;
