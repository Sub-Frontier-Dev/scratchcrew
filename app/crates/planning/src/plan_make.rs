//! `scratchcrew plan make`: a plan in steps, in the form that `skeleton::Form` gives for the size of
//! the checklist. For a goal of one part, one step writes a plan of one task. If that task does not
//! fit, the same session goes on with the form of several parts. There the planner writes the
//! skeleton, a table of its tasks, `skeleton.rs` measures it, and the planner gets the numbers back
//! for at most two rounds. Then it writes the tickets in the same session. In both forms the plan
//! check runs with up to two rounds of corrections, which ask only for the tickets with errors. Each
//! step is one call of `scratchcrew delegate planner`, with a text from a prompt file in worker/prompts.

use scratchcrew_plan::texts::Texts;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

use crate::plan_facts::{Proofs, Start, with_proofs};
use scratchcrew_config::config::Config;
use scratchcrew_plan::plan::PlanRole;
use scratchcrew_plan::plan_marks::{PlanMarks, PlanSession};
use scratchcrew_plan::skeleton::{Choice, Form};
use scratchcrew_plan::{plan_check, plan_fix, skeleton};
use scratchcrew_worker::stages::{STAGE_VAR, Stage};

const ROUNDS: usize = 2;

/// One call of the planner in `stage`, with the settings `env`, such as `SESSION_ID`. Gives
/// the report, and fails on an error status. The next step follows within seconds, while the server
/// still holds the prompt cache, so no step sets `RESUME_LATER`: a compaction would save nothing and
/// the planner would lose the reasoning behind the tickets. Only the step itself says that it
/// follows a wait (`AFTER_WAIT`), never the caller of the command. The same holds for the files and
/// the session of a step (`OF_A_STEP`).
pub(crate) fn planner(stage: Stage, task: &Path, env: &[(&str, &OsStr)]) -> Result<String> {
    let mut command = planner_command(&scratchcrew_base::procs::own_program()?, stage, task, env);
    let out = command.stdin(Stdio::null()).stderr(Stdio::inherit()).output().context("cannot start the planner")?;
    let report = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() {
        bail!("the planner ended with {}. Its last report:\n{}", out.status, report.chars().skip(report.chars().count().saturating_sub(2000)).collect::<String>());
    }
    Ok(report)
}

/// The settings that a step names in `env` if it has them. One that the caller of the command set for
/// another worker would give the planner a foreign plan, checklist or session.
const OF_A_STEP: [&str; 4] = ["PLAN", "CHECKLIST", "SESSION_ID", "WORKTREE"];

fn planner_command(scratchcrew: &Path, stage: Stage, task: &Path, env: &[(&str, &OsStr)]) -> Command {
    let mut command = scratchcrew_worker::delegate::command(scratchcrew, "planner", task);
    for name in OF_A_STEP {
        command.env_remove(name);
    }
    command.env_remove("AFTER_WAIT").envs(env.iter().copied()).env_remove("RESUME_LATER").env(STAGE_VAR, stage.name());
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

/// The fields that the plan check demands of the ticket of each role, one role on a line.
pub(crate) fn fields() -> String {
    let roles = scratchcrew_plan::plan::ROLES.iter().filter_map(|name| PlanRole::of(name));
    roles
        .map(|role| {
            let names: Vec<String> = plan_check::needed_fields(role).iter().map(|f| format!("`{f}:`")).collect();
            format!("- {}: {}\n", role.name(), names.join(", "))
        })
        .collect()
}

/// `notes` are files of research. They go into the first step of the planner, after the goal.
pub fn make(config: &Config, goal: &Path, checklist_file: &Path, notes: &[PathBuf]) -> Result<String> {
    let mut ask = |task: &Path, session: Option<&str>| {
        let mut env = vec![("CHECKLIST", checklist_file.as_os_str())];
        env.extend(session.map(|id| ("SESSION_ID", OsStr::new(id))));
        planner(Stage::Planning, task, &env)
    };
    with_proofs(&config.sandbox, Start::NewPlan, goal.parent(), |proofs| make_with(config, goal, checklist_file, notes, proofs, &mut ask))
}

/// One step of the planner: the task file, and the session to go on in, or None for a new one.
pub(crate) type Ask<'a> = dyn FnMut(&Path, Option<&str>) -> Result<String> + 'a;

/// The rounds of corrections of a new plan in the session of its planner, each with a step file
/// next to `task`. Gives the plan and what its last check still found.
pub(crate) fn corrected(
    config: &Config,
    task: &Path,
    plan: String,
    session: &str,
    check: &dyn Fn(&str) -> (plan_check::Findings, Vec<skeleton::Drift>),
    ask: &mut Ask,
) -> Result<(String, plan_check::Findings, Vec<skeleton::Drift>)> {
    let mut correct = |round: usize, text: &str| ask(&step_file(task, &format!("corrections-{round}"), text)?, Some(session));
    plan_fix::rounds(&config.worker_dir, plan, None, plan_fix::Left::Skeleton, check, &mut correct, &Texts::built_in())
}

fn make_with(config: &Config, goal: &Path, checklist_file: &Path, notes: &[PathBuf], proofs: &Proofs, ask: &mut Ask) -> Result<String> {
    let read = |file: &Path| std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()));
    let checklist = read(checklist_file)?;
    plan_check::checklist::refuse_escapes(&config.worker_dir, &checklist)?;
    let mut given = read(goal)?;
    for file in notes {
        given += &prompt(config, "plan-notes.md")?.replace("{FILE}", &file.display().to_string()).replace("{TEXT}", read(file)?.trim_end());
    }
    let texts = &Texts::built_in();
    let choice = Choice::of(&checklist);
    match choice.form {
        Form::SeveralParts => {
            let first = step_file(goal, "skeleton", &format!("{}\n\n{given}", skeleton_prompt(config)?))?;
            Ok(several_parts(config, goal, &checklist, proofs, ask, &first, None)?.output(goal, &choice, texts))
        }
        Form::OnePart => match one_part(config, goal, &checklist, &given, proofs, ask, texts)? {
            OnePart::Made(made) => Ok(made.output(goal, &choice, texts)),
            OnePart::Split { noted, why } => {
                eprintln!("scratchcrew plan make: the plan of one task does not fit: {why}. The planner writes the skeleton now.");
                let text = format!("{}\n\n{}", prompt(config, "plan-one-part-split.md")?.replace("{WHY}", &why), skeleton_prompt(config)?);
                let first = step_file(goal, "skeleton", &text)?;
                Ok(several_parts(config, goal, &checklist, proofs, ask, &first, Some(noted))?.output(goal, &choice.split(why), texts))
            }
        },
    }
}

/// What the steps of a plan wrote: the plan, its check, its parts and its session.
struct Made {
    plan: String,
    found: plan_check::Findings,
    parts: Option<skeleton::Parts>,
    noted: PlanSession,
}

impl Made {
    fn output(self, goal: &Path, choice: &Choice, texts: &Texts) -> String {
        let mut found = self.found;
        found.form = choice.line(texts);
        // A planner that answers ask_planner later starts from the goal, not from the first step.
        PlanMarks { session: Some(self.noted.with_goal(goal)), rounds: 0, parts: self.parts }.below(&self.plan, &found.section(texts))
    }
}

/// The plan of one part, or its session and the reason why its work needs more than one task.
enum OnePart {
    Made(Made),
    Split { noted: PlanSession, why: String },
}

/// One step writes the plan of one task, and the corrections follow while the check finds errors.
fn one_part(config: &Config, goal: &Path, checklist: &str, given: &str, proofs: &Proofs, ask: &mut Ask, texts: &Texts) -> Result<OnePart> {
    let text = prompt(config, "plan-one-part.md")?
        .replace("{LINES}", &Choice::of(checklist).lines.to_string())
        .replace("{MOST_LINES}", &skeleton::MOST_LINES.to_string())
        .replace("{FIELDS}", &fields())
        .replace("{MOST_PLAN_LINES}", &scratchcrew_plan::plan::MOST_PLAN_LINES.to_string())
        .replace("{MOST_SIZE}", scratchcrew_plan::plan::PlanRole::Senior.size().letter());
    let answer = ask(&step_file(goal, "one-part", &format!("{text}\n\n{given}"))?, None)?;
    let noted = PlanSession::of_answer(&answer).context("the planner named no session, so the steps cannot go on in it")?;
    let plan = crate::plan_revise::written(&answer);
    if let Some(why) = skeleton::split_needed(&scratchcrew_plan::plan::parse_plan(&plan), texts) {
        return Ok(OnePart::Split { noted, why });
    }
    let check = |plan: &str| {
        let mut found = plan_check::check_for(plan, Some(checklist), plan_check::Purpose::OnePart, texts);
        proofs.check(plan, &mut found);
        (found, Vec::new())
    };
    let (plan, found, _) = corrected(config, goal, plan, &noted.id, &check, ask)?;
    Ok(OnePart::Made(Made { plan, found, parts: None, noted }))
}

fn skeleton_prompt(config: &Config) -> Result<String> {
    let columns = format!("| {} |", skeleton::COLUMNS.join(" | "));
    Ok(prompt(config, "plan-skeleton.md")?.replace("{COLUMNS}", &columns))
}

/// The plan of several parts: the skeleton and its rounds of measures, then the tickets and their
/// corrections, all in one session. `first` is the step of the skeleton. `noted` is the session to
/// go on in, or None for a new one, whose answer names it.
fn several_parts(config: &Config, goal: &Path, checklist: &str, proofs: &Proofs, ask: &mut Ask, first: &Path, noted: Option<PlanSession>) -> Result<Made> {
    let texts = &Texts::built_in();
    let mut report = ask(first, noted.as_ref().map(|n| n.id.as_str()))?;
    let noted = match noted {
        Some(noted) => noted,
        None => PlanSession::of_answer(&report).context("the planner named no session, so the steps cannot go on in it")?,
    };
    let session = noted.id.clone();
    let mut parts = skeleton::parts(&report, texts);
    let mut design = scratchcrew_plan::design::measure(&report, texts);
    // The answer to a correction can hold the table alone, so the design of the last answer that stated one counts.
    let mut design_text = report.clone();
    let measured = |report: &str, parts: Option<&skeleton::Parts>, design: &Option<skeleton::Measure>, design_text: &str| {
        let rows = skeleton::parse(report);
        let mut measures = skeleton::measure(&rows, checklist, parts, texts);
        measures.push(design.clone().unwrap_or_else(|| scratchcrew_plan::design::missing(texts)));
        measures.extend(scratchcrew_plan::design::measure_files(design_text, &rows, |file| Path::new(file).exists(), texts));
        measures
    };
    let mut measures = measured(&report, parts.as_ref(), &design, &design_text);
    for round in 1..=ROUNDS {
        if measures.iter().all(|m| m.met) {
            break;
        }
        eprintln!("scratchcrew plan make: the skeleton misses its targets, round {round} of {ROUNDS}:\n{}", skeleton::report(&measures, texts));
        let text = prompt(config, "plan-skeleton-fix.md")?.replace("{MEASURES}", &skeleton::report(&measures, texts));
        report = ask(&step_file(goal, &format!("skeleton-{round}"), &text)?, Some(&session))?;
        parts = skeleton::Parts::corrected(parts, skeleton::parts(&report, texts));
        if let Some(again) = scratchcrew_plan::design::measure(&report, texts) {
            design = Some(again);
            design_text = report.clone();
        }
        measures = measured(&report, parts.as_ref(), &design, &design_text);
    }
    eprintln!("scratchcrew plan make: the skeleton:\n{}", skeleton::report(&measures, texts));
    let text = prompt(config, "plan-from-skeleton.md")?
        .replace("{MEASURES}", &skeleton::report(&measures, texts))
        .replace("{FIELDS}", &fields())
        .replace("{MOST_PLAN_LINES}", &scratchcrew_plan::plan::MOST_PLAN_LINES.to_string());
    let skeleton_rows = skeleton::parse(&report);
    let plan = ask(&step_file(goal, "tickets", &text)?, Some(&session))?;
    // The tickets can bring back the chains that the skeleton removed, and move its lines.
    let check = |plan: &str| {
        let drift = skeleton::drift(&skeleton_rows, &skeleton::rows_of_plan(&scratchcrew_plan::plan::parse_plan(plan)), checklist, parts.as_ref(), texts);
        let mut found = plan_check::check_for(plan, Some(checklist), plan_check::Purpose::Goal, texts);
        proofs.check(plan, &mut found);
        (found, drift)
    };
    let (plan, mut found, drift) = corrected(config, goal, plan, &session, &check, ask)?;
    for left in drift {
        let text = format!("The plan left its skeleton: {}", left.text);
        if left.misses_target() { found.errors.push(text) } else { found.warnings.push(text) }
    }
    Ok(Made { plan, found, parts, noted })
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    const PLAN: &str = "# Plan\n\n## Specification\n\n`SPEC.md`\n\n## Conventions\n\nServices: none\n\n## Design\n\nPrecedent: none, a new product\nShape: one base and its parts.\nNew: none\n\n## Chosen values\n\nnone\n\n## Facts to prove\n\nnone\n\n## Task 1: Base\n\nRole: senior, size L.\nBase: yes\n\
        Goal: the build (C1).\nRead first: `SPEC.md`\nConstraints: none\nAcceptance criteria:\n1. The build runs.\nCheck: `make test`\nDepends on: none\n\n\
        ## Task 2: Part\n\nRole: coder, size M\nAcceptance tests: yes\nGoal: one part (C2).\nRead first: `a.txt`\nUse: nothing\nChange:\n\
        - `src/a.txt`: add a line\nSteps:\n1. Write.\nAcceptance criteria:\n1. It works.\nCheck: `test -f a.txt`\nDepends on: Task 1\n\n\
        ## Task 3: End\n\nRole: coder, size M\nUser documentation: yes\nGoal: run all (C2, C3, C4, C5, C6).\nRead first: `a.txt`\nUse: nothing\nChange:\n\
        - `src/b.txt`: add a line\nSteps:\n1. Run.\nAcceptance criteria:\n1. All pass.\nCheck: `make test`\nDepends on: Task 2\n";

    #[test]
    fn no_step_of_a_plan_compacts_at_its_end_whatever_its_caller_sets() {
        for env in [vec![], vec![("SESSION_ID", OsStr::new("s"))], vec![("SESSION_ID", OsStr::new("s")), ("RESUME_LATER", OsStr::new("1"))]] {
            let command = planner_command(Path::new("/bin/scratchcrew"), Stage::Revision, Path::new("/task.md"), &env);
            let set = |name: &str| command.get_envs().find(|(n, _)| *n == name).map(|(_, value)| value);
            assert_eq!(set("RESUME_LATER"), Some(None), "{env:?}");
            assert_eq!(set("AFTER_WAIT"), Some(None), "a step that does not name the wait removes that of its caller: {env:?}");
            assert_eq!(set(STAGE_VAR), Some(Some(OsStr::new("revision"))), "the step names the stage of its planner");
            assert_eq!(set("SESSION_ID"), Some((!env.is_empty()).then_some(OsStr::new("s"))), "{env:?}");
            for name in ["PLAN", "CHECKLIST", "WORKTREE"] {
                assert_eq!(set(name), Some(None), "a step does not take {name} from the caller of the command");
            }
        }
        let waited = planner_command(Path::new("/bin/scratchcrew"), Stage::Revision, Path::new("/task.md"), &[("AFTER_WAIT", OsStr::new("1"))]);
        assert_eq!(waited.get_envs().find(|(n, _)| *n == "AFTER_WAIT").map(|(_, value)| value), Some(Some(OsStr::new("1"))), "the step that follows a wait says so");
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

    /// A checklist of more lines than one coder task holds, so that the plan gets several parts.
    const SEVERAL: &str = "- C1 the build\n- C2 a part\n- C3 a flag\n- C4 a file\n- C5 a test\n- C6 a log\n";

    fn run_with_texts(answer: &dyn Fn(&str) -> String) -> (String, Steps, Vec<String>) {
        run_in(SEVERAL, None, answer)
    }

    /// Runs make for `checklist`, with a file of notes of the text `notes`.
    fn run_in(checklist_text: &str, notes: Option<&str>, answer: &dyn Fn(&str) -> String) -> (String, Steps, Vec<String>) {
        let dir = Folder::new("scratchcrew-plan-make");
        let (goal, checklist, notes_file) = (dir.join("goal.md"), dir.join("checklist.md"), dir.join("research.md"));
        std::fs::write(&goal, "Build it.").unwrap();
        std::fs::write(&checklist, checklist_text).unwrap();
        let notes: Vec<PathBuf> = notes.map(|text| std::fs::write(&notes_file, text).map(|_| notes_file.clone()).unwrap()).into_iter().collect();
        let config = Config { worker_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker"), ..Config::default() };
        let (mut steps, mut texts) = (Vec::new(), Vec::new());
        let out = make_with(&config, &goal, &checklist, &notes, &no_proofs(), &mut |task, session| {
            let step = task.file_name().unwrap().to_string_lossy().trim_start_matches("goal.").trim_end_matches(".md").to_string();
            steps.push((step.clone(), session.map(String::from)));
            texts.push(std::fs::read_to_string(task).unwrap());
            Ok(answer(&step))
        })
        .unwrap();
        (out, steps, texts)
    }

    const SESSION: &str = "<!-- scratchcrew-session session-t /w/repo /w/goal.skeleton.md -->";

    #[test]
    fn a_checklist_whose_proof_can_drop_out_stops_the_plan_before_a_planner_starts() {
        let dir = Folder::new("scratchcrew-plan-make");
        let (goal, checklist) = (dir.join("goal.md"), dir.join("checklist.md"));
        std::fs::write(&goal, "Build it.").unwrap();
        std::fs::write(&checklist, "- C1 the build. Check: `make`\n- C2 old CPUs. Check: it runs on an emulated CPU if an emulator is installed here.\n").unwrap();
        let config = Config { worker_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker"), ..Config::default() };
        let mut asked = 0;
        let error = make_with(&config, &goal, &checklist, &[], &no_proofs(), &mut |_, _| {
            asked += 1;
            Ok(String::new())
        })
        .unwrap_err()
        .to_string();
        assert_eq!(asked, 0, "no planner started");
        assert!(error.contains("- C2: \"if an emulator is installed here\"") && error.contains("must be able to fail here") && !error.contains("C1"), "{error}");
    }

    #[test]
    fn a_skeleton_without_a_design_goes_back_and_the_design_stays_when_a_later_answer_leaves_it_out() {
        let table = "| Task | Title | Role | Size | Files it creates or changes | Checklist lines | Depends on |\n|---|---|---|---|---|---|---|\n| 1 | Base | senior | L | `a.kt` | C1, C2, C3, C4, C5, C6 | none |\n";
        let design = "Design:\n- Precedent: `src/Old.kt`\n- Shape: as `src/Old.kt`.\n- New:\n  - `Router`: it is cleaner\n\n";
        let (_, steps, texts) = run_with_texts(&|step| match step {
            "skeleton" => format!("{SESSION}\nStatus: done\n\n{table}\n"),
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
            "skeleton" => format!("{SESSION}\nStatus: done\n\n| Task |\n|---|\n"),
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
            "skeleton" => format!("{SESSION}\nStatus: done\n"),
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
        let fixed = PLAN.split_at(PLAN.find("## Task 2").unwrap()).1.to_string();
        let table = format!(
            "Status: done\n\n| {} |\n|---|---|---|---|---|---|---|\n| 1 | Base | senior | L | none | C1 | none |\n| 2 | Part | coder | M | `src/a.txt` | C2 | 1 |\n| 3 | End | coder | M | `src/b.txt` | C2, C3, C4, C5, C6 | 2 |\n",
            skeleton::COLUMNS.join(" | ")
        );
        let (out, steps, texts) = run_with_texts(&|step| match step {
            "skeleton" => format!("{SESSION}\n{table}\n"),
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
            "Status: done\n\nIndependent parts:\n- the part: `src/a.txt`, `src/b.txt`\n\n| {} |\n|---|---|---|---|---|---|---|\n| 1 | Base | senior | L | none | C1 | none |\n| 2 | Part | coder | M | `src/a.txt` | C2 | 1 |\n| 3 | End | coder | M | `src/b.txt` | C2, C3, C4, C5, C6 | 2 |\n",
            skeleton::COLUMNS.join(" | ")
        );
        let more = "## Task 4: More\n\nRole: coder, size M\nGoal: more (C2).\nRead first: `a.txt`\nUse: nothing\nChange:\n- `src/c.txt`: add a line\nSteps:\n1. Write.\nAcceptance criteria:\n1. It works.\nCheck: `test -f c.txt`\nDepends on: Task 3\n";
        let grown = format!("{PLAN}\n{more}");
        let answers = |last: &'static str| {
            let (table, grown) = (table.clone(), grown.clone());
            move |step: &str| match step {
                "skeleton" => format!("{SESSION}\n{table}\n"),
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

    /// The plan of one bug fix in the form of one part.
    const ONE: &str = "# Plan\n\n## Specification\n\n`SPEC.md`\n\n## Conventions\n\nServices: none\n\n## Design\n\nPrecedent: none, a new product\n\
        Shape: one base and its parts.\nNew: none\n\n## Chosen values\n\nnone\n\n## Facts to prove\n\nnone\n\n## Task 1: Fix\n\nRole: coder, size M\n\
        Goal: the fix (C1, C2).\nRead first: `a.txt`\nUse: nothing\nChange:\n- `src/a.txt`: change a line\nSteps:\n1. Write.\nAcceptance criteria:\n1. It works.\n\
        Check: `make test`\nDepends on: none\n";
    const TWO: &str = "- C1 the fix\n- C2 a test\n";

    fn names(steps: &Steps) -> Vec<&str> {
        steps.iter().map(|(s, _)| s.as_str()).collect()
    }

    #[test]
    fn a_goal_whose_checklist_one_coder_task_holds_gets_a_plan_of_one_task_in_one_step() {
        let answer = format!("{SESSION}\nStatus: done\n\n{ONE}\n");
        let (out, steps, texts) = run_in(TWO, Some("The cause is in `src/a.txt:3`."), &|_| answer.clone());
        assert_eq!((names(&steps), steps[0].1.clone()), (vec!["one-part"], None));
        let first = &texts[0];
        assert!(first.contains("The checklist of this goal has 2 lines. One coder task holds up to 5 checklist lines") && !first.contains('{'), "{first}");
        assert!(first.contains("Build it.") && first.contains("## Notes of the research: `") && first.contains("The cause is in `src/a.txt:3`."), "{first}");
        assert!(out.contains("- form: one part: the checklist has 2 lines, and one coder task holds up to 5."), "{out}");
        assert!(!out.contains("- error") && out.contains("## Task 1: Fix"), "{out}");
        assert_eq!(out.matches("<!-- scratchcrew-session").count(), 1, "one session line, at the end: {out}");
    }

    #[test]
    fn a_plan_of_one_part_with_an_error_is_corrected_in_its_session() {
        let broken = format!("{SESSION}\nStatus: done\n\n{}\n", ONE.replace("Steps:\n1. Write.\n", ""));
        let fixed = format!("Status: done\n\n{}", ONE.split_at(ONE.find("## Task 1").unwrap()).1);
        let (out, steps, _) = run_in(TWO, None, &|step| if step == "one-part" { broken.clone() } else { fixed.clone() });
        assert_eq!(names(&steps), ["one-part", "corrections-1"]);
        assert_eq!(steps[1].1.as_deref(), Some("session-t"));
        assert!(!out.contains("- error") && out.contains("Steps:\n1. Write."), "{out}");
    }

    #[test]
    fn a_plan_of_one_part_that_needs_a_split_goes_on_with_the_skeleton_in_its_session() {
        let table = format!(
            "Status: done\n\n| {} |\n|---|---|---|---|---|---|---|\n| 1 | Base | senior | L | none | C1 | none |\n| 2 | Part | coder | M | `src/a.txt` | C2 | 1 |\n| 3 | End | coder | M | `src/b.txt` | C2 | 2 |\n",
            skeleton::COLUMNS.join(" | ")
        );
        let (first, why) = (PLAN, "it has 3 tasks");
        {
            let answer = format!("{SESSION}\nStatus: done\n\n{first}\n");
            let (out, steps, texts) = run_in(TWO, None, &|step| match step {
                "one-part" => answer.clone(),
                "skeleton" => table.clone(),
                _ => PLAN.to_string(),
            });
            assert_eq!(names(&steps)[..2], ["one-part", "skeleton"], "{why}");
            assert!(names(&steps).contains(&"tickets"), "{why}: {steps:?}");
            assert!(steps[1..].iter().all(|(_, s)| s.as_deref() == Some("session-t")), "{steps:?}");
            assert!(texts[1].starts_with(&format!("Your plan does not fit one task: {why}.")) && texts[1].contains("# Step 1 of the plan: the skeleton"), "{}", texts[1]);
            assert!(!texts[1].contains('{'), "{}", texts[1]);
            let form = format!("- form: several parts: the checklist has 2 lines, which one coder task holds, but the plan of one task did not fit: {why}.");
            assert!(out.contains(&form) && out.contains("Base: yes"), "{out}");
        }
    }

    #[test]
    fn a_goal_of_several_parts_starts_with_the_skeleton_and_says_why() {
        let (out, steps, texts) = run_in(SEVERAL, Some("A note."), &|step| match step {
            "skeleton" => format!("{SESSION}\nStatus: done\n"),
            _ => PLAN.to_string(),
        });
        assert_eq!(names(&steps)[0], "skeleton");
        assert!(texts[0].starts_with("# Step 1 of the plan: the skeleton") && texts[0].contains("A note."), "{}", texts[0]);
        assert!(out.contains("- form: several parts: the checklist has 6 lines, more than the 5 of one coder task."), "{out}");
    }

    /// The end of a ticket whose start was in an answer before it.
    const TAIL: &str = "This goes on where the last answer stopped.\n\n```sh\n# start it\n./run &\n```\n\nCheck: `make smoke`\nDepends on: Task 1.\n\n";

    #[test]
    fn a_text_before_the_first_section_does_not_stay_in_the_plan_and_the_check_names_it() {
        let (start, tasks) = PLAN.split_at(PLAN.find("## Task 2").unwrap());
        let (out, steps) = run(&|step| match step {
            "skeleton" => format!("{SESSION}\nStatus: done\n"),
            s if s.starts_with("skeleton-") => "Status: done\n".into(),
            "tickets" => format!("{TAIL}{tasks}"),
            _ => format!("Status: done\n\n{start}"),
        });
        assert!(names(&steps).contains(&"corrections-1"), "the missing sections come back: {steps:?}");
        assert!(out.contains("## Task 1: Base") && out.contains("## Task 3: End"), "{out}");
        assert!(out.starts_with("## ") && !out.contains("make smoke"), "{out}");
        assert!(out.contains("- warning: The text before the first `## ` heading (lines: 7)") && out.contains("This goes on where the last answer stopped."), "{out}");

        // The answer starts inside a code block, whose end hides the heading of task 1 up to the next block.
        let hides = format!("./run\n```\n\n{}\n```sh\nx\n```\n\n{tasks}", start.split_at(start.find("## Task 1").unwrap()).1);
        let (out, _, texts) = run_with_texts(&|step| match step {
            "skeleton" => format!("{SESSION}\nStatus: done\n"),
            s if s.starts_with("skeleton-") => "Status: done\n".into(),
            "tickets" => hides.clone(),
            _ => format!("Status: done\n\n{start}"),
        });
        let asked = texts.last().unwrap();
        assert!(asked.contains("- error: Task 1: its heading was inside a code block") && asked.contains("tickets of these tasks: 1"), "{asked}");
        assert!(out.contains("## Task 1: Base") && !out.contains("- error: Task 1: its heading"), "{out}");

        let answer = format!("{SESSION}\nStatus: done\n\n{TAIL}{ONE}\n");
        let (out, _, _) = run_in(TWO, None, &|_| answer.clone());
        assert!(out.starts_with("Status: done\n\n# Plan\n\n## Specification") && !out.contains("make smoke"), "a plan of one part: {out}");
        assert!(out.contains("- warning: The text before the first `## ` heading (lines: 7)"), "{out}");
    }

    #[test]
    fn an_answer_without_tasks_keeps_the_plan_before_it() {
        let broken = PLAN.replace("Steps:\n1. Write.\n", "");
        let (out, steps) = run(&|step| match step {
            "skeleton" => format!("{SESSION}\nStatus: done\n"),
            "tickets" => broken.clone(),
            "corrections-1" => "Status: blocked\n\nI cannot.".into(),
            _ => "Status: done\n".into(),
        });
        assert_eq!(steps.last().unwrap().0, "corrections-1", "no second round after an answer without tasks");
        assert!(out.contains("## Task 2: Part") && out.contains("no `Steps:` field"), "{out}");
    }
}
