//! The tasks of a plan of the planner, read from its Markdown. The dashboard, `scratchcrew run` and the
//! plan check all read plans here, so that they agree on what a plan says. `sections` is the one place
//! that cuts a plan at its `## ` headings, and `code_marks::Fences` says which lines are code.

use std::collections::{BTreeMap, BTreeSet};

use scratchcrew_base::code_marks::{self, Command, Fences};

pub mod graph;
pub(crate) mod head;
pub mod splice;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlanTask {
    pub number: u64,
    pub title: String,
    /// coder, frontend or senior, or empty.
    pub role: String,
    pub depends: Vec<u64>,
    pub joins: Vec<u64>,
    pub base: bool,
    /// The line `Acceptance tests: yes`: the task writes the acceptance tests from the specification.
    pub acceptance: bool,
    /// The line `User documentation: yes`: the task writes the document that tells a user how to
    /// configure and start the product.
    pub documents: bool,
    pub check: Command,
    /// The size of the `Role` line, such as "size M".
    pub size: Option<Size>,
    pub lines: Vec<String>,
    /// Every task number of the `Depends on` field, also those that are not earlier.
    pub depends_named: Vec<u64>,
    /// The text of each field, such as `Change`, with the lines up to the next field.
    pub fields: BTreeMap<String, String>,
}

/// The names of the fields of a ticket. A longer name is tried before a name that starts it.
pub const FIELDS: [&str; 20] = [
    "Acceptance criteria",
    "Acceptance tests",
    "User documentation",
    "Goal and problem",
    "Known features",
    "Depends on",
    "Read first",
    "Constraints",
    "Problem",
    "Example",
    "Blocked",
    "Do not",
    "Change",
    "Steps",
    "Joins",
    "Check",
    "Role",
    "Goal",
    "Base",
    "Use",
];

pub const ROLES: [&str; 3] = ["coder", "frontend", "senior"];

/// The limits of a ticket: the files that a coder ticket changes, its steps, and the files of a
/// senior ticket.
pub const MOST_CODER_FILES: usize = 3;
pub const MOST_STEPS: usize = 5;
pub const MOST_SENIOR_FILES: usize = 8;
/// The most lines of a plan file. A longer plan is more work than one run should hold: its readers
/// lose track of it, and a fault in it reaches more tasks.
pub const MOST_PLAN_LINES: usize = 3000;
/// The largest spike: a short senior task that checks facts that the design needs.
pub const SPIKE_SIZE: Size = Size::Medium;

/// The size of a task as its planner estimates it, like the size of a ticket in a sprint. It is a
/// rough number for the reader of the plan and for the cut of the tasks. The shape of a plan is
/// measured in tasks, never in sizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Size {
    Small,
    Medium,
    Large,
}

impl Size {
    /// The size that a word names: its letter or its full word, in any case.
    pub fn of(word: &str) -> Option<Size> {
        match word.to_lowercase().as_str() {
            "s" | "small" => Some(Size::Small),
            "m" | "medium" => Some(Size::Medium),
            "l" | "large" => Some(Size::Large),
            _ => None,
        }
    }

    pub fn letter(self) -> &'static str {
        match self {
            Size::Small => "S",
            Size::Medium => "M",
            Size::Large => "L",
        }
    }

    /// The minutes that a work session of a task of this size usually stays below. The run looks
    /// into a worker that takes much longer. No plan is measured by them.
    pub fn minutes(self) -> u32 {
        match self {
            Size::Small => 15,
            Size::Medium => 30,
            Size::Large => 45,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PlanRole {
    Coder,
    Frontend,
    Senior,
}

impl PlanRole {
    pub fn of(name: &str) -> Option<PlanRole> {
        match name {
            "coder" => Some(PlanRole::Coder),
            "frontend" => Some(PlanRole::Frontend),
            "senior" => Some(PlanRole::Senior),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            PlanRole::Coder => "coder",
            PlanRole::Frontend => "frontend",
            PlanRole::Senior => "senior",
        }
    }

    /// The largest size of a ticket of the role, which is also the size of a ticket that names none.
    pub fn size(self) -> Size {
        match self {
            PlanRole::Coder | PlanRole::Frontend => Size::Medium,
            PlanRole::Senior => Size::Large,
        }
    }
}

impl PlanTask {
    pub fn plan_role(&self) -> Option<PlanRole> {
        PlanRole::of(&self.role)
    }

    /// The minutes that a work session of the task usually stays below, by its size.
    pub fn timebox(&self) -> u32 {
        self.size.unwrap_or_else(|| self.plan_role().unwrap_or(PlanRole::Coder).size()).minutes()
    }

    /// The files that the task changes: its `Change` field, or for a senior ticket without one,
    /// its `Constraints`.
    pub fn changed_files(&self) -> BTreeSet<&str> {
        let field = |name: &str| self.fields.get(name).map(String::as_str).unwrap_or_default();
        let change = if field("Change").is_empty() { field("Constraints") } else { field("Change") };
        changed_paths(change)
    }
}

pub fn graph(tasks: &[PlanTask]) -> graph::Graph {
    graph::Graph::new(
        tasks.iter().map(|t| graph::Node { number: t.number, depends: t.depends.clone(), files: t.changed_files().into_iter().map(String::from).collect() }).collect(),
    )
}

/// The file of one line of a `Change` field: the first text in code marks of a list line or
/// of a line that starts with it, if that text looks like a path.
fn changed_path(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let rest = if line.starts_with('`') {
        line
    } else {
        let digits = line.chars().take_while(char::is_ascii_digit).count();
        let after = if digits > 0 { line.get(digits..).and_then(|rest| rest.strip_prefix(['.', ')'])) } else { line.strip_prefix(['-', '*']) }?;
        if !after.starts_with(char::is_whitespace) {
            return None;
        }
        after
    };
    let code = code_marks::spans(rest).into_iter().next()?;
    let chars: Vec<char> = code.chars().collect();
    let path = !code.starts_with('-') && !chars.iter().any(|c| c.is_whitespace()) && chars.len() >= 3 && chars.iter().skip(1).take(chars.len() - 2).any(|c| *c == '/' || *c == '.');
    path.then_some(code)
}

pub fn changed_paths(change: &str) -> BTreeSet<&str> {
    code_marks::prose(change).filter_map(changed_path).collect()
}

pub fn numbers(line: &str) -> Vec<u64> {
    line.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect()
}

/// The name and the value of a field line, such as `Depends on: Task 3`, `**Role:** coder`,
/// `- Change: ...`, `Steps - ...` or `Change (all under src/):`. The name is matched without
/// regard to case. A note in brackets between the name and the colon belongs to the value.
pub fn field_line(line: &str) -> Option<(&'static str, &str)> {
    crate::label::labeled(line, &FIELDS)
}

pub fn role_of(value: &str) -> String {
    let lower = value.to_lowercase();
    lower.split(|c: char| !c.is_ascii_alphanumeric()).find(|w| ROLES.contains(w)).unwrap_or_default().to_string()
}

/// The size in a `Role` line: the word after `size`, such as `size M`.
fn size_of(value: &str) -> Option<Size> {
    let mut words = value.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty());
    words.find(|w| w.eq_ignore_ascii_case("size")).and_then(|_| words.next()).and_then(Size::of)
}

/// The checklist names in a line: a `C` and digits, as a word of its own.
pub fn checklist_names(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let mut found = Vec::new();
    for (i, c) in chars.iter().enumerate() {
        if *c != 'C' || i.checked_sub(1).and_then(|before| chars.get(before)).is_some_and(|c| c.is_alphanumeric()) {
            continue;
        }
        let digits: String = chars.iter().skip(i + 1).take_while(|c| c.is_ascii_digit()).collect();
        let after = chars.get(i + 1 + digits.len());
        if !digits.is_empty() && after.is_none_or(|c| !c.is_alphanumeric()) {
            found.push(format!("C{digits}"));
        }
    }
    found
}

fn number_len(text: &str) -> usize {
    text.chars().take_while(char::is_ascii_digit).count()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heading<'a> {
    /// The lines before the first heading, such as the Status line.
    Start,
    Task(u64, &'a str),
    Other(&'a str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Section<'a> {
    pub heading: Heading<'a>,
    pub text: &'a str,
}

fn heading_of(line: &str) -> Option<Heading<'_>> {
    if let Some(rest) = line.strip_prefix("## Task ")
        && let Some((digits, title)) = rest.split_at_checked(number_len(rest))
        && let Ok(number) = digits.parse()
    {
        return Some(Heading::Task(number, title.trim_start_matches([':', ' ', '-'])));
    }
    line.strip_prefix("## ").map(|rest| Heading::Other(rest.trim()))
}

/// The sections of a plan, in order. A `## ` line inside a code block starts no section. The
/// texts of the sections, joined, give the plan byte for byte.
pub fn sections(text: &str) -> Vec<Section<'_>> {
    let mut out = Vec::new();
    let (mut fences, mut heading, mut start, mut at) = (Fences::default(), Heading::Start, 0, 0);
    for line in text.split_inclusive('\n') {
        let bare = line.strip_suffix('\n').map_or(line, |l| l.strip_suffix('\r').unwrap_or(l));
        if !fences.takes(bare)
            && let Some(next) = heading_of(bare)
        {
            if let Some(text) = text.get(start..at).filter(|part| !part.is_empty()) {
                out.push(Section { heading, text });
            }
            (heading, start) = (next, at);
        }
        at += line.len();
    }
    if let Some(text) = text.get(start..at).filter(|part| !part.is_empty()) {
        out.push(Section { heading, text });
    }
    out
}

pub fn heading_lines(text: &str) -> Vec<(usize, &str)> {
    let mut line = 1;
    let mut out = Vec::new();
    for section in sections(text) {
        if section.heading != Heading::Start {
            out.push((line, section.text.lines().next().unwrap_or_default().trim_end()));
        }
        line += section.text.matches('\n').count();
    }
    out
}

/// The sections with this heading, in any case. A plan has one, but a model can write it twice.
pub fn sections_named<'a>(text: &'a str, name: &str) -> impl Iterator<Item = &'a str> {
    sections(text).into_iter().filter(move |s| matches!(s.heading, Heading::Other(h) if h.eq_ignore_ascii_case(name))).map(|s| s.text)
}

pub fn specification(text: &str) -> Option<&str> {
    sections_named(text, SPECIFICATION).next()
}

/// True if a line of the text starts a task, `## Task N`, also inside a code block. A report
/// without such a line holds no plan.
pub fn names_tasks(text: &str) -> bool {
    text.lines().any(|line| line.strip_prefix("## Task ").is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit())))
}

/// The tasks of a plan: each `## Task N: title` with its fields. A field runs until the next
/// field. A code block holds no field and no task heading, but it belongs to its field.
pub fn parse_plan(text: &str) -> Vec<PlanTask> {
    let mut tasks: Vec<PlanTask> = Vec::new();
    for section in sections(text) {
        let Heading::Task(number, title) = section.heading else { continue };
        let mut task = PlanTask { number, title: title.to_string(), ..PlanTask::default() };
        read_fields(&mut task, section.text);
        tasks.push(task);
    }
    for task in &mut tasks {
        for value in task.fields.values_mut() {
            *value = value.trim().to_string();
        }
        let get = |name: &str| task.fields.get(name).map(String::as_str).unwrap_or_default();
        let (role, size) = (role_of(get("Role")), size_of(get("Role")));
        let (depends_named, joins) = (numbers(get("Depends on")), numbers(get("Joins")));
        let yes = |name: &str| get(name).to_lowercase().starts_with("yes");
        let (base, acceptance, check) = (yes("Base"), yes("Acceptance tests"), code_marks::command(get("Check")));
        let number = task.number;
        task.depends = depends_named.iter().copied().filter(|n| *n < number).collect();
        (task.role, task.size, task.depends_named, task.joins, task.base, task.check) = (role, size, depends_named, joins, base, check);
        task.acceptance = acceptance;
        task.documents = yes("User documentation");
    }
    tasks
}

/// The fields and the checklist lines of the text of one task section, after its heading.
fn read_fields(task: &mut PlanTask, text: &str) {
    let (mut fences, mut current): (Fences, Option<&'static str>) = (Fences::default(), None);
    for line in text.lines().skip(1) {
        if fences.takes(line) {
            if let Some(name) = current {
                push_line(task.fields.entry(name.to_string()).or_default(), line);
            }
            continue;
        }
        for name in checklist_names(line) {
            if !task.lines.contains(&name) {
                task.lines.push(name);
            }
        }
        for part in field_parts(line) {
            match field_line(part) {
                Some((name, value)) => {
                    current = Some(name);
                    push_line(task.fields.entry(name.to_string()).or_default(), value);
                }
                None => {
                    // A short field holds a few words, and at most a list below them. A line of
                    // prose after it, such as the end of a report, is no part of it: its numbers
                    // would read as tasks of `Depends on`.
                    if current.is_some_and(|name| SHORT_FIELDS.contains(&name)) && !is_list_item(part) {
                        current = None;
                    }
                    if let Some(name) = current {
                        push_line(task.fields.entry(name.to_string()).or_default(), part);
                    }
                }
            }
        }
    }
}

/// The fields whose value is a few words, so that a model may write several on one line, as in
/// "Depends on: 1. Acceptance tests: yes." A longer field such as `Change` holds sentences that may
/// name a field, so a line is never cut at it.
const SHORT_FIELDS: [&str; 6] = ["Acceptance tests", "User documentation", "Depends on", "Joins", "Role", "Base"];

/// The parts of a line: a line that starts a field is cut before each short field that follows on
/// it. Any other line is one part.
fn field_parts(line: &str) -> Vec<&str> {
    if field_line(line).is_none() {
        return vec![line];
    }
    let mut parts = Vec::new();
    let mut rest = line;
    let mut start = 0;
    for at in crate::label::inner_labels(line, &SHORT_FIELDS) {
        let Some((part, behind)) = rest.split_at_checked(at - start) else { break };
        parts.push(part.trim_end());
        (rest, start) = (behind, at);
    }
    parts.push(rest);
    parts
}

/// A line of a Markdown list, such as `- Task 2`, or an empty line between the items.
fn is_list_item(line: &str) -> bool {
    let line = line.trim_start();
    line.is_empty() || line.starts_with("- ") || line.starts_with("* ")
}

fn push_line(value: &mut String, line: &str) {
    if !value.is_empty() {
        value.push('\n');
    }
    value.push_str(line);
}

/// The tasks that many others build on or that the end of a plan waits for: the base and the joins.
/// Their review goes first and is shorter. The base is each task with `Base: yes`, or the first task
/// if no task has that line.
pub fn blocking(tasks: &[PlanTask]) -> BTreeSet<u64> {
    let mut found: BTreeSet<u64> = tasks.iter().filter(|t| t.base).map(|t| t.number).collect();
    if found.is_empty()
        && let Some(first) = tasks.iter().map(|t| t.number).min()
    {
        found.insert(first);
    }
    found.extend(tasks.iter().filter(|t| !t.joins.is_empty()).map(|t| t.number));
    found
}

/// The tasks whose review gets the bounds of a fix: each join, or in a plan without a join each
/// task that depends on a task of the acceptance tests. The planning method lets a join, or the end
/// task of a plan without one, fix what only the whole shows. A plan has no mark for its end task,
/// so this is a guess: it can name a task that is no end task, and it finds none in a plan without
/// a join and without acceptance tests.
pub fn fixes_the_whole(tasks: &[PlanTask]) -> BTreeSet<u64> {
    let joins: BTreeSet<u64> = tasks.iter().filter(|t| !t.joins.is_empty()).map(|t| t.number).collect();
    if !joins.is_empty() {
        return joins;
    }
    let tests: BTreeSet<u64> = tasks.iter().filter(|t| t.acceptance).map(|t| t.number).collect();
    tasks.iter().filter(|t| t.depends.iter().any(|n| tests.contains(n))).map(|t| t.number).collect()
}

pub const SPECIFICATION: &str = "Specification";
/// The headings of the sections that every task of a plan gets with its own section.
pub const SHARED: [&str; 3] = [SPECIFICATION, "Conventions", "Data model"];

/// The sections of `SHARED` of a plan, and the ticket of task `number` if there is one, in the order
/// of the plan.
fn sections_with(text: &str, number: Option<u64>) -> String {
    let kept = |heading: Heading| match heading {
        Heading::Start => false,
        Heading::Task(n, _) => Some(n) == number,
        Heading::Other(name) => SHARED.iter().any(|shared| name.starts_with(shared)),
    };
    sections(text).into_iter().filter(|s| kept(s.heading)).flat_map(|s| s.text.lines()).flat_map(|line| [line, "\n"]).collect()
}

/// The text that a worker of task `number` gets: its section and the sections of `SHARED`.
pub fn section(text: &str, number: u64) -> String {
    sections_with(text, Some(number))
}

/// The sections of `SHARED` alone, for a plan that is made from another plan.
pub fn shared_sections(text: &str) -> String {
    sections_with(text, None)
}

/// The fields of a ticket that say what a task must reach. The rest of a ticket says how to work.
const BRIEF_FIELDS: [&str; 10] = ["Role", "Goal and problem", "Change", "Acceptance criteria", "Check", "Depends on", "Base", "Acceptance tests", "User documentation", "Joins"];

/// The plan for a reader who compares a result with it: every section that is no task as it is, and of
/// each task the heading and the fields of `BRIEF_FIELDS`.
pub fn brief(text: &str) -> String {
    let mut out = String::new();
    for section in sections(text) {
        let is_task = matches!(section.heading, Heading::Task(..));
        let (mut keep, mut fences) = (true, Fences::default());
        for line in section.text.lines() {
            if !fences.takes(line) && is_task {
                let label =
                    line.trim_start_matches("- ").split_once(':').map(|(name, _)| name).filter(|name| name.chars().next().is_some_and(char::is_uppercase) && name.len() <= 24);
                if let Some(name) = label.filter(|name| !line.starts_with(' ') && name.chars().all(|c| c.is_alphabetic() || c == ' ')) {
                    keep = BRIEF_FIELDS.contains(&name);
                }
            }
            if keep {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    out
}

/// The ticket of task `number` alone, without the shared sections.
pub fn ticket(text: &str, number: u64) -> Option<&str> {
    sections(text).into_iter().find(|s| matches!(s.heading, Heading::Task(n, _) if n == number)).map(|s| s.text)
}

pub fn task_section(text: &str, number: u64) -> Option<String> {
    parse_plan(text).iter().any(|t| t.number == number).then(|| section(text, number))
}

/// The command of the field `Check` of one task: a section `## Task N` of a plan, or a task file
/// that a caller wrote without that heading.
pub fn check_of_task(text: &str) -> Command {
    let mut task = PlanTask::default();
    // The fields start after the heading line of a section.
    match text.trim_start().starts_with("## ") {
        true => read_fields(&mut task, text.trim_start()),
        false => read_fields(&mut task, &format!("\n{text}")),
    }
    code_marks::command(task.fields.get("Check").map(String::as_str).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_check_of_one_task_comes_from_a_ticket_or_a_task_file() {
        let given = |c: &str| Command::Given(c.to_string());
        let cases = [
            ("## Task 2: Count\nRole: coder\nCheck: `make test`\nDepends on: 1\n", given("make test")),
            ("Goal: a book never gets an empty tag.\nCheck: `python3 -m unittest`\nReport: the changed files\n", given("python3 -m unittest")),
            ("Goal: x\n- **Check:** `npm test -- --run`\n", given("npm test -- --run")),
            ("Goal: x\nCheck: run `make lint` and `make test`\n", Command::Unclear),
            ("Goal: x\nAcceptance criteria:\n1. `make test` passes.\n", Command::Missing),
            ("Check: `make test`\n", given("make test")),
        ];
        for (text, expected) in cases {
            assert_eq!(check_of_task(text), expected, "{text}");
        }
    }

    #[test]
    fn the_brief_keeps_what_a_task_must_reach_and_drops_how_to_work() {
        let plan = "## Specification\n\n`SPEC.md`\n\n## Design\n\nShape: one client.\n\n## Task 1: Base\nRole: senior, size M\nRead first: `A.kt`\nSteps:\n1. Read `A.kt`.\n2. Write it.\n\
                    Example: for 1 it gives 2\nAcceptance criteria:\n1. It gives 2 (checklist C1).\n2. The test passes.\nCheck: `make test`\nDo not: change `B.kt`.\nDepends on: none\n\n\
                    ## Task 2: Next\n- Role: `coder`\n- Constraints: keep the names\n- Acceptance criteria:\n  1. Done: yes\n- Check: `make lint`\n\n## Review findings\n\nSteps: none\n";
        let said = brief(plan);
        for kept in [
            "`SPEC.md`",
            "Shape: one client.",
            "## Task 1: Base",
            "Role: senior",
            "1. It gives 2 (checklist C1).",
            "2. The test passes.",
            "Check: `make test`",
            "Depends on: none",
            "- Role: `coder`",
            "  1. Done: yes",
            "- Check: `make lint`",
            "## Review findings\n\nSteps: none",
        ] {
            assert!(said.contains(kept), "{kept}: {said}");
        }
        for dropped in ["Read first", "1. Read `A.kt`.", "2. Write it.", "Example:", "Do not:", "Constraints"] {
            assert!(!said.contains(dropped), "{dropped}: {said}");
        }
        assert_eq!(brief("## Specification\n\ntext\n"), "## Specification\n\ntext\n", "a plan without tasks stays whole");
    }

    #[test]
    fn the_outline_names_the_line_of_each_section_and_skips_headings_in_code() {
        let plan = "Status: done\n\n## Specification\n\n`SPEC.md`\n\n## Task 1: Base\n\n```\n## not a section\n```\n\n## Task 2: Next\nRole: coder\n";
        assert_eq!(heading_lines(plan), [(3, "## Specification"), (7, "## Task 1: Base"), (13, "## Task 2: Next")]);
        assert_eq!(specification(plan), Some("## Specification\n\n`SPEC.md`\n\n"));
        assert_eq!(specification("## Task 1: x\n"), None);
    }

    #[test]
    fn a_task_section_holds_the_shared_sections_and_only_its_own_task() {
        let plan = "## Specification\n\n`SPEC.md`\n\n## Conventions\n\nNames.\n\n## Task 1: Base\n\nRole: senior\n\n## Task 12: Late\n\nRole: coder\n\n## Data model\n\nRows.\n";
        let part = task_section(plan, 1).unwrap();
        assert!(part.contains("## Specification\n\n`SPEC.md`") && part.contains("## Conventions") && part.contains("## Task 1: Base") && part.contains("## Data model"), "{part}");
        assert!(!part.contains("Task 12"), "task 12 is not task 1");
        assert_eq!(task_section(plan, 2), None, "the shared sections alone are no task");
    }

    /// Code blocks that hold lines like headings: a plain one, one in a list, one with tildes, and a
    /// longer one with a block inside.
    const BLOCKS: [&str; 4] = [
        "```md\n## Install\n## Task 7: Other\n## Conventions\n```\n",
        "- the text:\n  ```\n## Install\n## Task 7: Other\n  ```\n",
        "~~~\n## Install\n## Task 7: Other\n~~~\n",
        "````md\n```sh\nmake\n```\n## Install\n## Task 7: Other\n````\n",
    ];

    #[test]
    fn no_reader_of_a_plan_cuts_it_at_a_heading_in_a_code_block() {
        for block in BLOCKS {
            let ticket_text =
                format!("## Task 1: Docs\nRole: coder\nChange: `README.md`\n{block}Steps:\n1. Write it.\nAcceptance criteria:\n1. It is there.\nCheck: `make test`\n\n");
            let conventions = format!("## Conventions\n\n{block}Names are short.\n\n");
            let plan = format!("{conventions}{ticket_text}## Task 7: Real\nRole: coder\nGoal: x\n");
            assert_eq!(parse_plan(&plan).iter().map(|t| t.number).collect::<Vec<_>>(), [1, 7], "{block}");
            assert_eq!(task_section(&plan, 1).unwrap(), format!("{conventions}{ticket_text}"), "{block}");
            assert_eq!(task_section(&plan, 7).unwrap(), format!("{conventions}## Task 7: Real\nRole: coder\nGoal: x\n"), "{block}");
            assert_eq!(ticket(&plan, 1).unwrap(), ticket_text, "{block}");
            assert_eq!(ticket(&plan, 7).unwrap(), "## Task 7: Real\nRole: coder\nGoal: x\n", "{block}");
            assert_eq!(shared_sections(&plan), conventions, "{block}");
            assert_eq!(check_of_task(&ticket_text).given(), Some("make test"), "{block}");
            let said = brief(&plan);
            assert!(said.contains(block) && said.contains("Check: `make test`") && !said.contains("1. Write it."), "{block}: {said}");
        }
    }

    #[test]
    fn a_ticket_is_found_by_each_form_of_its_heading_that_the_plan_reader_takes() {
        for heading in ["## Task 7: Part", "## Task 7 - Part", "## Task 7"] {
            let plan = format!("## Task 1: Base\nRole: senior\n\n{heading}\nRole: coder\n");
            assert_eq!(ticket(&plan, 7).unwrap(), format!("{heading}\nRole: coder\n"));
        }
        assert!(ticket("## Task 17: Part\n", 7).is_none());
    }

    #[test]
    fn a_plan_gives_its_tasks_with_their_fields() {
        let plan = "# Plan\n\n## Conventions\n\nDepends on: nothing here\n\n## Task 1: Base\n\nRole: senior, size L. Shared files (C1).\nBase: yes\nDepends on: none.\nCheck: `make test`\n\n\
                    ## Task 2: Part\n\n**Role:** coder. Not a senior task.\n```yaml\nDepends on: Task 9\n```\n**Depends on:** Task 1\nChecks: none\n\n\
                    ## Task 3: Join\n\nRole: coder\nJoins: Tasks 1 and 2\nDepends on: Tasks 1, 2\nCheck: tests pass, C12 and C3x\n\n## Open questions\n\nDepends on: Task 1\n";
        let tasks = parse_plan(plan);
        assert_eq!(tasks.len(), 3);
        let base = &tasks[0];
        assert_eq!((base.title.as_str(), base.role.as_str(), base.depends.clone()), ("Base", "senior", vec![]));
        assert_eq!((base.base, base.check.given(), base.size, base.lines.clone()), (true, Some("make test"), Some(Size::Large), vec!["C1".to_string()]));
        assert_eq!((tasks[1].role.as_str(), tasks[1].depends.clone(), tasks[1].check.clone()), ("coder", vec![1], Command::Missing));
        assert_eq!((tasks[2].depends.clone(), tasks[2].joins.clone()), (vec![1, 2], vec![1, 2]));
        assert_eq!((tasks[2].check.clone(), tasks[2].lines.clone()), (Command::Missing, vec!["C12".to_string()]));
    }

    #[test]
    fn prose_after_a_short_field_is_no_part_of_it_and_names_no_task() {
        // The last task of a plan, followed by the end of a report without a heading.
        let plan = "## Task 1: Base\n\nRole: senior\nDepends on: none\n\n\
                    ## Task 2: Part\n\nRole: coder, size S\nDepends on: Task 1\nThe worker waits 15 minutes for 3 reviews.\n\n\
                    ## Task 3: Join\n\nRole: coder\nJoins:\n- Task 1\n- Task 2\nDepends on:\n- Task 1\n- Task 2\n\n\
                    ## Task 4: End\n\nRole: coder\nDepends on: none.</purpose>\n\nNot done: none, as of 2026-12-23.\nNot checked: the 405 tests of task 64.\n";
        let tasks = parse_plan(plan);
        assert_eq!(tasks[1].depends_named, vec![1], "a sentence after Depends on names no task");
        assert_eq!((tasks[2].depends_named.clone(), tasks[2].joins.clone()), (vec![1, 2], vec![1, 2]), "a list below a short field belongs to it");
        assert_eq!(tasks[3].depends_named, Vec::<u64>::new(), "the end of a report after the last task names no task");
        assert_eq!(tasks[3].fields["Depends on"], "none.</purpose>");
    }

    #[test]
    fn short_fields_after_another_field_on_its_line_are_fields() {
        let plan = "## Task 1: Base\n\nRole: senior, size large. Base: yes.\nDepends on: none.\n\n\
                    ## Task 2: Acceptance\n\nRole: coder, Size: m.\nDepends on: 1. Acceptance tests: yes.\n\n\
                    ## Task 3: More acceptance\n\nRole: coder\nAcceptance tests: yes. Depends on: 1.\n\n\
                    ## Task 4: Join\n\nRole: coder\nDepends on: 2, 3. **Joins:** 2, 3.\nCheck: `make`. Then `Base: yes` stays in the check.\n\
                    Change: the files. It is the last task. Base: no line of its own.\n";
        let tasks = parse_plan(plan);
        assert_eq!((tasks[0].base, tasks[0].role.as_str(), tasks[0].size, tasks[0].depends.clone()), (true, "senior", Some(Size::Large), vec![]));
        assert_eq!((tasks[1].acceptance, tasks[1].depends.clone(), tasks[1].size), (true, vec![1], Some(Size::Medium)));
        assert_eq!((tasks[2].acceptance, tasks[2].depends.clone()), (true, vec![1]), "a field before Depends on keeps the dependency");
        assert_eq!((tasks[3].depends.clone(), tasks[3].joins.clone()), (vec![2, 3], vec![2, 3]), "Joins in bold after Depends on");
        assert_eq!((tasks[3].base, tasks[3].check.clone()), (false, Command::Unclear), "a label in code marks or in a long field is text");
        assert!(tasks[3].fields["Check"].contains("`Base: yes` stays"), "{:?}", tasks[3].fields);
    }

    #[test]
    fn the_sections_of_a_plan_join_to_the_plan_and_skip_headings_in_code_blocks() {
        let plan = "Status: done\r\n\r\n## Conventions\r\n\r\n```md\r\n## Task 9: in a block\r\n```\r\n## Task 2 - Part\n\nRole: coder\n## Task x\n## Risks";
        let found = sections(plan);
        let headings: Vec<Heading> = found.iter().map(|s| s.heading).collect();
        assert_eq!(headings, [Heading::Start, Heading::Other("Conventions"), Heading::Task(2, "Part"), Heading::Other("Task x"), Heading::Other("Risks")]);
        assert_eq!(found.iter().map(|s| s.text).collect::<String>(), plan);
        assert_eq!(found[2].text, "## Task 2 - Part\n\nRole: coder\n");
        assert_eq!(sections("## Task 1: a\n").len(), 1, "no empty start before a first heading");
        assert!(sections("").is_empty());
    }

    #[test]
    fn a_note_in_brackets_after_the_field_name_is_allowed() {
        for line in ["Change (create):", "**Change** (package `x.y` and `.z`):", "Check (exact commands): `make`", "- Steps (in order):"] {
            assert!(field_line(line).is_some(), "{line}");
        }
        assert_eq!(field_line("Check (exact commands): `make`"), Some(("Check", "`make`")));
        for line in ["Change (see above) and more", "Changes (two):", "Change(x) - y"] {
            assert_eq!(field_line(line), None, "{line}");
        }
    }

    #[test]
    fn the_base_and_the_joins_block() {
        let task = |number, depends: Vec<u64>, joins: Vec<u64>, base| PlanTask { number, depends, joins, base, ..PlanTask::default() };
        let plain = vec![task(1, vec![], vec![], false), task(2, vec![1], vec![], false), task(3, vec![1], vec![], false), task(4, vec![2, 3], vec![2, 3], false)];
        assert_eq!(blocking(&plain), BTreeSet::from([1, 4]));
        assert_eq!(graph(&plain).levels(), BTreeMap::from([(1, 1), (2, 2), (3, 2), (4, 3)]));
        let marked = vec![task(1, vec![], vec![], false), task(2, vec![], vec![], true), task(3, vec![2], vec![], false)];
        assert_eq!(blocking(&marked), BTreeSet::from([2]));
    }

    #[test]
    fn a_join_fixes_the_whole_and_without_a_join_the_task_that_runs_the_acceptance_tests() {
        let task = |number, depends: Vec<u64>, joins: Vec<u64>, acceptance| PlanTask { number, depends, joins, acceptance, ..PlanTask::default() };
        let part = |number| task(number, vec![1], vec![], false);
        let cases = [
            (
                "the join, not the end task after it",
                vec![part(2), part(3), task(4, vec![1], vec![], true), task(5, vec![2, 3, 4], vec![2, 3], false), task(6, vec![5], vec![], false)],
                vec![5],
            ),
            ("each join of two", vec![part(2), part(3), task(4, vec![2, 3], vec![2, 3], false), task(5, vec![1], vec![], true), task(6, vec![4, 5], vec![4], false)], vec![4, 6]),
            (
                "a join that does not depend on the tests",
                vec![part(2), task(3, vec![1], vec![], true), task(4, vec![2], vec![2], false), task(5, vec![3, 4], vec![], false)],
                vec![4],
            ),
            (
                "without a join the end task, not the task after it",
                vec![part(2), task(3, vec![1], vec![], true), task(4, vec![2, 3], vec![], false), task(5, vec![4], vec![], false)],
                vec![4],
            ),
            ("without a join and without acceptance tests", vec![part(2), part(3), task(4, vec![2, 3], vec![], false)], vec![]),
            ("acceptance tests that no task runs", vec![part(2), task(3, vec![1], vec![], true)], vec![]),
            ("each task that depends on the tests", vec![part(2), task(3, vec![1], vec![], true), task(4, vec![2, 3], vec![], false), task(5, vec![3], vec![], false)], vec![4, 5]),
            ("one end task for two tasks of tests", vec![task(2, vec![1], vec![], true), task(3, vec![1], vec![], true), part(4), task(5, vec![2, 3, 4], vec![], false)], vec![5]),
            ("a plan of one task", vec![task(1, vec![], vec![], false)], vec![]),
        ];
        for (name, tasks, expected) in cases {
            assert_eq!(fixes_the_whole(&tasks), BTreeSet::from_iter(expected), "{name}");
        }
    }
}
