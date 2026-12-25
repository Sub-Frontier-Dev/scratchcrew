//! The config of crewhand for one worker, and the command line that starts it (`Launch`). This module
//! decides which hooks and command tools a worker gets. The variables that switch them are read in
//! `Switches::from_env`. SCRATCHCREW_INDEX and SCRATCHCREW_BUILD follow the one rule of `index::enabled` and
//! `index::build_allowed`, which the index reads too.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use scratchcrew_base::prompts::{self, Files};
use scratchcrew_base::run_dir::RunDir;
use scratchcrew_base::vars::Vars;

/// The default time limit of one answer of the planner to `ask_planner`.
pub const ASK_SECONDS: u64 = 900;

/// The variables that set up the task of one worker (`delegate::settings`). Whoever starts another
/// one, such as `scratchcrew run` or a review, must not pass them on. `SCRATCHCREW_WORKER` is not in the list: a
/// nested worker reads it to name its parent.
pub const WORKER_VARS: [&str; 18] = [
    "TASK_NO",
    "PLAN",
    "CHECKLIST",
    "SESSION_ID",
    "WORKTREE",
    "REVIEW",
    "RETRY",
    "JOBS",
    "CAN_WAIT",
    "START_COMMIT",
    "CHANGE_BASE",
    "TASK_NOTE",
    "RESULT",
    "SCRATCHCREW_WORKER_ID",
    "ASK_PLAN",
    "ASK_TASK_NO",
    "RESUME_LATER",
    crate::stages::STAGE_VAR,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    ReadOnly,
    WorkspaceWrite,
}

impl Mode {
    /// The permission of crewhand for this mode.
    pub fn permission(self) -> crewhand_protocol::config::Permission {
        match self {
            Mode::ReadOnly => crewhand_protocol::config::Permission::ReadOnly,
            Mode::WorkspaceWrite => crewhand_protocol::config::Permission::WorkspaceWrite,
        }
    }
}

/// One worker, as `scratchcrew delegate` set it up.
#[derive(Debug, Clone)]
pub struct Worker {
    pub role: String,
    /// The folder of the worker files of scratchcrew.
    pub worker_dir: PathBuf,
    /// The run folder of the worker, which holds the models part of the config.
    pub run: PathBuf,
    pub mode: Mode,
    /// The repository, where a planner that answers a question starts.
    pub repo: PathBuf,
    pub task: PathBuf,
    /// The plan that the worker can ask about, and the file with its answers.
    pub plan: Option<PathBuf>,
    pub answers: Option<PathBuf>,
    /// The task of the worker in that plan.
    pub task_no: Option<String>,
    /// The commands of the worker run in the sandbox.
    pub sandboxed: bool,
    /// The /tmp of the commands that lasts for the whole worker, if it has one.
    pub tmp: Option<PathBuf>,
    pub sessions: Option<PathBuf>,
    /// The hard limit of the worker, as `timeout` takes it.
    pub hard_limit: Option<String>,
}

/// The variables that switch hooks and tools of a worker. See the help text of `scratchcrew delegate`.
#[derive(Debug, Clone)]
pub struct Switches {
    pub index: bool,
    pub build: bool,
    pub ask: bool,
    /// SCRATCHCREW_ASK_SECONDS, which only a worker with ask_planner reads
    pub ask_seconds: Option<String>,
    pub crewhand_bin: String,
}

impl Switches {
    pub fn from_env() -> Result<Switches> {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        let on = |name: &str| var(name).is_none_or(|v| v != "0");
        Ok(Switches {
            index: scratchcrew_index::index::enabled(),
            build: scratchcrew_index::index::build_allowed(),
            ask: on("SCRATCHCREW_ASK"),
            ask_seconds: var("SCRATCHCREW_ASK_SECONDS"),
            crewhand_bin: var("CREWHAND_BIN").unwrap_or_else(|| "crewhand".into()),
        })
    }
}

/// The command line that starts the harness of a worker, with the option that names a session to continue.
#[derive(Debug, Clone, PartialEq)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub resume: String,
}

impl Launch {
    /// The arguments with the session to continue, if any, and `-` for the task on standard input.
    pub fn args(&self, session: Option<&str>) -> Vec<String> {
        let mut args = self.args.clone();
        if let Some(id) = session {
            args.extend([self.resume.clone(), id.to_string()]);
        }
        args.push("-".into());
        args
    }
}

pub fn code_tools(run: &RunDir) -> Result<String> {
    let file = run.code_tools();
    Ok(std::fs::read_to_string(&file).with_context(|| format!("cannot read {}", file.display()))?.trim().to_string())
}

pub fn index_notes(run: &RunDir, switches: &Switches) -> Result<bool> {
    Ok(switches.index && code_tools(run)? != "none")
}

pub fn sandbox_wrapper(worker_dir: &Path) -> PathBuf {
    worker_dir.join("sandbox/bwrap-keep-tmp")
}

/// The sandbox wrapper in which a build of the index may run the build tool: only in the room of
/// a worker that writes, and only with SCRATCHCREW_BUILD.
fn index_runner(worker: &Worker, switches: &Switches, worker_dir: &Path) -> Option<PathBuf> {
    (worker.tmp.is_some() && switches.build).then(|| sandbox_wrapper(worker_dir))
}

/// The hook of the code index before a command of a worker: `scratchcrew hook before-tool`.
pub fn index_before_hook(worker: &Worker, scratchcrew: &Path, worker_dir: &Path) -> Vec<String> {
    let path = |p: &Path| p.display().to_string();
    vec![path(scratchcrew), "hook".into(), "before-tool".into(), "--worker-dir".into(), path(worker_dir), "--run".into(), path(&worker.run), "--repo".into(), path(&worker.repo)]
}

pub fn index_hook(worker: &Worker, switches: &Switches, scratchcrew: &Path, worker_dir: &Path) -> Vec<String> {
    let path = |p: &Path| p.display().to_string();
    let mut command = vec![path(scratchcrew), "hook".into(), "after-tool".into(), "--worker-dir".into(), path(worker_dir), "--run".into(), path(&worker.run)];
    command.extend(["--repo".into(), path(&worker.repo)]);
    if let Some(runner) = index_runner(worker, switches, worker_dir) {
        command.extend(["--runner".into(), path(&runner)]);
    }
    command
}

/// The tool ask_planner of one worker: `scratchcrew ask` with the plan of the worker, and the texts that
/// the model reads. The rules of the tool live only in `scratchcrew ask`.
#[derive(Debug, Clone, PartialEq)]
pub struct AskTool {
    pub command: Vec<String>,
    pub description: String,
    pub question: String,
    pub timeout_secs: u64,
}

/// The tool ask_planner of a worker that writes and whose task comes from a plan, or None.
/// `worker_dir` is the absolute folder of the worker files.
pub fn ask(worker: &Worker, switches: &Switches, scratchcrew: &Path, worker_dir: &Path) -> Result<Option<AskTool>> {
    let (Some(plan), Some(answers)) = (&worker.plan, &worker.answers) else { return Ok(None) };
    if !switches.ask || prompts::load(&worker.worker_dir, &worker.role)?.files != Files::Write {
        return Ok(None);
    }
    let seconds: u64 = match &switches.ask_seconds {
        Some(text) => text.parse().with_context(|| format!("SCRATCHCREW_ASK_SECONDS is not a number of seconds: {text}"))?,
        None => ASK_SECONDS,
    };
    let texts = prompts::Parts::load(worker_dir, "ask-planner.md")?;
    let path = |p: &Path| p.display().to_string();
    let mut command = vec![path(scratchcrew), "ask".into(), "--worker-dir".into(), path(worker_dir), "--repo".into(), path(&worker.repo), "--plan".into(), path(plan)];
    command.extend(["--task".into(), path(&worker.task), "--answers".into(), path(answers), "--role".into(), worker.role.clone()]);
    command.extend(["--seconds".into(), seconds.to_string(), "--run".into(), path(&worker.run)]);
    if let Some(task_no) = worker.task_no.as_ref().filter(|t| !t.is_empty()) {
        command.extend(["--task-no".into(), task_no.clone()]);
    }
    Ok(Some(AskTool { command, description: texts.get("description", &[]), question: texts.get("question", &[]), timeout_secs: crate::ask::tool_seconds(seconds) }))
}

pub fn setup_crewhand(setup: &crate::crewhand::Setup) -> Result<Launch> {
    let run = RunDir(setup.worker.run.clone());
    crate::crewhand::write(&run.crewhand_config(), &crate::crewhand::worker(setup)?)?;
    let config = |file: PathBuf| ["-c".to_string(), file.display().to_string()];
    // The outcome in JSON names the endpoint and the answer of a model server that did not serve.
    let output = ["--output".to_string(), "json".to_string()];
    let args = [vec!["run".to_string()], config(run.crewhand_models()).to_vec(), config(run.crewhand_config()).to_vec(), output.to_vec()].concat();
    Ok(Launch { program: setup.switches.crewhand_bin.clone(), args, resume: "--resume".into() })
}

/// The process of a harness that this module started, by its command line: crewhand with the config of
/// a run folder.
pub fn is_harness(args: &[String]) -> bool {
    args.windows(2).any(|w| matches!(w, [flag, file] if flag == "-c" && Path::new(file).file_name().is_some_and(|n| n == scratchcrew_base::run_dir::CREWHAND_CONFIG)))
}

/// Refuses a worker that writes in the sandbox from a work folder that holds its own git folder,
/// as a plain checkout does. The sandbox mounts that git folder read only, so that no hook of git
/// that a command writes runs outside it, and a folder that the commands can write cannot hold a
/// mount: a command could swap it for a link to a hidden folder. A git work tree keeps its git
/// folder outside.
pub fn check_work_folder(worker: &Worker, work: &Path) -> Result<()> {
    if !worker.sandboxed || worker.mode != Mode::WorkspaceWrite {
        return Ok(());
    }
    let (work, git) = (scratchcrew_sandbox::sandbox::real(work), scratchcrew_sandbox::sandbox::real(&scratchcrew_index::index::git_home(work)?));
    if git.starts_with(&work) {
        bail!(
            "the work folder {} holds its git folder, so a {} worker in the sandbox cannot write there. Give it a git work tree (git worktree add), as scratchcrew does without WORKTREE.",
            work.display(),
            worker.role
        );
    }
    Ok(())
}

/// Writes the config of crewhand for this worker into its run folder, and gives the command line that
/// starts it. `vars` are the variables that crewhand gets.
pub async fn launch(config: &scratchcrew_config::config::Config, worker: &Worker, work: &Path, vars: &Vars) -> Result<Launch> {
    check_work_folder(worker, work)?;
    let switches = Switches::from_env()?;
    let scratchcrew = scratchcrew_base::procs::own_program().context("cannot name the program scratchcrew")?;
    let run = RunDir(worker.run.clone());
    // A worker whose index notes cannot work does not start without them.
    let notes = index_notes(&run, &switches)?;
    let indexer = if notes { Some(scratchcrew_setup::index(config)?) } else { None };
    if let Some(indexer) = &indexer {
        indexer.require()?;
    }
    let url = vars.get("SCRATCHCREW_URL").unwrap_or_else(|| config.mcp_url());
    let own = vars.get("SCRATCHCREW_SANDBOX_OWN").unwrap_or_default();
    let view = worker
        .sandboxed
        .then(|| scratchcrew_sandbox::sandbox::Inputs::of(vars, scratchcrew_index::index::copies_of).map(|i| scratchcrew_sandbox::sandbox::View::new(&i)))
        .transpose()?;
    let setup = crate::crewhand::Setup {
        worker,
        switches: &switches,
        scratchcrew: &scratchcrew,
        url,
        view: view.as_ref(),
        work,
        own: &own,
        user_hooks: &config.hooks.worker,
        command_wait_secs: config.worker.command_wait_secs,
    };
    let launch = setup_crewhand(&setup)?;
    // The code index notes build the index again when a build file changes after this stamp.
    if let Some(indexer) = &indexer {
        let patterns = indexer.build_file_patterns(work).await;
        if patterns.is_empty() {
            eprintln!(
                "warning: no provider of the code index names a build file of {}, so the index notes will not build the index again after a change of the build",
                work.display()
            );
        }
        let notes = scratchcrew_index::index::notes::Setup { scratchcrew, worker_dir: PathBuf::new(), repo: worker.repo.clone(), folder: work.to_path_buf(), run, runner: None };
        // Without a work tree of git the catalog is unknown, and the rule "code index first" stays as it is.
        let catalog = scratchcrew_index::index::work_tree(work).ok().map(|tree| indexer.list_file(&tree));
        scratchcrew_index::index::notes::baseline(&notes, patterns, catalog)?;
    }
    Ok(launch)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shipped() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker")
    }

    fn worker(run: &Path, role: &str) -> Worker {
        Worker {
            role: role.into(),
            worker_dir: shipped(),
            run: run.to_path_buf(),
            mode: Mode::WorkspaceWrite,
            repo: "/r".into(),
            task: "/t.md".into(),
            plan: Some("/p.md".into()),
            answers: Some("/p.answers.md".into()),
            task_no: Some("2".into()),
            sandboxed: true,
            tmp: Some("/tmp/w".into()),
            sessions: None,
            hard_limit: None,
        }
    }

    fn switches() -> Switches {
        Switches { index: true, build: true, ask: true, ask_seconds: None, crewhand_bin: "crewhand".into() }
    }

    #[test]
    fn a_worker_that_writes_in_the_sandbox_needs_a_work_tree_with_its_git_folder_outside() {
        let root = std::env::temp_dir().join(format!("scratchcrew-check-work-{}", scratchcrew_base::paths::random_hex(4)));
        let (repo, tree) = (root.join("repo"), root.join("tree"));
        std::fs::create_dir_all(&repo).unwrap();
        let git = |folder: &Path, args: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(folder).args(args).status().unwrap().success());
        git(&repo, &["init", "-q"]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "start"]);
        git(&repo, &["worktree", "add", "-q", tree.to_str().unwrap()]);
        let coder = worker(&root, "coder");
        for folder in [repo.clone(), repo.join(".")] {
            let refused = check_work_folder(&coder, &folder).unwrap_err().to_string();
            assert!(refused.contains("holds its git folder") && refused.contains("git worktree add"), "{refused}");
        }
        check_work_folder(&coder, &tree).unwrap();
        check_work_folder(&Worker { mode: Mode::ReadOnly, ..worker(&root, "reviewer") }, &repo).unwrap();
        check_work_folder(&Worker { sandboxed: false, ..coder.clone() }, &repo).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    fn run_dir(code: &str) -> PathBuf {
        let run = std::env::temp_dir().join(format!("scratchcrew-harness-{}", scratchcrew_base::paths::random_hex(6)));
        std::fs::create_dir_all(&run).unwrap();
        std::fs::write(run.join("code-tools"), code).unwrap();
        run
    }

    fn parts(w: &Worker, s: &Switches) -> Result<(Vec<String>, Vec<String>)> {
        let setup = crate::crewhand::Setup {
            worker: w,
            switches: s,
            scratchcrew: Path::new("/bin/scratchcrew"),
            url: "http://o/mcp".into(),
            view: None,
            work: Path::new("/w"),
            own: "",
            user_hooks: &[],
            command_wait_secs: None,
        };
        let part = serde_json::to_value(crate::crewhand::worker(&setup)?)?;
        let names = |key: &str, field: &str| part[key].as_array().unwrap().iter().map(|h| h[field].as_str().unwrap().to_string()).collect();
        Ok((names("hooks", "event"), names("tools", "name")))
    }

    #[test]
    fn hooks_and_tools_follow_the_switches_the_role_and_the_room() {
        let run = run_dir("none\n");
        let both = |w: &Worker, s: &Switches| parts(w, s).unwrap();
        // The fence, and the note after a command that failed on the closed web. The last after_tool
        // hook of a worker of a task brings the plan changes of the planner.
        let fence = || vec!["before_tool".to_string(), "after_tool".into()];
        let with_answers = || fence().into_iter().chain(["after_tool".to_string()]).collect::<Vec<_>>();
        assert_eq!(both(&worker(&run, "coder"), &switches()), (with_answers(), vec!["ask_planner".into()]), "no code tools, no index notes");
        std::fs::write(run.join("code-tools"), "short").unwrap();
        let notes = vec!["before_tool".to_string(), "before_tool".into(), "after_tool".into(), "after_tool".into()];
        let with_changes: Vec<String> = notes.iter().cloned().chain(["after_tool".to_string()]).collect();
        assert_eq!(both(&worker(&run, "reviewer"), &switches()), (with_changes, vec![]), "a role that only reads asks no planner, and hears of its answers");
        let no_plan = Worker { plan: None, ..worker(&run, "senior") };
        assert_eq!(both(&no_plan, &switches()), (notes.clone(), vec![]), "no plan, no planner to ask and no answers");
        let no_task = Worker { task_no: None, ..worker(&run, "senior") };
        assert_eq!(both(&no_task, &switches()).0, notes, "a worker without a task has no task that an answer can change");
        let off = Switches { index: false, ask: false, ..switches() };
        assert_eq!(both(&Worker { sandboxed: false, ..worker(&run, "coder") }, &off), (with_answers(), vec![]));
        let hook = |w: &Worker| index_hook(w, &switches(), Path::new("/bin/scratchcrew"), &shipped());
        let no_room = hook(&Worker { tmp: None, ..worker(&run, "coder") });
        assert!(!no_room.iter().any(|a| a == "--runner"), "without a room the build tool does not run: {no_room:?}");
        let roomy = hook(&worker(&run, "coder"));
        assert_eq!(roomy[..3], ["/bin/scratchcrew", "hook", "after-tool"]);
        assert!(roomy.iter().any(|a| a == "--runner"), "{roomy:?}");
        let slow = Switches { ask_seconds: Some("soon".into()), ..switches() };
        assert!(parts(&worker(&run, "reviewer"), &slow).is_ok(), "a worker without ask_planner does not read SCRATCHCREW_ASK_SECONDS");
        assert!(parts(&worker(&run, "coder"), &slow).is_err(), "a worker with ask_planner needs a number of seconds");
        std::fs::remove_file(run.join("code-tools")).unwrap();
        assert!(parts(&worker(&run, "coder"), &switches()).is_err(), "a missing list of code tools is an error");
        std::fs::remove_dir_all(run).unwrap();
    }

    #[test]
    fn a_harness_is_known_by_its_command_line_and_its_wrappers_are_not() {
        let line = |text: &str| text.split(' ').map(String::from).collect::<Vec<_>>();
        assert!(is_harness(&line("/o/crewhand run -c /r/crewhand-models.json -c /r/crewhand.json --resume s -")));
        for not in [
            "scratchcrew delegate coder /t.md",
            "crewhand run -c /x/other.yaml",
            "bash -c make",
            "cargo run -c crewhand.json.bak",
            "other-harness --profile headless --patch /r/scratchcrew.yml -",
        ] {
            assert!(!is_harness(&line(not)), "{not}");
        }
    }
}
