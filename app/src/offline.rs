//! The commands that need no settings of scratchcrew, such as those that the sandbox and
//! the hooks of a worker call.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::cli::{AskArgs, HookAction, PlanAction, RoomAction, SandboxAction, Task};

pub(crate) fn without_settings(task: &Task) -> Option<Result<i32>> {
    let done = match task {
        Task::Plan { action: PlanAction::Check { plan, checklist, review, form } } => plan_check(plan, checklist.as_deref(), review.as_deref(), form),
        Task::Plan { action: PlanAction::Brief { plan } } => printed(read(plan).map(|text| scratchcrew_plan::plan::brief(&text))),
        Task::Wait { plan: Some(plan), minutes } => printed(scratchcrew_run::wait::wait(plan, std::time::Duration::from_secs(minutes * 60)).map(|(_, text)| text)),
        Task::Wait { plan: None, minutes } => printed(scratchcrew_base::steps::wait(std::time::Duration::from_secs(minutes * 60))),
        Task::Change { work, repo, base } => change(work, repo, base.as_deref()),
        Task::Sandbox { action } => sandbox(action),
        Task::Hook { action } => hook(action),
        Task::Ask(args) => ask(args),
        Task::FetchHint { command } => fetch_hint(command),
        Task::Provider { name, arguments } => provider(name, arguments),
        // These read scratchcrew.toml, and `Doctor` runs in main. Each command is named here or above, so
        // that the compiler finds a new one that neither half handles.
        Task::Doctor
        | Task::Up
        | Task::Down
        | Task::Serve
        | Task::Index(_)
        | Task::Clean { .. }
        | Task::Workers { .. }
        | Task::Worker { .. }
        | Task::Find { .. }
        | Task::Gitignore { .. }
        | Task::Lookup { .. }
        | Task::Docs { .. }
        | Task::Artifacts { .. }
        | Task::Delegate(_)
        | Task::Check(_)
        | Task::Take { .. }
        | Task::Run(_)
        | Task::Status
        | Task::Url
        | Task::Token { .. }
        | Task::Model { .. }
        | Task::Scheduler { .. }
        | Task::Dash(_)
        | Task::Graph { .. }
        | Task::Plan { action: PlanAction::Make { .. } | PlanAction::Revise { .. } | PlanAction::Fixes { .. } } => return None,
    };
    Some(done)
}

fn printed(text: Result<String>) -> Result<i32> {
    print!("{}", text?);
    Ok(0)
}

/// The change of a work tree as JSON.
fn change(work: &Path, repo: &Path, base: Option<&str>) -> Result<i32> {
    printed(scratchcrew_worker::change::of(repo, work, base).and_then(|change| Ok(serde_json::to_string(&change)? + "\n")))
}

/// Gives the note of a hook to crewhand. A note without a text is not sent: a worker gains nothing
/// from an empty message, and the warning about its cause is on standard error already.
fn send(answer: &scratchcrew_index::index::notes::Answer) -> Result<()> {
    if !answer.note.trim().is_empty() {
        println!("{}", serde_json::to_string(answer)?);
    }
    Ok(())
}

fn read(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))
}

fn plan_check(plan: &Path, checklist: Option<&Path>, review: Option<&Path>, form: &scratchcrew_plan::plan_check::Form) -> Result<i32> {
    let texts = &scratchcrew_plan::texts::Texts::built_in();
    let text = read(plan)?;
    let checklist = checklist.map(std::fs::read_to_string).transpose().context("cannot read the checklist")?;
    let mut found = scratchcrew_plan::plan_check::check(&text, checklist.as_deref(), texts);
    if let Some(review) = review {
        found.errors.extend(scratchcrew_plan::plan_check::check_review(&text, &read(review)?, texts));
    }
    let (report, status) = found.report();
    match form {
        scratchcrew_plan::plan_check::Form::Report => print!("{report}"),
        // A report that holds no plan, such as the report of a blocked planner, gets no section.
        scratchcrew_plan::plan_check::Form::Section if !scratchcrew_plan::plan::names_tasks(&text) => {}
        scratchcrew_plan::plan_check::Form::Section => print!("{}", found.section(texts)),
    }
    Ok(status)
}

/// Starts one command of a worker in bwrap, and returns only with the reason why it cannot. A
/// command outside a worker gets a network namespace that ends with it, as exec keeps the process.
fn sandbox_run(view: &scratchcrew_sandbox::sandbox::View, inputs: &scratchcrew_sandbox::sandbox::Inputs, given: &[String]) -> anyhow::Error {
    let start = || -> Result<anyhow::Error> {
        let host = scratchcrew_sandbox::sandbox_run::Host::from_env(inputs)?;
        let plan = scratchcrew_sandbox::sandbox_run::plan(view, &host, given);
        let is_link = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink());
        if let Some(why) = scratchcrew_sandbox::sandbox_run::refusal(&plan.args, scratchcrew_sandbox::sandbox::real, is_link) {
            anyhow::bail!("{why}");
        }
        let net = match std::env::var("SCRATCHCREW_SANDBOX_NET").ok().filter(|n| !n.is_empty()) {
            Some(holder) => Some(holder.parse().with_context(|| format!("SCRATCHCREW_SANDBOX_NET is no process: {holder}"))?),
            None => scratchcrew_sandbox::sandbox_net::open(view, std::process::id()).context("no own network for the command")?,
        };
        Ok(scratchcrew_sandbox::sandbox_run::exec(view, &plan, net))
    };
    start().unwrap_or_else(|e| e)
}

fn print_paths(paths: &[PathBuf]) -> i32 {
    for path in paths {
        println!("{}", path.display());
    }
    if paths.is_empty() { 0 } else { scratchcrew_sandbox::sandbox::HIDDEN }
}

fn room(action: &RoomAction) -> Result<i32> {
    use scratchcrew_sandbox::room::{Folders, Room};
    let (folders, home) = (Folders::new(&scratchcrew_base::paths::cache_dir()?), scratchcrew_base::paths::home()?);
    match action {
        RoomAction::Make { work, containers_only } => {
            let room = if *containers_only { Room::for_containers(&folders, work) } else { Room::make(&folders, &home, work) }?;
            // Without its socket, the sandbox gives the commands of the room no container service. A
            // role that has the service gets no room then, so that its commands do not run without it.
            if let Err(error) = scratchcrew_sandbox::sandbox_containers::start(&room) {
                let wanted =
                    scratchcrew_sandbox::sandbox::Inputs::from_env(scratchcrew_index::index::copies_of).map(|inputs| scratchcrew_sandbox::sandbox::View::new(&inputs).containers);
                if !matches!(wanted, Ok(false)) {
                    Room::remove(&folders, &room.tmp)?;
                    return Err(error);
                }
                eprintln!("scratchcrew: {error:#}");
            }
            printed(Ok(format!("{}\n", room.tmp.display())))
        }
        RoomAction::Env { tmp, command } => {
            use std::os::unix::process::CommandExt;
            let room = Room::of(tmp).with_context(|| format!("{} is no folder tmp of a room", tmp.display()))?;
            let (program, args) = command.split_first().context("no command")?;
            let vars = room.variables(&folders, &home, |name| std::env::var(name).ok());
            let error = std::process::Command::new(program).args(args).envs(vars).exec();
            eprintln!("cannot run {}: {error}", program.to_string_lossy());
            Ok(if error.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 })
        }
        RoomAction::Remove { tmp } => Room::remove(&folders, tmp).map(|()| 0),
        RoomAction::Containers { tmp } => scratchcrew_sandbox::sandbox_containers::run(tmp).map(|()| 0),
        RoomAction::Forward { tmp, kind, id, port, container } => scratchcrew_sandbox::sandbox_containers::forward::run(tmp, kind, id, *port, *container).map(|()| 0),
        RoomAction::Reach { ports } => scratchcrew_sandbox::sandbox_containers::forward::reach(ports, scratchcrew_sandbox::sandbox_containers::forward::SEEN).map(|()| 0),
    }
}

fn sandbox(action: &SandboxAction) -> Result<i32> {
    use scratchcrew_sandbox::sandbox::{Inputs, View};
    if let SandboxAction::Room { action } = action {
        return room(action);
    }
    let inputs = match (action, Inputs::from_env(scratchcrew_index::index::copies_of)) {
        // A command that cannot start ends with the status of one, whatever the reason.
        (SandboxAction::Run { .. }, Err(error)) => {
            eprintln!("{}{error:#}, so the command does not run", scratchcrew_sandbox::sandbox_run::FAILURE);
            return Ok(scratchcrew_sandbox::sandbox_run::CANNOT_START);
        }
        (_, inputs) => inputs?,
    };
    let view = View::new(&inputs);
    Ok(match action {
        SandboxAction::View => {
            print!("{}", view.lines());
            0
        }
        SandboxAction::Check { paths } => print_paths(&paths.iter().filter(|p| !view.visible(p)).cloned().collect::<Vec<_>>()),
        SandboxAction::Call { worker_dir } => sandbox_call(&view, &inputs, worker_dir.as_deref())?,
        SandboxAction::Run { given } => {
            let error = sandbox_run(&view, &inputs, given);
            eprintln!("{}{error:#}, so the command does not run", scratchcrew_sandbox::sandbox_run::FAILURE);
            scratchcrew_sandbox::sandbox_run::CANNOT_START
        }
        SandboxAction::Net { until } => {
            if let Some(holder) = scratchcrew_sandbox::sandbox_net::open(&view, *until)? {
                println!("{holder}");
            }
            0
        }
        SandboxAction::Room { action } => room(action)?,
    })
}

/// The tool ask_planner of a worker of crewhand: the call as JSON on standard input, the answer of
/// the planner as text on standard output.
fn ask(args: &AskArgs) -> Result<i32> {
    let input: scratchcrew_worker::ask::Input = serde_json::from_reader(std::io::stdin()).context("a call of ask_planner as JSON on standard input")?;
    let setup = scratchcrew_worker::ask::Setup {
        scratchcrew: scratchcrew_base::procs::own_program().context("cannot find the program scratchcrew")?,
        worker_dir: args.worker_dir.clone(),
        repo: args.repo.clone(),
        plan: args.plan.clone(),
        task: args.task.clone(),
        answers: args.answers.clone(),
        role: args.role.clone(),
        task_no: args.task_no.clone().filter(|t| !t.is_empty()),
        seconds: args.seconds,
        most: args.most,
        run: scratchcrew_base::run_dir::RunDir(args.run.clone()),
    };
    println!("{}", scratchcrew_worker::ask::ask(&setup, &input.arguments.question)?);
    Ok(0)
}

/// A hook of a worker of crewhand: the call as JSON on standard input, the answer as JSON on standard
/// output, or nothing.
fn hook(action: &HookAction) -> Result<i32> {
    let folder = std::env::current_dir()?;
    match action {
        HookAction::BeforeTool { worker_dir, run, repo } => {
            let input: scratchcrew_index::index::notes::Input = serde_json::from_reader(std::io::stdin()).context("a tool call of a before_tool hook as JSON on standard input")?;
            let setup = scratchcrew_index::index::notes::Setup {
                scratchcrew: scratchcrew_base::procs::own_program().context("cannot find the program scratchcrew")?,
                worker_dir: worker_dir.clone(),
                repo: repo.clone(),
                folder,
                run: scratchcrew_base::run_dir::RunDir(run.clone()),
                runner: None,
            };
            // This hook only steers. A fault of its own must not stop the command of the worker.
            let decision = scratchcrew_index::index::hand_first::before_tool(&setup, &input).unwrap_or_else(|e| {
                eprintln!("scratchcrew: the code index does not judge this call: {e:#}");
                scratchcrew_base::before_tool::allow()
            });
            println!("{}", serde_json::to_string(&decision)?);
            Ok(0)
        }
        HookAction::AfterTool { worker_dir, run, repo, runner } => {
            let input: scratchcrew_index::index::notes::Input = serde_json::from_reader(std::io::stdin()).context("a tool call of an after_tool hook as JSON on standard input")?;
            let setup = scratchcrew_index::index::notes::Setup {
                scratchcrew: scratchcrew_base::procs::own_program().context("cannot find the program scratchcrew")?,
                worker_dir: worker_dir.clone(),
                repo: repo.clone(),
                folder,
                run: scratchcrew_base::run_dir::RunDir(run.clone()),
                runner: runner.clone(),
            };
            if let Some(answer) = scratchcrew_index::index::notes::after_tool(&setup, &input)? {
                send(&answer)?;
            }
            Ok(0)
        }
        HookAction::Answers { worker_dir, run, answers, task, role } => {
            let run = scratchcrew_base::run_dir::RunDir(run.clone());
            if let Some(answer) = scratchcrew_worker::plan_change::after_tool(&run, worker_dir, answers, (*task, role))? {
                send(&answer)?;
            }
            Ok(0)
        }
        HookAction::Lookups { worker_dir, run } => {
            let input: scratchcrew_index::index::notes::Input = serde_json::from_reader(std::io::stdin()).context("a tool call of an after_tool hook as JSON on standard input")?;
            let layout = scratchcrew_sandbox::cache_layout::Layout::new(&scratchcrew_base::paths::cache_dir()?);
            let run = scratchcrew_base::run_dir::RunDir(run.clone());
            if let Some(answer) = scratchcrew_index::lookups::after_tool(&run, worker_dir, &[layout.lib(), layout.src()], &input)? {
                send(&answer)?;
            }
            Ok(0)
        }
        HookAction::Web { worker_dir } => {
            let input: scratchcrew_index::index::notes::Input = serde_json::from_reader(std::io::stdin()).context("a tool call of an after_tool hook as JSON on standard input")?;
            if let Some(answer) = scratchcrew_index::web_note::after_tool(worker_dir, &input, scratchcrew_web::reach::report_of_worker)? {
                send(&answer)?;
            }
            Ok(0)
        }
    }
}

/// Whether a tool call of a worker may run: the call as JSON on standard input. The answer is
/// the exit status and the reason, or with `hook` the answer of a `before_tool` hook of crewhand.
fn sandbox_call(view: &scratchcrew_sandbox::sandbox::View, inputs: &scratchcrew_sandbox::sandbox::Inputs, worker_dir: Option<&Path>) -> Result<i32> {
    let call: crewhand_protocol::hooks::Heard = serde_json::from_reader(std::io::stdin()).context("a tool call as JSON on standard input")?;
    let (tool, arguments, cwd) = (call.tool.context("the tool call names no tool")?, call.arguments.unwrap_or_default(), call.cwd);
    let refusal = scratchcrew_sandbox::fence::refusal(&tool, &arguments, &cwd, &inputs.home, |p| view.visible(p))
        .map(|reason| other_copy(view, &tool, &arguments, &cwd, &inputs.home, worker_dir).unwrap_or(reason));
    println!("{}", serde_json::to_string(&scratchcrew_base::before_tool::of(refusal))?);
    Ok(0)
}

/// For a call refused at a copy of the code index of another repository: the hint of the graph
/// tools for such a project, which says how to get a copy for this one. None keeps the refusal of
/// the fence. The text only explains: the call is refused either way.
fn other_copy(view: &scratchcrew_sandbox::sandbox::View, tool: &str, arguments: &serde_json::Value, cwd: &Path, home: &Path, worker_dir: Option<&Path>) -> Option<String> {
    let paths = scratchcrew_sandbox::fence::paths_of(tool, arguments, cwd, home).ok()?;
    let project = paths.iter().filter(|p| !view.visible(p)).find_map(|p| view.copy_project(p))?;
    scratchcrew_base::prompts::note(worker_dir?, "graph-other-project", &project).ok()
}

/// `scratchcrew fetch-hint`. Each hint names code_index, which cannot work while a daemon outside the memory limit stops index jobs.
fn fetch_hint(command: &str) -> Result<i32> {
    let tool = scratchcrew_index::index::Indexer::from_env(Default::default())?.tool;
    if !scratchcrew_index::index::memory::refuses_jobs(&tool) {
        for hint in scratchcrew_webcache::source_fetch::hints(command) {
            println!("{hint}");
        }
    }
    Ok(0)
}

/// A provider waits for its downloads, which a thread of the runtime must not do.
fn provider(name: &str, arguments: &[String]) -> Result<i32> {
    let done = std::thread::scope(|scope| scope.spawn(|| scratchcrew_providers::call(name, arguments)).join());
    match done {
        Ok(done) => {
            if let Err(problem) = &done {
                println!("{}", serde_json::to_string(&scratchcrew_index::index::failed::Failed::of(problem)).context("cannot write the reason as JSON")?);
            }
            done.map(|()| 0)
        }
        Err(panic) => std::panic::resume_unwind(panic),
    }
}
