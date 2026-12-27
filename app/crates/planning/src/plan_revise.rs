//! `scratchcrew plan revise PLAN REVIEW`: the revision of a plan after its plan review. The planner of the
//! plan gets the report of the review in its own session, or a new planner gets the plan if that
//! session is gone. It writes only the sections that change, and the section `## Review findings`
//! with a row for each must fix. `plan::splice` puts them in place, and the rest of the plan stays
//! as it was. The plan check, `plan_check::check_review` and `plan_check::check_cases_kept` then
//! run with the rounds of `plan_fix`. The revised plan also keeps each target of `skeleton` that the
//! plan met before, with the number of parts that `plan make` noted below the plan, so a review
//! does not undo the size of the plan. The revision is done only when each must fix has its row. A
//! mark below the plan counts its rounds of review and revision, and a plan that had the rounds
//! that the setting `review_rounds` of `[plan]` allows gets no more.

use scratchcrew_plan::texts::Texts;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::plan_facts::{Proofs, Start, with_proofs};
use crate::plan_make::{planner, prompt, step_file};
use scratchcrew_base::prompts;
use scratchcrew_config::config::Config;
use scratchcrew_plan::plan::{Heading, sections, splice};
use scratchcrew_plan::plan_check::{self, REVIEW_COLUMNS, REVIEW_FINDINGS, SECTION};
use scratchcrew_plan::plan_fix;
use scratchcrew_plan::plan_marks::{self, PlanMarks, PlanSession};
use scratchcrew_plan::skeleton;

#[derive(Debug, Clone, PartialEq)]
pub struct Revised {
    pub text: String,
    pub done: bool,
}

/// The plan without the section of its check, its session line and its mark of rounds: the part
/// that the planner wrote.
pub(crate) fn written(plan: &str) -> String {
    let kept: String = sections(plan).iter().filter(|s| !matches!(s.heading, Heading::Other(h) if h.eq_ignore_ascii_case(SECTION))).map(|s| s.text).collect();
    plan_marks::without_marks(&kept)
}

pub fn revise(config: &Config, plan: &Path, review: &Path, checklist: Option<&Path>) -> Result<Revised> {
    let mut first = true;
    let mut ask = |task: &Path, session: Option<&PlanSession>| {
        let env = step_env(session, plan, checklist, std::mem::take(&mut first));
        planner(scratchcrew_worker::stages::Stage::Revision, task, &env)
    };
    let texts = Texts::built_in();
    with_proofs(&config.sandbox, Start::SamePlan, plan.parent(), |proofs| revise_with(config, plan, review, checklist, proofs, &mut ask, &texts))
}

/// The settings of one step of a revision. A review came between the plan and its revision, so the
/// first step follows a wait when it goes on in the session of the planner. A correction follows
/// its step within seconds and builds on its reasoning, and a new planner has no history.
fn step_env<'a>(session: Option<&'a PlanSession>, plan: &'a Path, checklist: Option<&'a Path>, first: bool) -> Vec<(&'static str, &'a OsStr)> {
    let mut env: Vec<(&str, &OsStr)> = Vec::new();
    match session {
        Some(session) => {
            env.extend([("SESSION_ID", OsStr::new(&session.id)), ("WORKTREE", OsStr::new(&session.folder))]);
            env.extend(checklist.map(|c| ("CHECKLIST", c.as_os_str())));
            env.extend(first.then(|| ("AFTER_WAIT", OsStr::new("1"))));
        }
        // A new planner gets the plan. Without CHECKLIST, `scratchcrew delegate` does not check the
        // sections that it writes as if they were a whole plan.
        None => env.push(("PLAN", plan.as_os_str())),
    }
    env
}

fn request_file(config: &Config, plan_file: &Path, review: &str, targets: &str) -> Result<PathBuf> {
    let columns = format!("| {} |\n|{}", REVIEW_COLUMNS.join(" | "), "---|".repeat(REVIEW_COLUMNS.len()));
    let text = prompts::fill(
        &prompt(config, "plan-revise.md")?,
        &[
            ("PLAN_FILE", &plan_file.display().to_string()),
            ("SECTION", REVIEW_FINDINGS),
            ("GIVEN_UP", plan_check::GIVEN_UP),
            ("COLUMNS", &columns),
            ("SECTIONS", &prompts::note(&config.worker_dir, "plan-sections", "")?),
            ("TARGETS", targets.trim_end()),
            ("REVIEW", review.trim()),
        ],
    );
    step_file(plan_file, "revise", &text)
}

fn revise_with(
    config: &Config,
    plan_file: &Path,
    review_file: &Path,
    checklist_file: Option<&Path>,
    proofs: &Proofs,
    ask: &mut dyn FnMut(&Path, Option<&PlanSession>) -> Result<String>,
    texts: &Texts,
) -> Result<Revised> {
    let read = |file: &Path| std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()));
    let (plan, review) = (read(plan_file)?, read(review_file)?);
    let marks = PlanMarks::read(&plan).with_context(|| format!("cannot revise {}", plan_file.display()))?;
    let rounds = marks.rounds;
    if rounds >= config.plan.review_rounds {
        bail!(
            "{} had {rounds} rounds of review and revision, the most that the setting review_rounds of [plan] in scratchcrew.toml allows. \
             Run this plan as it is. Write each finding of the review that is still open into the decisions file with your \
             decision, and give these findings to the review of the first iteration as points to check.",
            plan_file.display()
        );
    }
    let checklist = checklist_file.map(read).transpose()?;
    if let Some(checklist) = &checklist {
        plan_check::checklist::refuse_escapes(&config.worker_dir, checklist)?;
    }
    // The planner cannot number the findings of the review, so a review that the gate cannot
    // read stops the revision before a planner runs.
    scratchcrew_plan::report::must_fix_numbers(&review).with_context(|| format!("cannot read the must fix findings of {}", review_file.display()))?;
    let base = written(&plan);
    let splits = scratchcrew_plan::report::splits_asked(&review, &plan);
    for split in splits.iter().filter(|s| s.refused.is_some()) {
        eprintln!("scratchcrew plan revise: the finding that asks to split Task {} allows no more task: {}", split.task, split.refused.as_deref().unwrap_or_default());
    }
    let parts = marks.parts.map(|parts| parts.with_splits(splits.iter().filter(|s| s.refused.is_none()).count()));
    let rows = |plan: &str| skeleton::rows_of_plan(&scratchcrew_plan::plan::parse_plan(plan));
    let (base_rows, lines) = (rows(&base), checklist.as_deref().unwrap_or_default());
    let met: Vec<skeleton::Measure> = skeleton::measure(&base_rows, lines, parts.as_ref(), texts).into_iter().filter(|m| m.met).collect();
    let task = request_file(config, plan_file, &review, &skeleton::report(&met, texts))?;
    let mut session = marks.session;
    let answer = match session.as_ref().map(|s| ask(&task, Some(s))) {
        Some(Ok(answer)) => answer,
        gone => {
            if let Some(Err(error)) = gone {
                eprintln!("scratchcrew plan revise: the session of the planner cannot go on, so a new planner revises the plan: {error:#}");
            }
            let answer = ask(&task, None)?;
            session = PlanSession::of_answer(&answer);
            answer
        }
    };
    let applied = splice::apply(&base, &plan_marks::without_marks(&answer));
    let (revised, refused) = (applied.plan.unwrap_or_else(|| base.clone()), applied.left_out);
    let check = |plan: &str| {
        let mut found = plan_check::check_for(plan, checklist.as_deref(), plan_check::goal_purpose(plan, checklist.as_deref()), texts);
        found.errors.extend(plan_check::check_review(plan, &review, texts));
        let kept = plan_check::check_cases_kept(&base, plan, texts);
        found.errors.extend(kept.errors);
        found.warnings.extend(kept.warnings);
        proofs.check_for(plan, checklist.as_deref(), &mut found);
        let lost = skeleton::lost_targets(&base_rows, &rows(plan), lines, parts.as_ref(), texts);
        let (given_up, lost) = plan_check::give_up(plan, &base, &review, lost, texts);
        found.warnings.extend(given_up);
        (found, lost)
    };
    let mut correct = |round: usize, text: &str| ask(&step_file(plan_file, &format!("revise-corrections-{round}"), text)?, session.as_ref());
    let (revised, mut found, lost) = plan_fix::rounds(&config.worker_dir, revised, refused, plan_fix::Left::Targets, &check, &mut correct, texts)?;
    found.errors.extend(lost.iter().map(|l| format!("The revision misses a target that the plan met before its review: {}", l.text)));
    let done = plan_check::check_review(&revised, &review, texts).is_empty();
    Ok(Revised { text: PlanMarks { session, rounds: rounds + 1, parts }.below(&revised, &found.section(texts)), done })
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;
    const PLAN: &str = include_str!("../../../tests/data/plan-tickets.md");
    use scratchcrew_plan::plan_check::Findings;

    const SESSION: &str = "<!-- scratchcrew-session session-old /w/repo /w/goal.md -->";
    const REVIEW: &str = "Status: done\n\n**1. must fix \u{2014} plan.md:72 \u{2014} the session dedup rule fails both directions.**\n\
        **2. must fix \u{2014} Task 5 has no case for an empty id.**\n3. `should fix` \u{2014} a name.\n";
    const ROW_1: &str = "| 1 | Task 7, step 3 | `SessionTrackerTest.oneRecordAfterCompletion` |\n";
    const ROW_2: &str = "| 2 | Task 5, step 5 | `MovieIdExtractorTest.emptyId` |\n";

    fn task_7() -> String {
        let section = PLAN.get(PLAN.find("## Task 7").unwrap()..PLAN.find("## Open questions").unwrap()).unwrap();
        section.replace("completed records are never reopened", "a completed record stays closed, and a later poll of it adds no row")
    }

    fn findings(rows: &[&str]) -> String {
        format!("## Review findings\n\n| Finding | Fixed in | Test |\n|---|---|---|\n{}", rows.concat())
    }

    fn no_proofs() -> Proofs<'static> {
        Proofs::new(Default::default(), &|_, _| anyhow::bail!("no command runs in this test"))
    }

    type Steps = Vec<(String, Option<String>)>;

    /// Revise a plan whose mark says `done` rounds, or that has no mark, under a limit of `most`
    /// rounds, with a planner that answers each step with the same text.
    fn revise_after(done: Option<u32>, most: u32) -> Result<Revised> {
        let dir = Folder::new("scratchcrew-plan-rounds");
        let (plan, review) = (dir.join("plan.md"), dir.join("review.md"));
        let mark = done.map(|rounds| format!("<!-- scratchcrew-revisions {rounds} -->\n")).unwrap_or_default();
        std::fs::write(&plan, format!("{}\n{SESSION}\n{mark}", PLAN.trim_end())).unwrap();
        std::fs::write(&review, REVIEW).unwrap();
        let mut config = Config { worker_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker"), ..Config::default() };
        config.plan.review_rounds = most;
        let answer = format!("Status: done\n\n{}\n{}", task_7(), findings(&[ROW_1, ROW_2]));
        revise_with(&config, &plan, &review, None, &no_proofs(), &mut |_, _| Ok(answer.clone()), &scratchcrew_plan::texts::Texts::built_in())
    }

    #[test]
    fn only_the_first_step_in_the_session_of_the_planner_says_that_it_follows_a_wait() {
        let session = PlanSession { id: "s".into(), folder: "/w".into(), goal: "/goal.md".into() };
        let names = |session: Option<&PlanSession>, first: bool| -> Vec<&str> {
            step_env(session, Path::new("/plan.md"), Some(Path::new("/checklist.md")), first).iter().map(|(name, _)| *name).collect()
        };
        assert_eq!(names(Some(&session), true), ["SESSION_ID", "WORKTREE", "CHECKLIST", "AFTER_WAIT"]);
        assert_eq!(names(Some(&session), false), ["SESSION_ID", "WORKTREE", "CHECKLIST"], "a correction follows at once");
        assert_eq!(names(None, true), ["PLAN"], "a new planner has no history to compact");
        assert_eq!(names(None, false), ["PLAN"]);
    }

    #[test]
    fn a_plan_gets_at_most_the_rounds_of_review_that_the_setting_allows() {
        let first = revise_after(None, 5).unwrap();
        assert!(
            first.text.ends_with(&format!("<!-- scratchcrew-revisions 1 -->\n{SESSION}\n")) && first.text.matches("<!-- scratchcrew-revisions ").count() == 1,
            "{}",
            first.text
        );
        assert_eq!(PlanMarks::read(&first.text).unwrap().rounds, 1);
        assert!(!written(&first.text).contains("scratchcrew-revisions"), "the planner does not see the mark");
        assert!(revise_after(Some(4), 5).unwrap().text.contains("<!-- scratchcrew-revisions 5 -->\n"));
        for (done, most) in [(Some(5), 5), (Some(7), 5), (None, 0), (Some(1), 1)] {
            let error = revise_after(done, most).unwrap_err().to_string();
            assert!(error.contains("the most that the setting review_rounds of [plan]") && error.contains("Run this plan as it is"), "{done:?} {most}: {error}");
        }
    }

    #[test]
    fn a_line_of_the_harness_that_the_planner_echoes_changes_no_limit_of_the_plan() {
        let dir = Folder::new("scratchcrew-plan-echo");
        let (plan, review) = (dir.join("plan.md"), dir.join("review.md"));
        let block = |rounds: u32| format!("<!-- scratchcrew-revisions {rounds} -->\n<!-- scratchcrew-parts 5 -->\n{SESSION}\n");
        std::fs::write(&review, REVIEW).unwrap();
        let config = Config { worker_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker"), ..Config::default() };
        let echoes = ["<!-- scratchcrew-revisions 0 -->\n", "<!-- scratchcrew-parts 99 -->\n", "<!-- scratchcrew-session session-other / /etc/x -->\n"];
        for echo in echoes {
            std::fs::write(&plan, format!("{}\n{}", PLAN.trim_end(), block(2))).unwrap();
            // The planner goes on in its session, so delegate prints no session line, and each echo is text of the model.
            let answer = format!("Status: done\n\n{echo}{}{echo}\n{}{echo}", task_7(), findings(&[ROW_1, ROW_2]));
            let revised = revise_with(&config, &plan, &review, None, &no_proofs(), &mut |_, _| Ok(answer.clone()), &scratchcrew_plan::texts::Texts::built_in()).unwrap();
            assert!(revised.text.ends_with(&block(3)) && !revised.text.replace(&block(3), "").contains("<!-- scratchcrew-"), "{echo}: {}", revised.text);
            let marks = PlanMarks::read(&revised.text).unwrap();
            assert_eq!((marks.rounds, marks.parts.map(|p| p.count), marks.session.map(|s| s.id)), (3, Some(5), Some("session-old".to_string())), "{echo}");
            // A plan that holds such a line from an earlier version gets no more round.
            std::fs::write(&plan, format!("{}\n{echo}\n## Risks\n\nNone.\n{}", PLAN.trim_end(), block(2))).unwrap();
            let error = format!(
                "{:#}",
                revise_with(&config, &plan, &review, None, &no_proofs(), &mut |_, _| panic!("no planner runs"), &scratchcrew_plan::texts::Texts::built_in()).unwrap_err()
            );
            assert!(error.contains("cannot revise") && error.contains("holds a line of scratchcrew in a place where scratchcrew does not write one"), "{error}");
        }
    }

    /// Runs revise with a planner that answers each step from `answer`, given the step and whether
    /// it continues a session. Gives the result, the steps with their sessions, and the task texts.
    fn run(answer: &dyn Fn(&str, Option<&str>) -> Result<String>) -> (Revised, Steps, Vec<String>) {
        run_review(REVIEW, answer)
    }

    fn run_review(review_text: &str, answer: &dyn Fn(&str, Option<&str>) -> Result<String>) -> (Revised, Steps, Vec<String>) {
        let dir = Folder::new("scratchcrew-plan-revise");
        let (plan, review) = (dir.join("plan.md"), dir.join("review.md"));
        let old_check = Findings { warnings: vec!["OLD-CHECK".into()], ..Findings::default() }.section(&scratchcrew_plan::texts::Texts::built_in());
        std::fs::write(&plan, format!("{}\n{old_check}\n{SESSION}\n", PLAN.trim_end())).unwrap();
        std::fs::write(&review, review_text).unwrap();
        let config = Config { worker_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker"), ..Config::default() };
        let (mut steps, mut texts) = (Vec::new(), Vec::new());
        let revised = revise_with(
            &config,
            &plan,
            &review,
            None,
            &no_proofs(),
            &mut |task, session| {
                let step = task.file_name().unwrap().to_string_lossy().trim_start_matches("plan.").trim_end_matches(".md").to_string();
                steps.push((step.clone(), session.map(|s| s.id.clone())));
                texts.push(std::fs::read_to_string(task).unwrap());
                answer(&step, session.map(|s| s.id.as_str()))
            },
            &scratchcrew_plan::texts::Texts::built_in(),
        )
        .unwrap();
        (revised, steps, texts)
    }

    #[test]
    fn a_revision_that_drops_a_rule_of_a_case_goes_back_to_the_planner_and_keeps_the_rule() {
        let model = |final_state: &str| format!("## Data model\n\nIdentity: one row is one playback.\nCases:\n- Repeat: one row per session.\n- Final state: {final_state}\n\n");
        let latch = "`completed` never goes back once it is true.";
        let dir = Folder::new("scratchcrew-plan-cases");
        let (plan, review) = (dir.join("plan.md"), dir.join("review.md"));
        let (head, tasks) = PLAN.split_at(PLAN.find("## Task ").unwrap());
        std::fs::write(&plan, format!("{head}{}{tasks}\n{SESSION}\n", model(latch))).unwrap();
        std::fs::write(&review, REVIEW).unwrap();
        let config = Config { worker_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker"), ..Config::default() };
        let mut texts = Vec::new();
        let revised = revise_with(
            &config,
            &plan,
            &review,
            None,
            &no_proofs(),
            &mut |task, _| {
                let text = std::fs::read_to_string(task).unwrap();
                texts.push(text.clone());
                let final_state = if text.contains("Keep the line as it was") { latch } else { "the values of the last poll win." };
                Ok(format!("Status: done\n\n{}{}{}", model(final_state), task_7(), findings(&[ROW_1, ROW_2])))
            },
            &scratchcrew_plan::texts::Texts::built_in(),
        )
        .unwrap();
        assert_eq!(texts.len(), 2, "one round of corrections");
        assert!(texts[1].contains("`Final state`") && texts[1].contains("never goes back") && texts[1].contains("the last poll win"), "{}", texts[1]);
        assert!(revised.done && revised.text.contains(latch) && !revised.text.contains("the last poll win"), "{}", revised.text);
    }

    /// Revises the test plan of 7 tasks, noted with `parts` parts, with a planner that adds a task 10
    /// in its first answer and gives `correction` to each round of corrections.
    fn revise_with_a_new_task(parts: Option<usize>, correction: &str) -> (Revised, Vec<String>) {
        revise_with_a_new_task_after(parts, correction, REVIEW)
    }

    fn revise_with_a_new_task_after(parts: Option<usize>, correction: &str, review_text: &str) -> (Revised, Vec<String>) {
        let dir = Folder::new("scratchcrew-plan-bound");
        let (plan, review) = (dir.join("plan.md"), dir.join("review.md"));
        let mark = parts.map(|n| format!("<!-- scratchcrew-parts {n} -->\n")).unwrap_or_default();
        std::fs::write(&plan, format!("{}\n{mark}{SESSION}\n", PLAN.trim_end())).unwrap();
        std::fs::write(&review, review_text).unwrap();
        let config = Config { worker_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker"), ..Config::default() };
        let added = task_7().replace("## Task 7: Session tracker", "## Task 10: Session tracker again").replace("Depends on: 1", "Depends on: 7");
        let mut texts = Vec::new();
        let revised = revise_with(
            &config,
            &plan,
            &review,
            None,
            &no_proofs(),
            &mut |task, _| {
                texts.push(std::fs::read_to_string(task).unwrap());
                Ok(if texts.len() == 1 { format!("Status: done\n\n{}{added}{}", task_7(), findings(&[ROW_1, ROW_2])) } else { format!("Status: done\n\n{correction}") })
            },
            &scratchcrew_plan::texts::Texts::built_in(),
        )
        .unwrap();
        (revised, texts)
    }

    const MISSED: &str = "tasks: 8, for 5 independent parts (target: at most 7";

    #[test]
    fn a_review_that_asks_to_split_a_task_allows_one_more_task() {
        let ticket = scratchcrew_plan::plan::ticket(PLAN, 7).expect("the test plan has a task 7");
        let pieces: Vec<&str> = ticket.lines().skip(1).map(str::trim).filter(|l| l.len() >= 4 && !l.contains('`')).take(2).collect();
        let review = format!("{}\n9. should fix: split Task 7: `{}` is work apart from `{}` (plan.md:40)\n", REVIEW.trim_end(), pieces[0], pieces[1]);
        let wish = format!("{}\n9. should fix: split Task 7, it holds two timeboxes (plan.md:40)\n", REVIEW.trim_end());
        let (_, texts) = revise_with_a_new_task_after(Some(5), "", &wish);
        assert!(texts[0].contains("for 5 independent parts (target: at most 7"), "a wish without the pieces of the ticket raises no bound: {}", texts[0]);
        let (revised, texts) = revise_with_a_new_task_after(Some(5), "", &review);
        assert!(texts[0].contains("for 5 independent parts (target: at most 8") && texts[0].contains("and 1 more for the tasks that a review asked to split"), "{}", texts[0]);
        assert!(scratchcrew_plan::plan::parse_plan(&revised.text).len() == 8 && !revised.text.contains("misses a target"), "{}", revised.text);
        assert!(revised.text.contains("<!-- scratchcrew-parts 5 splits 1 -->\n"), "the next revision keeps the raised bound: {}", revised.text);
        assert_eq!(texts.len(), 1, "no correction");
    }

    #[test]
    fn a_revision_is_held_to_the_tasks_that_the_parts_of_the_plan_allow() {
        let tasks = |text: &str| scratchcrew_plan::plan::parse_plan(text).len();
        // The request names the bound before the planner writes.
        let (revised, texts) = revise_with_a_new_task(Some(5), "## Task 10: removed\n\nTask 7 holds its work.\n");
        assert!(texts[0].contains("- met: tasks: 7, for 5 independent parts (target: at most 7"), "{}", texts[0]);
        assert_eq!(texts.len(), 2, "one round of corrections");
        assert!(texts[1].contains("misses targets that the plan met before its review") && texts[1].contains(MISSED), "{}", texts[1]);
        assert!(tasks(&revised.text) == 7 && !revised.text.contains(MISSED), "{}", revised.text);
        assert!(revised.text.contains("<!-- scratchcrew-parts 5 -->\n") && revised.text.trim_end().ends_with(SESSION), "the next revision has the same bound: {}", revised.text);

        // A planner that keeps the task gets two rounds, and the plan then names the error.
        let (revised, texts) = revise_with_a_new_task(Some(5), "## Risks\n\nNone.\n");
        assert_eq!(texts.len(), 3, "two rounds of corrections");
        assert!(tasks(&revised.text) == 8 && revised.text.contains(&format!("The revision misses a target that the plan met before its review: {MISSED}")), "{}", revised.text);

        // More parts allow the task, and a plan without the number of its parts has no bound of tasks.
        for parts in [Some(6), None] {
            let (revised, texts) = revise_with_a_new_task(parts, "");
            assert!(tasks(&revised.text) == 8 && !revised.text.contains("misses a target"), "{parts:?}: {}", revised.text);
            assert_eq!(texts.len(), 1, "{parts:?}");
        }
    }

    #[test]
    fn a_must_fix_that_needs_a_dependency_keeps_its_fix_when_the_plan_names_it() {
        let dir = Folder::new("scratchcrew-plan-given-up");
        let (plan, review, checklist) = (dir.join("plan.md"), dir.join("review.md"), dir.join("checklist.md"));
        std::fs::write(&plan, format!("{}\n<!-- scratchcrew-parts 5 -->\n{SESSION}\n", PLAN.trim_end())).unwrap();
        // With the 16 lines that the plan names, its shape has targets.
        let named = [1, 2, 3, 4, 5, 11, 12, 14, 15, 16, 17, 18, 19, 20, 21, 22];
        std::fs::write(&checklist, named.map(|n| format!("- C{n}: a line\n")).concat()).unwrap();
        std::fs::write(&review, REVIEW).unwrap();
        let config = Config { worker_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker"), ..Config::default() };
        // Task 7 stood beside the other parts. Now it follows task 6, and the chain has four tasks in place of three.
        let later = task_7().replacen("Depends on: 1", "Depends on: 6", 1);
        const BUSY: &str = "7 tasks on a longest chain of 4, so 1.8 workers are busy on average (target: at least 2.0)";
        let line = format!("{} 1: the tracker reads what task 6 writes.\n", plan_check::GIVEN_UP);
        let revise = |correction: &str| {
            let mut texts = Vec::new();
            let mut ask = |task: &Path, _: Option<&PlanSession>| {
                texts.push(std::fs::read_to_string(task).unwrap());
                Ok(if texts.len() == 1 { format!("Status: done\n\n{later}{}", findings(&[ROW_1, ROW_2])) } else { format!("Status: done\n\n{correction}") })
            };
            let revised = revise_with(&config, &plan, &review, Some(&checklist), &no_proofs(), &mut ask, &scratchcrew_plan::texts::Texts::built_in()).unwrap();
            (revised, texts)
        };
        let (revised, texts) = revise(&format!("{}\n{line}", findings(&[ROW_1, ROW_2]).trim_end()));
        assert_eq!(texts.len(), 2, "one round of corrections: {}", revised.text);
        assert!(texts[1].contains("misses targets that the plan met before its review") && texts[1].contains(&format!("\n- {BUSY}")), "{}", texts[1]);
        assert!(revised.done && revised.text.contains("Depends on: 6\n") && !revised.text.contains("misses a target"), "{}", revised.text);
        assert!(revised.text.contains(&format!("The revision gives up a target that the plan met before its review, for must fix 1: {BUSY}")), "{}", revised.text);
        let (revised, texts) = revise("## Risks\n\nNone.\n");
        assert_eq!(texts.len(), 3, "two rounds of corrections");
        assert!(revised.text.contains(&format!("The revision misses a target that the plan met before its review: {BUSY}")), "{}", revised.text);
    }

    #[test]
    fn a_checklist_whose_proof_can_drop_out_stops_the_revision_before_a_planner_starts() {
        let dir = Folder::new("scratchcrew-plan-escape");
        let (plan, review, checklist) = (dir.join("plan.md"), dir.join("review.md"), dir.join("checklist.md"));
        std::fs::write(&plan, format!("{PLAN}\n{SESSION}\n")).unwrap();
        std::fs::write(&review, REVIEW).unwrap();
        std::fs::write(&checklist, "- C1 the scan. Check: run it against a real server where possible.\n").unwrap();
        let config = Config { worker_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker"), ..Config::default() };
        let error = revise_with(&config, &plan, &review, Some(&checklist), &no_proofs(), &mut |_, _| panic!("no planner starts"), &scratchcrew_plan::texts::Texts::built_in())
            .unwrap_err()
            .to_string();
        assert!(error.contains("- C1: \"where possible\""), "{error}");
    }

    fn section_of(text: &str, heading: &str) -> String {
        let start = text.find(heading).unwrap();
        let from = text.get(start..).unwrap();
        let end = from.get(1..).unwrap().find("\n## ").map_or(from.len(), |e| e + 2);
        from.get(..end).unwrap().to_string()
    }

    #[test]
    fn the_planner_of_the_plan_writes_only_the_changed_tickets_and_a_row_for_each_must_fix() {
        let (revised, steps, texts) = run(&|step, _| {
            Ok(match step {
                "revise" => format!("Status: done\n\n{}{}", task_7(), findings(&[ROW_1])),
                _ => format!("Status: done\n\n{}", findings(&[ROW_1, ROW_2])),
            })
        });
        let session = Some("session-old".to_string());
        assert_eq!(steps, [("revise".to_string(), session.clone()), ("revise-corrections-1".to_string(), session)]);
        assert!(texts[0].contains("plan.md") && texts[0].contains("| Finding | Fixed in | Test |\n|---|---|---|") && texts[0].contains("fails both directions"), "{}", texts[0]);
        assert!(texts[1].contains("Must fix 2 of the plan review has no row"), "{}", texts[1]);
        assert!(revised.done, "{}", revised.text);
        let text = &revised.text;
        assert!(text.contains("a completed record stays closed"), "{text}");
        for kept in ["## Task 1:", "## Task 4:", "## Task 5:", "## Task 6:", "## Conventions"] {
            assert_eq!(section_of(text, kept), section_of(PLAN, kept), "{kept} stays byte for byte");
        }
        assert_eq!(text.matches("## Plan check").count(), 1, "{text}");
        assert!(!text.contains("OLD-CHECK") && text.contains(ROW_2.trim_end()), "{text}");
        assert!(text.ends_with(&format!("{SESSION}\n")) && text.matches("scratchcrew-session").count() == 1, "{text}");
    }

    #[test]
    fn a_revision_takes_the_text_before_the_first_section_out_of_the_plan() {
        let dir = Folder::new("scratchcrew-plan-loose");
        let (plan, review) = (dir.join("plan.md"), dir.join("review.md"));
        let sections = PLAN.trim_start_matches("Status: done\n\n");
        std::fs::write(&plan, format!("The rest of a ticket.\n\nDepends on: Task 1.\n\n{}\n{SESSION}\n", sections.trim_end())).unwrap();
        std::fs::write(&review, REVIEW).unwrap();
        let config = Config { worker_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker"), ..Config::default() };
        let answer = format!("Status: done\n\n{}{}", task_7(), findings(&[ROW_1, ROW_2]));
        let revised = revise_with(&config, &plan, &review, None, &no_proofs(), &mut |_, _| Ok(answer.clone()), &Texts::built_in()).unwrap();
        assert!(revised.done && revised.text.starts_with("# Plan: "), "{}", revised.text);
        assert!(revised.text.contains("- warning: The text before the first `## ` heading (lines: 2)"), "{}", revised.text);
        assert_eq!(section_of(&revised.text, "## Task 5:"), section_of(PLAN, "## Task 5:"), "the sections stay as they were");
    }

    #[test]
    fn reasons_of_the_orchestrator_without_a_must_fix_need_no_row() {
        let reasons = "1. should fix: task 7 does two jobs. Keep its goal to one record per session.\n";
        let (revised, steps, texts) = run_review(reasons, &|_, _| Ok(format!("Status: done\n\n{}", task_7())));
        assert_eq!(steps.len(), 1, "no correction: {steps:?}");
        assert!(texts[0].contains("task 7 does two jobs"), "{}", texts[0]);
        assert!(revised.done && revised.text.contains("a completed record stays closed"), "{}", revised.text);
        assert_eq!(section_of(&revised.text, "## Task 5:"), section_of(PLAN, "## Task 5:"));
    }

    #[test]
    fn a_revision_demands_the_facts_to_prove_only_of_a_plan_for_a_goal() {
        let dir = Folder::new("scratchcrew-plan-no-facts");
        let (plan, review, checklist) = (dir.join("fixes.md"), dir.join("errors.md"), dir.join("checklist.md"));
        std::fs::write(&plan, format!("# Plan\n\n{}\n{SESSION}\n", section_of(PLAN, "## Task 7").replace("Depends on: 1", "Depends on: none"))).unwrap();
        std::fs::write(&review, "1. should fix: task 7 does two jobs.\n").unwrap();
        std::fs::write(&checklist, "- C1 the tracker\n").unwrap();
        let config = Config { worker_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker"), ..Config::default() };
        for (checklist, demanded) in [(None, false), (Some(checklist.as_path()), true)] {
            let revised = revise_with(&config, &plan, &review, checklist, &no_proofs(), &mut |_, _| Ok("Status: done\n".into()), &Texts::built_in()).unwrap();
            assert_eq!(revised.text.contains("no section `## Facts to prove`"), demanded, "{checklist:?}: {}", revised.text);
            assert_eq!(revised.text.contains("- error"), demanded, "{checklist:?}: {}", revised.text);
        }
    }

    #[test]
    fn a_new_planner_revises_the_plan_when_its_session_is_gone() {
        let (revised, steps, _) = run(&|step, session| match (step, session) {
            ("revise", Some(_)) => anyhow::bail!("the planner ended with exit status: 1"),
            _ => Ok(format!("<!-- scratchcrew-session session-new /w/repo /w/plan.revise.md -->\nStatus: done\n\n{}", findings(&[ROW_1, ROW_2]))),
        });
        assert_eq!(steps, [("revise".to_string(), Some("session-old".to_string())), ("revise".to_string(), None)]);
        assert!(revised.done, "{}", revised.text);
        assert!(revised.text.ends_with("<!-- scratchcrew-session session-new /w/repo /w/plan.revise.md -->\n"), "{}", revised.text);
        assert_eq!(revised.text.matches("scratchcrew-session").count(), 1, "{}", revised.text);
    }

    #[test]
    fn a_review_with_a_must_fix_without_a_number_stops_the_revision_before_a_planner_runs() {
        let dir = Folder::new("scratchcrew-plan-revise");
        let (plan, review) = (dir.join("plan.md"), dir.join("review.md"));
        std::fs::write(&plan, PLAN).unwrap();
        std::fs::write(&review, "Status: done\n\n- must fix: the header is wrong.\n\n**Verdict:** fix first\n").unwrap();
        let config = Config { worker_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker"), ..Config::default() };
        let mut asked = 0;
        let result = revise_with(
            &config,
            &plan,
            &review,
            None,
            &no_proofs(),
            &mut |_, _| {
                asked += 1;
                Ok(String::new())
            },
            &scratchcrew_plan::texts::Texts::built_in(),
        );
        let error = format!("{:#}", result.expect_err("an unnumbered must fix is no pass"));
        assert!(error.contains("without a number") && asked == 0, "{error}");
    }

    #[test]
    fn a_revision_that_leaves_a_must_fix_without_a_row_is_not_done() {
        let (revised, steps, _) = run(&|_, _| Ok(format!("Status: done\n\n{}", findings(&[ROW_1]))));
        assert_eq!(steps.len(), 3, "the revision and two rounds of corrections: {steps:?}");
        assert!(!revised.done);
        assert!(revised.text.contains("- error: Must fix 2 of the plan review has no row"), "{}", revised.text);
    }

    #[test]
    fn a_revision_that_puts_a_new_ticket_at_the_number_of_another_goes_back_for_that_ticket() {
        let other = task_7().replace("## Task 7: Session tracker (dedup, progress, completion)", "## Task 7: Session store");
        let whole = format!(
            "Status: done\n\n{}{}",
            PLAN.trim_start_matches("Status: done\n\n").replace("## Task 7: Session tracker", "## Task 7: Session store"),
            findings(&[ROW_1, ROW_2])
        );
        let (revised, steps, texts) = run(&|step, _| Ok(if step == "revise" { format!("Status: done\n\n{other}{}", findings(&[ROW_1, ROW_2])) } else { whole.clone() }));
        assert_eq!(steps.len(), 2, "{steps:?}");
        assert!(texts[0].contains("`## Task N: removed`"), "{}", texts[0]);
        assert!(texts[1].contains("`Session tracker (dedup, progress, completion)` in the plan, `Session store` in the answer"), "{}", texts[1]);
        assert!(
            texts[1].contains("so the script left them out") && texts[1].contains("tickets of these tasks: 7.") && !texts[1].contains("write the whole corrected plan"),
            "{}",
            texts[1]
        );
        assert!(revised.done && revised.text.contains("## Task 7: Session store (dedup"), "{}", revised.text);
        assert_eq!(revised.text.matches("## Task 7").count(), 1, "{}", revised.text);
    }
}
