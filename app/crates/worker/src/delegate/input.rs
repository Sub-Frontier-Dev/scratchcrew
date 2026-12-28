//! The first message of a worker: its mark, the code index, the web tools that do not work, the
//! findings of the automatic checks, the plan as background, and the task. The texts come from
//! `worker/prompts/notes.md` and `worker/prompts/web.md`.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result};

use super::{Tree, Worker};
use scratchcrew_base::prompts::note;
use scratchcrew_config::config::Config;

pub(super) struct Parts<'a> {
    pub mark: Option<&'a str>,
    pub index: &'a str,
    /// The section on the web tools that do not work, from [`web`].
    pub web: Option<&'a str>,
    pub hidden: Option<&'a str>,
    /// The setting `iteration_runs_product` of `[review]`.
    pub runs_product: bool,
    /// The setting `tests` of `[plan]`.
    pub tests: scratchcrew_config::config::Tests,
    pub containers: Containers,
}

/// What the commands of a worker get of the container service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Containers {
    Without,
    /// The service, and its socket gives the containers of the worker the user namespace of
    /// `scratchcrew_sandbox::sandbox_containers::users`.
    KeepUser,
    /// The service as it is.
    Plain,
}

impl Containers {
    /// The most time that the start of a worker waits for the service to say what it is. The socket
    /// of the room has its own limit for the same question, and without an answer the worker gets no note.
    const ASK: Duration = Duration::from_secs(3);

    /// What the commands of `worker` get: the setting of its role, and what the service answers.
    pub(super) async fn of_worker(config: &Config, worker: &Worker<'_>) -> Containers {
        let own =
            scratchcrew_sandbox::sandbox::gets_containers(worker.vars.get(scratchcrew_sandbox::sandbox::CONTAINERS).as_deref(), config.sandbox.of_role(worker.role()).containers);
        let Some(service) = scratchcrew_sandbox::sandbox_containers::upstream().filter(|_| own) else {
            if own {
                eprintln!(
                    "note: the role {} has the setting `containers`, but this user may use no socket of a container service on this computer, so its commands get none",
                    worker.role()
                );
            }
            return Containers::of(own, false, false);
        };
        let asked = scratchcrew_sandbox::sandbox_containers::keeps_user(config.sandbox.containers_keep_user, &service);
        Containers::of(own, true, tokio::time::timeout(Self::ASK, asked).await.unwrap_or(false))
    }

    /// `own`: the role may use the service. `service`: this computer has one (`sandbox_containers::upstream`).
    /// `keeps_user`: `sandbox_containers::keeps_user` of that service.
    fn of(own: bool, service: bool, keeps_user: bool) -> Containers {
        match (own && service, keeps_user) {
            (false, _) => Containers::Without,
            (true, true) => Containers::KeepUser,
            (true, false) => Containers::Plain,
        }
    }

    /// The note that the worker hears at its start. Without the service, the error of a container
    /// client reads like a fault of the setup, and the worker tries to fix it. With the user
    /// namespace, Podman can count a second copy of a layer of an image, and the commands that
    /// show the size of the image do not say so.
    fn note(self) -> Option<&'static str> {
        match self {
            Containers::Without => Some("no-containers"),
            Containers::KeepUser => Some("image-size"),
            Containers::Plain => None,
        }
    }
}

/// The note on lean tests goes to the roles that decide how many tests a change gets: the planner
/// writes them into the tickets, and a reviewer can ask for more. A writer follows its ticket.
fn decides_tests(role: &str) -> bool {
    role == super::planner::ROLE || scratchcrew_plan::report::is_reviewer(role)
}

fn read(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))
}

/// Builds the code graphs of the work folder and its libraries, and gives their list. A worker can
/// work without them.
pub(super) fn index(worker: &Worker, web: &Web) -> Result<String> {
    if crate::harness::code_tools(&worker.run)? == "none" {
        return Ok(String::new());
    }
    worker.left.hold();
    let mut command = Command::new(&worker.scratchcrew);
    worker.vars.give(&mut command);
    let work = worker.work.display().to_string();
    let record = worker.run.index_start().display().to_string();
    command.args(scratchcrew_index::index::notes::for_worker("index", &[work.clone(), "--build-in".into(), work, "--start".into(), record]));
    if let Some(closed) = &web.closed {
        command.env(scratchcrew_web::reach::CLOSED_VAR, closed);
    }
    let done = command.stdin(Stdio::null()).stderr(Stdio::inherit()).output().context("cannot run scratchcrew index")?;
    if !done.status.success() {
        eprintln!("warning: no code index for this worker");
    }
    Ok(String::from_utf8_lossy(&done.stdout).trim_end_matches('\n').to_string())
}

/// What `index` took over and what it built, for the start event. None without a code index.
pub(super) fn index_start(worker: &Worker) -> Option<scratchcrew_index::index::takeover::Start> {
    // A start whose index failed wrote no record, and its event names none.
    serde_json::from_slice(&std::fs::read(worker.run.index_start()).ok()?).ok()
}

/// What the start of a worker knows of the web: the report of the scratchcrew server and its own
/// check of the search server.
pub(super) struct Web {
    /// The value of `reach::CLOSED_VAR` for the programs of the start, such as the code index.
    pub closed: Option<String>,
    /// The section on the web tools that do not work now, for the first message of the worker and
    /// the persona of each helper.
    pub section: Option<String>,
}

impl Web {
    /// It only adds text and stops downloads early, so a server that does not answer gives a warning
    /// and leaves all as it is.
    pub(super) async fn at_start(config: &scratchcrew_config::config::Config, vars: &scratchcrew_base::vars::Vars, worker_dir: &Path) -> Web {
        // The caller sees at once that the search server is stopped, and the worker reads it.
        let search_answered = scratchcrew_web::search::answers(config).await;
        if !search_answered {
            eprintln!("warning: the search server at {} does not answer a search, so web_search of this worker fails. Start it with: scratchcrew up", config.searxng_url);
        }
        let report = match (vars.get("SCRATCHCREW_URL"), vars.get("SCRATCHCREW_TOKEN")) {
            (Some(url), Some(token)) => scratchcrew_web::reach::report(&url, &token).await.unwrap_or_else(|error| {
                eprintln!("warning: the scratchcrew server does not say which web tools work: {error:#}");
                scratchcrew_web::reach::Report::default()
            }),
            // Without the token the worker has no web tools.
            _ => return Web { closed: None, section: None },
        };
        let section = match scratchcrew_web::reach::Texts::load(worker_dir) {
            Ok(texts) => texts.start(&report, search_answered),
            Err(error) => {
                eprintln!("warning: no note on the web tools: {error:#}");
                None
            }
        };
        Web { closed: scratchcrew_web::reach::var_of(&report), section }
    }
}

/// The findings of the checks that a script can do, so that no model has to. They judge only the
/// change of the worker. A check that cannot run finds nothing.
pub(super) fn checks(worker: &Worker) -> String {
    let file = worker.run.change();
    let written =
        crate::change::of(&worker.repo, &worker.work, worker.settings.change_base.as_deref()).and_then(|change| Ok(std::fs::write(&file, serde_json::to_string(&change)?)?));
    if let Err(error) = written {
        eprintln!("warning: the automatic checks do not run: {error:#}");
        return String::new();
    }
    let run = |check: &str, names: &[String]| {
        let script = worker.worker_dir.join("checks").join(check);
        Command::new("python3")
            .arg(script)
            .arg(&worker.work)
            .arg(&file)
            .args(names)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map(|done| String::from_utf8_lossy(&done.stdout).into_owned())
            .unwrap_or_default()
    };
    run("comments.py", &checklist_names(worker)) + &run("copies.py", &[])
}

/// The checklist lines that the task and its plan name. They mean nothing in the code once the plan is gone.
fn checklist_names(worker: &Worker) -> Vec<String> {
    let texts = [Some(worker.task.as_path()), worker.settings.plan.as_deref()].into_iter().flatten();
    let names: BTreeSet<String> = texts.filter_map(|file| std::fs::read_to_string(file).ok()).flat_map(|text| scratchcrew_plan::plan::checklist_names(&text)).collect();
    names.into_iter().collect()
}

pub(super) fn text(worker: &Worker, parts: &Parts) -> Result<String> {
    let mut text = String::new();
    if let Some(mark) = parts.mark {
        text += &format!("{mark}\n");
    }
    if !parts.index.is_empty() {
        text += &format!("{}\n\n", parts.index);
    }
    if let Some(web) = parts.web {
        text += &format!("{web}\n\n");
    }
    // A reviewer in a copy gets the findings in front of its task.
    if worker.place.tree == Tree::Copy {
        let found = checks(worker);
        if !found.trim().is_empty() {
            text += &format!("{}\n\n{}\n\n", note(&worker.worker_dir, "automatic-checks", "")?, found.trim_end_matches('\n'));
        }
    }
    text += &background(worker)?;
    if let Some((name, value)) = basis(worker.role(), worker.settings.plan.as_deref()) {
        text += &format!("{}\n\n", note(&worker.worker_dir, name, &value)?);
    }
    if worker.role() == "reviewer" {
        text += &format!("{}\n\n", note(&worker.worker_dir, change_note(worker), "")?);
        if parts.runs_product {
            text += &format!("{}\n\n", read(&worker.worker_dir.join("prompts/review-run.md"))?.trim());
        }
    }
    if reviews_change(worker.role()) {
        text += &format!("{}\n\n", note(&worker.worker_dir, "base-code", base_commit(&worker.place.tree))?);
    }
    if parts.tests == scratchcrew_config::config::Tests::Lean && decides_tests(worker.role()) {
        text += &format!("{}\n\n", note(&worker.worker_dir, "tests-lean", "")?);
    }
    if let Some(name) = parts.containers.note() {
        text += &format!("{}\n\n", note(&worker.worker_dir, name, "")?);
    }
    text += &format!("## Task\n\n{}", read(&worker.task)?);
    if let Some(note) = &worker.settings.note {
        text += &format!("\n\n{}", read(note)?);
    }
    if let Some(hidden) = parts.hidden {
        text += &format!("\n\n{hidden}\n");
    }
    Ok(text)
}

/// The name of the note that says with which command a reviewer sees the change. A task reviewer has
/// it in its task, and a plan has no change.
fn change_note(worker: &Worker) -> &'static str {
    let subject = || scratchcrew_base::git::subject(&worker.work);
    match worker.place.tree {
        Tree::Copy if subject().is_ok_and(|subject| subject == scratchcrew_base::git::STAGED) => "change-staged",
        Tree::Copy => "change-range",
        Tree::Own | Tree::Given(_) | Tree::Checkout => "change-tree",
    }
}

/// The reviewers of a change in code. The reviewers of a plan see no change.
fn reviews_change(role: &str) -> bool {
    matches!(role, "reviewer" | scratchcrew_config::roles::TASK_REVIEWER | scratchcrew_config::roles::FINAL_REVIEWER)
}

/// The commit with the code of before the change, by the name that git takes in the work folder of
/// a reviewer. A copy holds the change as its last commit, as `change_note` and the task of a
/// task-reviewer say. In every other work folder the change is not committed.
fn base_commit(tree: &Tree) -> &'static str {
    match tree {
        Tree::Copy => "HEAD~1",
        Tree::Own | Tree::Given(_) | Tree::Checkout => "HEAD",
    }
}

/// The plan of the whole work and the answers of its planner. A reviewer gets an outline, as a long
/// review sends its whole context again with each request.
fn background(worker: &Worker) -> Result<String> {
    let (worker_dir, answers) = (&worker.worker_dir, worker.answers());
    let plan = worker.settings.plan.as_deref();
    if let Some(plan) = plan.filter(|_| scratchcrew_plan::report::is_reviewer(worker.role())) {
        return Ok(outline(worker_dir, plan, answers.as_deref())? + "\n");
    }
    let mut text = String::new();
    if let Some(plan) = plan {
        text += &format!("{}\n\n{}\n\n", note(worker_dir, "plan-background", "")?, read(plan)?);
    }
    if let (Some(answers), Some(plan)) = (answers.filter(|file| file.is_file()), &worker.plan) {
        let mine = crate::ask::read_for_task(worker_dir, &answers, Some(&read(plan)?), worker.settings.plan_task())?;
        if let Some(mine) = mine.filter(|t| !t.is_empty()) {
            text += &format!("{}\n\n", note(worker_dir, "plan-answers", &mine)?);
        }
    }
    Ok(text)
}

/// The note that says what a reviewer of the whole work checks it against, with its value: the
/// brief of the plan, or the task file of work without a plan, such as the one task of a small goal.
fn basis(role: &str, plan: Option<&Path>) -> Option<(&'static str, String)> {
    match (role, plan) {
        ("reviewer" | scratchcrew_config::roles::FINAL_REVIEWER, Some(plan)) => Some(("plan-brief", plan.display().to_string())),
        (scratchcrew_config::roles::FINAL_REVIEWER, None) => Some(("task-basis", String::new())),
        _ => None,
    }
}

/// The line of each section of the plan, its specification, and the line and question of each answer.
fn outline(worker_dir: &Path, plan: &Path, answers: Option<&Path>) -> Result<String> {
    let text = read(plan)?;
    let mut out = note(worker_dir, "plan-outline", &plan.display().to_string())? + "\n\n";
    for (line, heading) in scratchcrew_plan::plan::heading_lines(&text) {
        out += &format!("- line {line}: {heading}\n");
    }
    if let Some(specification) = scratchcrew_plan::plan::specification(&text) {
        out += &format!("\n{}\n", specification.trim_end());
    }
    if let Some(answers) = answers.filter(|file| file.is_file()) {
        let lines = crate::ask::outline(&read(answers)?);
        if !lines.is_empty() {
            out += &format!("\n{}\n\n{}\n", note(worker_dir, "answers-outline", &answers.display().to_string())?, lines.join("\n"));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reviewer_of_the_whole_work_checks_it_against_the_plan_or_the_task_file() {
        let plan = Path::new("/r/plan.md");
        let cases = [
            ("final-reviewer", Some(plan), Some(("plan-brief", "/r/plan.md"))),
            ("final-reviewer", None, Some(("task-basis", ""))),
            ("reviewer", Some(plan), Some(("plan-brief", "/r/plan.md"))),
            ("reviewer", None, None),
            ("task-reviewer", Some(plan), None),
            ("plan-reviewer", Some(plan), None),
            ("coder", None, None),
        ];
        for (role, plan, expected) in cases {
            let found = basis(role, plan);
            assert_eq!(found.as_ref().map(|(name, value)| (*name, value.as_str())), expected, "{role}");
        }
        let worker_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker");
        let brief = note(&worker_dir, "plan-brief", "/r/plan.md").unwrap();
        assert!(brief.contains("`scratchcrew plan brief /r/plan.md`") && !brief.contains("PLAN"), "{brief}");
        let task = note(&worker_dir, "task-basis", "").unwrap();
        assert!(task.contains("That task file is the specification, and its acceptance criteria are the checklist."), "{task}");
        let persona = scratchcrew_base::prompts::load(&worker_dir, "final-reviewer").unwrap().text;
        assert!(!persona.contains("plan brief") && persona.contains("`## What this review checks against`"), "the persona fits work with and without a plan");
    }

    #[test]
    fn the_planner_and_each_reviewer_decide_the_tests_and_a_writer_does_not() {
        let cases = [
            ("planner", true),
            ("plan-reviewer", true),
            ("reviewer-alternative", true),
            ("task-reviewer", true),
            ("reviewer", true),
            ("final-reviewer", true),
            ("coder", false),
            ("frontend", false),
            ("senior", false),
            ("researcher", false),
            ("scout", false),
        ];
        for (role, expected) in cases {
            assert_eq!(decides_tests(role), expected, "{role}");
        }
        let worker_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker");
        let text = note(&worker_dir, "tests-lean", "").unwrap();
        assert!(text.starts_with("Note of the harness:") && text.contains("setting `tests` of `[plan]`"), "{text}");
    }

    #[test]
    fn a_worker_hears_what_holds_for_its_container_service() {
        // The variable of the caller wins over the setting of the role, as in the view of the sandbox.
        let cases = [
            (None, false, true, true, Containers::Without),
            (None, true, true, true, Containers::KeepUser),
            (None, true, true, false, Containers::Plain),
            (Some("1"), false, true, true, Containers::KeepUser),
            (Some("1"), false, true, false, Containers::Plain),
            (Some("0"), true, true, true, Containers::Without),
            (Some("yes"), true, true, false, Containers::Without),
            // The role may use the service, but this computer has none.
            (None, true, false, false, Containers::Without),
            (Some("1"), false, false, true, Containers::Without),
        ];
        for (variable, setting, service, keeps_user, expected) in cases {
            let own = scratchcrew_sandbox::sandbox::gets_containers(variable, setting);
            assert_eq!(Containers::of(own, service, keeps_user), expected, "{variable:?} {setting} {service} {keeps_user}");
        }
        assert_eq!([Containers::Without.note(), Containers::KeepUser.note(), Containers::Plain.note()], [Some("no-containers"), Some("image-size"), None]);
        let worker_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker");
        let text = note(&worker_dir, "no-containers", "").unwrap();
        assert!(text.starts_with("Note of the harness:") && text.contains("`Not checked:`"), "{text}");
        let text = note(&worker_dir, "image-size", "").unwrap();
        assert!(text.starts_with("Note of the harness:") && text.contains("`podman save IMAGE | wc -c`") && !text.contains("no container service"), "{text}");
    }

    #[test]
    fn each_reviewer_of_code_gets_the_commit_of_the_code_before_the_change() {
        let given = Tree::Given("/w".into());
        let cases = [
            ("task-reviewer", Tree::Copy, Some("HEAD~1")),
            ("reviewer", Tree::Copy, Some("HEAD~1")),
            ("final-reviewer", Tree::Copy, Some("HEAD~1")),
            ("reviewer", given.clone(), Some("HEAD")),
            ("task-reviewer", given, Some("HEAD")),
            ("reviewer", Tree::Checkout, Some("HEAD")),
            ("plan-reviewer", Tree::Copy, None),
            ("reviewer-alternative", Tree::Copy, None),
            ("coder", Tree::Own, None),
        ];
        for (role, tree, expected) in cases {
            assert_eq!(reviews_change(role).then(|| base_commit(&tree)), expected, "{role} in {tree:?}");
        }
        let worker_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker");
        let text = note(&worker_dir, "base-code", "HEAD~1").unwrap();
        assert!(text.contains("is the commit `HEAD~1`.") && text.contains("run `git show HEAD~1:<path>`.") && !text.contains("{TEXT}"), "{text}");
    }
}
