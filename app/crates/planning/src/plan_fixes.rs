//! `scratchcrew plan fixes REPORT [--plan PLAN] [--check COMMAND]`: the plan of the fix tasks for the
//! findings of a review. This module owns the rule for when one worker fixes them in one session: it
//! then writes the plan of that one task from `worker/prompts/fix-ticket.md`. A planner needs many
//! minutes, so it writes only the plan for a larger report, and that plan goes through the plan check
//! and the rounds of corrections of a first plan. A plan that is not fit after them ends here: no
//! review and no revision follows it.

use scratchcrew_plan::texts::Texts;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::Path;

use anyhow::{Context, Result, bail};

use scratchcrew_base::code_marks::{self, Command};
use scratchcrew_base::prompts::Parts;
use scratchcrew_config::config::Config;
use scratchcrew_plan::plan::{self, PlanRole};
use scratchcrew_plan::plan_check::{self, unclear_check};
use scratchcrew_plan::plan_marks::{PlanMarks, PlanSession};
use scratchcrew_plan::report::report_blocked;
use scratchcrew_worker::stages::Stage;

use crate::plan_facts::{Proofs, Start, with_proofs};
use crate::plan_make::{Ask, corrected, fields, planner, step_file};
use crate::plan_revise::written;

/// The plan of the fix tasks.
#[derive(Debug, PartialEq)]
pub struct Fixes {
    pub text: String,
    /// False if the plan check still finds errors after the corrections, or if the planner says that
    /// it is blocked. The plan must not run then.
    pub fit: bool,
}

/// Who turns the findings of a review into work.
#[derive(Debug, PartialEq)]
enum Way {
    /// One worker fixes them in one session. The text is the plan of that one task.
    Direct(String),
    /// The planner cuts them into fix tasks. `why` says why, and `check` proves the whole work.
    Planner { why: String, check: String },
}

/// The work that the review read, and the command that proves it.
#[derive(Debug)]
pub enum Work<'a> {
    /// The work of a plan. Without a command, the check of the last task that has one proves the
    /// whole work, after the checks of the tasks whose files the findings name.
    Plan { file: &'a Path, text: String, check: Option<&'a str> },
    /// Work without a plan, such as the one task of a small goal. Only the caller knows its proof.
    Alone { check: &'a str },
}

impl<'a> Work<'a> {
    pub fn of(plan: Option<&'a Path>, check: Option<&'a str>) -> Result<Work<'a>> {
        match (plan, check) {
            (Some(file), check) => Ok(Work::Plan { file, text: std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?, check }),
            (None, Some(check)) => Ok(Work::Alone { check }),
            (None, None) => bail!("without --plan, give the command that proves the work with --check"),
        }
    }

    /// The command that proves the fixes of findings that name `files`. The last task of a plan
    /// proves the whole, but it does not have to run what an earlier task proves, such as a test
    /// that needs a service. So the checks of the tasks that change one of `files` run first, each
    /// once, in the order of the plan.
    fn check(&self, files: &BTreeSet<String>, texts: &Texts) -> Result<String> {
        let (file, text) = match self {
            Work::Plan { check: Some(check), .. } | Work::Alone { check } => return Ok((*check).to_string()),
            Work::Plan { file, text, check: None } => (file, text),
        };
        let tasks = plan::parse_plan(text);
        let Some(last) = tasks.iter().rev().find(|task| task.check != Command::Missing) else {
            bail!("{} has no task with a `Check:`, so give the command that proves the work with --check", file.display());
        };
        let unclear = || format!("{}: {} Or give the command that proves the work with --check.", file.display(), unclear_check(last, texts).unwrap_or_default());
        let whole = last.check.given().with_context(unclear)?;
        let touched = tasks.iter().filter(|task| task.number != last.number && task.changed_files().iter().any(|changed| files.contains(*changed)));
        let mut commands: Vec<&str> = Vec::new();
        for command in touched.filter_map(|task| task.check.given()).chain([whole]) {
            if !commands.contains(&command) {
                commands.push(command);
            }
        }
        Ok(match commands.as_slice() {
            [one] => (*one).to_string(),
            // Each command in a shell of its own, so that an `||` or a `cd` of one does not reach the next.
            many => many.iter().map(|command| format!("( {command} )")).collect::<Vec<_>>().join(" && "),
        })
    }
}

/// The decision by the size of the report: `findings` must fix and should fix findings that name
/// `files` files of the repository, and at most `most` findings go to one worker. None means that
/// one worker fixes them.
fn planner_needed(findings: u32, files: usize, most: u32) -> Option<String> {
    if most == 0 {
        Some("the setting direct_fixes of [review] is 0, so every review report goes to the planner".into())
    } else if findings > most {
        Some(format!("the report has {findings} findings, and one worker fixes at most {most} without a planner (setting direct_fixes of [review])"))
    } else if files == 0 {
        Some("the findings name no file of this repository, so a worker would not know where to start. A finding names its file in code marks, as `<path>:<line>` with the path from the top folder of the repository".into())
    } else {
        None
    }
}

/// The files of the repository that a text names in code marks, such as `src/a.kt` or `src/a.kt:12`.
fn named_files(text: &str, repository: &Path) -> BTreeSet<String> {
    let spans = code_marks::spans(text).into_iter();
    let paths = spans.map(|span| span.split(':').next().unwrap_or_default().trim()).filter(|path| !path.is_empty() && !path.starts_with('/'));
    paths.filter(|path| repository.join(path).is_file()).map(String::from).collect()
}

/// The plan of the fix tasks for the findings of `report` on `work` in `repository`.
pub fn fixes(config: &Config, repository: &Path, report: &Path, work: &Work) -> Result<Fixes> {
    let review = std::fs::read_to_string(report).with_context(|| format!("cannot read {}", report.display()))?;
    let (why, check) = match way(config, repository, report, &review, work)? {
        Way::Direct(text) => return Ok(Fixes { text, fit: true }),
        Way::Planner { why, check } => (why, check),
    };
    eprintln!("scratchcrew plan fixes: {why}. The planner writes the fix tasks now.");
    let mut ask = |task: &Path, session: Option<&str>| planner(Stage::Planning, task, &step_env(session, work));
    with_proofs(&config.sandbox, Start::NewPlan, report.parent(), |proofs| planned(config, report, &review, &check, proofs, &mut ask))
}

/// The settings of one step of the planner. The first step gets the plan of the work as its
/// background, and a correction has it in its session.
fn step_env<'a>(session: Option<&'a str>, work: &Work<'a>) -> Vec<(&'static str, &'a OsStr)> {
    match (session, work) {
        (Some(session), _) => vec![("SESSION_ID", OsStr::new(session))],
        (None, Work::Plan { file, .. }) => vec![("PLAN", file.as_os_str())],
        (None, Work::Alone { .. }) => Vec::new(),
    }
}

/// The fix tasks of the planner, whose last task runs `proof`. The plan check has no checklist,
/// because a plan of fixes needs no base and names no line of the goal.
fn planned(config: &Config, report: &Path, review: &str, proof: &str, proofs: &Proofs, ask: &mut Ask) -> Result<Fixes> {
    let (prompts, texts) = (Parts::load(&config.worker_dir, "plan-fixes.md")?, &Texts::built_in());
    let step = prompts.get("step", &[("FIELDS", fields().trim_end()), ("CHECK", &code_marks::wrap(proof)), ("REPORT", review.trim())]);
    let answer = ask(&step_file(report, "fix-tasks", &step)?, None)?;
    let noted = PlanSession::of_answer(&answer).context("the planner named no session, so its plan cannot be corrected in it")?;
    let marks = PlanMarks { session: Some(noted.with_goal(report)), rounds: 0, parts: None };
    // A request for corrections asks for a plan, and a planner with a question then guesses the answer.
    let with_question = |answer: &str| Fixes { text: marks.below(&written(answer), ""), fit: false };
    if report_blocked(&answer) {
        return Ok(with_question(&answer));
    }
    let check = |plan: &str| {
        let mut found = plan_check::check(plan, None, texts);
        check_last_task(plan, proof, &prompts, &mut found);
        proofs.check_given(plan, &mut found);
        (found, Vec::new())
    };
    let mut blocked = None;
    let mut correct = |task: &Path, session: Option<&str>| {
        let answer = ask(task, session)?;
        if !report_blocked(&answer) {
            return Ok(answer);
        }
        blocked = Some(answer);
        // An answer without a section ends the rounds.
        Ok(String::new())
    };
    let (plan, found, _) = corrected(config, report, written(&answer), &noted.id, &check, &mut correct)?;
    Ok(match blocked {
        Some(answer) => with_question(&answer),
        None => Fixes { text: marks.below(&plan, &found.section(texts)), fit: found.errors.is_empty() },
    })
}

/// The rule of the last fix task: it depends on each other task and runs `proof`, so that the
/// command proves the work with every fix.
fn check_last_task(text: &str, proof: &str, prompts: &Parts, found: &mut plan_check::Findings) {
    let tasks = plan::parse_plan(text);
    let Some(last) = tasks.iter().max_by_key(|task| task.number) else { return };
    let number = last.number.to_string();
    if !last.check.given().is_some_and(|command| ends_with_proof(command, proof)) {
        found.errors.push(prompts.get("last-task-check", &[("N", &number), ("CHECK", &code_marks::wrap(proof))]));
        found.tickets.insert(last.number);
    }
    let before = plan::graph(&tasks).ancestors(last.number);
    let missing: Vec<String> = tasks.iter().map(|task| task.number).filter(|n| *n != last.number && !before.contains(n)).map(|n| n.to_string()).collect();
    if !missing.is_empty() {
        found.errors.push(prompts.get("last-task-depends", &[("N", &number), ("MISSING", &missing.join(", "))]));
        found.tickets.insert(last.number);
    }
}

/// True if `command` fails whenever `proof` fails: it is `proof`, or `proof` stands at its end after
/// an `&&`. There, a `proof` of several commands needs parentheses, because an `||` or a `;` of it
/// would else take in what stands before it.
fn ends_with_proof(command: &str, proof: &str) -> bool {
    let (command, proof) = (command.trim(), proof.trim());
    let after_and = |own: &str| own.trim_end().ends_with("&&");
    let one_command = !["||", ";", "\n"].iter().any(|separator| proof.contains(separator));
    command == proof
        || command.strip_suffix(&format!("( {proof} )")).is_some_and(|own| own.is_empty() || after_and(own))
        || (one_command && command.strip_suffix(proof).is_some_and(after_and))
}

/// The way for the findings of the text `review` of `report` on `work` in `repository`.
fn way(config: &Config, repository: &Path, report: &Path, review: &str, work: &Work) -> Result<Way> {
    let findings = scratchcrew_plan::report::findings(review);
    if findings == 0 {
        bail!("{} names no `must fix` and no `should fix` finding, so there is nothing to fix", report.display());
    }
    let files = named_files(review, repository);
    let check = work.check(&files, &Texts::built_in())?;
    if let Some(why) = planner_needed(findings, files.len(), config.review.direct_fixes) {
        return Ok(Way::Planner { why, check });
    }
    let full = |file: &Path| file.canonicalize().unwrap_or_else(|_| file.to_path_buf()).display().to_string();
    let listed: Vec<String> = files.iter().map(|file| format!("`{file}`")).collect();
    let texts = Parts::load(&config.worker_dir, "fix-ticket.md")?;
    let (report, listed) = (full(report), listed.join(", "));
    let (read, shared) = match work {
        Work::Plan { file, text, .. } => (texts.get("read-plan", &[("REPORT", &report), ("PLAN", &full(file)), ("FILES", &listed)]), plan::shared_sections(text)),
        Work::Alone { .. } => (texts.get("read", &[("REPORT", &report), ("FILES", &listed)]), String::new()),
    };
    let values = [("SHARED", shared.as_str()), ("SIZE", PlanRole::Senior.size().letter()), ("REPORT", &report), ("READ", &read), ("CHECK", &code_marks::wrap(&check))];
    Ok(Way::Direct(texts.get("ticket", &values) + "\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn a_small_set_of_findings_with_files_goes_to_one_worker_and_all_else_to_the_planner() {
        let cases = [
            (1, 1, 6, None),
            (6, 3, 6, None),
            (7, 3, 6, Some("7 findings")),
            (3, 0, 6, Some("name no file")),
            (1, 1, 0, Some("direct_fixes of [review] is 0")),
            (2, 2, 1, Some("at most 1")),
        ];
        for (findings, files, most, expected) in cases {
            let found = planner_needed(findings, files, most);
            match expected {
                None => assert_eq!(found, None, "{findings} findings, {files} files, most {most}"),
                Some(text) => assert!(found.as_deref().is_some_and(|why| why.contains(text)), "{found:?}"),
            }
        }
    }

    const PLAN: &str = "# Plan\n\n## Specification\n\n`SPEC.md`\n\n## Conventions\n\nServices: none\n\n## Chosen values\n\nnone\n\n## Task 1: Base\n\nRole: senior, size L.\nGoal: the build.\n\
        Read first: `SPEC.md`\nConstraints: none\nAcceptance criteria:\n1. The build runs.\nCheck: `make build`\nDepends on: none\n\n## Task 2: End\n\nRole: senior, size M.\nGoal: all.\n\
        Read first: `SPEC.md`\nConstraints: none\nAcceptance criteria:\n1. All pass.\nCheck: `make test`\nDepends on: Task 1\n";

    /// The way in a repository with the file `src/a.txt`, with the report text and the most
    /// findings, on the work of `PLAN` or, without `plan`, on work without a plan.
    fn run_on(review: &str, most: u32, plan: bool, check: Option<&str>) -> Result<Way> {
        run_with(review, most, plan.then_some(PLAN), check)
    }

    /// The same with the text of the plan, or without a plan.
    fn run_with(review: &str, most: u32, plan: Option<&str>, check: Option<&str>) -> Result<Way> {
        let dir = Folder::new("scratchcrew-plan-fixes");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        for file in ["src/a.txt", "src/b.txt", "src/c.txt"] {
            std::fs::write(dir.join(file), "a\n").unwrap();
        }
        let (report, plan_file) = (dir.join("review.md"), dir.join("plan.md"));
        std::fs::write(&report, review).unwrap();
        std::fs::write(&plan_file, plan.unwrap_or(PLAN)).unwrap();
        let mut config = Config { worker_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker"), ..Config::default() };
        config.review.direct_fixes = most;
        Work::of(plan.map(|_| plan_file.as_path()), check).and_then(|work| way(&config, &dir, &report, review, &work))
    }

    fn run(review: &str, most: u32, check: Option<&str>) -> Result<Way> {
        run_on(review, most, true, check)
    }

    #[test]
    fn the_plan_of_one_task_passes_the_plan_check_and_holds_the_check_of_the_last_task() {
        let review = "1. `must fix`, `src/a.txt:3`: the line is wrong.\n2. `should fix`, `src/a.txt:9` and `src/gone.txt`: no test.\n3. nit: a name.\n";
        let Way::Direct(plan) = run(review, 6, None).unwrap() else { panic!("two findings go to one worker") };
        let found = scratchcrew_plan::plan_check::check(&plan, None, &scratchcrew_plan::texts::Texts::built_in());
        assert_eq!(found.errors, Vec::<String>::new(), "{plan}");
        let tasks = plan::parse_plan(&plan);
        assert_eq!(tasks.len(), 1);
        assert_eq!((tasks[0].role.as_str(), tasks[0].check.given()), ("senior", Some("make test")));
        assert!(plan.contains("## Specification\n\n`SPEC.md`") && plan.contains("## Conventions") && !plan.contains("## Chosen values"), "{plan}");
        assert!(plan.contains("the findings name: `src/a.txt`\n"), "only the files that exist: {plan}");
        assert!(plan.contains("/review.md`, the plan `") && plan.contains("/plan.md`, and the files"), "the task names the plan: {plan}");
        assert!(!plan.contains('{'), "no placeholder is left: {plan}");
        let Way::Direct(plan) = run(review, 6, Some("make all")).unwrap() else { panic!() };
        assert_eq!(plan::parse_plan(&plan)[0].check.given(), Some("make all"));
        for command in ["grep -F '`a`' src/a.txt", "echo `date` && test -f src/a.txt", "sh -c 'echo ``x``'"] {
            let Way::Direct(plan) = run(review, 6, Some(command)).unwrap() else { panic!() };
            assert_eq!(plan::parse_plan(&plan)[0].check.given(), Some(command), "{plan}");
        }
    }

    #[test]
    fn the_check_of_the_fixes_runs_the_checks_of_the_tasks_whose_files_the_findings_name() {
        let ticket = |n: u32, title: &str, files: &str, check: &str, depends: &str| {
            format!(
                "## Task {n}: {title}\n\nRole: senior, size M.\nGoal: the part.\nRead first: `SPEC.md`\nConstraints:\n- {files}: change only this file\nAcceptance criteria:\n1. It works.\n{check}Depends on: {depends}\n\n"
            )
        };
        let plan = "# Plan\n\n## Specification\n\n`SPEC.md`\n\n## Conventions\n\nServices: none\n\n## Chosen values\n\nnone\n\n".to_string()
            + &ticket(1, "Base", "`src/a.txt`", "Check: `make unit || make unit`\n", "none")
            + &ticket(2, "Live", "`src/b.txt`", "Check: `LIVE=1 make live`\n", "Task 1")
            + &ticket(3, "Notes", "`src/c.txt`", "", "Task 1")
            + &ticket(4, "Again", "`src/c.txt`", "Check: `make unit || make unit`\n", "Task 1")
            + &ticket(5, "End", "`README.md`", "Check: `make all`\n", "Task 2, Task 3, Task 4");
        let check_for = |review: &str, given: Option<&str>| {
            let Way::Direct(fix) = run_with(review, 6, Some(&plan), given).unwrap() else { panic!("a small report goes to one worker") };
            assert_eq!(scratchcrew_plan::plan_check::check(&fix, None, &scratchcrew_plan::texts::Texts::built_in()).errors, Vec::<String>::new(), "{fix}");
            plan::parse_plan(&fix)[0].check.given().map(String::from).unwrap()
        };
        // A finding in the file of a task with a check of its own: that check runs before the one of the last task.
        assert_eq!(check_for("1. `must fix`, `src/b.txt:3`: wrong.\n", None), "( LIVE=1 make live ) && ( make all )");
        // Several tasks in the order of the plan, each command once, and a task without a check adds none.
        assert_eq!(
            check_for("1. `must fix`, `src/c.txt:1`, `src/b.txt:3` and `src/a.txt:2`: wrong.\n", None),
            "( make unit || make unit ) && ( LIVE=1 make live ) && ( make all )"
        );
        assert_eq!(check_for("1. `must fix`, `src/c.txt:1`: wrong.\n", None), "( make unit || make unit ) && ( make all )");
        // The command of the caller stays the one command.
        assert_eq!(check_for("1. `must fix`, `src/b.txt:3`: wrong.\n", Some("make mine")), "make mine");
    }

    /// Work without a plan, such as the one task of a small goal: the plan of one task has no
    /// shared sections and names no plan, and the caller gives its check.
    #[test]
    fn work_without_a_plan_gets_the_plan_of_one_task_with_the_given_check() {
        let review = "1. `must fix`, `src/a.txt:3`: the line is wrong.\n2. nit: a name.\n";
        for command in ["make test", "grep -F '`a`' src/a.txt", "sh -c 'echo {CHECK}'"] {
            let Way::Direct(plan) = run_on(review, 6, false, Some(command)).unwrap() else { panic!("one finding goes to one worker") };
            assert_eq!(scratchcrew_plan::plan_check::check(&plan, None, &scratchcrew_plan::texts::Texts::built_in()).errors, Vec::<String>::new(), "{plan}");
            assert_eq!(plan::parse_plan(&plan)[0].check.given(), Some(command), "{plan}");
            assert!(plan.starts_with("# Plan\n\n## Task 1: "), "no shared sections: {plan}");
            assert!(plan.contains("/review.md` and the files that the findings name: `src/a.txt`\n") && !plan.contains("the plan `"), "{plan}");
            assert!(!plan.replace(command, "").contains('{') && plan.ends_with("Depends on: none\n"), "no placeholder is left: {plan}");
        }
        for review in [review, "1. `must fix`, `src/gone.txt`: wrong.\n", "All is fine.\n"] {
            let error = run_on(review, 6, false, None).unwrap_err().to_string();
            assert_eq!(error, "without --plan, give the command that proves the work with --check");
        }
        let many: String = (1..=7).map(|n| format!("{n}. `must fix`, `src/a.txt:{n}`: wrong.\n")).collect();
        assert!(matches!(run_on(&many, 6, false, Some("make test")).unwrap(), Way::Planner { why, check } if why.contains("7 findings") && check == "make test"));
        let Way::Planner { why, .. } = run_on("1. `must fix`, src/a.txt line 3: wrong.\n", 6, false, Some("make test")).unwrap() else { panic!("no file in code marks") };
        assert!(why.contains("in code marks, as `<path>:<line>`"), "the reason names the form of a finding: {why}");
    }

    #[test]
    fn a_report_of_many_findings_or_without_a_file_goes_to_the_planner() {
        let many: String = (1..=7).map(|n| format!("{n}. `must fix`, `src/a.txt:{n}`: wrong.\n")).collect();
        for (review, most, reason) in [
            (many.as_str(), 6, "7 findings"),
            ("1. must fix: the design is wrong.\n", 6, "no file"),
            ("1. `must fix`, `/etc/passwd`: outside.\n", 6, "no file"),
            ("1. `must fix`, `src/a.txt:3`: wrong.\n", 0, "is 0"),
        ] {
            // Without a command of the caller, the check of the last task of the plan proves the work.
            for (given, expected) in [(None, "make test"), (Some("make mine"), "make mine")] {
                let Way::Planner { why, check } = run(review, most, given).unwrap() else { panic!("{review} goes to the planner") };
                assert!(why.contains(reason) && check == expected, "{why}, {check}");
            }
        }
        assert!(run("All is fine.\n", 6, None).unwrap_err().to_string().contains("nothing to fix"));
    }

    const HEAD: &str = "Status: done\n\n# Plan: fix the findings\n\n## Specification\n\n`SPEC.md`\n\n## Conventions\n\nnone\n\n";
    const SESSION: &str = "<!-- scratchcrew-session session-f /w/repo /w/review.fix-tasks.md -->\n";
    /// Prose that stands joined to the line `Check:`.
    const PROSE: &str = "If `make b` fails at first, look into `src/a.txt`.\n";

    fn ticket(n: u32, writes: &str, reads: &str, after_check: &str, depends: &str) -> String {
        format!(
            "## Task {n}: Fix {n}\n\nRole: coder, size M\nGoal: the finding is fixed.\nRead first: `{reads}`\nUse: nothing\nChange:\n- `{writes}`: change a line\nSteps:\n1. Write.\n\
             Acceptance criteria:\n1. It works.\nCheck: `make fix{n}`\n{after_check}Depends on: {depends}\n\n"
        )
    }

    /// The last ticket of three: it depends on the others and runs the proof after its own check.
    fn last() -> String {
        ticket(3, "src/3.txt", "SPEC.md", "", "Task 1, Task 2").replace("`make fix3`", "`( make fix3 ) && ( make all )`")
    }

    /// The plan of one ticket, which runs the proof.
    fn alone() -> String {
        format!("{HEAD}{}", ticket(1, "src/1.txt", "SPEC.md", "", "none").replace("`make fix1`", "`make all`"))
    }

    fn proofs() -> Proofs<'static> {
        Proofs::new(Default::default(), &|_, _| Ok(crate::plan_facts::Outcome { status: 1, stopped: false, output: "no such tool".into() }))
    }

    /// Runs the planner path on a report, with a planner that gives `first` and then `correction` to
    /// each round. Gives the result, the texts of the steps and their sessions.
    fn plan_with(first: &str, correction: &str) -> (Fixes, Vec<String>, Vec<Option<String>>) {
        let (mut texts, mut sessions) = (Vec::new(), Vec::new());
        let fixes = plan_by(&mut |task, session| {
            texts.push(std::fs::read_to_string(task).unwrap());
            sessions.push(session.map(String::from));
            Ok(if texts.len() == 1 { format!("{SESSION}{first}") } else { format!("Status: done\n\n{correction}") })
        });
        (fixes.unwrap(), texts, sessions)
    }

    /// Runs the planner path on a report with the planner `ask`.
    fn plan_by(ask: &mut Ask) -> Result<Fixes> {
        let dir = Folder::new("scratchcrew-plan-fixes");
        let config = Config { worker_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker"), ..Config::default() };
        planned(&config, &dir.join("review.md"), "1. `must fix`, `src/a.txt:3`: echo {CHECK}.\n", "make all", &proofs(), ask)
    }

    #[test]
    fn a_plan_of_the_planner_with_errors_goes_back_until_it_is_fit_to_run() {
        let good = |n: u32| ticket(n, &format!("src/{n}.txt"), "SPEC.md", "", "none");
        let reads = |depends: &str| ticket(2, "src/2.txt", "src/1.txt", "", depends);
        let facts = "## Facts to prove\n\n| Fact | Needed for | Command | Expected |\n|---|---|---|---|\n| the tool is there | Task 1 | `tool` | exit status 0 |\n\n";
        let cases = [
            ("prose at the check", format!("{}{}", ticket(1, "src/1.txt", "SPEC.md", PROSE, "none"), good(2)), good(1), "- error: Task 1: the command of the line"),
            ("a file of a task beside it", good(1) + &reads("none"), reads("Task 1"), "- error: Task 2 reads `src/1.txt`, which only task 1 writes"),
            ("a missing field", good(1) + &good(2).replace("Steps:\n1. Write.\n", ""), good(2), "- error: Task 2: no `Steps:` field"),
            ("a dependency on no task", good(1) + &reads("Task 9"), reads("Task 1"), "- error: Task 2:"),
            (
                "a fact that does not hold",
                format!("{facts}{}{}", good(1), good(2)),
                "## Facts to prove\n\nnone\n".into(),
                "- error: The fact `the tool is there` does not hold here",
            ),
            ("a last task without the proof", good(1) + &good(2) + &last().replace(" && ( make all )", ""), last(), "- error: Task 3 is the last task"),
            ("a last task with another command", good(1) + &good(2) + &last().replace("( make all )", "make all-fast"), last(), "- error: Task 3 is the last task"),
            (
                "a last task beside another",
                good(1) + &good(2) + &last().replace("Task 1, Task 2", "Task 1"),
                last(),
                "- error: Task 3 is the last task, but it does not depend on these tasks: 2.",
            ),
        ];
        for (name, first, correction, error) in cases {
            let end = if first.contains("## Task 3") { String::new() } else { last() };
            let first = format!("{HEAD}{first}{end}");
            let (fixes, texts, sessions) = plan_with(&first, &correction);
            assert_eq!(sessions, [None, Some("session-f".to_string())], "{name}: one round, in the session of the plan");
            assert!(texts[1].contains(error), "{name}: {}", texts[1]);
            assert!(fixes.fit && !fixes.text.contains("- error"), "{name}: {}", fixes.text);
            assert_eq!(plan_check::check(&fixes.text, None, &Texts::built_in()).errors, Vec::<String>::new(), "{name}");
            assert_eq!(plan::parse_plan(&fixes.text).len(), 3, "{name}: the ticket without an error stays");
            // A planner that keeps the errors gets two rounds, and the plan is not fit to run.
            let (fixes, texts, _) = plan_with(&first, &first);
            assert_eq!(texts.len(), 3, "{name}: two rounds of corrections");
            assert!(!fixes.fit && fixes.text.contains(error), "{name}: {}", fixes.text);
        }
    }

    #[test]
    fn a_planner_that_is_blocked_gives_no_plan_to_run_and_its_question_comes_out() {
        let question = "Which of the two orders is right?";
        let task = ticket(1, "src/1.txt", "SPEC.md", "", "none");
        for tasks in ["", &task, &alone()] {
            // The planner gets no request for corrections, which it would answer with an invented plan.
            let (fixes, texts, _) = plan_with(&format!("Status: blocked\n\n{question}\n\n{tasks}"), &alone());
            assert!(!fixes.fit && fixes.text.contains(question) && texts.len() == 1, "{}", fixes.text);
        }
        // A planner that is blocked in a correction, with a ticket that repairs the plan, with a whole plan, or without a section.
        let broken = format!("{HEAD}{}", ticket(1, "src/1.txt", "SPEC.md", PROSE, "none"));
        let fixed = ticket(1, "src/1.txt", "SPEC.md", "", "none").replace("`make fix1`", "`make all`");
        for tasks in [fixed, alone(), String::new()] {
            let mut steps = 0;
            let fixes = plan_by(&mut |_, _| {
                steps += 1;
                Ok(if steps == 1 { format!("{SESSION}{broken}") } else { format!("Status: blocked\n\n{question}\n\n{tasks}") })
            })
            .unwrap();
            assert!(!fixes.fit && fixes.text.starts_with("Status: blocked") && fixes.text.contains(question), "{}", fixes.text);
            assert_eq!((steps, fixes.text.matches("scratchcrew-session").count()), (2, 1), "{}", fixes.text);
        }
    }

    #[test]
    fn a_check_ends_with_the_proof_only_if_it_fails_whenever_the_proof_fails() {
        let two = "( make unit || make slow ) && ( make all )";
        for (command, proof, expected) in [
            ("make all", "make all", true),
            ("( make all )", "make all", true),
            ("make fix && make all", "make all", true),
            ("( make fix ) && ( make all )", "make all", true),
            ("( make fix ) && ( ( make unit || make slow ) && ( make all ) )", two, true),
            ("make a || make b", "make a || make b", true),
            ("make fix && ( make a || make b )", "make a || make b", true),
            ("make fix && make a || make b", "make a || make b", false),
            ("make fix && make a; make b", "make a; make b", false),
            ("make fix; make all", "make all", false),
            ("make fix || make all", "make all", false),
            ("make all || true", "make all", false),
            ("make all && make fix", "make all", false),
            ("make all-fast", "make all", false),
            ("remake all", "make all", false),
            ("make fix", "make all", false),
        ] {
            assert_eq!(ends_with_proof(command, proof), expected, "`{command}` for `{proof}`");
        }
    }

    #[test]
    fn a_planner_that_fails_or_names_no_session_is_an_error_with_its_cause() {
        let error = plan_by(&mut |_, _| bail!("the planner ended with exit status: 1")).unwrap_err().to_string();
        assert_eq!(error, "the planner ended with exit status: 1");
        let mut steps = 0;
        let error = plan_by(&mut |_, _| {
            steps += 1;
            Ok(format!("{HEAD}{}", ticket(1, "src/1.txt", "SPEC.md", "", "none")))
        });
        assert!(error.unwrap_err().to_string().contains("the planner named no session"));
        assert_eq!(steps, 1);
    }

    #[test]
    fn a_correction_that_fails_keeps_the_fix_tasks_with_their_errors() {
        let broken = format!("{SESSION}{HEAD}{}", ticket(1, "src/1.txt", "SPEC.md", PROSE, "none"));
        let mut steps = 0;
        let fixes = plan_by(&mut |_, session| {
            steps += 1;
            if session.is_none() { Ok(broken.clone()) } else { bail!("the server is gone") }
        })
        .unwrap();
        assert_eq!(steps, 2, "no second round after a failure");
        assert!(!fixes.fit && fixes.text.contains("- error: Task 1: the command of the line"), "{}", fixes.text);
        assert_eq!(plan::parse_plan(&fixes.text).len(), 1, "the plan of the first step stays: {}", fixes.text);
    }

    #[test]
    fn a_plan_of_fix_tasks_needs_nothing_that_only_a_plan_for_a_goal_has() {
        let (fixes, texts, _) = plan_with(&alone(), "");
        assert!(fixes.fit && texts.len() == 1, "no base, no design, no facts and no correction: {}", fixes.text);
        assert!(fixes.text.lines().last().unwrap().ends_with("/review.md -->"), "a question of a worker later starts from the report: {}", fixes.text);
        assert!(texts[0].contains("- coder: `Role:`, `Goal:`") && texts[0].ends_with("echo {CHECK}."), "the report stays as it is: {}", texts[0]);
        assert!(texts[0].contains("This command proves the whole work: `make all`\n") && texts[0].contains("Its `Depends on` names each other task"), "{}", texts[0]);
    }

    #[test]
    fn the_first_step_gets_the_plan_of_the_work_and_a_correction_goes_on_in_its_session() {
        let work = Work::Plan { file: Path::new("/run/plan.md"), text: String::new(), check: None };
        assert_eq!(step_env(None, &work), [("PLAN", OsStr::new("/run/plan.md"))]);
        assert_eq!(step_env(Some("s"), &work), [("SESSION_ID", OsStr::new("s"))]);
        assert_eq!(step_env(None, &Work::Alone { check: "make" }), []);
    }
}
