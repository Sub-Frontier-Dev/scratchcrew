//! The decisions of the orchestrator on escalated tasks: --retry, --note, --set-check and --done, and
//! on refused endpoints: --endpoint-ok.
//! It owns their form, how the arguments become `Decisions`, and how the runner applies them. It
//! also owns the hand-over to a run that runs: a call of `scratchcrew run --resume` writes its decisions
//! into a file of the run folder, and the run applies the file on its next step, as a resume does.
//! Only an escalated task takes a decision then, because the steps of the other tasks still go. A
//! note is the exception: a task whose first worker did not start yet takes it too.

use scratchcrew_plan::texts::Texts;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use super::folder::RunFolder;
use super::{Problem, Runner, runs, state};
use scratchcrew_base::code_marks::{self, Command};
use scratchcrew_base::flock::{self, Held};
use scratchcrew_base::git;
use scratchcrew_plan::plan;
use state::{Refusal, RunState, State, Task};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Retry {
    pub task: u64,
    pub role: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub task: u64,
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SetCheck {
    pub task: u64,
    pub command: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Decisions {
    pub retry: Vec<Retry>,
    pub notes: Vec<Note>,
    pub set_checks: Vec<SetCheck>,
    pub done: Vec<u64>,
    /// Endpoints that refused a worker for reasons of the account and may serve again.
    pub endpoints_ok: Vec<String>,
}

impl Decisions {
    /// The decisions of the arguments of `scratchcrew run`. A note is read from its file now, so that a
    /// missing file fails before anything changes.
    pub fn from_args(retry: &[String], done: Vec<u64>, notes: &[String], set_checks: &[String], endpoints_ok: Vec<String>, texts: &Texts) -> Result<Decisions> {
        let home = scratchcrew_base::paths::home().ok().map(|h| h.to_string_lossy().into_owned());
        let notes = notes
            .iter()
            .map(|n| {
                let (task, file) = parse_note(n)?;
                let text = std::fs::read_to_string(&file).with_context(|| format!("cannot read the note {}", file.display()))?;
                Ok(Note { task, text })
            })
            .collect::<Result<_>>()?;
        Ok(Decisions {
            retry: retry.iter().map(|r| parse_retry(r)).collect::<Result<_>>()?,
            notes,
            set_checks: set_checks.iter().map(|c| parse_set_check(c, home.as_deref(), texts)).collect::<Result<_>>()?,
            done,
            endpoints_ok,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.retry.is_empty() && self.notes.is_empty() && self.set_checks.is_empty() && self.done.is_empty() && self.endpoints_ok.is_empty()
    }

    fn by_task(&self) -> BTreeMap<u64, Decisions> {
        let mut tasks: BTreeMap<u64, Decisions> = BTreeMap::new();
        for r in &self.retry {
            tasks.entry(r.task).or_default().retry.push(r.clone());
        }
        for n in &self.notes {
            tasks.entry(n.task).or_default().notes.push(n.clone());
        }
        for c in &self.set_checks {
            tasks.entry(c.task).or_default().set_checks.push(c.clone());
        }
        for d in &self.done {
            tasks.entry(*d).or_default().done.push(*d);
        }
        tasks
    }

    /// The decisions that a running run takes now, and the reason for each other one. A running
    /// run takes a decision only for a task that waits for the orchestrator: the steps of each
    /// other task still go, and a decision would cut into them. A note alone cuts into nothing
    /// before the first worker of its task starts, so such a task takes one too. It
    /// takes --endpoint-ok only for an endpoint in `refused`.
    pub(super) fn for_running(&self, tasks: &BTreeMap<u64, Task>, refused_endpoints: &BTreeMap<String, Refusal>) -> (Decisions, Vec<String>) {
        let mut refused = Vec::new();
        let mut takes = |flag: &str, n: u64, before_its_start: bool| match tasks.get(&n) {
            Some(task) if task.state.escalated() || (before_its_start && task.before_first_worker()) => true,
            Some(task) => {
                let which =
                    if before_its_start { "a note only for a task that did not start yet, or that failed or is blocked" } else { "a decision only for a failed or blocked task" };
                refused.push(format!("--{flag} {n}: task {n} is {}, and a running run takes {which}", task.state.name()));
                false
            }
            None => {
                refused.push(format!("--{flag} {n}: the plan has no task {n}"));
                false
            }
        };
        let taken = Decisions {
            retry: self.retry.iter().filter(|r| takes("retry", r.task, false)).cloned().collect(),
            notes: self.notes.iter().filter(|n| takes("note", n.task, true)).cloned().collect(),
            set_checks: self.set_checks.iter().filter(|c| takes("set-check", c.task, false)).cloned().collect(),
            done: self.done.iter().copied().filter(|n| takes("done", *n, false)).collect(),
            endpoints_ok: Vec::new(),
        };
        let (endpoints_ok, unknown): (Vec<String>, Vec<String>) = self.endpoints_ok.iter().cloned().partition(|e| refused_endpoints.contains_key(e));
        refused.extend(unknown.iter().map(|e| not_refused(e)));
        (Decisions { endpoints_ok, ..taken }, refused)
    }
}

/// Take the lock of the run in `folder`, and give it with the state that `load` reads then. If a
/// run holds it, hand `decisions` to that run, say so, and give none: two runs of one plan would
/// start each task twice. `load` runs only under the gate and after the try of the lock: a run
/// that ends holds both until its last save, so a start that waited at the gate never goes on
/// with the state from before that save.
pub(super) fn lock_or_hand_over(folder: &RunFolder, decisions: &Decisions, own_only: bool, load: impl FnOnce() -> Result<RunState>) -> Result<Option<(Held, RunState)>> {
    let gate = folder.take_gate()?;
    if let Some(held) = Held::try_take(flock::open(&folder.lock())?).with_context(|| format!("cannot lock {}", folder.lock().display()))? {
        return Ok(Some((held, load()?)));
    }
    if own_only {
        bail!("another scratchcrew run of this plan runs now, and --project-check changes only a run that this call starts. Give it with --resume after the run has ended");
    }
    if decisions.is_empty() {
        bail!("another scratchcrew run of this plan runs now");
    }
    let state = load()?;
    hand_over(folder, decisions, &state.tasks, &state.refused, &gate)?;
    print!("{}", handed(&folder.log()));
    Ok(None)
}

/// What a call that handed its decisions to the running run prints. `log` is the log of the run.
pub fn handed(log: &Path) -> String {
    format!("scratchcrew run of this plan runs now. It applies these decisions on its next step, and its log {} names each one.\n", log.display())
}

/// Hand `decisions` to the run that runs in `folder`, whose state is `tasks` and `endpoints`. It refuses all of
/// them if one is refused, so that a call either hands over all or nothing. The caller holds the
/// gate.
fn hand_over(folder: &RunFolder, decisions: &Decisions, tasks: &BTreeMap<u64, Task>, endpoints: &BTreeMap<String, Refusal>, _gate: &Held) -> Result<PathBuf> {
    let (_, refused) = decisions.for_running(tasks, endpoints);
    if !refused.is_empty() {
        bail!("the run of this plan runs now, and it refuses: {}", refused.join("; "));
    }
    let (file, tmp) = folder.new_decision(scratchcrew_base::whole(scratchcrew_base::clock::now() * 1e6), &scratchcrew_base::paths::random_hex(4));
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot make {}", dir.display()))?;
    }
    std::fs::write(&tmp, serde_json::to_string_pretty(decisions)?).with_context(|| format!("cannot write {}", tmp.display()))?;
    std::fs::rename(&tmp, &file).with_context(|| format!("cannot move {} into place", tmp.display()))?;
    Ok(file)
}

fn read(file: &Path) -> Result<Decisions> {
    let text = std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?;
    serde_json::from_str(&text).with_context(|| format!("{} is no file of decisions", file.display()))
}

pub(super) fn next_step(plan: &str) -> String {
    format!(
        "Next: decide each escalation, then go on with: scratchcrew run {plan} --resume, with --retry N, --retry N:ROLE, --note N=FILE, --set-check N=COMMAND, --done N or --endpoint-ok NAME."
    )
}

fn not_refused(endpoint: &str) -> String {
    format!("--endpoint-ok {endpoint}: the endpoint {endpoint} refused no worker of this run")
}

/// `N` or `N:ROLE`.
fn parse_retry(text: &str) -> Result<Retry> {
    let (number, role) = match text.split_once(':') {
        Some((n, r)) => (n, Some(r.trim().to_string())),
        None => (text, None),
    };
    if let Some(role) = &role
        && !plan::ROLES.contains(&role.as_str())
    {
        bail!("--retry {text}: the role must be one of {}", plan::ROLES.join(", "));
    }
    Ok(Retry { task: number.trim().parse().with_context(|| format!("--retry {text}: not a task number"))?, role })
}

/// `N=COMMAND`. A command that names a file which the check cannot see is refused here: the check would
/// fail on each work, and the worker would get fix rounds for a fault that is not its own.
/// The error for a task that still needs its check while its `Check` line cannot be read whole and no
/// check of the orchestrator replaces it. Such a check would run cut, so the run does not start.
pub(super) fn unclear_check(tasks: &BTreeMap<u64, plan::PlanTask>, state: &RunState, decisions: &Decisions, texts: &Texts) -> Option<String> {
    let replaced = |n: u64| decisions.set_checks.iter().any(|c| c.task == n) || state.tasks.get(&n).is_some_and(|t| t.check_command.is_some());
    let needed = |n: u64| !decisions.done.contains(&n) && state.tasks.get(&n).is_none_or(|t| t.state != State::Merged);
    let task = tasks.values().find(|t| t.check == Command::Unclear && !replaced(t.number) && needed(t.number))?;
    Some(format!("{} Or set the check with --set-check {}=COMMAND.", scratchcrew_plan::plan_check::unclear_check(task, texts)?, task.number))
}

fn parse_set_check(text: &str, home: Option<&str>, texts: &Texts) -> Result<SetCheck> {
    let (number, command) = text.split_once('=').with_context(|| format!("--set-check {text}: write N=COMMAND"))?;
    let command = command.trim();
    if command.is_empty() {
        bail!("--set-check {text}: the command is empty");
    }
    if let Some(hidden) = scratchcrew_plan::plan_check::hidden_in_a_check(command, home, texts) {
        bail!("--set-check {}: {hidden} Write a longer check into the command itself, such as `python3 -c '...'`.", number.trim());
    }
    Ok(SetCheck { task: number.trim().parse().with_context(|| format!("--set-check {text}: not a task number"))?, command: command.to_string() })
}

/// `N=FILE`.
fn parse_note(text: &str) -> Result<(u64, PathBuf)> {
    let (number, file) = text.split_once('=').with_context(|| format!("--note {text}: write N=FILE"))?;
    Ok((number.trim().parse().with_context(|| format!("--note {text}: not a task number"))?, PathBuf::from(file)))
}

impl Runner<'_> {
    /// Apply the decisions that calls of `scratchcrew run --resume` handed over, oldest first, and remove their files.
    pub(super) fn take_decisions(&mut self, _gate: &Held) -> Result<bool> {
        let files = self.folder.pending_decisions()?;
        for file in &files {
            match read(file) {
                Ok(decisions) => self.decide_running(&decisions),
                Err(e) => self.answer(format!("decision refused: {e:#}")),
            }
            std::fs::remove_file(file).with_context(|| format!("cannot remove {}", file.display()))?;
        }
        Ok(!files.is_empty())
    }

    fn decide_running(&mut self, decisions: &Decisions) {
        let (taken, refused) = decisions.for_running(&self.state.tasks, &self.state.refused);
        for why in refused {
            self.answer(format!("decision refused: {why}"));
        }
        for (n, one) in taken.by_task() {
            match self.decide(&one) {
                Ok(()) => {
                    let now = self.task(n).state.name();
                    self.answer(format!("decision taken: task {n} is {now} now"));
                }
                Err(e) => self.answer(format!("decision refused: {e:#}")),
            }
        }
        for endpoint in &taken.endpoints_ok {
            match self.endpoint_ok(endpoint) {
                Ok(()) => self.answer(format!("decision taken: the endpoint {endpoint} may serve again")),
                Err(e) => self.answer(format!("decision refused: {e:#}")),
            }
        }
    }

    /// The answer of the run to a decision that a call handed over. It goes into the summary, and
    /// into the state, where `scratchcrew wait` sees it: a refusal changes no escalation, and the caller
    /// that waits must still learn it at once.
    fn answer(&mut self, line: String) {
        self.say(&line);
        self.state.answers.push(line);
    }

    /// Apply the decisions: the notes and retries first, then the new checks, then the tasks that
    /// the orchestrator accepts.
    pub(super) fn decide(&mut self, decisions: &Decisions) -> Result<()> {
        self.give_notes_and_retries(decisions)?;
        self.set_checks(decisions)?;
        self.accept_done(decisions)?;
        decisions.endpoints_ok.iter().try_for_each(|endpoint| self.endpoint_ok(endpoint))
    }

    /// --endpoint-ok: the jobs of the roles on a refused endpoint start again. Their tasks kept their tries.
    fn endpoint_ok(&mut self, endpoint: &str) -> Result<()> {
        if self.state.refused.remove(endpoint).is_none() {
            bail!("{}", not_refused(endpoint));
        }
        self.log(&format!("the orchestrator says that the endpoint {endpoint} may serve again, so the jobs of its roles start"));
        Ok(())
    }

    /// A merged task gets one more worker, after a plan change that reached it too late.
    fn reopen(&mut self, n: u64, role: Option<&str>, note: Option<&str>) -> Result<()> {
        let text = scratchcrew_base::prompts::note(&self.config.worker_dir, "task-reopened", note.unwrap_or_default())?;
        let task = self.task(n);
        task.reopen(text);
        if let Some(role) = role {
            task.role = role.into();
        }
        self.event(scratchcrew_worker::events::Event::State { id: None, task_no: n, state: state::State::Fix.name() });
        self.log(&format!("task {n}: the orchestrator opens the merged task again for one more worker"));
        Ok(())
    }

    fn give_notes_and_retries(&mut self, decisions: &Decisions) -> Result<()> {
        let mut notes: HashMap<u64, String> = HashMap::new();
        for note in &decisions.notes {
            self.task_exists(note.task)?;
            notes.insert(note.task, note.text.clone());
        }
        for Retry { task: n, role } in decisions.retry.clone() {
            self.task_exists(n)?;
            if self.task(n).state == state::State::Merged {
                self.reopen(n, role.as_deref(), notes.remove(&n).as_deref())?;
                continue;
            }
            let task = self.task(n);
            if !task.state.escalated() {
                bail!("--retry {n}: task {n} is {}, and only a failed, blocked or merged task gets a retry", task.state.name());
            }
            task.retry(role.as_deref(), notes.remove(&n).as_deref());
            self.log(&format!("task {n}: the orchestrator gives it one more try"));
        }
        for (n, note) in notes {
            let task = self.task(n);
            task.note = Some(match task.note.take() {
                Some(earlier) => format!("{earlier}\n\nThe orchestrator adds:\n\n{note}"),
                None => note,
            });
            self.log(&format!("task {n}: the orchestrator adds a note for its next worker"));
        }
        Ok(())
    }

    fn set_checks(&mut self, decisions: &Decisions) -> Result<()> {
        // A new check replaces the one of the plan. A task that stopped at its check runs the
        // new check on the work that it has, without a new worker, and with its rounds of fixes
        // and one worker again. A task that stopped for another cause only gets the command.
        for SetCheck { task: n, command } in decisions.set_checks.clone() {
            self.task_exists(n)?;
            let task = self.task(n);
            task.check_command = Some(command.clone());
            let checked_again = task.state.escalated() && task.cause.is_some_and(state::Cause::at_check) && task.worktree.is_some() && !runs(task.job.as_ref());
            if checked_again {
                (task.job, task.reason, task.cause, task.check_wrong) = (None, None, None, None);
                (task.check_fixes, task.check_kills) = (0, 0);
                task.tries = task.tries.min(state::WORKERS - 1);
            }
            self.log(&format!("task {n}: the orchestrator sets the check {}", code_marks::wrap(&command)));
            if checked_again {
                self.set_state(n, State::Checking);
            }
        }
        Ok(())
    }

    /// --done: accept a task as it is. Its work tree is merged first, without its check, so that work
    /// that never reached a merge is not lost when the work tree goes. Work that no review saw yet gets
    /// its task review. Its findings come back as an escalation, and a second --done accepts them.
    fn accept_done(&mut self, decisions: &Decisions) -> Result<()> {
        for n in decisions.done.clone() {
            self.task_exists(n)?;
            let task = self.task(n);
            // A job whose process ended, for example with the shell of the orchestrator, is no
            // reason to refuse. Only a job that still runs is.
            if runs(task.job.as_ref()) {
                bail!("--done {n}: a job of task {n} still runs");
            }
            task.job = None;
            let mut brought = false;
            if let Some(tree) = self.state.of(n).worktree.clone() {
                match self.try_merge(n)? {
                    Ok((commit, files)) => {
                        self.task(n).merged = Some(commit);
                        if !files.is_empty() {
                            brought = true;
                            self.log(&format!("task {n}: merged {} files as it is: {}", files.len(), files.join(" ")));
                        }
                    }
                    Err(problem) => {
                        let why = match problem {
                            Problem::Conflict(files) | Problem::Markers(files) => format!("its work conflicts in {}", files.join(", ")),
                            Problem::Refused(why) => format!("the repository refused its work: {why}"),
                        };
                        bail!("--done {n}: {why}. Give it one more try with --retry {n}, which starts from the merged work");
                    }
                }
                git::remove_worktree(&self.repo, &tree);
                // Its review can send the task back to the orchestrator, and the next decision must
                // not look for the tree.
                self.task(n).worktree = None;
            }
            let reviews = self.config.review.task_reviews;
            let task = self.task(n);
            let reviewed = brought && reviews && task.reviews == 0 && !task.accepted;
            task.ever_merged = true;
            task.accepted = true;
            (task.reason, task.cause) = (None, None);
            if reviewed {
                (task.review_failures, task.settled) = (0, false);
                self.set_state(n, State::Reviewing);
                self.log(&format!("task {n}: the orchestrator accepts it as it is, and its change gets a review"));
            } else {
                self.set_state(n, State::Merged);
                self.log(&format!("task {n}: the orchestrator accepts it as it is"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn decisions_are_read_from_the_arguments() {
        assert_eq!(parse_retry("3").unwrap(), Retry { task: 3, role: None });
        assert_eq!(parse_retry("3:senior").unwrap(), Retry { task: 3, role: Some("senior".into()) });
        assert!(parse_retry("3:planner").is_err());
        assert!(parse_retry("x").is_err());
        assert_eq!(parse_note("4=answer.md").unwrap(), (4, PathBuf::from("answer.md")));
        assert!(parse_note("4").is_err());
        let home = Some("/home/agent");
        assert_eq!(parse_set_check(" 2 = make test ", home, &scratchcrew_plan::texts::Texts::built_in()).unwrap(), SetCheck { task: 2, command: "make test".into() });
        assert!(parse_set_check("2=  ", home, &scratchcrew_plan::texts::Texts::built_in()).is_err());
        for hidden in ["python3 /home/agent/run/check0.py", "./gradlew test && sh ~/run/check.sh", "test -f $HOME/notes.md"] {
            let error = parse_set_check(&format!("0={hidden}"), home, &scratchcrew_plan::texts::Texts::built_in()).unwrap_err().to_string();
            assert!(error.starts_with("--set-check 0: the check names `") && error.contains("the home folder is hidden"), "{hidden}: {error}");
        }
        for seen in ["python3 scripts/check0.py", "python3 -c 'import yaml'", "test -f /deployments/config/application.yml", "grep -q agent /etc/passwd"] {
            assert!(parse_set_check(&format!("0={seen}"), home, &scratchcrew_plan::texts::Texts::built_in()).is_ok(), "{seen}");
        }
        assert!(
            Decisions::from_args(&[], vec![], &["4=/no/such/note.md".into()], &[], vec![], &scratchcrew_plan::texts::Texts::built_in()).is_err(),
            "a missing note fails before the run"
        );
    }

    fn tasks() -> BTreeMap<u64, Task> {
        let task = |state| Task { state, ..Task::new("coder") };
        let works = Task { worker: Some("worker-1".into()), worktree: Some("/w/tree".into()), tries: 1, ..task(State::Running) };
        BTreeMap::from([(1, task(State::Merged)), (2, task(State::Blocked)), (3, works), (4, task(State::Failed)), (5, task(State::Waiting))])
    }

    fn some() -> Decisions {
        Decisions {
            retry: vec![Retry { task: 4, role: Some("senior".into()) }],
            notes: vec![Note { task: 4, text: "Keep the \"old\" name.\n".into() }],
            set_checks: vec![SetCheck { task: 2, command: "test -f a.txt && echo 'ok'".into() }],
            done: vec![],
            endpoints_ok: vec![],
        }
    }

    #[test]
    fn a_running_run_takes_decisions_for_escalated_tasks_and_a_note_before_the_first_worker() {
        let asked = Decisions { done: vec![1, 2, 3, 9], retry: vec![Retry { task: 5, role: None }, Retry { task: 4, role: None }], ..some() };
        let (taken, refused) = asked.for_running(&tasks(), &BTreeMap::new());
        assert_eq!(taken.done, vec![2], "a blocked task can be accepted");
        assert_eq!(taken.retry, vec![Retry { task: 4, role: None }], "a failed task gets a retry");
        assert_eq!((taken.notes.len(), taken.set_checks.len()), (1, 1));
        assert_eq!(
            refused,
            vec![
                "--retry 5: task 5 is waiting, and a running run takes a decision only for a failed or blocked task",
                "--done 1: task 1 is merged, and a running run takes a decision only for a failed or blocked task",
                "--done 3: task 3 is running, and a running run takes a decision only for a failed or blocked task",
                "--done 9: the plan has no task 9",
            ]
        );
        let note = |task| Note { task, text: "Use the port 8080.\n".into() };
        let mut all = tasks();
        // A task in a queue of jobs is running, with no worker yet.
        all.insert(6, Task { state: State::Running, ..Task::new("coder") });
        // The worker of a parked task ended: the task waits for other tasks, and then its check runs.
        all.insert(7, Task { state: State::Waiting, waits_for: vec![5], ..all[&3].clone() });
        // No server answered the first worker, so the try does not count, but the task started.
        all.insert(8, Task { tries: 0, ..all[&3].clone() });
        let asked = Decisions { notes: vec![note(5), note(2), note(3), note(1), note(6), note(7), note(8)], ..Decisions::default() };
        let (taken, refused) = asked.for_running(&all, &BTreeMap::new());
        assert_eq!(taken.notes, vec![note(5), note(2), note(6)], "a note reaches a task before its first worker starts");
        assert_eq!(
            refused,
            vec![
                "--note 3: task 3 is running, and a running run takes a note only for a task that did not start yet, or that failed or is blocked",
                "--note 1: task 1 is merged, and a running run takes a note only for a task that did not start yet, or that failed or is blocked",
                "--note 7: task 7 is waiting, and a running run takes a note only for a task that did not start yet, or that failed or is blocked",
                "--note 8: task 8 is running, and a running run takes a note only for a task that did not start yet, or that failed or is blocked",
            ]
        );
        let split = some().by_task();
        assert_eq!(split.keys().copied().collect::<Vec<_>>(), vec![2, 4]);
        assert_eq!((split[&4].retry.len(), split[&4].notes.len(), split[&4].set_checks.len()), (1, 1, 0), "a note stays with the retry of its task");
        assert!(Decisions::default().is_empty() && !some().is_empty());
        let refused = BTreeMap::from([("paid".to_string(), Refusal::default())]);
        let asked = Decisions { endpoints_ok: vec!["paid".into(), "free".into()], ..Decisions::default() };
        let (taken, why) = asked.for_running(&tasks(), &refused);
        assert_eq!((taken.endpoints_ok, why), (vec!["paid".to_string()], vec!["--endpoint-ok free: the endpoint free refused no worker of this run".to_string()]));
        assert!(!asked.is_empty(), "a decision on an endpoint alone is a decision");
    }

    #[test]
    fn decisions_go_to_a_running_run_in_whole_files_oldest_first() {
        let dir = Folder::new("scratchcrew-decide");
        let folder = RunFolder::of(&dir.join("plan.md"));
        std::fs::create_dir_all(folder.path()).unwrap();
        assert!(folder.pending_decisions().unwrap().is_empty(), "no folder of decisions yet");
        let gate = folder.take_gate().unwrap();
        let first = hand_over(&folder, &some(), &tasks(), &BTreeMap::new(), &gate).unwrap();
        let second = hand_over(&folder, &Decisions { done: vec![2], ..Decisions::default() }, &tasks(), &BTreeMap::new(), &gate).unwrap();
        // A file that is still being written does not count.
        std::fs::write(folder.new_decision(1, "half").1, "{\"retry\": [").unwrap();
        let mut both = vec![first.clone(), second.clone()];
        both.sort();
        assert_eq!(folder.pending_decisions().unwrap(), both);
        let (late, early) = (folder.new_decision(10, "a").0, folder.new_decision(9, "z").0);
        std::fs::write(&late, "{}").unwrap();
        std::fs::write(&early, "{}").unwrap();
        assert_eq!(folder.pending_decisions().unwrap()[..2], [early.clone(), late.clone()], "the older file first, by its time");
        std::fs::remove_file(late).unwrap();
        std::fs::remove_file(early).unwrap();
        assert_eq!(read(&first).unwrap(), some(), "quotes, a new line and shell marks come back as they were");
        assert_eq!(read(&second).unwrap().done, vec![2]);
        let refused = hand_over(&folder, &Decisions { done: vec![2, 3], ..Decisions::default() }, &tasks(), &BTreeMap::new(), &gate);
        assert!(refused.unwrap_err().to_string().contains("--done 3: task 3 is running"));
        assert_eq!(folder.pending_decisions().unwrap().len(), 2, "a refused call hands over nothing, also not task 2");
        std::fs::write(&first, "{\"retry\": [], \"skip\": [3]}").unwrap();
        assert!(read(&first).is_err(), "an unknown key is no decision");
    }

    pub(crate) fn runner<'a>(config: &'a scratchcrew_config::config::Config, plan: &Path, state: RunState) -> Runner<'a> {
        let plan_text = std::fs::read_to_string(plan).unwrap();
        let parsed = plan::parse_plan(&plan_text);
        let folder = RunFolder::of(plan);
        let options = super::super::Options {
            plan: plan.into(),
            checklist: None,
            jobs: None,
            checks: 1,
            check_minutes: 1,
            project_check: None,
            resume: true,
            decisions: Decisions::default(),
            poll: std::time::Duration::from_millis(10),
            first_pause: std::time::Duration::from_secs(60),
        };
        let service = super::super::service::Service::new(options.first_pause);
        Runner {
            notes: std::sync::Arc::new(state::notes::Notes::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker")).unwrap()),
            config,
            options,
            repo: plan.parent().unwrap().into(),
            plan_file: plan.into(),
            plan_text,
            blocking: plan::blocking(&parsed),
            levels: plan::graph(&parsed).levels(),
            tasks: parsed.into_iter().map(|t| (t.number, t)).collect(),
            dir: folder.path().into(),
            folder,
            state,
            children: HashMap::new(),
            events: None,
            exe: PathBuf::new(),
            checklist: None,
            index: None,
            build_file_merged: false,
            refresh: Default::default(),
            memory: Default::default(),
            service,
            queued_since: HashMap::new(),
            lock: None,
            notify: super::super::notify::Notifier::new(&[], Path::new("/")),
        }
    }

    #[test]
    fn a_run_refuses_a_check_that_it_cannot_read_whole_unless_the_task_needs_none() {
        let plan = "## Task 1: one\n\nRole: coder\nCheck: `grep -F '`Status`' README.md`\n\n## Task 2: two\n\nRole: coder\nCheck: `` grep -F '`Status`' a.md ``\n\n\
                    ## Task 3: three\n\nRole: coder\nCheck: `make test` and `make lint`\n";
        let tasks: BTreeMap<u64, plan::PlanTask> = plan::parse_plan(plan).into_iter().map(|t| (t.number, t)).collect();
        let state_with = |n: u64, task: Task| RunState { tasks: BTreeMap::from([(n, task)]), ..RunState::default() };
        let merged = |n: u64| state_with(n, Task { state: State::Merged, ..Task::new("coder") });
        let set = |n: u64| Decisions { set_checks: vec![SetCheck { task: n, command: "make".into() }], ..Decisions::default() };
        let refused = |state: &RunState, decisions: &Decisions| {
            unclear_check(&tasks, state, decisions, &scratchcrew_plan::texts::Texts::built_in()).map(|e| e.split(':').next().unwrap_or_default().to_string())
        };
        let none = Decisions::default();
        assert_eq!(refused(&RunState::default(), &none).as_deref(), Some("Task 1"));
        assert!(unclear_check(&tasks, &RunState::default(), &none, &scratchcrew_plan::texts::Texts::built_in()).unwrap().contains("--set-check 1=COMMAND"));
        assert_eq!(refused(&merged(1), &none).as_deref(), Some("Task 3"), "a merged task needs no check");
        assert_eq!(refused(&RunState::default(), &set(1)).as_deref(), Some("Task 3"), "a new check of the orchestrator replaces it");
        assert_eq!(refused(&state_with(1, Task { check_command: Some("make".into()), ..Task::new("coder") }), &none).as_deref(), Some("Task 3"));
        let done = Decisions { done: vec![1, 3], ..Decisions::default() };
        assert_eq!(refused(&RunState::default(), &done), None, "task 2 holds its backtick in double marks");
    }

    #[test]
    fn the_check_of_a_task_is_its_own_then_that_of_the_project() {
        let dir = Folder::new("scratchcrew-decide-checks");
        let plan = dir.join("plan.md");
        std::fs::write(&plan, "## Task 1: one\n\nRole: coder\nCheck: `make test`\n\n## Task 2: two\n\nRole: coder\n").unwrap();
        let config = scratchcrew_config::config::Config::default();
        let mut run = runner(&config, &plan, RunState::default());
        assert_eq!((run.checks_of(1), run.checks_of(2)), (vec!["make test".to_string()], vec![]), "without a check of the project");
        run.state.project_check = Some("lint --all".into());
        assert_eq!((run.checks_of(1), run.checks_of(2)), (vec!["make test".to_string(), "lint --all".into()], vec!["lint --all".to_string()]));
        run.state.tasks.insert(1, Task { check_command: Some("make unit".into()), ..Task::new("coder") });
        assert_eq!(run.checks_of(1), ["make unit", "lint --all"], "a check of the orchestrator keeps the check of the project");
        run.state.project_check = Some("lint || true".into());
        assert_eq!((run.check_line(1), run.check_line(2)), ("(make unit) && (lint || true)".to_string(), "lint || true".to_string()));
    }

    #[test]
    fn a_new_check_of_the_project_is_refused_while_another_run_of_the_plan_runs() {
        let dir = Folder::new("scratchcrew-decide-project");
        let folder = RunFolder::of(&dir.join("plan.md"));
        std::fs::create_dir_all(folder.path()).unwrap();
        let tasks = BTreeMap::from([(2, Task { state: State::Failed, ..Task::new("coder") })]);
        RunState { tasks, project_check: Some("lint".into()), ..RunState::default() }.save(&folder.state()).unwrap();
        let held = Held::try_take(flock::open(&folder.lock()).unwrap()).unwrap().unwrap();
        let decisions = Decisions { done: vec![2], ..Decisions::default() };
        let refused = lock_or_hand_over(&folder, &decisions, true, || RunState::load(&folder.state())).unwrap_err();
        assert!(refused.to_string().contains("--project-check changes only a run that this call starts"), "{refused}");
        assert!(folder.pending_decisions().unwrap().is_empty(), "the decisions of a refused call are not handed over either");
        drop(held);
        let (_, state) = lock_or_hand_over(&folder, &decisions, true, || RunState::load(&folder.state())).unwrap().unwrap();
        assert_eq!(state.project_check.as_deref(), Some("lint"), "the state keeps the check of the project for a resume");
    }

    #[test]
    fn each_answer_of_the_running_run_to_a_decision_wakes_scratchcrew_wait() {
        use super::super::wait::{Waited, wait};
        let dir = Folder::new("scratchcrew-decide-answer");
        let dir = dir.canonicalize().unwrap();
        let plan = dir.join("plan.md");
        std::fs::write(&plan, "## Task 1: one\n\nRole: coder\n\n## Task 2: two\n\nRole: coder\n\n## Task 3: three\n\nRole: coder\n").unwrap();
        let folder = RunFolder::of(&plan);
        std::fs::create_dir_all(folder.path()).unwrap();
        // The work tree of task 1 still has conflict markers, so its merge for --done fails.
        let tree = dir.join("tree1");
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(tree.join("a.txt"), "<<<<<<< ours\nx\n=======\ny\n>>>>>>> theirs\n").unwrap();
        let task = |state| Task { state, reason: Some("why".into()), ..Task::new("coder") };
        let first = Task { worktree: Some(tree), conflicts: vec!["a.txt".into()], ..task(State::Blocked) };
        let tasks = BTreeMap::from([(1, first), (2, task(State::Failed)), (3, task(State::Blocked))]);
        let config = scratchcrew_config::config::Config::default();
        let mut run = runner(&config, &plan, RunState { plan: plan.clone(), escalations: 3, tasks: tasks.clone(), ..RunState::default() });
        run.state.save(&folder.state()).unwrap();
        let held = flock::open(&folder.lock()).unwrap();
        held.lock().unwrap();
        assert_eq!(wait(&plan, std::time::Duration::from_secs(10)).unwrap().0, Waited::News, "the first wait shows the escalations");

        let gate = folder.take_gate().unwrap();
        hand_over(&folder, &Decisions { done: vec![1], ..Decisions::default() }, &tasks, &BTreeMap::new(), &gate).unwrap();
        run.take_decisions(&gate).unwrap();
        drop(gate);
        run.state.save(&folder.state()).unwrap();
        let begin = std::time::Instant::now();
        let (waited, text) = wait(&plan, std::time::Duration::from_secs(20)).unwrap();
        assert_eq!(waited, Waited::News, "a refusal is news, though no escalation came");
        assert!(begin.elapsed() < std::time::Duration::from_secs(5), "the wait returns at once");
        assert!(text.contains("- decision refused: --done 1: its work conflicts in a.txt") && text.contains("- Task 1 (coder) is blocked: why."), "{text}");

        let gate = folder.take_gate().unwrap();
        hand_over(&folder, &Decisions { done: vec![3], ..Decisions::default() }, &tasks, &BTreeMap::new(), &gate).unwrap();
        std::fs::write(folder.new_decision(u64::MAX, "bad").0, "{\"skip\": [1]}").unwrap();
        run.task(3).state = State::Running;
        hand_over(&folder, &Decisions { retry: vec![Retry { task: 2, role: None }], ..Decisions::default() }, &tasks, &BTreeMap::new(), &gate).unwrap();
        run.take_decisions(&gate).unwrap();
        drop(gate);
        run.state.save(&folder.state()).unwrap();
        let (waited, text) = wait(&plan, std::time::Duration::from_secs(20)).unwrap();
        assert_eq!(waited, Waited::News);
        assert!(!text.contains("--done 1"), "an answer that a wait showed does not come again: {text}");
        assert!(text.contains("- decision refused: --done 3: task 3 is running"), "{text}");
        assert!(text.contains("- decision taken: task 2 is running now"), "{text}");
        assert!(text.contains("is no file of decisions"), "{text}");
        let begin = std::time::Instant::now();
        assert_eq!(wait(&plan, std::time::Duration::from_secs(3)).unwrap().0, Waited::Runs, "no news after the answers were shown");
        assert!(begin.elapsed() >= std::time::Duration::from_secs(3));
        held.unlock().unwrap();
    }

    /// The run before holds the gate and the lock, as the end of a run does, and saves `last` while a
    /// start with `decisions` waits at the gate. Then it frees the gate, and the lock too if it `ends`.
    /// Gives what the start took: the state of a start, or the tasks of a hand-over.
    fn start_while_the_run_saves(last: &RunState, decisions: Decisions, ends: bool) -> Result<Option<RunState>> {
        let dir = Folder::new("scratchcrew-decide-start");
        let folder = RunFolder::of(&dir.join("plan.md"));
        std::fs::create_dir_all(folder.path()).unwrap();
        RunState { tasks: BTreeMap::from([(2, Task { state: State::Running, ..Task::new("coder") })]), ..RunState::default() }.save(&folder.state()).unwrap();
        let gate = folder.take_gate().unwrap();
        let lock = Held::try_take(flock::open(&folder.lock()).unwrap()).unwrap().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let start = {
            let folder = RunFolder::of(&dir.join("plan.md"));
            std::thread::spawn(move || {
                let started = lock_or_hand_over(&folder, &decisions, false, || RunState::load(&folder.state()));
                tx.send(()).unwrap();
                started.map(|s| s.map(|(_, state)| state))
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(rx.try_recv().is_err(), "the start waits at the gate");
        last.save(&folder.state()).unwrap();
        let lock = if ends {
            drop(lock);
            None
        } else {
            Some(lock)
        };
        drop(gate);
        let started = start.join().unwrap();
        drop(lock);
        let handed = folder.pending_decisions().unwrap();
        match (started?, handed.as_slice()) {
            (Some(state), []) => Ok(Some(state)),
            (None, [_]) => Ok(None),
            other => panic!("a start either runs or hands over one file: {other:?}"),
        }
    }

    #[test]
    fn a_start_reads_the_state_only_under_the_gate_and_after_the_try_of_the_lock() {
        let blocked = |next| RunState { next, tasks: BTreeMap::from([(2, Task { state: State::Blocked, ..Task::new("coder") })]), ..RunState::default() };
        let done = Decisions { done: vec![2], ..Decisions::default() };
        let resumed = start_while_the_run_saves(&blocked(7), done.clone(), true).unwrap().expect("the run ended, so the start runs");
        assert_eq!(resumed, blocked(7), "a resume goes on with the last save of the run before, not with the state it saw first");
        let plain = start_while_the_run_saves(&blocked(8), Decisions::default(), true).unwrap().expect("a start without decisions runs too");
        assert_eq!(plain.next, 8);
        assert!(start_while_the_run_saves(&blocked(9), done, false).unwrap().is_none(), "the run goes on, and the task that it blocked meanwhile takes the decision");
        let refused = start_while_the_run_saves(&RunState::default(), Decisions { done: vec![2], ..Decisions::default() }, false).unwrap_err();
        assert!(refused.to_string().contains("--done 2: the plan has no task 2"), "the hand-over checks the newer state: {refused:#}");
    }
}
