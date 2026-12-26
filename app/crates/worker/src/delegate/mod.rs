//! `scratchcrew delegate`: the start of one worker of crewhand on one task, its whole life, and what its caller
//! gets. It picks the model, makes the work tree, the code index and the sandbox, runs the turns of
//! the worker and the reviews of its change, and prints the report. A person calls it, and `scratchcrew
//! run`, `scratchcrew plan make` and `scratchcrew ask` start it as a process of its own (`command`).

pub mod check_end;
mod finish;
pub use finish::FAILED;
mod input;
pub mod models;
mod own_checks;
mod planner;
mod review;
mod sandbox;
pub mod session;
mod settings;
pub mod shell;
mod stop;
pub mod turns;
pub use turns::{ACCOUNT_REFUSED, LIMIT_REACHED, NO_SERVICE, unserved};

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use anyhow::{Context, Result};

use crate::events::{self, Event};
use crate::harness::{self, Mode};
use crate::review_task;
use scratchcrew_base::git::{self, TreeKind};
use scratchcrew_base::prompts::{self, Files};
use scratchcrew_base::run_dir::RunDir;
use scratchcrew_base::vars::Vars;
use scratchcrew_config::config::{Config, ORCHESTRATOR_KEYS};
use scratchcrew_config::roles;
use settings::Settings;
use stop::{Guard, Leftovers};
use turns::{Harness, Session};

/// The exit status of a call that names something wrong, such as an unknown role. The worker did
/// not start.
const REFUSED: i32 = 2;

/// The name of the subcommand, by which `is_worker` knows the process of a worker.
const COMMAND: &str = "delegate";

/// What `scratchcrew delegate` gets on its command line.
#[derive(Debug, Clone, clap::Args)]
pub struct Call {
    /// The role of the worker
    #[arg(value_parser = clap::builder::PossibleValuesParser::new(roles::BUILT_IN))]
    pub role: String,
    /// The file with the task
    pub task: PathBuf,
    /// The model. Without it, scratchcrew picks the model from scratchcrew.toml
    pub model: Option<String>,
}

/// The command that starts a worker with the program `scratchcrew`.
pub fn command(scratchcrew: &Path, role: &str, task: &Path) -> Command {
    let mut command = Command::new(scratchcrew);
    command.args([COMMAND, role]).arg(task);
    command
}

/// True for the command line of a worker that `command` or a person started.
pub(crate) fn is_worker(args: &[String]) -> bool {
    matches!(args, [program, command, ..] if command == COMMAND && program.rsplit('/').next().is_some_and(|name| name.starts_with("scratchcrew")))
}

/// A wrong call: its text goes to the caller as it is, with the status `REFUSED`.
#[derive(Debug)]
struct Refused(String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

/// Runs one worker to its end and gives the exit status of `scratchcrew delegate`.
pub async fn run(config: &Config, call: &Call) -> Result<i32> {
    let left = Leftovers::watch();
    let _guard = Guard(left.clone());
    match work(config, call, &left).await {
        Err(error) if error.is::<Refused>() => {
            eprintln!("{error}");
            Ok(REFUSED)
        }
        done => done,
    }
}

/// How a worker works: what it may write, and where.
#[derive(Debug, Clone, PartialEq)]
struct Place {
    mode: Mode,
    tree: Tree,
}

#[derive(Debug, Clone, PartialEq)]
enum Tree {
    /// A new work tree on a branch, which stays for `scratchcrew take`.
    Own,
    /// A copy for a reviewer who runs the build and the tests, removed at the end.
    Copy,
    Given(PathBuf),
    /// The checkout of the repository, for a role that only reads.
    Checkout,
}

impl Place {
    /// `given` is the work tree that the caller names, if any, and `is_checkout` says that it is the
    /// repository itself.
    fn of(role: &str, files: Files, given: Option<&Path>, is_checkout: bool) -> Place {
        let tree = given.map(|tree| Tree::Given(tree.to_path_buf()));
        if files == Files::Write {
            return Place { mode: Mode::WorkspaceWrite, tree: tree.unwrap_or(Tree::Own) };
        }
        if scratchcrew_plan::report::is_reviewer(role) {
            // The repository itself is the same as no work tree. That of a worker stays as it is.
            return match tree.filter(|_| !is_checkout) {
                Some(tree) => Place { mode: Mode::ReadOnly, tree },
                None => Place { mode: Mode::WorkspaceWrite, tree: Tree::Copy },
            };
        }
        Place { mode: Mode::ReadOnly, tree: tree.unwrap_or(Tree::Checkout) }
    }

    /// True if the change in the work folder is the result of this worker.
    fn keeps_change(&self) -> bool {
        self.mode == Mode::WorkspaceWrite && self.tree != Tree::Copy
    }
}

/// One worker after its start: what each later step reads.
struct Worker<'a> {
    call: &'a Call,
    settings: &'a Settings,
    place: Place,
    worker_dir: PathBuf,
    scratchcrew: PathBuf,
    repo: PathBuf,
    work: PathBuf,
    id: String,
    run: RunDir,
    vars: Vars,
    /// The task file of the caller, and the part of it that is the task of this worker.
    task_file: PathBuf,
    task: PathBuf,
    /// The plan that the worker can ask about.
    plan: Option<PathBuf>,
    left: &'a Leftovers,
}

impl Worker<'_> {
    fn role(&self) -> &str {
        &self.call.role
    }

    fn answers(&self) -> Option<PathBuf> {
        self.plan.as_ref().map(|plan| plan.with_extension("answers.md"))
    }

    /// A lost line of the event log costs only the view of the worker, so the worker goes on.
    fn event(&self, event: Event) {
        if let Some(path) = events::path()
            && let Err(error) = events::append(&path, event)
        {
            eprintln!("warning: cannot write the event log {}: {error}", path.display());
        }
    }

    /// The change of the worker as one commit on its start. The work tree stays as it is.
    fn snapshot(&self) -> Result<String> {
        crate::change::commit(&self.repo, &self.work, self.settings.change_base.as_deref())
    }
}

/// The files of the call and its repository, checked before anything starts.
fn checked(call: &Call, settings: &Settings) -> Result<(PathBuf, PathBuf)> {
    let task = call.task.canonicalize().with_context(|| format!("cannot find the task file {}", call.task.display()))?;
    let here = std::env::current_dir()?;
    let repo = git::top(&here).map_err(|_no_repository| {
        Refused(format!("scratchcrew delegate starts a worker for a git repository, but {} is in none. Change to the repository first.", here.display()))
    })?;
    // Else a worker could read or change other work.
    if let Some(tree) = &settings.worktree
        && git::git_dir(tree).ok() != Some(git::git_dir(&repo)?)
    {
        return Err(Refused(format!("WORKTREE is not a worktree of this repository: {}", tree.display())).into());
    }
    Ok((task, repo))
}

/// The variables of the worker before its model is chosen: no settings of its task, which a worker
/// that it starts would take for its own, and the address and the token of the scratchcrew server.
fn first_vars(config: &Config, repo: &Path, scratchcrew: &Path) -> Result<Vars> {
    let mut vars = Vars::default();
    for name in harness::WORKER_VARS {
        vars.remove(name);
    }
    let dir = scratchcrew_base::paths::config_dir()?;
    let file = scratchcrew_config::config::token_file(&dir);
    if file.is_file() {
        // It opens the code index of this repository only.
        let token = scratchcrew_config::config::load_or_create_token(&dir)?;
        vars.set("SCRATCHCREW_TOKEN", scratchcrew_base::scope::token(&token, &scratchcrew_index::index::git_home(repo)?));
    } else {
        eprintln!("warning: no {}, so the worker has no web tools. Run: scratchcrew serve", file.display());
        vars.remove("SCRATCHCREW_TOKEN");
    }
    vars.set("SCRATCHCREW_URL", vars.get("SCRATCHCREW_URL").unwrap_or_else(|| config.mcp_url()));
    // Workers run "scratchcrew artifacts" and "scratchcrew find".
    let folder = scratchcrew.parent().unwrap_or(Path::new("/")).display().to_string();
    vars.set("PATH", vars.get("PATH").map_or(folder.clone(), |path| format!("{folder}:{path}")));
    Ok(vars)
}

fn work_folder(call: &Call, place: &Place, settings: &Settings, repo: &Path, left: &Leftovers) -> Result<PathBuf> {
    let made = |kind| git::add_worktree(repo, &git::worktrees_folder()?, &call.role, kind, settings.start_commit.as_deref());
    match &place.tree {
        Tree::Own => made(TreeKind::Branch),
        Tree::Copy => {
            let copy = made(TreeKind::Detach)?;
            left.copy(repo, &copy);
            Ok(copy)
        }
        Tree::Given(tree) => Ok(std::path::absolute(tree)?),
        Tree::Checkout => Ok(repo.to_path_buf()),
    }
}

async fn work(config: &Config, call: &Call, left: &Leftovers) -> Result<i32> {
    let started = Instant::now();
    let settings = Settings::from_env()?;
    let (task_file, repo) = checked(call, &settings)?;
    let worker_dir = config.worker_dir.canonicalize().with_context(|| format!("no folder of the worker files {}", config.worker_dir.display()))?;
    let scratchcrew = scratchcrew_base::procs::own_program().context("cannot name the program scratchcrew")?;
    let mut vars = first_vars(config, &repo, &scratchcrew)?;
    let run = RunDir::make()?;
    left.run(&run.0);
    let demand = models::Demand {
        role: &call.role,
        model: call.model.clone(),
        jobs: settings.jobs,
        can_wait: settings.can_wait,
        retry: settings.retry,
        resume_later: settings.resume_later || settings.review,
        after_wait: settings.after_wait,
    };
    let web = input::Web::at_start(config, &vars, &worker_dir).await;
    let chosen = models::prepare(config, &demand, &worker_dir, &run, web.section.as_deref()).await?;
    let keys = config.key_variables();
    for key in ORCHESTRATOR_KEYS.iter().filter(|name| !keys.iter().any(|key| key == *name)) {
        vars.remove(key);
    }
    let id = settings.id.clone().unwrap_or_else(|| format!("w-{}-{}", scratchcrew_base::clock::now_secs(), std::process::id()));
    vars.set("SCRATCHCREW_WORKER", &id);
    for (name, value) in scratchcrew_webcache::webcache::worker_env(config, &id) {
        vars.set(&name, value);
    }
    let is_checkout = settings.worktree.as_ref().is_some_and(|tree| tree.canonicalize().ok() == repo.canonicalize().ok());
    let place = Place::of(&call.role, prompts::load(&worker_dir, &call.role)?.files, settings.worktree.as_deref(), is_checkout);
    // Each step that runs a command for the worker has the settings of its role, also the index at its start.
    sandbox::of_role(&mut vars, &run, &config.sandbox, &call.role)?;
    let (task, plan) = (settings.task_part(&task_file, &run)?, settings.asked_plan(&task_file));
    sandbox::refuse_hidden(&vars, (&call.role, settings.session.is_some()), (&task, &sandbox::task_files(&task_file, &settings)), &repo, &worker_dir, &scratchcrew)?;
    let work = work_folder(call, &place, &settings, &repo, left)?;
    if place.mode == Mode::WorkspaceWrite {
        say(&format!("worktree: {}\n", work.display()))?;
    }
    vars.set("SCRATCHCREW_CODE", harness::code_tools(&run)?);
    let worker = Worker { call, settings: &settings, place, worker_dir, scratchcrew, repo, work, id, run, vars, task_file, task, plan, left };
    live(config, worker, &chosen, &web, started).await
}

fn millis(time: std::time::Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

/// The life of a worker whose model and work folder are ready.
async fn live(config: &Config, mut worker: Worker<'_>, chosen: &models::Chosen, web: &input::Web, started: Instant) -> Result<i32> {
    let mut setup = crate::events::Setup { model_ms: millis(started.elapsed()), ..Default::default() };
    let step = Instant::now();
    let index = input::index(&worker, web)?;
    setup.index_ms = millis(step.elapsed());
    let taken = input::index_start(&worker);
    (setup.index_graph, setup.index_libraries) = (taken.map(|start| start.graph), taken.map(|start| start.libraries));
    let step = Instant::now();
    let room = sandbox::enter(&mut worker, &config.secret_variables())?;
    setup.sandbox_ms = millis(step.elapsed());
    let answers_before = worker.answers().and_then(|f| std::fs::read_to_string(f).ok()).map_or(0, |text| crate::ask::count(&text));
    // Without the count, the worker starts to count at its first tool call.
    if let Err(error) = crate::plan_change::start(&worker.run, answers_before) {
        eprintln!("warning: the count of the answers of the planner is not written: {error:#}");
    }
    note_start(&worker)?;
    let sessions = crate::workers::sessions_of(&worker.work)?;
    // Several workers can run in one folder at once. A mark in the input finds the session of this
    // one among them: to continue it, to count its tokens, and so that a planner can answer
    // questions of workers later, with all that it read and thought.
    let mark = worker.settings.session.is_none().then(|| format!("<!-- scratchcrew run {} -->", worker.run.name()));
    let records_before = worker.settings.session.as_ref().map_or(0, |id| session::records(&sessions, id));
    let hidden = sandbox::file_notes(&mut worker, room.sandboxed);
    let hard_limit = worker.settings.hard_limit.clone().or_else(|| chosen.hard_limit_minutes.map(|minutes| format!("{minutes}m")));
    let limit = hard_limit.as_deref().map(crate::crewhand::timeout_secs).transpose()?.flatten();
    let vars = room.vars(&worker.vars)?;
    let step = Instant::now();
    let launch = harness::launch(config, &worker.setup(&room, &sessions, hard_limit.clone()), &worker.work, &vars).await?;
    setup.launch_ms = millis(step.elapsed());
    worker.event(finish::start_event(&worker, &sessions, mark.as_deref(), setup));
    let text = input::text(
        &worker,
        &input::Parts {
            mark: mark.as_deref(),
            index: &index,
            web: web.section.as_deref(),
            hidden: hidden.as_deref(),
            runs_product: config.review.iteration_runs_product,
            tests: config.plan.tests,
            without_containers: input::without_containers(scratchcrew_sandbox::sandbox::gets_containers(
                worker.vars.get(scratchcrew_sandbox::sandbox::CONTAINERS).as_deref(),
                config.sandbox.of_role(worker.role()).containers,
            )),
        },
    )?;
    let harness = Harness { launch: &launch, vars: &vars, work: &worker.work, run: &worker.run, limit: limit.map(std::time::Duration::from_secs), left: worker.left };
    let mut session = Session::start(&harness, &worker, &sessions, mark.as_deref(), &text)?;
    session.keep_going(&worker)?;
    own_checks::run(&worker, &mut session)?;
    let review = review::run(&worker, &mut session)?;
    let plan_findings = planner::correct(&worker, &mut session)?;
    // The role resolved before the worker started, so an error here cannot come.
    let endpoint = scratchcrew_config::roles::Role::resolve(config, &worker.call.role).ok().and_then(|role| role.endpoint);
    let server = scratchcrew_config::roles::server_table(endpoint.as_deref());
    let end = finish::End { sessions: &sessions, records_before, answers_before, plan_findings, review, started, limit: hard_limit.unwrap_or_default(), server };
    finish::finish(&worker, &session, &end)
}

impl Worker<'_> {
    fn setup(&self, room: &sandbox::Entered, sessions: &Path, hard_limit: Option<String>) -> harness::Worker {
        harness::Worker {
            role: self.call.role.clone(),
            worker_dir: self.worker_dir.clone(),
            run: self.run.0.clone(),
            mode: self.place.mode,
            repo: self.repo.clone(),
            task: self.task.clone(),
            plan: self.plan.clone(),
            answers: self.answers(),
            task_no: self.settings.any_task_no(),
            sandboxed: room.sandboxed,
            tmp: room.lasting_tmp(),
            sessions: Some(sessions.to_path_buf()),
            hard_limit,
        }
    }
}

/// Notes the commit that a task of a plan starts from, so that the review of a join sees the change
/// of its whole group.
fn note_start(worker: &Worker) -> Result<()> {
    let (Some(plan), Some(number), true) = (&worker.plan, worker.settings.task_no, worker.place.keeps_change()) else { return Ok(()) };
    let head = crate::change::head(&worker.repo, &worker.work)?;
    let file = review_task::starts_file(plan);
    let line = format!("{number} {head}\n");
    std::fs::OpenOptions::new().create(true).append(true).open(&file).and_then(|mut f| f.write_all(line.as_bytes())).with_context(|| format!("cannot write {}", file.display()))
}

/// Prints text for the caller. A caller that is gone ends the worker with an error, not a panic.
fn say(text: &str) -> Result<()> {
    let mut out = std::io::stdout().lock();
    out.write_all(text.as_bytes()).and_then(|()| out.flush()).context("cannot print the result of the worker")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_role_gets_its_place() {
        let tree = Path::new("/t");
        let given = || Tree::Given(tree.to_path_buf());
        let cases = [
            ("coder", Files::Write, None, false, Mode::WorkspaceWrite, Tree::Own, true),
            ("coder", Files::Write, Some(tree), false, Mode::WorkspaceWrite, given(), true),
            ("task-reviewer", Files::Read, None, false, Mode::WorkspaceWrite, Tree::Copy, false),
            ("reviewer", Files::Read, Some(tree), false, Mode::ReadOnly, given(), false),
            ("final-reviewer", Files::Read, Some(tree), true, Mode::WorkspaceWrite, Tree::Copy, false),
            ("planner", Files::Read, None, false, Mode::ReadOnly, Tree::Checkout, false),
            ("scout", Files::Read, Some(tree), true, Mode::ReadOnly, given(), false),
        ];
        for (role, files, given, is_checkout, mode, tree, keeps) in cases {
            let place = Place::of(role, files, given, is_checkout);
            assert_eq!(place, Place { mode, tree }, "{role}");
            assert_eq!(place.keeps_change(), keeps, "{role}");
        }
    }

    #[test]
    fn the_process_of_a_worker_is_known_by_its_command_line() {
        let line = |text: &str| text.split(' ').map(String::from).collect::<Vec<_>>();
        let command = command(Path::new("/opt/bin/scratchcrew"), "coder", Path::new("/t.md"));
        let started: Vec<String> = std::iter::once(command.get_program()).chain(command.get_args()).map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(started, line("/opt/bin/scratchcrew delegate coder /t.md"));
        assert!(is_worker(&started) && is_worker(&line("scratchcrew delegate planner goal.md big-model")));
        for not in ["scratchcrew run plan.md", "timeout 9 scratchcrew delegate coder t.md", "crewhand run -c /r/crewhand.json", "git delegate x", "scratchcrew"] {
            assert!(!is_worker(&line(not)), "{not}");
        }
    }
}
