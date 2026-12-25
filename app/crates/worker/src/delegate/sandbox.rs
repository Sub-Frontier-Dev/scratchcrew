//! The sandbox of the commands of one worker, or of one check command: the folders that it shows
//! (SCRATCHCREW_SANDBOX_OWN), the network that its commands share, and its room. `scratchcrew sandbox` reads
//! these variables at each command. See docs/isolation.md.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

use super::Worker;
use super::settings::Settings;
use super::stop::Leftovers;
use crate::harness::Mode;
use scratchcrew_base::run_dir::RunDir;
use scratchcrew_base::vars::Vars;
use scratchcrew_config::config;
use scratchcrew_sandbox::named;
use scratchcrew_sandbox::room::{Folders, Room};
use scratchcrew_sandbox::sandbox::{self, Inputs, View};

/// The variable with the folders that the sandbox shows at their own place.
const OWN: &str = "SCRATCHCREW_SANDBOX_OWN";

/// Shows the commands the work tree, the git folder of the repository, the worker files and the
/// folder of scratchcrew. The git folder comes from `repo`, because a command can point the file .git of
/// the work tree anywhere.
pub(super) fn show(vars: &mut Vars, work: &Path, repo: &Path, worker_dir: &Path, scratchcrew: &Path) -> Result<()> {
    let scratchcrew = sandbox::real(scratchcrew);
    let folder = scratchcrew.parent().context("the program scratchcrew has no folder")?;
    let own = [&sandbox::real(work), &scratchcrew_base::git::git_dir(repo)?, worker_dir, folder].map(|p| p.display().to_string());
    vars.set(OWN, own.join(":"));
    vars.set("SCRATCHCREW_SANDBOX_BIN", scratchcrew.display().to_string());
    Ok(())
}

/// Gives the commands the [sandbox] settings of `role`, in place of any that the caller passed on.
/// Each command that runs in the sandbox of a role gets its settings here, such as the container
/// service of `containers`.
pub(super) fn of_role(vars: &mut Vars, run: &RunDir, settings: &config::Sandbox, role: &str) -> Result<()> {
    let file = run.sandbox_settings();
    std::fs::write(&file, settings.json(role)).with_context(|| format!("cannot write the sandbox settings {}", file.display()))?;
    vars.set(sandbox::SETTINGS, file.display().to_string());
    Ok(())
}

/// Keeps variables from the commands. The harness itself still has them.
pub(super) fn hide_variables(vars: &mut Vars, secrets: &[String]) {
    vars.set("SCRATCHCREW_SANDBOX_UNSET", secrets.join(":"));
}

fn show_too(vars: &mut Vars, paths: &[PathBuf]) {
    let more: String = paths.iter().map(|p| format!(":{}", p.display())).collect();
    vars.set(OWN, vars.get(OWN).unwrap_or_default() + &more);
}

/// Runs `scratchcrew sandbox ARGS` and gives the line that it prints. The network and the container socket
/// of a room are processes that outlive this command. As no child of the worker, they do not stop
/// with its processes: the socket still removes the containers of a worker that was stopped.
fn own(scratchcrew: &Path, vars: &Vars, args: &[&str], path: Option<&Path>) -> Result<String> {
    let mut command = Command::new(scratchcrew);
    vars.give(&mut command);
    let out =
        command.arg("sandbox").args(args).args(path).stdin(Stdio::null()).stderr(Stdio::inherit()).output().with_context(|| format!("cannot run {}", scratchcrew.display()))?;
    if !out.status.success() {
        bail!("scratchcrew sandbox {} failed", args.join(" "));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

/// Gives all commands one network namespace until this process ends, or that of the computer for a
/// role that has it.
pub(super) fn network(vars: &mut Vars, scratchcrew: &Path) -> Result<()> {
    let holder = own(scratchcrew, vars, &["net", "--until", &std::process::id().to_string()], None)?;
    vars.set("SCRATCHCREW_SANDBOX_NET", holder);
    Ok(())
}

/// Makes the room of commands that write in `work`.
pub(super) fn writing_room(vars: &Vars, scratchcrew: &Path, work: &Path, left: &Leftovers) -> Result<Room> {
    room(vars, scratchcrew, &["room", "make"], work, left)
}

fn room(vars: &Vars, scratchcrew: &Path, args: &[&str], work: &Path, left: &Leftovers) -> Result<Room> {
    let tmp = PathBuf::from(own(scratchcrew, vars, args, Some(work))?);
    left.room(&tmp);
    Room::of(&tmp).with_context(|| format!("{} is no folder tmp of a room", tmp.display()))
}

/// The variables of a command that writes in this room.
pub(super) fn in_room(vars: &Vars, room: &Room) -> Result<Vars> {
    let (folders, home) = (Folders::new(&scratchcrew_base::paths::cache_dir()?), scratchcrew_base::paths::home()?);
    let mut all = vars.clone();
    for (name, value) in room.variables(&folders, &home, |name| vars.get(name)) {
        all.set(&name, value);
    }
    Ok(all)
}

pub(super) struct Entered {
    pub sandboxed: bool,
    /// The room of a worker that writes: its /tmp lasts for the whole worker, and all workers share
    /// the download caches.
    room: Option<Room>,
}

impl Entered {
    pub(crate) fn vars(&self, vars: &Vars) -> Result<Vars> {
        self.room.as_ref().map_or_else(|| Ok(vars.clone()), |room| in_room(vars, room))
    }

    pub(crate) fn lasting_tmp(&self) -> Option<PathBuf> {
        self.room.as_ref().map(|room| room.tmp.clone())
    }
}

/// The files of the task of a worker, whose folders it reads (`named::shown_by_task`).
pub(super) fn task_files<'a>(task_file: &'a Path, settings: &'a Settings) -> Vec<&'a Path> {
    [Some(task_file), settings.plan.as_deref(), settings.ask_plan.as_deref(), settings.checklist.as_deref()].into_iter().flatten().collect()
}

/// Refuses the start of a worker whose task names a file that exists and that its sandbox hides,
/// before the work tree and the first request: the worker could not read the file. `vars` hold the
/// settings of the role. The work tree does not exist yet, and a file of the checkout never counts.
pub(super) fn refuse_hidden(vars: &Vars, (role, continues): (&str, bool), (task, files): (&Path, &[&Path]), repo: &Path, worker_dir: &Path, scratchcrew: &Path) -> Result<()> {
    if !checks_named_files(role, continues) || !scratchcrew_sandbox::sandbox_run::bwrap_works() {
        return Ok(());
    }
    let home = scratchcrew_base::paths::home()?;
    let mut probe = vars.clone();
    show(&mut probe, repo, repo, worker_dir, scratchcrew)?;
    show_too(&mut probe, &named::shown_by_task(files, &home));
    let text = std::fs::read_to_string(task).with_context(|| format!("cannot read {}", task.display()))?;
    let trees = scratchcrew_base::git::worktrees_folder()?;
    let hidden = named::hidden_named(&View::new(&Inputs::of(&probe, scratchcrew_index::index::copies_of)?), &text, &home, &[repo, &trees]);
    if hidden.is_empty() {
        return Ok(());
    }
    let paths: Vec<String> = hidden.iter().map(|p| p.display().to_string()).collect();
    Err(super::Refused(format!(
        "the task names files that the sandbox of the {role} worker hides, so the worker did not start:\n{}\nPut each file into the folder of the task file, or add it to read in [sandbox] of scratchcrew.toml or to {}, and start the worker again.",
        paths.join("\n"),
        sandbox::READ
    ))
    .into())
}

/// Whether the start of a worker is refused for a hidden file that its task names. A task that
/// quotes the text of another worker can name any path, so it gets the note of `file_notes` in
/// place of a refusal. That holds for the task of a task-reviewer, which quotes the report of a
/// worker, and for a worker that continues a session: its first task passed this check, and what
/// follows is a note, such as the review of its work.
fn checks_named_files(role: &str, continues: bool) -> bool {
    role != scratchcrew_config::roles::TASK_REVIEWER && !continues
}

/// Sets up the sandbox of a worker. Without a working bwrap the worker runs no command at all.
pub(super) fn enter(worker: &mut Worker, secrets: &[String]) -> Result<Entered> {
    show(&mut worker.vars, &worker.work, &worker.repo, &worker.worker_dir, &worker.scratchcrew)?;
    // The worker reads the files that its task names, so the folders of the task, the plan and the
    // checklist come back, read only.
    let home = scratchcrew_base::paths::home()?;
    show_too(&mut worker.vars, &named::shown_by_task(&task_files(&worker.task_file, worker.settings), &home));
    hide_variables(&mut worker.vars, secrets);
    if !scratchcrew_sandbox::sandbox_run::bwrap_works() {
        return Ok(Entered { sandboxed: false, room: None });
    }
    network(&mut worker.vars, &worker.scratchcrew)?;
    if worker.place.mode == Mode::WorkspaceWrite {
        let room = writing_room(&worker.vars, &worker.scratchcrew, &worker.work, worker.left)?;
        return Ok(Entered { sandboxed: true, room: Some(room) });
    }
    if View::new(&Inputs::of(&worker.vars, scratchcrew_index::index::copies_of)?).containers {
        // A worker that only reads gets a room for its container socket alone: it changes only the
        // containers that it made, and they go with the room.
        let made = room(&worker.vars, &worker.scratchcrew, &["room", "make", "--containers-only"], &worker.work, worker.left)?;
        worker.vars.set("SCRATCHCREW_CONTAINER_ROOM", made.tmp.display().to_string());
    }
    Ok(Entered { sandboxed: true, room: None })
}

/// The note for the worker on files that its task names and that it does not see in its work tree.
/// Files of the checkout that are not committed become readable at their place there. The caller
/// gets a warning on each path that the sandbox hides, so that it can add the path to its settings.
pub(super) fn file_notes(worker: &mut Worker, sandboxed: bool) -> Option<String> {
    let found = || -> Result<(Vec<PathBuf>, Vec<String>)> {
        let home = scratchcrew_base::paths::home()?;
        let text = std::fs::read_to_string(&worker.task).with_context(|| format!("cannot read {}", worker.task.display()))?;
        let missing = named::missing_in_work(&text, &home, &worker.repo, &worker.work);
        let hidden = match sandboxed {
            true => {
                let trees = scratchcrew_base::git::worktrees_folder()?;
                named::hidden_named(&View::new(&Inputs::of(&worker.vars, scratchcrew_index::index::copies_of)?), &text, &home, &[&worker.repo, &trees])
            }
            false => Vec::new(),
        };
        let list = |paths: &[PathBuf]| paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n");
        let mut notes = Vec::new();
        if !missing.is_empty() {
            notes.push(scratchcrew_base::prompts::note(&worker.worker_dir, "missing-files", &list(&missing))?);
        }
        if !hidden.is_empty() {
            eprintln!(
                "warning: the sandbox hides these paths that the task names. Add them to read in [sandbox] of scratchcrew.toml or to SCRATCHCREW_SANDBOX_READ:\n{}",
                list(&hidden)
            );
            notes.push(scratchcrew_base::prompts::note(&worker.worker_dir, "hidden-paths", &list(&hidden))?);
        }
        Ok((missing, notes))
    };
    match found() {
        Ok((missing, notes)) => {
            show_too(&mut worker.vars, &missing);
            (!notes.is_empty()).then(|| notes.join("\n\n"))
        }
        // The note only saves the worker a search, so it starts without one.
        Err(error) => {
            eprintln!("warning: no note on the files that the task names: {error:#}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::checks_named_files;

    #[test]
    fn only_the_first_task_of_a_worker_that_a_caller_wrote_is_refused_for_a_hidden_file() {
        for (role, continues, checked) in [
            ("coder", false, true),
            ("senior", false, true),
            ("researcher", false, true),
            // The harness wrote these tasks, and they quote the text of another worker.
            ("task-reviewer", false, false),
            ("coder", true, false),
            ("senior", true, false),
            ("task-reviewer", true, false),
        ] {
            assert_eq!(checks_named_files(role, continues), checked, "{role}, continues: {continues}");
        }
    }
}
