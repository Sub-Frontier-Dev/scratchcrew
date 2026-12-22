//! `scratchcrew run`: the dispatch loop of a plan. It starts the workers of the tasks through
//! `scratchcrew delegate`, checks and merges their changes, reviews them next to the work that
//! builds on them, and turns findings into fixes. The orchestrator gets the milestones
//! and the decisions that are left.

mod admission;
pub mod decide;
pub mod folder;
mod handover;
mod jobs;
mod long;
mod memory;
pub mod notify;
mod plan_changes;
mod process;
mod service;
pub mod state;
pub mod wait;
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

use crate::clock::now;
use crate::config::Config;
use crate::events::Event;
use crate::git;
use crate::index::Indexer;
use crate::plan::{self, PlanTask};
use crate::report::{self, Outcome};
use crate::review_task;
use crate::roles::Role;
use decide::Decisions;
use folder::RunFolder;
use state::{Effect, Ended, Job, Kind, RunState, State, Task};

pub const ESCALATED: i32 = crate::exit::NO;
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
    pub poll: Duration,
}

fn tail(path: &Path, lines: usize) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

/// Why a worker failed, from its error output: the last line that its harness wrote. Without the
/// mark of `scratchcrew delegate`, the end of the output.
fn failure(err: &Path) -> String {
    let text = std::fs::read_to_string(err).unwrap_or_default();
    cause_in(&text).map(str::to_string).unwrap_or_else(|| tail(err, 3).replace('\n', " "))
}

fn cause_in(text: &str) -> Option<&str> {
    let lines: Vec<&str> = text.lines().collect();
    let mark = lines.iter().rposition(|line| line.starts_with(crate::delegate::FAILED))?;
    lines[..mark].iter().rev().map(|line| line.trim()).find(|line| !line.is_empty())
}

fn report_text(path: &Path) -> String {
    report::without_worktree_line(&std::fs::read_to_string(path).unwrap_or_default()).to_string()
}

fn list(numbers: impl IntoIterator<Item = u64>) -> String {
    numbers.into_iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", ")
}

/// The folders that a review can read besides its own: what the worker of the task could read of
/// the plan, as `scratchcrew delegate` decides it. A ticket names files next to the
/// plan, such as research notes, and the review checks the change against them.
fn read_for_review(plan_file: &Path, home: &Path, before: Option<&str>) -> String {
    let folder = crate::sandbox::readable_for(plan_file, home).display().to_string();
    match before.filter(|b| !b.is_empty()) {
        Some(before) => format!("{before}:{folder}"),
        None => folder,
    }
}

fn home_folder() -> PathBuf {
    // Without a home folder, "/" stands for it, which keeps every folder out of the reads.
    crate::config::home().unwrap_or_else(|_| PathBuf::from("/"))
}

const PLAN_ROLES: [&str; 4] = [plan::ROLES[0], plan::ROLES[1], plan::ROLES[2], REVIEW_ROLE];

const REVIEW_ROLE: &str = crate::roles::TASK_REVIEWER;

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
    index: Option<(Arc<Indexer>, Vec<String>)>,
    index_due: bool,
    memory: memory::Memory,
    service: service::Service,
    /// Since when each queued job of a task waits, so that the queue keeps the order of arrival,
    /// such as the order of the merges for the reviews. Not saved: a resume starts the order anew.
    queued_since: HashMap<(u64, u8), f64>,
    lock: Option<crate::flock::Held>,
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
    let index = if crate::index::enabled() {
        let indexer = Indexer::of(config)?;
        indexer.require()?;
        let patterns = indexer.build_file_patterns(&repo).await;
        Some((Arc::new(indexer), patterns))
    } else {
        None
    };
    let notify = notify::Notifier::new(&config.hooks.run, &folder.log());
    let mut runner = Runner {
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
        events: crate::events::path(),
        exe: crate::procs::own_program()?,
        checklist,
        index,
        index_due: false,
        memory: memory::Memory::default(),
        service: service::Service::default(),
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
            // A lost line of the log costs only the log, and the run goes on.
            let _ = writeln!(f, "{line}");
        }
    }

    fn event(&self, event: Event) {
        if let Some(path) = &self.events
            && let Err(error) = crate::events::append(path, event)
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
        if let Some(unclear) = decide::unclear_check(&self.tasks, &self.state, &decisions) {
            bail!("{}: {unclear}", self.plan_file.display());
        }
        self.decide(&decisions)?;
        // Decisions that a call handed to a run that then stopped, for example in a crash.
        self.take_decisions(&self.folder.take_gate()?)?;
        self.recover_jobs();
        self.state.save(&self.state_file())
    }

    fn recover_jobs(&mut self) {
        for task in self.state.tasks.values_mut() {
            if let Some(job) = &task.job {
                let alive = job_runs(job);
                if job.kind == Kind::Check && alive {
                    kill_group(job.pid);
                }
                task.recover(alive);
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
            self.reap()?;
            self.take_decisions(&self.folder.take_gate()?)?;
            if self.index_due {
                self.index_due = false;
                self.refresh_index().await;
            }
            self.look_at_plan_changes();
            self.promote();
            let started = self.start_jobs().await?;
            self.milestones();
            self.look_at_long_sessions();
            self.state.save(&self.state_file())?;
            let busy = self.state.tasks.values().any(|t| t.job.is_some());
            if !busy && started == 0 && !self.service.waits(now()) {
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

    /// Build the index of the repository again after a merge that changed a build file. The list of new
    /// libraries of the workers that start next is measured against this one.
    async fn refresh_index(&mut self) {
        let Some((indexer, _)) = self.index.clone() else { return };
        match indexer.rebuild(&self.repo).await {
            Some(Ok(catalog)) => {
                let fresh = if catalog.fresh.is_empty() { "no new library".to_string() } else { format!("new library projects: {}", catalog.fresh.join(", ")) };
                self.log(&format!("index: a merge changed a build file, so the code index was built again, {fresh}"));
                self.event(Event::Index { fresh: catalog.fresh });
            }
            Some(Err(e)) => self.log(&format!("index: a merge changed a build file, and the code index failed: {e:#}")),
            None => {}
        }
    }

    fn reap(&mut self) -> Result<()> {
        let numbers: Vec<u64> = self.state.tasks.keys().copied().collect();
        for n in numbers {
            let Some(job) = self.state.tasks[&n].job.clone() else { continue };
            let code = match self.children.get_mut(&n) {
                Some(child) => child.try_wait()?.map(|status| status.code()),
                None => (!job_runs(&job)).then_some(None),
            };
            let Some(code) = code else {
                if job.kind == Kind::Check && now() - job.started > self.options.check_minutes as f64 * 60.0 {
                    kill_group(job.pid);
                    if let Some(running) = self.task(n).job.as_mut() {
                        running.stopped = true;
                    }
                    self.log(&format!("task {n}: the check ran longer than {} minutes, so it was stopped", self.options.check_minutes));
                }
                continue;
            };
            self.children.remove(&n);
            match job.kind {
                Kind::Work | Kind::Fix => self.worker_ended(n, &job, code),
                Kind::Check => self.check_ended(n, &job, code),
                Kind::Review => self.review_ended(n, &job, code),
            }
        }
        Ok(())
    }

    fn worker_ended(&mut self, n: u64, job: &Job, code: Option<i32>) {
        let outcome = job.result.as_deref().and_then(Outcome::read);
        if code.is_none() && outcome.is_none() {
            // A worker of a run before that left no result was lost. It starts again.
            let task = self.task(n);
            task.recover(false);
            self.log(&format!("task {n}: the worker {} was lost, so the step starts again", job.worker.clone().unwrap_or_default()));
            return;
        }
        let outcome = outcome.unwrap_or_default();
        let exit = code.or(outcome.exit).unwrap_or(-1);
        let end = self.ended(n, job, &outcome, exit);
        let (done, why, has_check) = (end.done, end.why.clone(), !self.checks_of(n).is_empty());
        let task = self.task(n);
        task.seconds += now() - job.started;
        task.report = Some(job.out.clone());
        if let Some(session) = outcome.session.filter(|s| !s.is_empty()) {
            task.session = Some(session);
        }
        if let Some(tree) = outcome.worktree.filter(|w| !w.is_empty()).map(PathBuf::from) {
            task.worktree = Some(tree);
        }
        let (before, role) = (task.state, task.role.clone());
        let texts = self.handover(n);
        let task = self.task(n);
        let effect = task.worker_ended(&end, has_check, texts.as_ref().map(handover::Texts::handover).as_ref());
        let now_role = task.role.clone();
        let waiting = (task.state == State::Waiting).then(|| task.waits_for.iter().map(u64::to_string).collect::<Vec<_>>().join(", "));
        self.log(&format!("task {n}: the worker ended with status {exit}, done {done}{}", if why.is_empty() { String::new() } else { format!(", {why}") }));
        self.heard_of_service(exit);
        if now_role != role {
            self.log(&format!("task {n}: its {role} worker asked for a handover, so a {now_role} worker takes the task over"));
        }
        if let Some(tasks) = waiting {
            self.log(&format!("task {n}: waits for the merge of tasks {tasks}, then its check runs on their code"));
        }
        self.after(n, before, effect);
    }

    /// What the end of a worker of task `n` says: its result file first, then its report.
    fn ended(&self, n: u64, job: &Job, outcome: &Outcome, exit: i32) -> Ended {
        let report = report_text(&job.out);
        let done = outcome.done.unwrap_or_else(|| report::report_done(&report));
        let status = outcome.status.or_else(|| report::report_status(&report));
        let why = if exit != 0 {
            format!("the worker ended with status {exit}: {}", failure(&job.err))
        } else if !done {
            match report::status_word(&report) {
                w if w.is_empty() => "its report has no Status line".to_string(),
                w => format!("its report says {w}"),
            }
        } else {
            String::new()
        };
        Ended {
            ok: exit == 0,
            done,
            blocked: status == Some(report::Status::Blocked),
            handover: (status == Some(report::Status::Handover)).then(|| report.clone()),
            why,
            check_wrong: outcome.check_wrong.clone().or_else(|| report::check_wrong(&report)),
            at_limit: exit == state::AT_LIMIT,
            no_service: exit == crate::delegate::NO_SERVICE,
            new_worker: job.new_worker,
            waits_for: self.waits(n, if outcome.waits_for.is_empty() { report::waits_for(&report) } else { outcome.waits_for.clone() }),
        }
    }

    /// The tasks that a worker of task `n` says it waits for, without those that do not exist and
    /// those that wait for `n`, which would never be ready.
    fn waits(&self, n: u64, named: Vec<u64>) -> Vec<u64> {
        let graph = plan::graph(&self.tasks.values().cloned().collect::<Vec<_>>());
        named.into_iter().filter(|w| *w != n && self.tasks.contains_key(w) && !graph.ancestors(*w).contains(&n)).collect()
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

    fn check_ended(&mut self, n: u64, job: &Job, code: Option<i32>) {
        let command = self.check_line(n);
        let passed = code == Some(0);
        let output = tail(&job.out, CHECK_LINES);
        let stopped = job.stopped.then_some(self.options.check_minutes);
        let task = self.task(n);
        task.passed_check = passed.then(|| job.out.clone());
        let before = task.state;
        let effect = task.check_ended(passed, stopped, &command, &output);
        self.log(&format!("task {n}: the check {}", if passed { "passed" } else { "failed" }));
        self.after(n, before, effect);
    }

    /// Each end of a worker says whether the model server serves. One without a server starts a
    /// pause, and one that ended well ends it.
    fn heard_of_service(&mut self, exit: i32) {
        if exit == 0 {
            self.service.answered();
        } else if exit == crate::delegate::NO_SERVICE
            && let Some(pause) = self.service.gone(now())
        {
            self.say(&format!(
                "{}: a worker got no answer of the model server in all its tries, so no new worker starts for {:.0} minutes. Its task goes on then, and this does not count as a try.",
                crate::clock::utc_time(crate::clock::now_secs()),
                pause / 60.0
            ));
        }
    }

    fn review_ended(&mut self, n: u64, job: &Job, code: Option<i32>) {
        let outcome = job.result.as_deref().and_then(Outcome::read).unwrap_or_default();
        let exit = code.or(outcome.exit).unwrap_or(-1);
        self.heard_of_service(exit);
        if exit == crate::delegate::NO_SERVICE && self.task(n).no_service() {
            self.task(n).job = None;
            self.log(&format!("task {n}: the review found no model server, so it starts again"));
            return;
        }
        let review = report_text(&job.out);
        let gave = code.or(outcome.exit) == Some(0) && !review.trim().is_empty();
        let verdict = gave.then(|| match outcome.verdict {
            Some(v) => v == report::Verdict::FixFirst,
            None => report::needs_fix(&review),
        });
        let (chain, texts) = (self.chain(n), self.handover(n));
        let task = self.task(n);
        let round = task.reviews + 1;
        if gave {
            task.review = Some(job.out.clone());
        }
        let (before, role) = (task.state, task.role.clone());
        let effect = task.review_ended(verdict, &review, chain, texts.as_ref().map(handover::Texts::handover).as_ref());
        let now_role = task.role.clone();
        let worker = task.worker.clone();
        let said = match verdict {
            Some(true) => report::Verdict::FixFirst.name(),
            Some(false) => report::Verdict::Ship.name(),
            None => "no report",
        };
        self.event(Event::Review { id: worker, task_no: Some(n), round, verdict: Some(said.into()), reviewer: job.worker.clone() });
        self.log(&format!("task {n}: review {round}: {said}"));
        if now_role != role {
            self.log(&format!("task {n}: a must fix remains after its reviews, so a {now_role} worker takes the task over from the {role}"));
        }
        self.after(n, before, effect);
    }

    fn after(&mut self, n: u64, before: State, effect: Effect) {
        let task = &self.state.tasks[&n];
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
                if let Some(tree) = self.state.tasks[&n].worktree.clone() {
                    git::remove_worktree(&self.repo, &tree);
                }
                self.log(&format!("task {n}: merged and reviewed"));
            }
        }
    }

    fn escalation(&mut self, n: u64) {
        self.state.escalations += 1;
        let task = &self.state.tasks[&n];
        let (state, reason) = (task.state.name(), task.reason.clone().unwrap_or_default());
        self.say(&format!("escalation: task {n} is {state}: {reason}"));
        self.notify.send(&notify::Notice::Escalation { plan: &self.plan_file, task: n, state: &state, reason: &reason });
    }

    /// After a merge of a blocking task that fixes its review: each task that builds on it and is not
    /// merged yet gets its change before its check.
    fn mark_moved(&mut self, n: u64) {
        if !self.blocking.contains(&n) || self.state.tasks[&n].reviews == 0 {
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
        let before = self.state.tasks[&n].state;
        let effect = match merged {
            Ok(Ok((commit, files))) => {
                self.mark_moved(n);
                if let Some((_, patterns)) = &self.index
                    && files.iter().any(|f| crate::index::provider::is_build_file(patterns, f))
                {
                    self.index_due = true;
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
                self.task(n).markers_left(files)
            }
            Ok(Err(Problem::Conflict(files))) if self.state.tasks[&n].can_resolve() => self.resolve(n, files),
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
        let tree = self.state.tasks[&n].worktree.clone();
        let merged = tree.context("the task has no work tree").and_then(|tree| {
            let theirs = git::current(&self.repo)?;
            git::merge_into_worktree(&git::Tree::of(&self.repo, &tree)?, &theirs, &self.start_of(n, &tree)?)
        });
        match merged {
            Ok((theirs, conflicts)) => {
                self.log(&format!("task {n}: a conflict in {}, merged into its work tree for its worker: {}", files.join(" "), conflicts.join(" ")));
                self.task(n).resolve(theirs, conflicts)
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
    pub(super) fn start_of(&self, n: u64, tree: &Path) -> Result<String> {
        match &self.state.tasks[&n].start {
            Some(start) => Ok(start.clone()),
            None => crate::take::change_base(&self.repo, &git::Tree::of(&self.repo, tree)?),
        }
    }

    fn try_merge(&mut self, n: u64) -> Result<std::result::Result<(String, Vec<String>), Problem>> {
        let task = &self.state.tasks[&n];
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

    fn promote(&mut self) {
        let ready: Vec<u64> = self.tasks.values().filter(|t| self.state.tasks[&t.number].state == State::Waiting && state::ready(t, &self.state.tasks)).map(|t| t.number).collect();
        for n in ready {
            // A task that waited for other tasks has its change: their code comes in at its check.
            let waited = {
                let t = &self.state.tasks[&n];
                !t.waits_for.is_empty() && t.worktree.is_some() && t.base_moved.is_some()
            };
            self.set_state(n, if waited { State::Checking } else { State::Running });
        }
    }

    fn parallel_of_roles(&self) -> Result<Vec<(&'static str, Option<u32>)>> {
        // Without task reviews, the role of their reviewer is off, and no job of it runs.
        let on = |r: &&&str| **r != REVIEW_ROLE || self.config.review.task_reviews;
        PLAN_ROLES.iter().filter(on).map(|r| Role::resolve(self.config, r).map(|role| (*r, role.parallel))).collect()
    }

    async fn start_jobs(&mut self) -> Result<usize> {
        let jobs = match self.options.jobs {
            Some(jobs) => jobs.max(1),
            None => all_jobs(&self.parallel_of_roles()?.into_iter().map(|(_, p)| p).collect::<Vec<_>>()),
        };
        let running = self.running();
        let room = self.memory_room();
        let mut queue = self.queue();
        for job in &mut queue {
            let group = self.memory_group(&self.memory_role(job.task, job.kind));
            job.mb = self.job_mb(&room, group);
        }
        if self.service.waits(now()) {
            // A check needs no model server.
            queue.retain(|q| q.kind == Kind::Check);
        }
        let mut roles = HashMap::new();
        for job in queue.iter().filter(|q| q.kind != Kind::Check) {
            if !roles.contains_key(&job.role) {
                roles.insert(job.role.clone(), Role::resolve(self.config, &job.role)?.parallel.unwrap_or(jobs));
            }
        }
        let limits = admission::Limits { jobs, checks: self.options.checks, roles, memory: room.mb };
        let admitted = admission::admit(queue, running, &limits);
        self.memory_held(admitted.held, &room);
        let chosen: Vec<(u64, Kind, String)> = admitted.jobs.into_iter().map(|q| (q.task, q.kind, q.role)).collect();
        let models = self.models(&chosen).await?;
        let started = chosen.len();
        for (n, kind, role) in chosen {
            let model = models.get(&role).cloned();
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

    fn queue(&mut self) -> Vec<admission::Queued> {
        // Fixes and the reviews of blocking tasks first, because other tasks wait for them.
        let mut queue = Vec::new();
        for (n, task) in &self.state.tasks {
            if task.job.is_some() {
                continue;
            }
            let blocks = self.blocking.contains(n);
            let (class, kind, role) = match task.state {
                State::Checking => (0, Kind::Check, String::new()),
                State::Fix => (1, Kind::Fix, task.role.clone()),
                State::Reviewing => (if blocks { 1 } else { 3 }, Kind::Review, REVIEW_ROLE.to_string()),
                State::Running => (2, Kind::Work, task.role.clone()),
                _ => continue,
            };
            queue.push(admission::Queued { task: *n, kind, role, class, since: 0.0, mb: 0 });
        }
        // A job keeps the time of its first tick in the queue while it stays there with its kind.
        let mut since = HashMap::new();
        for job in &mut queue {
            let key = (job.task, job.kind as u8);
            job.since = self.queued_since.get(&key).copied().unwrap_or_else(now);
            since.insert(key, job.since);
        }
        self.queued_since = since;
        queue
    }

    async fn models(&self, chosen: &[(u64, Kind, String)]) -> Result<HashMap<String, String>> {
        // A scheduler learns how many workers of each role start now, as with "scratchcrew model --jobs".
        let mut models: HashMap<String, String> = HashMap::new();
        if !self.config.llm.scheduler.trim().is_empty() {
            let mut counts: BTreeMap<String, u32> = BTreeMap::new();
            for (_, kind, role) in chosen {
                if *kind != Kind::Check {
                    *counts.entry(role.clone()).or_default() += 1;
                }
            }
            for (role, count) in counts {
                let choice = crate::schedule::choose(self.config, &role, count, false).await?;
                models.insert(role, choice.model);
            }
        }
        Ok(models)
    }

    fn milestones(&mut self) {
        let mut lines = Vec::new();
        for n in &self.blocking {
            let task = &self.state.tasks[n];
            let key = format!("reviewed {n}");
            if task.state == State::Merged && !self.state.said.contains(&key) {
                let what = if self.tasks[n].joins.is_empty() { "the base" } else { "the join" };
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
            if plain && numbers.iter().all(|n| self.state.tasks[n].ever_merged) && !self.state.said.contains(&key) {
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
        let mut lines = vec![format!(
            "scratchcrew run: {merged} of {} tasks are {done}, after {minutes} {}. The changes are staged in the repository, and nothing is committed.",
            tasks.len(),
            if minutes == 1.0 { "minute" } else { "minutes" }
        )];
        let plan = self.options.plan.display().to_string();
        let escalated: Vec<u64> = tasks.iter().filter(|(_, t)| t.state.escalated()).map(|(n, _)| *n).collect();
        if !escalated.is_empty() {
            lines.push("Escalations:".into());
            for n in &escalated {
                lines.push(tasks[n].escalation_line(*n));
            }
        }
        let stuck: Vec<u64> = tasks.iter().filter(|(_, t)| t.state == State::Waiting).map(|(n, _)| *n).collect();
        if !stuck.is_empty() {
            lines.push(format!("- Tasks {} wait for tasks that are not merged.", list(stuck)));
        }
        for (n, t) in tasks {
            if let Some(box_minutes) = self.tasks[n].minutes
                && t.seconds > 2.0 * 60.0 * box_minutes as f64
            {
                lines.push(format!("Note: task {n} ran {} minutes, more than twice its timebox of {box_minutes}. The plan was cut too coarse there.", (t.seconds / 60.0).round()));
            }
        }
        if escalated.is_empty() && merged == tasks.len() {
            lines.push(crate::ctl::after_tasks(&self.config.review, tasks.len()));
        } else {
            lines.push(decide::next_step(&plan));
        }
        for line in &lines {
            self.say(line);
        }
        let status = if escalated.is_empty() && merged == tasks.len() { 0 } else { ESCALATED };
        let (tasks, text) = (tasks.len(), lines[0].clone());
        self.notify.send(&notify::Notice::RunEnd { plan: &self.plan_file, status, merged, tasks, escalated, text: &text });
        status
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn a_review_reads_the_folder_of_the_plan_but_never_the_home_folder() {
        let home = Path::new("/r");
        assert_eq!(read_for_review(Path::new("/r/run/plan.md"), home, None), "/r/run");
        assert_eq!(read_for_review(Path::new("/r/run/plan.md"), home, Some("/ref")), "/ref:/r/run");
        assert_eq!(read_for_review(Path::new("/r/plan.md"), home, None), "/r/plan.md");
        assert_eq!(read_for_review(Path::new("/plan.md"), home, Some("")), "/plan.md");
    }

    #[test]
    fn a_report_loses_the_line_of_its_work_tree() {
        let dir = std::env::temp_dir().join(format!("scratchcrew-run-report-{}", crate::config::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("out.md");
        std::fs::write(&file, "worktree: /w/coder-1\nStatus: done\n").unwrap();
        assert_eq!(report_text(&file), "Status: done\n");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
