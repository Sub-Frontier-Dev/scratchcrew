//! `scratchcrew run`: the dispatch loop of a plan. It starts the workers of the tasks through
//! `scratchcrew delegate`, checks and merges their changes, reviews them next to the work that
//! builds on them, and turns findings into fixes. The orchestrator gets the milestones
//! and the decisions that are left.
//!
//! This crate owns the state machine of a task (`state`), the admission of jobs (`admission`),
//! the folder of a run with its lock and its state file (`folder`), the decisions of the
//! orchestrator (`decide`), and what the status and the end of a run say about the reviews
//! (`review_words`). It starts workers through the worker crate and decides nothing about what a
//! worker gets. The commands `scratchcrew run` and `scratchcrew wait`, the dashboard and the
//! scenario tests of the orchestrate skill use it.

// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]

mod admission;
pub mod decide;
mod ends;
pub mod folder;
mod handover;
mod jobs;
pub mod long;
mod lost;
mod memory;
pub mod notify;
mod plan_changes;
mod process;
mod refresh;
pub mod review_words;
mod service;
pub mod state;
pub mod wait;
use admission::Class;
use process::{job_runs, kill_group, runs, start_ticks};

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, bail};

use std::sync::Arc;

use decide::Decisions;
use folder::RunFolder;
use scratchcrew_base::child_text::plain;
use scratchcrew_base::clock::now;
use scratchcrew_base::git;
use scratchcrew_config::config::Config;
use scratchcrew_config::roles::Role;
use scratchcrew_index::index::Indexer;
use scratchcrew_index::index::provider::{BuildFiles, is_build_file};
use scratchcrew_plan::plan::{self, PlanTask};
use scratchcrew_plan::report::{self, Outcome};
use scratchcrew_worker::delegate::check_end::CheckEnd;
use scratchcrew_worker::events::Event;
use scratchcrew_worker::review_task;
use state::{Effect, Ended, How, Job, Kind, RunState, State, Task};

pub const ESCALATED: i32 = scratchcrew_base::exit::NO;
/// The lines from the end of the output of a check that a worker or a review gets.
const CHECK_LINES: usize = 40;
/// The variable of `scratchcrew delegate` that a worker must not get from the caller of `scratchcrew run`.
/// A worker of scratchcrew run is no child of the worker that runs scratchcrew run, so it gets no parent either.
const OWN_TOO: &str = "SCRATCHCREW_WORKER";

pub struct Options {
    pub plan: PathBuf,
    pub checklist: Option<PathBuf>,
    /// All workers at once. None: as many as the `parallel` settings of the roles allow.
    pub jobs: Option<u32>,
    pub checks: u32,
    pub check_minutes: u64,
    /// A new check of the whole project for each task. None keeps the one of the run.
    pub project_check: Option<String>,
    pub resume: bool,
    pub decisions: Decisions,
    /// The wait between two looks at the jobs.
    pub poll: Duration,
    /// The pause of an endpoint after the first worker without an answer of its model server.
    pub first_pause: Duration,
}

fn tail(path: &Path, lines: usize) -> String {
    let text = plain(&std::fs::read(path).unwrap_or_default());
    let all: Vec<&str> = text.lines().collect();
    all.get(all.len().saturating_sub(lines)..).unwrap_or_default().join("\n")
}

/// Why a worker failed, from its error output: the last line that its harness wrote. Without the
/// mark of `scratchcrew delegate`, the end of the output.
fn failure(err: &Path) -> String {
    let text = plain(&std::fs::read(err).unwrap_or_default());
    cause_in(&text).map(str::to_string).unwrap_or_else(|| tail(err, 3).replace('\n', " "))
}

fn cause_in(text: &str) -> Option<&str> {
    let lines: Vec<&str> = text.lines().collect();
    let mark = lines.iter().rposition(|line| line.starts_with(scratchcrew_worker::delegate::FAILED))?;
    lines.iter().take(mark).rev().map(|line| line.trim()).find(|line| !line.is_empty())
}

fn report_text(path: &Path) -> String {
    report::without_worktree_line(&std::fs::read_to_string(path).unwrap_or_default()).to_string()
}

fn list(numbers: impl IntoIterator<Item = u64>) -> String {
    numbers.into_iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", ")
}

fn home_folder() -> PathBuf {
    // Without a home folder, "/" stands for it, which keeps every folder out of the reads.
    scratchcrew_base::paths::home().unwrap_or_else(|_| PathBuf::from("/"))
}

const PLAN_ROLES: [&str; 4] = [plan::ROLES[0], plan::ROLES[1], plan::ROLES[2], REVIEW_ROLE];

const REVIEW_ROLE: &str = scratchcrew_config::roles::TASK_REVIEWER;

/// The most workers at once by default: the sum of the `parallel` settings of the roles. A role
/// without one sets no limit. The plan does not size itself by workers: ready tasks wait here, and
/// the scheduler and the free memory decide the rest.
fn all_jobs(parallel: &[Option<u32>]) -> u32 {
    parallel.iter().try_fold(0u32, |sum, p| p.map(|p| sum.saturating_add(p))).unwrap_or(u32::MAX).max(1)
}

/// The cap of all workers, as the log says it at the start. A run without a cap names the roles
/// that cause it: a model server that gets more requests at once than it serves runs them in turn,
/// and each request can push the prompt cache of the others out, so every worker gets slow.
fn workers_line(jobs: Option<u32>, parallel: &[(&str, Option<u32>)]) -> String {
    if let Some(jobs) = jobs {
        return format!("workers: at most {} at once, as --jobs says", jobs.max(1));
    }
    let unset: Vec<&str> = parallel.iter().filter(|(_, p)| p.is_none()).map(|(role, _)| *role).collect();
    if unset.is_empty() {
        let sum = all_jobs(&parallel.iter().map(|(_, p)| *p).collect::<Vec<_>>());
        return format!("workers: at most {sum} at once, the sum of the setting parallel of the roles");
    }
    format!("workers: no cap, as the roles {} set no parallel and --jobs is not given", unset.join(", "))
}

enum Problem {
    Conflict(Vec<String>),
    Refused(String),
    Markers(Vec<String>),
}

struct Runner<'a> {
    config: &'a Config,
    /// The texts of the notes for workers whose task goes on.
    notes: Arc<state::notes::Notes>,
    options: Options,
    repo: PathBuf,
    plan_file: PathBuf,
    plan_text: String,
    tasks: BTreeMap<u64, PlanTask>,
    blocking: BTreeSet<u64>,
    levels: BTreeMap<u64, u32>,
    dir: PathBuf,
    folder: RunFolder,
    state: RunState,
    children: HashMap<u64, Child>,
    events: Option<PathBuf>,
    exe: PathBuf,
    checklist: Option<String>,
    index: Option<(Arc<Indexer>, Vec<BuildFiles>)>,
    /// A merge changed a build file, and no rebuild of the index started since.
    build_file_merged: bool,
    /// The rebuild of the index of the repository after a merge that can bring other libraries.
    refresh: refresh::Refresh<Option<Result<scratchcrew_index::index::Catalog>>>,
    memory: memory::Memory,
    service: service::Service,
    /// Since when each queued job of a task waits, so that the queue keeps the order of arrival,
    /// such as the order of the merges for the reviews. Not saved: a resume starts the order anew.
    queued_since: HashMap<(u64, u8), f64>,
    lock: Option<scratchcrew_base::flock::Held>,
    notify: notify::Notifier,
}

pub async fn run(config: &Config, options: Options) -> Result<i32> {
    let plan_file = std::fs::canonicalize(&options.plan).with_context(|| format!("no plan {}", options.plan.display()))?;
    let plan_text = std::fs::read_to_string(&plan_file)?;
    let parsed = plan::parse_plan(&plan_text);
    if parsed.is_empty() {
        bail!("{} has no section ## Task N", plan_file.display());
    }
    if let Some(task) = parsed.iter().find(|t| t.role.is_empty()) {
        bail!("task {} has no Role line with coder, frontend or senior", task.number);
    }
    // A call that hands its decisions to the run of this plan that runs now needs no repository,
    // so it works from any folder, such as the folder of the plan. A run of its own needs it.
    let repo = git::top(&std::env::current_dir()?).context("run scratchcrew run inside the git repository of the work");
    let folder = RunFolder::of(&plan_file);
    let dir = folder.path().to_path_buf();
    let own_only = options.project_check.is_some();
    let Some((lock, mut state)) = decide::lock_or_hand_over(&folder, &options.decisions, own_only, || start_state(&folder, &plan_file, options.resume))? else {
        return Ok(0);
    };
    if let Some(command) = &options.project_check {
        state.project_check = Some(command.clone()).filter(|c| !c.trim().is_empty());
    }
    let repo = repo?;
    let checklist = options.checklist.as_ref().map(|f| std::fs::read_to_string(f).with_context(|| format!("cannot read {}", f.display()))).transpose()?;
    // The workers of the run need the code index, so the run does not start without it.
    let index = if scratchcrew_index::index::enabled() {
        let indexer = scratchcrew_setup::index(config)?;
        indexer.require()?;
        let patterns = indexer.build_file_patterns(&repo).await;
        Some((Arc::new(indexer), patterns))
    } else {
        None
    };
    let notify = notify::Notifier::new(&config.hooks.run, &folder.log());
    let mut runner = Runner {
        notes: Arc::new(state::notes::Notes::load(&config.worker_dir)?),
        config,
        repo,
        plan_text,
        blocking: plan::blocking(&parsed),
        levels: plan::graph(&parsed).levels(),
        tasks: parsed.into_iter().map(|t| (t.number, t)).collect(),
        plan_file,
        dir,
        folder,
        state,
        children: HashMap::new(),
        events: scratchcrew_worker::events::path(),
        exe: scratchcrew_base::procs::own_program()?,
        checklist,
        index,
        build_file_merged: false,
        refresh: Default::default(),
        memory: memory::Memory::default(),
        service: service::Service::new(options.first_pause),
        queued_since: HashMap::new(),
        notify,
        options,
        lock: Some(lock),
    };
    runner.prepare()?;
    runner.run().await
}

fn start_state(folder: &RunFolder, plan_file: &Path, resume: bool) -> Result<RunState> {
    let state_file = folder.state();
    Ok(match (state_file.exists(), resume) {
        (true, true) => RunState::load(&state_file)?,
        (false, true) => bail!("no run to resume: {} does not exist", state_file.display()),
        (true, false) => bail!("a run of this plan exists in {}. Go on with --resume, or remove the folder.", folder.path().display()),
        (false, false) => {
            std::fs::create_dir_all(folder.path()).with_context(|| format!("cannot make {}", folder.path().display()))?;
            RunState { plan: plan_file.to_path_buf(), started: now(), ..RunState::default() }
        }
    })
}

impl Runner<'_> {
    fn task(&mut self, n: u64) -> &mut Task {
        self.state.tasks.get_mut(&n).expect("each task of the plan has a state, made in prepare")
    }

    fn state_file(&self) -> PathBuf {
        self.folder.state()
    }

    fn say(&self, line: &str) {
        println!("{line}");
        self.log_to(&self.folder.summary(), line);
    }

    fn log(&self, line: &str) {
        folder::log_line(&self.folder.log(), line);
    }

    fn log_to(&self, file: &Path, line: &str) {
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(file) {
            #[expect(clippy::let_underscore_must_use, reason = "a lost line of the log costs only the log, and the run goes on")]
            let _ = writeln!(f, "{line}");
        }
    }

    fn event(&self, event: Event) {
        if let Some(path) = &self.events
            && let Err(error) = scratchcrew_worker::events::append(path, event)
        {
            self.log(&format!("cannot write the event log {}: {error}", path.display()));
        }
    }

    fn set_state(&mut self, n: u64, to: State) {
        let task = self.task(n);
        if task.state != to {
            task.state = to;
            let worker = task.worker.clone();
            self.event(Event::State { id: worker, task_no: n, state: to.name() });
        }
    }

    fn next(&mut self) -> u64 {
        self.state.next += 1;
        self.state.next
    }

    fn prepare(&mut self) -> Result<()> {
        for (n, task) in &self.tasks {
            self.state.tasks.entry(*n).or_insert_with(|| Task::new(&task.role));
        }
        let decisions = self.options.decisions.clone();
        let texts = scratchcrew_plan::texts::Texts::built_in();
        if let Some(unclear) = decide::unclear_check(&self.tasks, &self.state, &decisions, &texts) {
            bail!("{}: {unclear}", self.plan_file.display());
        }
        self.decide(&decisions)?;
        // Decisions that a call handed to a run that then stopped, for example in a crash.
        self.take_decisions(&self.folder.take_gate()?)?;
        self.recover_jobs();
        self.state.save(&self.state_file())
    }

    fn recover_jobs(&mut self) {
        let numbers: Vec<u64> = self.state.tasks.keys().copied().collect();
        for n in numbers {
            let Some(job) = self.state.of(n).job.clone() else { continue };
            let alive = job_runs(&job);
            if job.kind == Kind::Check && alive {
                kill_group(job.pid);
            }
            if matches!(job.kind, Kind::Work | Kind::Fix) && state::lost(&job, alive) {
                self.recover_lost(n, &job);
            } else {
                self.task(n).recover(alive);
            }
        }
    }

    fn task_exists(&self, n: u64) -> Result<()> {
        if !self.tasks.contains_key(&n) {
            bail!("the plan has no task {n}");
        }
        Ok(())
    }

    async fn run(&mut self) -> Result<i32> {
        let waiting: Vec<u64> = self.tasks.keys().copied().collect();
        self.log(&format!("start: {} tasks, blocking {}", waiting.len(), list(self.blocking.iter().copied())));
        self.log(&workers_line(self.options.jobs, &self.parallel_of_roles()?));
        loop {
            if self.step(now()).await? {
                // A call that hands over decisions takes the gate too, so it either comes before
                // this last look, or it finds the run ended and resumes it itself.
                let gate = self.folder.take_gate()?;
                if self.take_decisions(&gate)? {
                    continue;
                }
                let status = self.finish();
                drop(self.lock.take());
                drop(gate);
                // After the lock: a caller that waits for the end of the run does not wait for these.
                self.notify.wait();
                return Ok(status);
            }
            tokio::time::sleep(self.options.poll).await;
        }
    }

    /// One look at all jobs. True if nothing runs and nothing can start, so the run is over. Each
    /// decision takes the one time `at`: with two readings of the clock, a pause can hold a job for
    /// the first and be over for the second, and the run ends with the job undone.
    async fn step(&mut self, at: f64) -> Result<bool> {
        self.reap(at)?;
        self.take_decisions(&self.folder.take_gate()?)?;
        self.look_at_refresh().await;
        self.look_at_plan_changes();
        self.promote();
        let started = self.start_jobs(at).await?;
        self.milestones();
        self.look_at_long_sessions(at);
        self.state.save(&self.state_file())?;
        let busy = self.state.tasks.values().any(|t| t.job.is_some()) || self.refresh.busy();
        Ok(!busy && started == 0 && !self.service.any_waits(at))
    }

    /// Builds the index of the repository again after a merge that can bring other libraries, beside the
    /// loop: this records a rebuild that ended and starts one that a merge asked for. The workers that
    /// start while it runs measure their new libraries against the list of before.
    async fn look_at_refresh(&mut self) {
        match self.refresh.ended().await {
            Some(Ok(result)) => self.refreshed(result),
            Some(Err(fault)) => self.log(&format!("index: a merge can bring other libraries, and the code index failed: its build stopped by a fault ({fault})")),
            None => {}
        }
        if let Some((indexer, _)) = &self.index {
            let (indexer, repo) = (indexer.clone(), self.repo.clone());
            let merged = &mut self.build_file_merged;
            self.refresh.start(move || {
                let build_file_merged = std::mem::take(merged);
                async move { indexer.rebuild_if(&repo, build_file_merged).await }
            });
        }
    }

    fn refreshed(&mut self, result: Option<Result<scratchcrew_index::index::Catalog>>) {
        match result {
            Some(Ok(catalog)) => {
                let fresh = if catalog.fresh.is_empty() { "no new library".to_string() } else { format!("new library projects: {}", catalog.fresh.join(", ")) };
                self.log(&format!("index: a merge can bring other libraries, so the code index was built again, {fresh}"));
                self.event(Event::Index { fresh: catalog.fresh });
            }
            Some(Err(e)) => self.log(&format!("index: a merge can bring other libraries, and the code index failed: {e:#}")),
            None => {}
        }
    }

    /// The commands of the check of task `n`: its own, from the orchestrator or the plan, then the
    /// check of the project.
    fn checks_of(&self, n: u64) -> Vec<String> {
        let own = self.state.tasks.get(&n).and_then(|t| t.check_command.clone()).or_else(|| self.tasks.get(&n).and_then(|t| t.check.given().map(String::from)));
        own.into_iter().chain(self.state.project_check.clone()).collect()
    }

    /// The check of task `n` as one line for the log and the worker. It is never run.
    fn check_line(&self, n: u64) -> String {
        match self.checks_of(n).as_slice() {
            [one] => one.clone(),
            all => all.iter().map(|c| format!("({c})")).collect::<Vec<_>>().join(" && "),
        }
    }

    fn after(&mut self, n: u64, before: State, effect: Effect) {
        let task = &self.state.of(n);
        let (now_state, worker) = (task.state, task.worker.clone());
        if now_state != before {
            self.event(Event::State { id: worker, task_no: n, state: now_state.name() });
            if now_state == State::Merged {
                self.notify.send(&notify::Notice::Merged { plan: &self.plan_file, task: n });
            }
        }
        match effect {
            Effect::Wait => {}
            Effect::Merge => self.merge(n),
            Effect::Escalate => self.escalation(n),
            Effect::Final => {
                if let Some(tree) = self.state.of(n).worktree.clone() {
                    git::remove_worktree(&self.repo, &tree);
                }
                self.log(&format!("task {n}: merged and reviewed"));
            }
        }
    }

    fn escalation(&mut self, n: u64) {
        self.state.escalations += 1;
        let task = &self.state.of(n);
        let (state, reason) = (task.state.name(), task.reason.clone().unwrap_or_default());
        self.say(&format!("escalation: task {n} is {state}: {reason}"));
        self.notify.send(&notify::Notice::Escalation { plan: &self.plan_file, task: n, state: &state, reason: &reason });
    }

    /// After a merge of a blocking task that fixes its review: each task that builds on it and is not
    /// merged yet gets its change before its check.
    fn mark_moved(&mut self, n: u64) {
        if !self.blocking.contains(&n) || self.state.of(n).reviews == 0 {
            return;
        }
        let graph = plan::graph(&self.tasks.values().cloned().collect::<Vec<_>>());
        let later: Vec<u64> = self.tasks.keys().copied().filter(|t| graph.ancestors(*t).contains(&n)).collect();
        for t in later {
            // A task that has not started yet starts from the fixed state anyway. A running one
            // names its work tree only at its end, so the state decides, not the work tree.
            let task = self.task(t);
            if !task.ever_merged && task.state != State::Waiting {
                task.base_moved = Some(n);
            }
        }
    }

    /// True for a task of the chain: one that blocks others, or one of the last level of the plan,
    /// which the end of the run waits for. Its review is shorter. See `Task::review_ended`.
    fn chain(&self, n: u64) -> bool {
        self.blocking.contains(&n) || self.levels.get(&n).is_some_and(|level| Some(level) == self.levels.values().max())
    }

    fn merge(&mut self, n: u64) {
        let reviews = self.config.review.task_reviews;
        let merged = self.try_merge(n);
        let before = self.state.of(n).state;
        let effect = match merged {
            Ok(Ok((commit, files))) => {
                self.mark_moved(n);
                if let Some((_, patterns)) = &self.index {
                    self.build_file_merged |= files.iter().any(|f| is_build_file(patterns, f));
                    self.refresh.ask();
                }
                let task = self.task(n);
                let worker = task.worker.clone();
                let effect = task.merge_ended(Ok(commit), reviews);
                self.event(Event::Merge { id: worker, task_no: n, files: files.len() });
                self.log(&format!("task {n}: merged {} files: {}", files.len(), files.join(" ")));
                effect
            }
            Ok(Err(Problem::Markers(files))) => {
                self.log(&format!("task {n}: conflict markers remain in {}", files.join(" ")));
                let notes = self.notes.clone();
                self.task(n).markers_left(files, &notes)
            }
            Ok(Err(Problem::Conflict(files))) if self.state.of(n).can_resolve() => self.resolve(n, files),
            Ok(Err(problem)) => {
                let why = match problem {
                    Problem::Conflict(files) | Problem::Markers(files) => format!("a conflict in {}", files.join(", ")),
                    Problem::Refused(why) => format!("the repository refused the change: {why}"),
                };
                self.task(n).merge_ended(Err(why), reviews)
            }
            Err(e) => self.task(n).merge_ended(Err(format!("{e:#}")), reviews),
        };
        self.after(n, before, effect);
    }

    fn resolve(&mut self, n: u64, files: Vec<String>) -> Effect {
        let tree = self.state.of(n).worktree.clone();
        let merged = tree.context("the task has no work tree").and_then(|tree| {
            let theirs = git::current(&self.repo)?;
            git::merge_into_worktree(&git::Tree::of(&self.repo, &tree)?, &theirs, &self.start_of(n, &tree)?)
        });
        match merged {
            Ok((theirs, conflicts)) => {
                self.log(&format!("task {n}: a conflict in {}, merged into its work tree for its worker: {}", files.join(" "), conflicts.join(" ")));
                let notes = self.notes.clone();
                self.task(n).resolve(theirs, conflicts, &notes)
            }
            Err(e) => {
                let why = format!("a conflict in {}, and the merge into its work tree failed: {e:#}", files.join(", "));
                let reviews = self.config.review.task_reviews;
                self.task(n).merge_ended(Err(why), reviews)
            }
        }
    }

    /// The commit that the change of task `n` in `tree` starts from: the start that the run recorded
    /// for it, or else the start of its work tree.
    pub(crate) fn start_of(&self, n: u64, tree: &Path) -> Result<String> {
        match &self.state.of(n).start {
            Some(start) => Ok(start.clone()),
            None => scratchcrew_worker::take::change_base(&self.repo, &git::Tree::of(&self.repo, tree)?),
        }
    }

    fn try_merge(&mut self, n: u64) -> Result<std::result::Result<(String, Vec<String>), Problem>> {
        let task = &self.state.of(n);
        let tree = task.worktree.clone().context("the worker named no work tree")?;
        let left = git::markers(&tree, &task.conflicts);
        if !left.is_empty() {
            return Ok(Err(Problem::Markers(left)));
        }
        let start = self.start_of(n, &tree)?;
        let base = task.merged.clone().unwrap_or_else(|| start.clone());
        let commit = git::snapshot(&git::Tree::of(&self.repo, &tree)?, &start)?;
        self.task(n).start = Some(start);
        Ok(match git::merge(&self.repo, &base, &commit)? {
            git::Merge::Clean(files) => Ok((commit, files)),
            git::Merge::Conflict(files) => Err(Problem::Conflict(files)),
            git::Merge::Refused(why) => Err(Problem::Refused(why)),
        })
    }

    /// True if a task that waits for reviews depends on task `n`, so that the review of `n` holds it.
    fn review_awaited(&self, n: u64) -> bool {
        let waits = |t: &PlanTask| self.state.of(t.number).state == State::Waiting && self.config.review.waits_for_review(!t.joins.is_empty());
        self.tasks.values().any(|t| t.depends.contains(&n) && waits(t))
    }

    fn promote(&mut self) {
        let waiting: Vec<PlanTask> = self.tasks.values().filter(|t| self.state.of(t.number).state == State::Waiting).cloned().collect();
        for task in waiting {
            let n = task.number;
            let reviewed = self.config.review.waits_for_review(!task.joins.is_empty());
            let said = format!("waits for reviews {n}");
            if state::ready(&task, &self.state.tasks, reviewed) {
                // A dependency that is reopened later makes the task wait again, and the log says so again.
                self.state.said.remove(&said);
                self.set_state(n, self.state.of(n).state_when_ready());
            } else if reviewed && state::ready(&task, &self.state.tasks, false) && self.state.said.insert(said) {
                let open = list(state::in_review(&task, &self.state.tasks));
                self.log(&format!("task {n}: its dependencies are merged, and it waits for tasks {open}, whose review is not done"));
            }
        }
    }

    fn parallel_of_roles(&self) -> Result<Vec<(&'static str, Option<u32>)>> {
        // Without task reviews, the role of their reviewer is off, and no job of it runs.
        let on = |r: &&&str| **r != REVIEW_ROLE || self.config.review.task_reviews;
        PLAN_ROLES.iter().filter(on).map(|r| Role::resolve(self.config, r).map(|role| (*r, role.parallel))).collect()
    }

    async fn start_jobs(&mut self, at: f64) -> Result<usize> {
        let jobs = match self.options.jobs {
            Some(jobs) => jobs.max(1),
            None => all_jobs(&self.parallel_of_roles()?.into_iter().map(|(_, p)| p).collect::<Vec<_>>()),
        };
        let running = self.running();
        let room = self.memory_room(at);
        let mut queue = self.queue(at);
        for job in &mut queue {
            let group = self.memory_group(&self.memory_role(job.task, job.kind));
            job.mb = self.job_mb(&room, group);
        }
        self.hold_unserved(&mut queue, at);
        let mut roles = HashMap::new();
        for role in queue.iter().filter_map(|q| q.role.as_ref()) {
            if !roles.contains_key(role) {
                roles.insert(role.clone(), Role::resolve(self.config, role)?.parallel.unwrap_or(jobs));
            }
        }
        let limits = admission::Limits { jobs, checks: self.options.checks, roles, memory: room.room.clone() };
        let admitted = admission::admit(queue, running, &limits);
        self.memory_held(admitted.held, &room);
        let chosen: Vec<(u64, Kind, Option<String>)> = admitted.jobs.into_iter().map(|q| (q.task, q.kind, q.role)).collect();
        let models = self.models(&chosen).await?;
        let started = chosen.len();
        for (n, kind, role) in chosen {
            let model = role.and_then(|role| models.get(&role).cloned());
            let result = match kind {
                Kind::Check => self.start_check(n),
                Kind::Review => self.start_review(n, model),
                Kind::Work | Kind::Fix => self.start_worker(n, kind, model),
            };
            if let Err(e) = result {
                let task = self.task(n);
                let before = task.state;
                task.state = State::Failed;
                (task.cause, task.reason) = (Some(state::Cause::Start), Some(format!("cannot start its job: {e:#}")));
                self.after(n, before, Effect::Escalate);
            }
        }
        Ok(started)
    }

    fn running(&self) -> admission::Running {
        let mut running = admission::Running::default();
        for task in self.state.tasks.values() {
            let Some(job) = &task.job else { continue };
            match job.kind {
                Kind::Check => running.checks += 1,
                Kind::Review => {
                    running.workers += 1;
                    *running.by_role.entry(REVIEW_ROLE.into()).or_default() += 1;
                }
                Kind::Work | Kind::Fix => {
                    running.workers += 1;
                    *running.by_role.entry(task.role.clone()).or_default() += 1;
                }
            }
        }
        running
    }

    fn queue(&mut self, at: f64) -> Vec<admission::Queued> {
        // Fixes and the reviews of blocking tasks first, because other tasks wait for them.
        let mut queue = Vec::new();
        for (n, task) in &self.state.tasks {
            if task.job.is_some() {
                continue;
            }
            let blocks = self.blocking.contains(n) || self.review_awaited(*n);
            let (class, kind, role) = match task.state {
                State::Checking => (Class::Check, Kind::Check, None),
                State::Fix => (Class::Urgent, Kind::Fix, Some(task.role.clone())),
                State::Reviewing => (if blocks { Class::Urgent } else { Class::Review }, Kind::Review, Some(REVIEW_ROLE.to_string())),
                State::Running => (Class::Work, Kind::Work, Some(task.role.clone())),
                State::Waiting | State::Merged | State::Failed | State::Blocked => continue,
            };
            queue.push(admission::Queued { task: *n, kind, role, class, since: 0.0, mb: 0 });
        }
        // A job keeps the time of its first tick in the queue while it stays there with its kind.
        let mut since = HashMap::new();
        for job in &mut queue {
            let key = (job.task, job.kind as u8);
            job.since = self.queued_since.get(&key).copied().unwrap_or(at);
            since.insert(key, job.since);
        }
        self.queued_since = since;
        queue
    }

    async fn models(&self, chosen: &[(u64, Kind, Option<String>)]) -> Result<HashMap<String, String>> {
        // A scheduler learns how many workers of each role start now, as with "scratchcrew model --jobs".
        let mut models: HashMap<String, String> = HashMap::new();
        if !self.config.llm.scheduler.trim().is_empty() {
            let mut counts: BTreeMap<String, u32> = BTreeMap::new();
            for role in chosen.iter().filter_map(|(_, _, role)| role.as_ref()) {
                *counts.entry(role.clone()).or_default() += 1;
            }
            for (role, count) in counts {
                let choice = scratchcrew_config::schedule::choose(self.config, &role, count, false).await?;
                models.insert(role, choice.model);
            }
        }
        Ok(models)
    }

    fn milestones(&mut self) {
        let mut lines = Vec::new();
        for n in &self.blocking {
            let task = &self.state.of(*n);
            let key = format!("reviewed {n}");
            if task.state == State::Merged && !self.state.said.contains(&key) {
                let what = if self.tasks.get(n).is_none_or(|task| task.joins.is_empty()) { "the base" } else { "the join" };
                let done = if self.config.review.task_reviews { "merged and reviewed" } else { "merged" };
                lines.push((key, format!("milestone: task {n}, {what}, is {done}.")));
            }
        }
        let mut by_level: BTreeMap<u32, Vec<u64>> = BTreeMap::new();
        for (n, level) in &self.levels {
            by_level.entry(*level).or_default().push(*n);
        }
        for (level, numbers) in by_level {
            let key = format!("level {level}");
            // A level of only the base or only a join has its own milestone.
            let plain = numbers.iter().any(|n| !self.blocking.contains(n));
            if plain && numbers.iter().all(|n| self.state.of(*n).ever_merged) && !self.state.said.contains(&key) {
                lines.push((key, format!("milestone: level {level} is merged: tasks {}.", list(numbers))));
            }
        }
        for (key, line) in lines {
            self.say(&line);
            self.state.said.insert(key);
        }
    }

    fn finish(&mut self) -> i32 {
        let tasks = &self.state.tasks;
        let merged = tasks.values().filter(|t| t.state == State::Merged).count();
        let minutes = ((now() - self.state.started) / 60.0).round().max(1.0);
        let done = if self.config.review.task_reviews { "merged and reviewed" } else { "merged" };
        let mut lines = vec![summary_line(merged, tasks.len(), done, minutes)];
        lines.extend(self.stages_line());
        let plan = self.options.plan.display().to_string();
        let escalated: Vec<u64> = tasks.iter().filter(|(_, t)| t.state.escalated()).map(|(n, _)| *n).collect();
        let refused = self.state.refusal_lines();
        if !escalated.is_empty() || !refused.is_empty() {
            lines.push("Escalations:".into());
            lines.extend(escalated.iter().map(|n| tasks[n].escalation_line(*n)));
            lines.extend(refused);
        }
        let waiting = |n: &u64| tasks.get(n).is_some_and(|t| t.state == State::Waiting);
        let (unreviewed, stuck): (Vec<&PlanTask>, Vec<&PlanTask>) = self.tasks.values().filter(|t| waiting(&t.number)).partition(|t| state::ready(t, tasks, false));
        if !stuck.is_empty() {
            lines.push(format!("- Tasks {} wait for tasks that are not merged.", list(stuck.iter().map(|t| t.number))));
        }
        for task in unreviewed {
            lines.push(format!("- Task {} waits for tasks {}, which are merged, but whose review is not done.", task.number, list(state::in_review(task, tasks))));
        }
        for (n, t) in tasks {
            if let Some(box_minutes) = self.tasks.get(n).filter(|task| task.size.is_some()).map(|task| task.timebox())
                && t.seconds > 2.0 * 60.0 * box_minutes as f64
            {
                lines.push(format!(
                    "Note: task {n} ran {} minutes, more than twice the usual {box_minutes} minutes of a task of its size. The plan was cut too coarse there.",
                    (t.seconds / 60.0).round()
                ));
            }
        }
        if escalated.is_empty() && merged == tasks.len() {
            lines.push(review_words::after_tasks(&self.config.review, tasks.len()));
        } else {
            lines.push(decide::next_step(&plan));
        }
        for line in &lines {
            self.say(line);
        }
        let status = if escalated.is_empty() && merged == tasks.len() { 0 } else { ESCALATED };
        let (tasks, text) = (tasks.len(), lines.first().cloned().unwrap_or_default());
        self.notify.send(&notify::Notice::RunEnd { plan: &self.plan_file, status, merged, tasks, escalated, text: &text });
        status
    }
}

impl Runner<'_> {
    /// The stages of the whole work in the folder of the plan, also the steps before this run.
    fn stages_line(&self) -> Option<String> {
        let (log, folder) = (self.events.as_deref()?, self.plan_file.parent()?);
        // The line only informs, so a folder that cannot be read leaves it out with a warning.
        scratchcrew_worker::stages::of_folder(log, folder).unwrap_or_else(|error| {
            eprintln!("warning: no times of the stages: {error:#}");
            None
        })
    }
}

/// The first line of the summary of a run, which `scratchcrew wait` finds as the last stop of a run.
pub fn summary_line(merged: usize, tasks: usize, done: &str, minutes: f64) -> String {
    let unit = if minutes == 1.0 { "minute" } else { "minutes" };
    format!("scratchcrew run: {merged} of {tasks} tasks are {done}, after {minutes} {unit}. The changes are staged in the repository, and nothing is committed.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn the_cause_of_a_failed_worker_is_the_last_line_above_the_end_lines_of_delegate() {
        let outage = "crewhand: cannot reach the model server (after 11 tries). The session s-1 stays.\n\nscratchcrew-failed: status=1\nthe change is kept as refs/x\nchanged files in /w:\nM\ta.kt\n";
        assert_eq!(cause_in(outage), Some("crewhand: cannot reach the model server (after 11 tries). The session s-1 stays."));
        let resumed = "first error\nscratchcrew-failed: status=1\nM\ta.kt\nsecond error\nscratchcrew-failed: status=2\n";
        assert_eq!(cause_in(resumed), Some("second error"), "the last failure counts");
        assert_eq!(cause_in("an old error output\nM\ta.kt\n"), None, "without the mark, the caller takes the end");
        assert_eq!(cause_in("scratchcrew-failed: status=127\n"), None, "nothing stands above the mark");
    }

    #[test]
    fn the_default_number_of_workers_is_the_sum_of_the_roles() {
        assert_eq!(all_jobs(&[Some(24), Some(8), Some(8), Some(12)]), 52);
        assert_eq!(all_jobs(&[Some(24), None, Some(8), Some(12)]), u32::MAX, "a role without a setting sets no limit");
        assert_eq!(all_jobs(&[Some(0), Some(0)]), 1);
    }

    #[test]
    fn the_log_says_the_cap_of_workers_and_what_leaves_it_open() {
        let set = [("coder", Some(2)), ("senior", Some(1))];
        assert_eq!(workers_line(None, &set), "workers: at most 3 at once, the sum of the setting parallel of the roles");
        let open = [("coder", None), ("senior", Some(1)), ("task-reviewer", None)];
        assert_eq!(workers_line(None, &open), "workers: no cap, as the roles coder, task-reviewer set no parallel and --jobs is not given");
        assert_eq!(workers_line(Some(1), &open), "workers: at most 1 at once, as --jobs says");
        assert_eq!(workers_line(Some(0), &set), "workers: at most 1 at once, as --jobs says");
    }

    #[test]
    fn a_report_loses_the_line_of_its_work_tree() {
        let dir = Folder::new("scratchcrew-run-report");
        let file = dir.join("out.md");
        std::fs::write(&file, "worktree: /w/coder-1\nStatus: done\n").unwrap();
        assert_eq!(report_text(&file), "Status: done\n");
    }
}
