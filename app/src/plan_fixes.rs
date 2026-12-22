//! `scratchcrew plan fixes REPORT --plan PLAN`: the plan for a small set of review findings. A planner needs
//! many minutes to turn a few findings into tasks with a base and a join, and a worker fixes them
//! in one session in a fraction of that. This module owns the rule for when one worker gets the
//! findings without a planner, and it writes that plan of one task from
//! `worker/prompts/fix-ticket.md`. `scratchcrew run` runs it like any plan: the check, the merge and
//! the task review stay the same. A larger set of findings goes to the planner, as before.

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::code_marks::{self, Command};
use crate::config::Config;
use crate::plan::{self, PlanRole};
use crate::plan_check::unclear_check;

/// Who turns the findings of a review into work.
#[derive(Debug, PartialEq)]
pub enum Way {
    /// One worker fixes them in one session. The text is the plan of that one task.
    Direct(String),
    /// The planner cuts them into fix tasks. The text says why.
    Planner(String),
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
        Some("the findings name no file of this repository in code marks, so a worker would not know where to start".into())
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

fn fill(template: &str, pairs: &[(&str, &str)]) -> String {
    pairs.iter().fold(template.to_string(), |text, (name, value)| text.replace(name, value))
}

/// The way for the findings of `report` on the work of `plan` in `repository`. `check` replaces
/// the check of the last task of the plan, which proves the whole work.
pub fn fixes(config: &Config, repository: &Path, report: &Path, plan_file: &Path, check: Option<&str>) -> Result<Way> {
    let read = |file: &Path| std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()));
    let (review, plan_text) = (read(report)?, read(plan_file)?);
    let findings = crate::report::findings(&review);
    if findings == 0 {
        bail!("{} names no `must fix` and no `should fix` finding, so there is nothing to fix", report.display());
    }
    let files = named_files(&review, repository);
    if let Some(why) = planner_needed(findings, files.len(), config.review.direct_fixes) {
        return Ok(Way::Planner(why));
    }
    let tasks = plan::parse_plan(&plan_text);
    let check = match check {
        Some(check) => check.to_string(),
        None => {
            let Some(last) = tasks.iter().rev().find(|task| task.check != Command::Missing) else {
                bail!("{} has no task with a `Check:`, so give the command that proves the work with --check", plan_file.display());
            };
            let unclear = || format!("{}: {} Or give the command that proves the work with --check.", plan_file.display(), unclear_check(last).unwrap_or_default());
            last.check.given().map(String::from).with_context(unclear)?
        }
    };
    let full = |file: &Path| file.canonicalize().unwrap_or_else(|_| file.to_path_buf()).display().to_string();
    let listed: Vec<String> = files.iter().map(|file| format!("`{file}`")).collect();
    let template = crate::plan_make::prompt(config, "fix-ticket.md")?;
    let pairs = [
        ("{SHARED}", plan::shared_sections(&plan_text)),
        ("{MINUTES}", PlanRole::Senior.minutes().to_string()),
        ("{REPORT}", full(report)),
        ("{PLAN}", full(plan_file)),
        ("{FILES}", listed.join(", ")),
        ("{CHECK}", code_marks::wrap(&check)),
    ];
    let pairs: Vec<(&str, &str)> = pairs.iter().map(|(name, value)| (*name, value.as_str())).collect();
    Ok(Way::Direct(fill(&template, &pairs)))
}

#[cfg(test)]
mod tests {
    use super::*;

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

    const PLAN: &str = "# Plan\n\n## Specification\n\n`SPEC.md`\n\n## Conventions\n\nServices: none\n\n## Chosen values\n\nnone\n\n## Task 1: Base\n\nRole: senior, about 40 minutes.\nGoal: the build.\n\
        Read first: `SPEC.md`\nConstraints: none\nAcceptance criteria:\n1. The build runs.\nCheck: `make build`\nDepends on: none\n\n## Task 2: End\n\nRole: senior, about 20 minutes.\nGoal: all.\n\
        Read first: `SPEC.md`\nConstraints: none\nAcceptance criteria:\n1. All pass.\nCheck: `make test`\nDepends on: Task 1\n";

    /// Runs `fixes` in a repository with the file `src/a.txt`, with the report text and the most findings.
    fn run(review: &str, most: u32, check: Option<&str>) -> Result<Way> {
        let dir = std::env::temp_dir().join(format!("scratchcrew-plan-fixes-{}", crate::config::random_hex(6)));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.txt"), "a\n").unwrap();
        let (report, plan) = (dir.join("review.md"), dir.join("plan.md"));
        std::fs::write(&report, review).unwrap();
        std::fs::write(&plan, PLAN).unwrap();
        let mut config = Config { worker_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../worker"), ..Config::default() };
        config.review.direct_fixes = most;
        let way = fixes(&config, &dir, &report, &plan, check);
        std::fs::remove_dir_all(dir).unwrap();
        way
    }

    #[test]
    fn the_plan_of_one_task_passes_the_plan_check_and_holds_the_check_of_the_last_task() {
        let review = "1. `must fix`, `src/a.txt:3`: the line is wrong.\n2. `should fix`, `src/a.txt:9` and `src/gone.txt`: no test.\n3. nit: a name.\n";
        let Way::Direct(plan) = run(review, 6, None).unwrap() else { panic!("two findings go to one worker") };
        let found = crate::plan_check::check(&plan, None);
        assert_eq!(found.errors, Vec::<String>::new(), "{plan}");
        let tasks = plan::parse_plan(&plan);
        assert_eq!(tasks.len(), 1);
        assert_eq!((tasks[0].role.as_str(), tasks[0].check.given()), ("senior", Some("make test")));
        assert!(plan.contains("## Specification\n\n`SPEC.md`") && plan.contains("## Conventions") && !plan.contains("## Chosen values"), "{plan}");
        assert!(plan.contains("the findings name: `src/a.txt`\n"), "only the files that exist: {plan}");
        assert!(!plan.contains('{'), "no placeholder is left: {plan}");
        let Way::Direct(plan) = run(review, 6, Some("make all")).unwrap() else { panic!() };
        assert_eq!(plan::parse_plan(&plan)[0].check.given(), Some("make all"));
        for command in ["grep -F '`a`' src/a.txt", "echo `date` && test -f src/a.txt", "sh -c 'echo ``x``'"] {
            let Way::Direct(plan) = run(review, 6, Some(command)).unwrap() else { panic!() };
            assert_eq!(plan::parse_plan(&plan)[0].check.given(), Some(command), "{plan}");
        }
    }

    #[test]
    fn a_report_of_many_findings_or_without_a_file_goes_to_the_planner() {
        let many: String = (1..=7).map(|n| format!("{n}. `must fix`, `src/a.txt:{n}`: wrong.\n")).collect();
        assert!(matches!(run(&many, 6, None).unwrap(), Way::Planner(why) if why.contains("7 findings")));
        assert!(matches!(run("1. must fix: the design is wrong.\n", 6, None).unwrap(), Way::Planner(why) if why.contains("no file")));
        assert!(matches!(run("1. `must fix`, `/etc/passwd`: outside.\n", 6, None).unwrap(), Way::Planner(why) if why.contains("no file")));
        assert!(matches!(run("1. `must fix`, `src/a.txt:3`: wrong.\n", 0, None).unwrap(), Way::Planner(why) if why.contains("is 0")));
        assert!(run("All is fine.\n", 6, None).unwrap_err().to_string().contains("nothing to fix"));
    }
}
