//! The section `## Facts to prove` of a plan: facts about the computer, the build and the libraries
//! that the tickets rest on, each with a command that proves it. `scratchcrew plan make`,
//! `scratchcrew plan revise` and `scratchcrew plan fixes` run the commands before any coder starts, in
//! a copy of the repository and in the sandbox of the role of each task that rests on the fact. A
//! fact that does not hold goes back to the planner as an error of the plan.
//!
//! A plan comes back several times: after each answer of its planner and after each review. A proof
//! that held is kept in the cache folder for the commit of the repository, so that a later call
//! runs only the commands that are new or that failed. The proofs live as long as their plan:
//! `scratchcrew plan make` and `scratchcrew plan fixes` start with none, and each
//! `scratchcrew plan revise` reads those of before. No clock decides: how long a plan and its
//! commands take says nothing about what is still true.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use scratchcrew_base::code_marks;
use scratchcrew_base::git::{Tree, TreeKind, add_worktree, commit_of, remove_worktree, worktrees_folder};
use scratchcrew_config::config::Sandbox;
use scratchcrew_plan::plan::{Heading, numbers, parse_plan, sections};
use scratchcrew_plan::plan_check::Findings;

pub const SECTION: &str = "Facts to prove";
pub const COLUMNS: [&str; 4] = ["Fact", "Needed for", "Command", "Expected"];

/// The longest time of one command.
const SECONDS: u64 = 120;
/// The most facts of a plan, so that the proofs end within minutes.
const MOST: usize = 12;

#[derive(Debug, Clone, PartialEq)]
pub struct Fact {
    pub text: String,
    pub tasks: BTreeSet<u64>,
    pub command: String,
    /// A text that the output must hold. Without one, the exit status 0 is the proof.
    pub expected: Option<String>,
}

/// The cells of a row of a table. A `|` in code marks or after a backslash is text: a command
/// often holds a pipe.
fn cells(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let (mut cells, mut cell) = (Vec::new(), String::new());
    let mut chars = line.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' if chars.peek().is_some_and(|(_, next)| *next == '|') => {
                chars.next();
                cell.push('|');
            }
            '|' if !code_marks::inside(line, at) => cells.push(std::mem::take(&mut cell).trim().to_string()),
            _ => cell.push(c),
        }
    }
    if !cell.trim().is_empty() {
        cells.push(cell.trim().to_string());
    }
    cells
}

fn section(plan: &str) -> Option<&str> {
    sections(plan).into_iter().find(|s| matches!(s.heading, Heading::Other(h) if h.eq_ignore_ascii_case(SECTION))).map(|s| s.text)
}

/// The facts of a plan, and the errors of the section. An empty section, or one that says `none`,
/// holds no facts.
pub fn parse(plan: &str) -> (Vec<Fact>, Vec<String>) {
    let form = format!("a table with the columns `{}`, or `none` if the tickets rest on no such fact", COLUMNS.join("`, `"));
    let Some(text) = section(plan) else {
        return (Vec::new(), vec![format!("The plan has no section `## {SECTION}`. Write it: {form}.")]);
    };
    let rows: Vec<Vec<String>> = text.lines().filter(|l| l.trim_start().starts_with('|')).map(cells).collect();
    let Some((head, rows)) = rows.split_first() else {
        let none = text.lines().skip(1).all(|l| l.trim().is_empty()) || text.to_lowercase().contains("none");
        return (Vec::new(), if none { vec![] } else { vec![format!("The section `## {SECTION}` has no table. Write {form}.")] });
    };
    let at = COLUMNS.map(|name| head.iter().position(|cell| cell.trim_matches('*').eq_ignore_ascii_case(name)));
    let [Some(fact), Some(tasks), Some(command), Some(expected)] = at else {
        return (Vec::new(), vec![format!("The table of `## {SECTION}` has other columns. Write {form}.")]);
    };
    let known: BTreeSet<u64> = parse_plan(plan).iter().map(|t| t.number).collect();
    let (mut facts, mut errors) = (Vec::new(), Vec::new());
    for row in rows.iter().filter(|row| !row.iter().all(|c| c.chars().all(|c| "-: ".contains(c)))) {
        let cell = |at: usize| row.get(at).map(String::as_str).unwrap_or_default();
        let name = cell(fact);
        let needed: BTreeSet<u64> = numbers(cell(tasks)).into_iter().filter(|n| known.contains(n)).collect();
        let (command, expected) = match (code_marks::command(cell(command)), code_marks::command(cell(expected))) {
            (code_marks::Command::Missing, _) => {
                errors.push(format!("The fact `{name}` of `## {SECTION}` has no command in code marks."));
                continue;
            }
            (code_marks::Command::Unclear, _) | (_, code_marks::Command::Unclear) => {
                errors.push(format!("The command or the expected text of the fact `{name}` of `## {SECTION}` {}", scratchcrew_plan::plan_check::UNCLEAR_MARKS));
                continue;
            }
            (code_marks::Command::Given(command), expected) => (command, expected.given().map(String::from)),
        };
        if needed.is_empty() {
            errors.push(format!("The fact `{name}` of `## {SECTION}` names no task of the plan under `{}`.", COLUMNS[1]));
        }
        facts.push(Fact { text: name.to_string(), tasks: needed, command, expected });
    }
    if facts.len() > MOST {
        errors.push(format!("`## {SECTION}` has {} facts. Keep the {MOST} whose failure would change the most tickets.", facts.len()));
        facts.truncate(MOST);
    }
    (facts, errors)
}

/// What a command gave: its exit status, whether the time limit ended it, and its output.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub status: i32,
    pub stopped: bool,
    pub output: String,
}

/// Words that mark a line of an output as the place of a failure, in any case of letters.
const FAILURE_WORDS: [&str; 10] = ["error", "fail", "exception", "panic", "cannot", "could not", "not found", "denied", "fatal", "traceback"];
/// The most lines of an output that an error of the plan shows, and the most characters of each.
const SHOWN_LINES: usize = 6;
const SHOWN_CHARS: usize = 200;

/// The lines of an output for the planner: the first ones that look like a failure, because the
/// cause comes before what follows from it. An output without such a line gives its last lines.
fn shown(output: &str) -> (&'static str, Vec<String>) {
    let lines: Vec<&str> = output.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let cut = |line: &&str| line.chars().take(SHOWN_CHARS).collect::<String>();
    let mut failures: Vec<String> = Vec::new();
    for line in lines.iter().filter(|line| FAILURE_WORDS.iter().any(|word| line.to_ascii_lowercase().contains(word))).map(cut) {
        if !failures.contains(&line) && failures.len() < SHOWN_LINES {
            failures.push(line);
        }
    }
    if failures.is_empty() {
        ("The end of its output", lines.get(lines.len().saturating_sub(SHOWN_LINES)..).unwrap_or_default().iter().map(cut).collect())
    } else {
        ("The first lines of its output that look like a failure", failures)
    }
}

/// How an outcome fails to prove its fact. The two kinds need different corrections: a command
/// that failed can be a wrong command, and one that ran without the expected text says that the
/// fact or the text is wrong.
#[derive(Debug, PartialEq)]
enum Disproof {
    TimeOver,
    Failed(i32),
    NoExpected(String),
}

fn disproof(fact: &Fact, outcome: &Outcome) -> Option<Disproof> {
    match (&fact.expected, outcome.status) {
        _ if outcome.stopped => Some(Disproof::TimeOver),
        (Some(text), 0) if !outcome.output.contains(text.as_str()) => Some(Disproof::NoExpected(text.clone())),
        (_, 0) => None,
        (_, status) => Some(Disproof::Failed(status)),
    }
}

/// Why the outcome does not prove the fact, for the planner, or None if it does. `kept` is the
/// file that holds the whole output.
fn disproved(fact: &Fact, outcome: &Outcome, kept: Option<&Path>) -> Option<String> {
    let why = match disproof(fact, outcome)? {
        Disproof::TimeOver => format!("did not end within {SECONDS} seconds"),
        Disproof::Failed(status) => format!("failed with the exit status {status}"),
        Disproof::NoExpected(text) => format!("ran with the exit status 0, but its output does not hold `{text}`"),
    };
    let (what, lines) = shown(&outcome.output);
    let lines = if lines.is_empty() { "nothing".to_string() } else { lines.join(" / ") };
    let whole = kept.map(|file| format!(" The whole output is in `{}`.", file.display())).unwrap_or_default();
    Some(format!("{why}. {what}: {lines}.{whole}"))
}

/// A proof that held: the command and the settings of the sandbox that it ran in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeptProof {
    sandbox: String,
    command: String,
    output: String,
}

/// The proofs that held for one commit of a repository, as the file in the cache folder holds them.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    commit: String,
    proofs: Vec<KeptProof>,
}

impl Kept {
    /// The proofs of this commit. Another commit can build in another way.
    fn good(self, commit: &str) -> Vec<KeptProof> {
        if self.commit == commit { self.proofs } else { Vec::new() }
    }

    fn file(repo: &Path) -> Result<PathBuf> {
        let name = scratchcrew_base::paths::hash(repo.as_os_str().as_encoded_bytes());
        Ok(scratchcrew_base::paths::cache_dir()?.join("facts").join(format!("{name:016x}.json")))
    }

    fn read(repo: &Path, commit: &str) -> Result<Vec<KeptProof>> {
        let text = std::fs::read_to_string(Kept::file(repo)?)?;
        Ok(serde_json::from_str::<Kept>(&text)?.good(commit))
    }

    fn write(repo: &Path, commit: &str, proofs: Vec<KeptProof>) -> Result<()> {
        let file = Kept::file(repo)?;
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        Ok(std::fs::write(file, serde_json::to_string(&Kept { commit: commit.to_string(), proofs })?)?)
    }
}

/// Runs a command in the sandbox of a role: `run(role, command)`.
type Run<'a> = &'a dyn Fn(&str, &str) -> Result<Outcome>;

/// The proofs of one plan while its planner corrects it. A command runs once in each sandbox, however
/// often the plan comes back with it.
pub struct Proofs<'a> {
    run: Run<'a>,
    sandbox: Sandbox,
    /// By the settings of the sandbox and the command: two roles with the same settings get the same answer.
    done: RefCell<HashMap<(String, String), Outcome>>,
    /// The keys of `done` whose outcome did not prove a fact of the plan. They are not kept, so that
    /// the command runs again when the plan comes back after somebody repaired the computer.
    disproved: RefCell<BTreeSet<(String, String)>>,
    /// The folder for the whole output of each command that did not prove its fact. The planner
    /// reads it there. None keeps no output.
    outputs: Option<PathBuf>,
}

impl<'a> Proofs<'a> {
    pub fn new(sandbox: Sandbox, run: Run<'a>) -> Proofs<'a> {
        Proofs { run, sandbox, done: RefCell::default(), disproved: RefCell::default(), outputs: None }
    }

    /// The proofs with those that held in an earlier call: their commands do not run again.
    pub fn with_kept(sandbox: Sandbox, run: Run<'a>, kept: Vec<KeptProof>) -> Proofs<'a> {
        let proofs = Proofs::new(sandbox, run);
        for proof in kept {
            proofs.done.borrow_mut().insert((proof.sandbox, proof.command), Outcome { status: 0, stopped: false, output: proof.output });
        }
        proofs
    }

    /// The proofs that held, to keep for a later call.
    pub fn held(&self) -> Vec<KeptProof> {
        let mut held: Vec<KeptProof> = self
            .done
            .borrow()
            .iter()
            .filter(|(key, outcome)| outcome.status == 0 && !self.disproved.borrow().contains(*key))
            .map(|(key, outcome)| KeptProof { sandbox: key.0.clone(), command: key.1.clone(), output: outcome.output.clone() })
            .collect();
        held.sort_by(|a, b| (&a.command, &a.sandbox).cmp(&(&b.command, &b.sandbox)));
        held
    }

    fn outcome(&self, role: &str, command: &str) -> Result<Outcome> {
        let key = (self.sandbox.json(role), command.to_string());
        if let Some(known) = self.done.borrow().get(&key) {
            return Ok(known.clone());
        }
        let outcome = (self.run)(role, command)?;
        self.done.borrow_mut().insert(key, outcome.clone());
        Ok(outcome)
    }

    /// Writes the whole output of a command that did not prove its fact, and gives its file. An
    /// output that cannot be kept is no reason to stop: the error then shows its lines alone.
    fn keep_output(&self, command: &str, output: &str) -> Option<PathBuf> {
        let file = self.outputs.as_ref()?.join(format!("fact-{:016x}.out", scratchcrew_base::paths::hash(command.as_bytes())));
        std::fs::write(&file, output).ok().map(|()| file)
    }

    /// Proves the facts of the plan, and adds what does not hold to its findings. A fact holds for
    /// each ticket that rests on it, so its command runs in the sandbox of the role of each of these
    /// tickets. A fact that names no task of the plan is an error already and runs nowhere. A command
    /// that cannot start says nothing about its fact, so it is a warning.
    pub fn check(&self, plan: &str, found: &mut Findings) {
        let (facts, errors) = parse(plan);
        found.errors.extend(errors);
        let roles: HashMap<u64, String> = parse_plan(plan).into_iter().map(|task| (task.number, task.role)).collect();
        for fact in &facts {
            let of_tasks: BTreeSet<&str> = fact.tasks.iter().filter_map(|n| roles.get(n)).map(String::as_str).collect();
            // The first role where the fact is not proven is enough for the planner.
            for role in of_tasks {
                match self.outcome(role, &fact.command) {
                    Err(error) => found.warnings.push(format!("Nobody proved the fact `{}`: {error:#}", fact.text)),
                    Ok(outcome) => {
                        if disproof(fact, &outcome).is_none() {
                            continue;
                        }
                        self.disproved.borrow_mut().insert((self.sandbox.json(role), fact.command.clone()));
                        let kept = self.keep_output(&fact.command, &outcome.output);
                        let Some(why) = disproved(fact, &outcome, kept.as_deref()) else { continue };
                        found.tickets.extend(&fact.tasks);
                        found.errors.push(format!(
                            "The fact `{}` does not hold here, in the sandbox of the role {role}: `{}` {why} If the fact is wrong, correct it and \
                             each ticket that rests on it. If only the command is wrong, correct the command.",
                            fact.text, fact.command
                        ));
                    }
                }
                break;
            }
        }
    }

    /// Proves the facts as `check` does, for a plan that can be one of fix tasks. Such a plan has no
    /// checklist and needs no facts, so without a checklist, a missing section is no error.
    pub fn check_for(&self, plan: &str, checklist: Option<&str>, found: &mut Findings) {
        if checklist.is_some() || section(plan).is_some() {
            self.check(plan, found);
        }
    }
}

/// A copy of the repository for the commands, which goes when this is dropped.
pub struct Copy {
    repo: PathBuf,
    work: PathBuf,
}

impl Drop for Copy {
    fn drop(&mut self) {
        remove_worktree(&self.repo, &self.work);
    }
}

impl Copy {
    pub fn of(repo: &Path) -> Result<Copy> {
        let repo = repo.canonicalize().with_context(|| format!("cannot find {}", repo.display()))?;
        let work = add_worktree(&repo, &worktrees_folder()?, "facts", TreeKind::Detach, None)?;
        Ok(Copy { repo, work })
    }

    /// Runs a command as `scratchcrew check` runs the check of a task of `role`.
    pub fn run(&self, role: &str, command: &str) -> Result<Outcome> {
        let ended = scratchcrew_worker::delegate::shell::limited(role, (&self.repo, &self.work), command, SECONDS)?;
        let status = scratchcrew_worker::delegate::turns::status_of(ended.status);
        if let Some(failure) = scratchcrew_sandbox::sandbox_run::start_failure(status, &ended.output) {
            anyhow::bail!("{failure}");
        }
        Ok(Outcome { status, stopped: ended.stopped, output: ended.output })
    }
}

/// Which proofs a call of the plan check starts with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Start {
    /// A new plan: nothing is proven yet.
    NewPlan,
    /// A plan that was checked before: what held then still holds for the same commit.
    SamePlan,
}

/// Runs `check` with the proofs of the repository in the current folder, in the sandboxes that
/// `sandbox` gives the roles. Without a copy of the repository, each fact becomes a warning.
/// `outputs` is the folder of the task of the planner, which it reads.
pub fn with_proofs<T>(sandbox: &Sandbox, start: Start, outputs: Option<&Path>, check: impl FnOnce(&Proofs) -> T) -> T {
    let copy = RefCell::new(None);
    let run = |role: &str, command: &str| {
        let mut copy = copy.borrow_mut();
        if copy.is_none() {
            *copy = Some(Copy::of(Path::new("."))?);
        }
        copy.as_ref().map(|copy| copy.run(role, command)).context("no copy of the repository")?
    };
    // The proofs of an earlier call only save time, so a file that is missing or broken means none.
    let repo = Path::new(".").canonicalize().ok();
    let commit = repo.as_ref().and_then(|repo| commit_of(&Tree::of(repo, repo).ok()?, "HEAD").ok());
    let kept = match start {
        Start::NewPlan => Vec::new(),
        Start::SamePlan => repo.as_ref().zip(commit.as_ref()).and_then(|(repo, commit)| Kept::read(repo, commit).ok()).unwrap_or_default(),
    };
    let proofs = Proofs { outputs: outputs.map(Path::to_path_buf), ..Proofs::with_kept(sandbox.clone(), &run, kept) };
    let checked = check(&proofs);
    if let (Some(repo), Some(commit)) = (repo, commit)
        && let Err(error) = Kept::write(&repo, &commit, proofs.held())
    {
        eprintln!("scratchcrew: cannot keep the proofs of the facts, so a later call proves them again: {error:#}");
    }
    checked
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    fn plan(section: &str) -> String {
        format!("# Plan\n\n{section}\n\n## Task 1: a\n\nRole: senior\n\n## Task 2: b\n\nRole: coder\n")
    }

    const HEAD: &str = "## Facts to prove\n\n| Fact | Needed for | Command | Expected |\n|---|---|:--|---|\n";

    #[test]
    fn a_row_keeps_the_pipes_of_its_command() {
        let (facts, errors) =
            parse(&plan(&format!("{HEAD}| the tool is new | Task 1, 2 | `tool --version | head -1` | `tool 4` |\n| a file | 2 | `ls a \\| wc -l` | exit status 0 |\n")));
        assert_eq!(errors, Vec::<String>::new());
        assert_eq!(facts[0], Fact { text: "the tool is new".into(), tasks: [1, 2].into(), command: "tool --version | head -1".into(), expected: Some("tool 4".into()) });
        assert_eq!((facts[1].command.as_str(), facts[1].expected.as_deref()), ("ls a | wc -l", None));
        let (facts, errors) = parse(&plan(&format!("{HEAD}| a | 1 | `` grep -c '`' f | head -1 `` | ``1`` |\n")));
        assert_eq!((errors, facts[0].command.as_str(), facts[0].expected.as_deref()), (Vec::<String>::new(), "grep -c '`' f | head -1", Some("1")));
    }

    #[test]
    fn a_section_without_a_fact_needs_the_word_none_and_a_bad_row_is_named() {
        for (section, wrong) in [
            ("", Some("has no section `## Facts to prove`")),
            ("## Facts to prove\n\nnone", None),
            ("## Facts to prove\n\nThe shop runs.", Some("has no table")),
            ("## Facts to prove\n\n| Fact | Command |\n|---|---|\n| a | `b` |", Some("other columns")),
            (&format!("{HEAD}| a | 1 | run it | x |"), Some("`a` of `## Facts to prove` has no command")),
            (&format!("{HEAD}| a | 7 | `b` | x |"), Some("names no task")),
            (&format!("{HEAD}| a | 1 | `grep -F '`x`' f` | x |"), Some("of the fact `a` of `## Facts to prove` is not clear")),
            (&format!("{HEAD}| a | 1 | `b` and `c` | x |"), Some("is not clear")),
            (&format!("{HEAD}| a | 1 | `b` | `x` or `y |"), Some("is not clear")),
        ] {
            let (_, errors) = parse(&plan(section));
            assert_eq!(errors.len(), usize::from(wrong.is_some()), "{section}: {errors:?}");
            assert!(wrong.is_none_or(|w| errors[0].contains(w)), "{section}: {errors:?}");
        }
    }

    #[test]
    fn a_fact_that_does_not_hold_is_an_error_of_its_tickets_and_each_command_runs_once() {
        let runs = RefCell::new(Vec::new());
        let run = |_: &str, command: &str| {
            runs.borrow_mut().push(command.to_string());
            match command {
                "old" => Ok(Outcome { status: 0, stopped: false, output: "tool 3\n".into() }),
                "missing" => Ok(Outcome { status: 127, stopped: false, output: String::new() }),
                "slow" => Ok(Outcome { status: 124, stopped: true, output: String::new() }),
                "own limit" => Ok(Outcome { status: 124, stopped: false, output: String::new() }),
                "broken" => anyhow::bail!("no sandbox"),
                _ => Ok(Outcome { status: 0, stopped: false, output: "tool 4\n".into() }),
            }
        };
        let proofs = Proofs::new(Sandbox::default(), &run);
        let text = plan(&format!(
            "{HEAD}| new | 1 | `new` | `tool 4` |\n| old | 2 | `old` | `tool 4` |\n| missing | 2 | `missing` | status 0 |\n| slow | 2 | `slow` | status 0 |\n\
             | own limit | 2 | `own limit` | status 0 |\n| broken | 1 | `broken` | x |\n"
        ));
        let mut found = Findings::default();
        proofs.check(&text, &mut found);
        assert_eq!(found.errors.len(), 4, "{:?}", found.errors);
        assert!(
            found.errors[0].contains("`old` ran with the exit status 0, but its output does not hold `tool 4`. The end of its output: tool 3. If the fact is wrong"),
            "{:?}",
            found.errors
        );
        assert!(found.errors[1].contains("exit status 127") && found.errors[2].contains("within 120 seconds"), "{:?}", found.errors);
        assert!(found.errors[3].contains("failed with the exit status 124"), "{:?}", found.errors);
        assert_eq!(found.tickets, BTreeSet::from([2]));
        assert!(found.warnings[0].contains("Nobody proved the fact `broken`: no sandbox"), "{:?}", found.warnings);
        proofs.check(&text, &mut Findings::default());
        assert_eq!(runs.borrow().iter().filter(|c| *c == "old").count(), 1);
    }

    #[test]
    fn a_proof_that_held_is_kept_for_a_later_call_and_a_failed_one_runs_again() {
        let runs = RefCell::new(Vec::new());
        let fixed = RefCell::new(false);
        let run = |_: &str, command: &str| {
            runs.borrow_mut().push(command.to_string());
            match command {
                "image" if !*fixed.borrow() => Ok(Outcome { status: 1, stopped: false, output: String::new() }),
                "broken" => anyhow::bail!("no sandbox"),
                _ => Ok(Outcome { status: 0, stopped: false, output: "ok\n".into() }),
            }
        };
        let text = |more: &str| {
            plan(&format!("{HEAD}| it builds | 1 | `build` | `ok` |\n| the image is there | 2 | `image` | status 0 |\n| a sandbox | 1 | `broken` | status 0 |\n{more}"))
        };
        // The first call of a plan runs each command.
        let first = Proofs::new(Sandbox::default(), &run);
        first.check(&text(""), &mut Findings::default());
        let held = first.held();
        assert_eq!(held.iter().map(|p| (p.command.as_str(), p.output.as_str())).collect::<Vec<_>>(), [("build", "ok\n")], "only the proof that held");
        // A later call, after somebody loaded the image and the planner added a fact: the proof that
        // held does not run, the one that failed and the one that could not start run again, and so does the new one.
        *fixed.borrow_mut() = true;
        runs.borrow_mut().clear();
        let later = Proofs::with_kept(Sandbox::default(), &run, held);
        let mut found = Findings::default();
        later.check(&text("| a new fact | 2 | `new` | status 0 |\n"), &mut found);
        assert_eq!(*runs.borrow(), ["image", "broken", "new"]);
        assert_eq!(found.errors, Vec::<String>::new());
        assert_eq!(later.held().into_iter().map(|p| p.command).collect::<Vec<_>>(), ["build", "image", "new"], "the kept proof and the new ones");
        // A kept proof still answers to the expected text of its fact.
        let mut found = Findings::default();
        let wrong = Proofs::with_kept(Sandbox::default(), &run, later.held());
        wrong.check(&plan(&format!("{HEAD}| it builds | 1 | `build` | `done` |\n| the image is there | 2 | `image` | status 0 |\n")), &mut found);
        assert!(found.errors[0].contains("`build` ran with the exit status 0, but its output does not hold `done`"), "{:?}", found.errors);
        // An outcome that ended with 0 and did not prove its fact is not kept, so the command runs
        // again in the next call. The proof beside it that held stays.
        assert_eq!(wrong.held().into_iter().map(|p| p.command).collect::<Vec<_>>(), ["image", "new"], "only the proofs that held");
        runs.borrow_mut().clear();
        Proofs::with_kept(Sandbox::default(), &run, wrong.held()).check(&plan(&format!("{HEAD}| it builds | 1 | `build` | `ok` |\n")), &mut Findings::default());
        assert_eq!(*runs.borrow(), ["build"], "the command of the fact that did not hold runs again");
    }

    #[test]
    fn kept_proofs_count_for_their_commit_however_old_they_are() {
        let proof = |command: &str| KeptProof { sandbox: "{}".into(), command: command.into(), output: String::new() };
        let kept = || Kept { commit: "abc".into(), proofs: vec![proof("build"), proof("image")] };
        let names = |proofs: Vec<KeptProof>| proofs.into_iter().map(|p| p.command).collect::<Vec<_>>();
        assert_eq!(names(kept().good("abc")), ["build", "image"]);
        assert_eq!(names(kept().good("def")), Vec::<String>::new(), "another commit can build in another way");
        // A file of an earlier version names a time for each proof. It reads, and the time decides nothing.
        let old = r#"{"commit":"abc","proofs":[{"sandbox":"{}","command":"build","output":"ok","at":1}]}"#;
        assert_eq!(names(serde_json::from_str::<Kept>(old).unwrap().good("abc")), ["build"]);
        let text = serde_json::to_string(&kept()).unwrap();
        assert_eq!(names(serde_json::from_str::<Kept>(&text).unwrap().good("abc")), ["build", "image"]);
    }

    #[test]
    fn the_error_of_a_fact_shows_where_its_command_failed_and_keeps_the_whole_output() {
        // A build prints its cause first and many lines of advice after it.
        let build = "Starting the build\n> Task :compile FAILED\nFAILURE: Build failed with an exception.\n* What went wrong:\nCould not resolve the library a:b:1.\n\
                     * Try:\n> Run with --stacktrace option to get the stack trace.\n> Run with --info to get more log output.\n> Get more help at the site.\nBUILD FAILED in 14s\n2 actionable tasks: 1 executed";
        let run = |_: &str, command: &str| match command {
            "build" => Ok(Outcome { status: 1, stopped: false, output: build.into() }),
            "quiet" => Ok(Outcome { status: 3, stopped: false, output: "one\ntwo\n".into() }),
            "silent" => Ok(Outcome { status: 0, stopped: false, output: String::new() }),
            _ => Ok(Outcome { status: 0, stopped: false, output: "tool 4\n".into() }),
        };
        let folder = Folder::new("scratchcrew-facts");
        let proofs = Proofs { outputs: Some(folder.to_path_buf()), ..Proofs::new(Sandbox::default(), &run) };
        let text = plan(&format!(
            "{HEAD}| it builds | 1 | `build` | status 0 |\n| no word of a failure | 1 | `quiet` | status 0 |\n| no output | 1 | `silent` | `ready` |\n| the tool | 1 | `tool` | `tool 4` |\n"
        ));
        let mut found = Findings::default();
        proofs.check(&text, &mut found);
        assert_eq!(found.errors.len(), 3, "{:?}", found.errors);
        let lines = "The first lines of its output that look like a failure: > Task :compile FAILED / FAILURE: Build failed with an exception. / Could not resolve the library a:b:1. / BUILD FAILED in 14s.";
        assert!(found.errors[0].contains(&format!("`build` failed with the exit status 1. {lines} The whole output is in `")), "{}", found.errors[0]);
        assert!(found.errors[1].contains("`quiet` failed with the exit status 3. The end of its output: one / two. The whole output is in `"), "{}", found.errors[1]);
        assert!(
            found.errors[2].contains("`silent` ran with the exit status 0, but its output does not hold `ready`. The end of its output: nothing. The whole output is in `"),
            "{}",
            found.errors[2]
        );
        // The file of each failed command holds the output as it came, and a proof that held keeps none.
        let kept: Vec<String> = std::fs::read_dir(&folder).unwrap().map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap()).collect();
        assert_eq!(kept.len(), 3);
        assert!(kept.iter().any(|whole| whole == build), "{kept:?}");
        let named = found.errors[0].split('`').rev().nth(1).unwrap();
        assert_eq!(std::fs::read_to_string(named).unwrap(), build, "the error names the file of its own command");
        // Without a folder, the error shows its lines alone.
        let mut found = Findings::default();
        Proofs::new(Sandbox::default(), &run).check(&text, &mut found);
        assert!(found.errors[0].contains("BUILD FAILED in 14s. If the fact is wrong"), "{}", found.errors[0]);
    }

    #[test]
    fn a_fact_runs_in_the_sandbox_of_the_role_of_each_task_that_rests_on_it() {
        // Task 1 is of the senior and task 2 of the coder. Only the coder gets the container service,
        // and the commands need it.
        let runs = RefCell::new(Vec::new());
        let run = |role: &str, command: &str| {
            runs.borrow_mut().push(format!("{role}: {command}"));
            Ok(Outcome { status: if role == "coder" { 0 } else { 125 }, stopped: false, output: "Error: cannot set up namespace\n".into() })
        };
        let containers = Sandbox { containers: vec!["coder".into()], ..Sandbox::default() };
        let text = plan(&format!("{HEAD}| a container starts | 2 | `run` | status 0 |\n| both start one | 1, 2 | `both` | status 0 |\n| no task | 7 | `nowhere` | status 0 |\n"));
        let mut found = Findings::default();
        Proofs::new(containers, &run).check(&text, &mut found);
        assert_eq!(*runs.borrow(), ["coder: run", "coder: both", "senior: both"], "a fact of no task of the plan runs in no sandbox");
        assert_eq!(found.errors.len(), 2, "{:?}", found.errors);
        assert!(found.errors[0].contains("names no task"), "{:?}", found.errors);
        assert!(found.errors[1].contains("`both start one` does not hold here, in the sandbox of the role senior: `both` failed with the exit status 125. The first lines of its output that look like a failure: Error: cannot set up namespace."), "{:?}", found.errors);
        assert_eq!(found.tickets, BTreeSet::from([1, 2]));
        // Two roles with the same settings have the same sandbox, so the command runs once.
        runs.borrow_mut().clear();
        Proofs::new(Sandbox::default(), &run).check(&text, &mut Findings::default());
        assert_eq!(*runs.borrow(), ["coder: run", "coder: both"]);
    }
}
