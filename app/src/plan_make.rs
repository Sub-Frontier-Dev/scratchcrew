//! `scratchcrew plan make`: a plan in steps, with the shape decided first. The planner writes the
//! skeleton of the plan, a table of its tasks. `skeleton.rs` measures it, and the planner gets the
//! numbers back, for at most two rounds. Then it writes the tickets for that skeleton in the same
//! session, and the plan check runs with a round of corrections, and a second one while it finds
//! errors. A correction asks only for the tickets with errors, and `plan::splice` puts them in
//! place of the old ones. Each step is one call of `scratchcrew delegate planner`. The texts of the steps are prompt files in worker/prompts.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

use crate::config::Config;
use crate::plan::PlanRole;
use crate::plan_facts::{Proofs, with_proofs};
use crate::plan_session::PlanSession;
use crate::stages::{STAGE_VAR, Stage};
use crate::{plan_check, skeleton};

const ROUNDS: usize = 2;

/// One call of the planner in `stage`, with the settings `env`, such as `SESSION_ID`. Gives
/// the report, and fails on an error status. The next step follows within seconds, while the server
/// still holds the prompt cache, so no step sets `RESUME_LATER`: a compaction would save nothing and
/// the planner would lose the reasoning behind the tickets.
pub(crate) fn planner(stage: Stage, task: &Path, env: &[(&str, &OsStr)]) -> Result<String> {
    let mut command = planner_command(&crate::procs::own_program()?, stage, task, env);
    let out = command.stdin(Stdio::null()).stderr(Stdio::inherit()).output().context("cannot start the planner")?;
    let report = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() {
        bail!("the planner ended with {}. Its last report:\n{}", out.status, report.chars().skip(report.chars().count().saturating_sub(2000)).collect::<String>());
    }
    Ok(report)
}

fn planner_command(scratchcrew: &Path, stage: Stage, task: &Path, env: &[(&str, &OsStr)]) -> Command {
    let mut command = crate::delegate::command(scratchcrew, "planner", task);
    command.envs(env.iter().copied()).env_remove("RESUME_LATER").env(STAGE_VAR, stage.name());
    command
}

/// A step file next to the goal, so that the planner can read the folder of the goal.
pub(crate) fn step_file(goal: &Path, name: &str, text: &str) -> Result<PathBuf> {
    let stem = goal.file_stem().and_then(|s| s.to_str()).unwrap_or("goal");
    let file = goal.with_file_name(format!("{stem}.{name}.md"));
    std::fs::write(&file, text).with_context(|| format!("cannot write {}", file.display()))?;
    Ok(file)
}

pub(crate) fn prompt(config: &Config, name: &str) -> Result<String> {
    let file = config.worker_dir.join("prompts").join(name);
    std::fs::read_to_string(&file).with_context(|| format!("cannot read {}", file.display()))
}

fn fields() -> String {
    let roles = crate::plan::ROLES.iter().filter_map(|name| PlanRole::of(name));
    roles
        .map(|role| {
            let names: Vec<String> = plan_check::needed_fields(role).iter().map(|f| format!("`{f}:`")).collect();
            format!("- {}: {}\n", role.name(), names.join(", "))
        })
        .collect()
}

pub fn make(config: &Config, goal: &Path, checklist_file: &Path) -> Result<String> {
    let mut ask = |task: &Path, session: Option<&str>| {
        let mut env = vec![("CHECKLIST", checklist_file.as_os_str())];
        env.extend(session.map(|id| ("SESSION_ID", OsStr::new(id))));
        planner(Stage::Planning, task, &env)
    };
    with_proofs(&config.sandbox, |proofs| make_with(config, goal, checklist_file, proofs, &mut ask))
}

fn make_with(config: &Config, goal: &Path, checklist_file: &Path, proofs: &Proofs, ask: &mut dyn FnMut(&Path, Option<&str>) -> Result<String>) -> Result<String> {
    let goal_text = std::fs::read_to_string(goal).with_context(|| format!("cannot read {}", goal.display()))?;
    let checklist = std::fs::read_to_string(checklist_file).with_context(|| format!("cannot read {}", checklist_file.display()))?;
    plan_check::checklist::refuse_escapes(&config.worker_dir, &checklist)?;
    let first = step_file(goal, "skeleton", &format!("{}\n\n{goal_text}", skeleton_prompt(config)?))?;
    several_parts(config, goal, &checklist, proofs, ask, &first, None)
}

fn skeleton_prompt(config: &Config) -> Result<String> {
    let columns = format!("| {} |", skeleton::COLUMNS.join(" | "));
    Ok(prompt(config, "plan-skeleton.md")?.replace("{COLUMNS}", &columns))
}

/// The plan of several parts: the skeleton and its rounds of measures, then the tickets and their
/// corrections, all in one session. `first` is the step of the skeleton. `noted` is the session to
/// go on in, or None for a new one, whose answer names it.
fn several_parts(
    config: &Config,
    goal: &Path,
    checklist: &str,
    proofs: &Proofs,
    ask: &mut dyn FnMut(&Path, Option<&str>) -> Result<String>,
    first: &Path,
    noted: Option<PlanSession>,
) -> Result<String> {
    let mut report = ask(first, noted.as_ref().map(|n| n.id.as_str()))?;
    let noted = match noted {
        Some(noted) => noted,
        None => PlanSession::find(&report).context("the planner named no session, so the steps cannot go on in it")?,
    };
    let session = noted.id.clone();
    let mut parts = skeleton::parts(&report);
    let mut design = crate::design::measure(&report);
    let measured = |report: &str, parts: Option<&skeleton::Parts>, design: &Option<skeleton::Measure>| {
        let mut measures = skeleton::measure(&skeleton::parse(report), checklist, parts);
        measures.push(design.clone().unwrap_or_else(crate::design::missing));
        measures
    };
    let mut measures = measured(&report, parts.as_ref(), &design);
    for round in 1..=ROUNDS {
        if measures.iter().all(|m| m.met) {
            break;
        }
        eprintln!("scratchcrew plan make: the skeleton misses its targets, round {round} of {ROUNDS}:\n{}", skeleton::report(&measures));
        let text = prompt(config, "plan-skeleton-fix.md")?.replace("{MEASURES}", &skeleton::report(&measures));
        report = ask(&step_file(goal, &format!("skeleton-{round}"), &text)?, Some(&session))?;
        parts = skeleton::Parts::corrected(parts, skeleton::parts(&report));
        design = crate::design::measure(&report).or(design);
        measures = measured(&report, parts.as_ref(), &design);
    }
    eprintln!("scratchcrew plan make: the skeleton:\n{}", skeleton::report(&measures));
    let text = prompt(config, "plan-from-skeleton.md")?
        .replace("{MEASURES}", &skeleton::report(&measures))
        .replace("{FIELDS}", &fields())
        .replace("{MOST_PLAN_LINES}", &crate::plan::MOST_PLAN_LINES.to_string());
    let skeleton_rows = skeleton::parse(&report);
    let plan = ask(&step_file(goal, "tickets", &text)?, Some(&session))?;
    // The tickets can bring back the chains that the skeleton removed, and move its lines.
    let check = |plan: &str| {
        let drift = skeleton::drift(&skeleton_rows, &skeleton::rows_of_plan(&crate::plan::parse_plan(plan)), checklist, parts.as_ref());
        let mut found = plan_check::check_for(plan, Some(checklist), plan_check::Purpose::Goal);
        proofs.check(plan, &mut found);
        (found, drift)
    };
    let mut correct = |round: usize, text: &str| ask(&step_file(goal, &format!("corrections-{round}"), text)?, Some(&session));
    let (plan, mut found, drift) = crate::plan_fix::rounds(&config.worker_dir, plan, None, crate::plan_fix::Left::Skeleton, &check, &mut correct)?;
    for left in drift {
        let text = format!("The plan left its skeleton: {}", left.text);
        if left.misses_target() { found.errors.push(text) } else { found.warnings.push(text) }
    }
    // A planner that answers ask_planner later starts from the goal, not from the step of the skeleton.
    let mark = parts.as_ref().map(skeleton::Parts::mark).unwrap_or_default();
    Ok(format!("{}\n{}\n{mark}{}\n", plan.trim_end(), found.section(), noted.with_goal(goal).line()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAN: &str = "# Plan\n\n## Specification\n\n`SPEC.md`\n\n## Conventions\n\nServices: none\n\n## Design\n\nPrecedent: none, a new product\nShape: one base and its parts.\nNew: none\n\n## Chosen values\n\nnone\n\n## Facts to prove\n\nnone\n\n## Task 1: Base\n\nRole: senior, about 40 minutes.\nBase: yes\n\
        Goal: the build (C1).\nRead first: `SPEC.md`\nConstraints: none\nAcceptance criteria:\n1. The build runs.\nCheck: `make test`\nDepends on: none\n\n\
        ## Task 2: Part\n\nRole: coder, about 20 minutes\nAcceptance tests: yes\nGoal: one part (C2).\nRead first: `a.txt`\nUse: nothing\nChange:\n\
        - `src/a.txt`: add a line\nSteps:\n1. Write.\nAcceptance criteria:\n1. It works.\nCheck: `test -f a.txt`\nDepends on: Task 1\n\n\
        ## Task 3: End\n\nRole: coder, about 20 minutes\nUser documentation: yes\nGoal: run all (C2).\nRead first: `a.txt`\nUse: nothing\nChange:\n\
        - `src/b.txt`: add a line\nSteps:\n1. Run.\nAcceptance criteria:\n1. All pass.\nCheck: `make test`\nDepends on: Task 2\n";

    #[test]
    fn no_step_of_a_plan_compacts_at_its_end_whatever_its_caller_sets() {
        for env in [vec![], vec![("SESSION_ID", OsStr::new("s"))], vec![("SESSION_ID", OsStr::new("s")), ("RESUME_LATER", OsStr::new("1"))]] {
            let command = planner_command(Path::new("/bin/scratchcrew"), Stage::Revision, Path::new("/task.md"), &env);
            let set = |name: &str| command.get_envs().find(|(n, _)| *n == name).map(|(_, value)| value);
            assert_eq!(set("RESUME_LATER"), Some(None), "{env:?}");
            assert_eq!(set(STAGE_VAR), Some(Some(OsStr::new("revision"))), "the step names the stage of its planner");
            assert_eq!(set("SESSION_ID").is_some(), !env.is_empty());
        }
    }

    fn no_proofs() -> Proofs<'static> {
        Proofs::new(Default::default(), &|_, _| anyhow::bail!("no command runs in this test"))
    }

    type Steps = Vec<(String, Option<String>)>;

    /// Runs make with a planner that answers each step from `answer`, and gives the output and
    /// the steps with their sessions.
    fn run(answer: &dyn Fn(&str) -> String) -> (String, Steps) {
        let (out, steps, _) = run_with_texts(answer);
        (out, steps)
    }

    fn run_with_texts(answer: &dyn Fn(&str) -> String) -> (String, Steps, Vec<String>) {
        let dir = std::env::temp_dir().join(format!("scratchcrew-plan-make-{}", crate::config::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        let (goal, checklist) = (dir.join("goal.md"), dir.join("checklist.md"));
        std::fs::write(&goal, "Build it.").unwrap();
        std::fs::write(&checklist, "- C1 the build\n- C2 a part\n").unwrap();
        let config = Config { worker_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../worker"), ..Config::default() };
        let (mut steps, mut texts) = (Vec::new(), Vec::new());
        let out = make_with(&config, &goal, &checklist, &no_proofs(), &mut |task, session| {
            let step = task.file_name().unwrap().to_string_lossy().trim_start_matches("goal.").trim_end_matches(".md").to_string();
            steps.push((step.clone(), session.map(String::from)));
            texts.push(std::fs::read_to_string(task).unwrap());
            Ok(answer(&step))
        })
        .unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        (out, steps, texts)
    }

    const SESSION: &str = "<!-- scratchcrew-session session-t /w/repo /w/goal.skeleton.md -->";

    #[test]
    fn a_checklist_whose_proof_can_drop_out_stops_the_plan_before_a_planner_starts() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-plan-make-{}", crate::config::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        let (goal, checklist) = (dir.join("goal.md"), dir.join("checklist.md"));
        std::fs::write(&goal, "Build it.").unwrap();
        std::fs::write(&checklist, "- C1 the build. Check: `make`\n- C2 old CPUs. Check: it runs on an emulated CPU if an emulator is installed here.\n").unwrap();
        let config = Config { worker_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../worker"), ..Config::default() };
        let mut asked = 0;
        let error = make_with(&config, &goal, &checklist, &no_proofs(), &mut |_, _| {
            asked += 1;
            Ok(String::new())
        })
        .unwrap_err()
        .to_string();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(asked, 0, "no planner started");
        assert!(error.contains("- C2: \"if an emulator is installed here\"") && error.contains("must be able to fail here") && !error.contains("C1"), "{error}");
    }

    #[test]
    fn a_skeleton_without_a_design_goes_back_and_the_design_stays_when_a_later_answer_leaves_it_out() {
        let table = "| Task | Title | Role | Minutes | Files it creates or changes | Checklist lines | Depends on |\n|---|---|---|---|---|---|---|\n| 1 | Base | senior | 40 | `a.kt` | C1, C2 | none |\n";
        let design = "Design:\n- Precedent: `src/Old.kt`\n- Shape: as `src/Old.kt`.\n- New:\n  - `Router`: it is cleaner\n\n";
        let (_, steps, texts) = run_with_texts(&|step| match step {
            "skeleton" => format!("Status: done\n\n{table}\n{SESSION}\n"),
            "skeleton-1" => format!("Status: done\n\n{design}{table}"),
            "skeleton-2" => format!("Status: done\n\n{table}"),
            _ => PLAN.to_string(),
        });
        let text_of = |name: &str| &texts[steps.iter().position(|(step, _)| step == name).unwrap()];
        assert!(text_of("skeleton-1").contains("no lines `Design:` above the parts"), "{}", text_of("skeleton-1"));
        assert!(text_of("skeleton-2").contains("`Router` under `New:` quotes no sentence of the specification that demands it"), "{}", text_of("skeleton-2"));
        assert!(text_of("tickets").contains("`Router` under `New:` quotes no sentence"), "the design of round 1 stays: {}", text_of("tickets"));
        assert!(text_of("tickets").contains("refuses a plan of more than 3000 lines.") && !text_of("tickets").contains('{'), "{}", text_of("tickets"));
    }

    #[test]
    fn the_steps_go_on_in_one_session_and_correct_again_while_errors_remain() {
        let broken = PLAN.replace("Steps:\n1. Write.\n", "");
        let (out, steps) = run(&|step| match step {
            "skeleton" => format!("Status: done\n\n| Task |\n|---|\n\n{SESSION}\n"),
            s if s.starts_with("skeleton-") => "Status: done\n\nno table".into(),
            "tickets" | "corrections-1" => broken.clone(),
            _ => PLAN.to_string(),
        });
        let names: Vec<&str> = steps.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(names, ["skeleton", "skeleton-1", "skeleton-2", "tickets", "corrections-1", "corrections-2"]);
        assert_eq!(steps[0].1, None);
        assert!(steps[1..].iter().all(|(_, s)| s.as_deref() == Some("session-t")), "{steps:?}");
        let last = out.lines().last().unwrap();
        assert!(last.starts_with("<!-- scratchcrew-session session-t /w/repo ") && last.ends_with("/goal.md -->"), "the session line names the goal: {last}");
        assert!(out.contains("Steps:\n1. Write."), "the corrected plan comes out: {out}");
    }

    #[test]
    fn the_step_of_the_tickets_names_the_fields_that_the_plan_check_demands_of_each_role() {
        let (_, steps, texts) = run_with_texts(&|step| match step {
            "skeleton" => format!("Status: done\n\n{SESSION}\n"),
            _ => PLAN.to_string(),
        });
        let tickets = &texts[steps.iter().position(|(s, _)| s == "tickets").unwrap()];
        for line in [
            "- coder: `Role:`, `Goal:`, `Read first:`, `Use:`, `Change:`, `Steps:`, `Acceptance criteria:`, `Depends on:`",
            "- frontend: `Role:`, `Goal:`, `Read first:`, `Use:`, `Change:`, `Steps:`, `Acceptance criteria:`, `Depends on:`",
            "- senior: `Role:`, `Goal:`, `Read first:`, `Constraints:`, `Acceptance criteria:`, `Depends on:`",
        ] {
            assert!(tickets.lines().any(|l| l == line), "{line} not in {tickets}");
        }
        assert!(!tickets.contains('{'), "a placeholder is left: {tickets}");
    }

    #[test]
    fn a_correction_asks_only_for_the_tickets_with_errors_and_keeps_the_others() {
        let broken = PLAN.replace("Steps:\n1. Write.\n", "");
        let fixed = PLAN[PLAN.find("## Task 2").unwrap()..].to_string();
        let table = format!(
            "Status: done\n\n| {} |\n|---|---|---|---|---|---|---|\n| 1 | Base | senior | 40 | none | C1 | none |\n| 2 | Part | coder | 20 | `src/a.txt` | C2 | 1 |\n| 3 | End | coder | 20 | `src/b.txt` | C2 | 2 |\n",
            skeleton::COLUMNS.join(" | ")
        );
        let (out, steps, texts) = run_with_texts(&|step| match step {
            "skeleton" => format!("{table}\n{SESSION}\n"),
            s if s.starts_with("skeleton-") => table.clone(),
            "tickets" => broken.clone(),
            _ => format!("Status: done\n\n{fixed}"),
        });
        let names: Vec<&str> = steps.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(names.last(), Some(&"corrections-1"), "one round is enough: {names:?}");
        let asked = texts.last().unwrap();
        assert!(asked.contains("The errors name the tickets of these tasks: 2.") && !asked.contains("whole corrected plan"), "{asked}");
        assert!(out.starts_with(PLAN.trim_end()), "task 1 and the sections stay as they were: {out}");
        assert!(!out.contains("- error"), "{out}");
    }

    #[test]
    fn a_plan_with_more_tasks_than_its_parts_allow_is_an_error_and_is_sent_back_twice() {
        let table = format!(
            "Status: done\n\nIndependent parts:\n- the part: `src/a.txt`, `src/b.txt`\n\n| {} |\n|---|---|---|---|---|---|---|\n| 1 | Base | senior | 40 | none | C1 | none |\n| 2 | Part | coder | 20 | `src/a.txt` | C2 | 1 |\n| 3 | End | coder | 20 | `src/b.txt` | C2 | 2 |\n",
            skeleton::COLUMNS.join(" | ")
        );
        let more = "## Task 4: More\n\nRole: coder, about 20 minutes\nGoal: more (C2).\nRead first: `a.txt`\nUse: nothing\nChange:\n- `src/c.txt`: add a line\nSteps:\n1. Write.\nAcceptance criteria:\n1. It works.\nCheck: `test -f c.txt`\nDepends on: Task 3\n";
        let grown = format!("{PLAN}\n{more}");
        let answers = |last: &'static str| {
            let (table, grown) = (table.clone(), grown.clone());
            move |step: &str| match step {
                "skeleton" => format!("{table}\n{SESSION}\n"),
                s if s.starts_with("skeleton-") => table.clone(),
                "tickets" => grown.clone(),
                s if s == last => "Status: done\n\n## Task 4: removed\n\nIts work is in task 3.\n".to_string(),
                _ => format!("Status: done\n\n{more}"),
            }
        };
        let (out, steps, texts) = run_with_texts(&answers("corrections-2"));
        let names: Vec<&str> = steps.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(names[names.len() - 2..], ["corrections-1", "corrections-2"], "a missed target gets the second round");
        let asked = &texts[texts.len() - 2];
        assert!(
            asked.contains("- tasks: 4, for 1 independent parts (target: at most 3:")
                && asked.contains("- task 4 is not in the skeleton")
                && asked.contains("write its section as removed"),
            "{asked}"
        );
        assert!(!out.contains("## Task 4") && !out.contains("- error"), "the removal brings the plan back to its skeleton: {out}");
        let (out, _) = run(&answers("never"));
        assert!(out.contains("- error: The plan left its skeleton: tasks: 4, for 1 independent parts"), "{out}");
        assert!(out.contains("- warning: The plan left its skeleton: task 4 is not in the skeleton"), "{out}");
    }

    #[test]
    fn an_answer_without_tasks_keeps_the_plan_before_it() {
        let broken = PLAN.replace("Steps:\n1. Write.\n", "");
        let (out, steps) = run(&|step| match step {
            "skeleton" => format!("Status: done\n\n{SESSION}\n"),
            "tickets" => broken.clone(),
            "corrections-1" => "Status: blocked\n\nI cannot.".into(),
            _ => "Status: done\n".into(),
        });
        assert_eq!(steps.last().unwrap().0, "corrections-1", "no second round after an answer without tasks");
        assert!(out.contains("## Task 2: Part") && out.contains("no `Steps:` field"), "{out}");
    }
}
