//! Starting the jobs of `scratchcrew run`: workers, fixes, checks and reviews, each a process of
//! `scratchcrew delegate` or `scratchcrew check`. The run loop in `mod.rs` decides which job starts.

use super::*;

impl Runner<'_> {
    pub(super) fn files(&mut self, n: u64, what: &str) -> (u64, PathBuf, PathBuf, PathBuf) {
        let k = self.next();
        let base = self.dir.join(format!("task-{n}-{k}-{what}"));
        (k, base.with_extension("md"), base.with_extension("err"), base.with_extension("json"))
    }

    pub(super) fn spawn_delegate(&self, role: &str, task_file: &Path, model: Option<String>, env: &[(&str, String)], out: &Path, err: &Path) -> Result<Child> {
        let mut command = scratchcrew_worker::delegate::command(&self.exe, role, task_file);
        // A group of its own, so that the end of the shell that runs scratchcrew run does not end the
        // worker. --resume takes a worker that still runs back.
        command.process_group(0);
        if let Some(model) = model {
            command.arg(model);
        }
        for name in scratchcrew_worker::harness::WORKER_VARS.iter().chain([&OWN_TOO]) {
            command.env_remove(name);
        }
        command.current_dir(&self.repo).stdin(Stdio::null()).stdout(File::create(out)?).stderr(File::create(err)?);
        for (key, value) in env {
            command.env(key, value);
        }
        command.spawn().with_context(|| format!("cannot run {}", self.exe.display()))
    }

    pub(super) fn keep(&mut self, n: u64, child: Child, job: Job) {
        let task = self.task(n);
        task.job = Some(Job { ticks: start_ticks(child.id()), ..job });
        self.children.insert(n, child);
    }

    /// Before the new worker of a retry: the work that other tasks merged since comes into the work
    /// tree of task `n`. False if the merge failed, so that no worker starts.
    fn refresh_for_retry(&mut self, n: u64) -> Result<bool> {
        if !self.state.of(n).refresh_tree {
            return Ok(true);
        }
        let Some(tree) = self.state.of(n).worktree.clone().filter(|tree| tree.exists()) else {
            // No tree is left to bring the work into, and a later fix of the task must not ask for it.
            self.task(n).refresh_tree = false;
            return Ok(true);
        };
        // The note is read before the merge, so that a missing note leaves the tree as it is.
        let note = scratchcrew_base::prompts::note(&self.config.worker_dir, "retry-merged-work", "")?;
        match self.bring_merged_work(n, &tree) {
            Ok(None) => self.task(n).refresh_tree = false,
            Ok(Some((theirs, files))) => {
                let conflict = if files.is_empty() { String::new() } else { format!(", with a conflict in {}", files.join(" ")) };
                self.log(&format!("task {n}: merged the work of other tasks into its work tree before its new worker{conflict}"));
                let notes = self.notes.clone();
                self.task(n).tree_refreshed(theirs, files, &note, &notes);
            }
            Err(e) => {
                let before = self.state.of(n).state;
                let why = format!("the merge of the work of other tasks into its work tree failed: {e:#}");
                let reviews = self.config.review.task_reviews;
                let effect = self.task(n).merge_ended(Err(why), reviews);
                self.after(n, before, effect);
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn start_worker(&mut self, n: u64, kind: Kind, model: Option<String>) -> Result<()> {
        if !self.refresh_for_retry(n)? {
            return Ok(());
        }
        let (k, out, err, result) = self.files(n, if kind == Kind::Fix { "fix" } else { "work" });
        let id = format!("w-{}-r{k}", scratchcrew_base::clock::now_secs());
        let task = self.state.of(n).clone();
        // A check and a review follow the worker, and their findings go back into its session.
        let mut env: Vec<(&str, String)> = vec![("RESULT", result.display().to_string()), ("SCRATCHCREW_WORKER_ID", id.clone()), ("RESUME_LATER", "1".into())];
        let note_file = self.dir.join(format!("task-{n}-{k}-note.md"));
        let in_session = task.goes_on_in_session(kind);
        let task_file = if in_session {
            // The same session still knows its task. It gets only the findings.
            std::fs::write(&note_file, task.note.clone().unwrap_or_default())?;
            env.push(("SESSION_ID", task.session.clone().unwrap_or_default()));
            // A finding can lead to a question about the plan, so the fix keeps the planner.
            env.push(("ASK_PLAN", self.plan_file.display().to_string()));
            env.push(("ASK_TASK_NO", n.to_string()));
            note_file
        } else {
            env.push(("TASK_NO", n.to_string()));
            if let Some(note) = &task.note {
                std::fs::write(&note_file, format!("## Notes of the harness\n\n{note}\n"))?;
                env.push(("TASK_NOTE", note_file.display().to_string()));
            }
            if task.raise {
                env.push(("RETRY", "1".into()));
            }
            self.plan_file.clone()
        };
        // The worker goes on with the change in this work tree. The checks after it judge that
        // change from its start, also after the run merged the work of other tasks into the tree.
        if let Some(tree) = task.worktree.as_ref().filter(|t| in_session || t.exists()) {
            env.push(("WORKTREE", tree.display().to_string()));
            env.extend(task.start.clone().map(|start| ("CHANGE_BASE", start)));
        }
        let child = self.spawn_delegate(&task.role, &task_file, model, &env, &out, &err)?;
        let t = self.task(n);
        t.worker_started(in_session, id.clone());
        let what = if in_session {
            "fix"
        } else if t.tries > 1 {
            "retry"
        } else {
            "work"
        };
        self.event(Event::Task { id: id.clone(), task_no: n, plan: self.plan_file.display().to_string(), kind: what.into() });
        self.log(&format!("task {n}: {} {} starts as {id}", task.role, if in_session { "fix in the same session" } else { "worker" }));
        let job = Job { kind, pid: child.id(), ticks: None, started: now(), worker: Some(id), out, err, result: Some(result), new_worker: !in_session, stopped: false };
        self.keep(n, child, job);
        Ok(())
    }

    /// The note for the worker and the words for the log, when the code of other tasks came into
    /// the work tree of task `n` before its check: tasks that it waited for, or a fixed task.
    fn moved_note(&self, n: u64, moved: u64) -> Result<(String, String)> {
        let waited = &self.state.of(n).waits_for;
        if waited.contains(&moved) {
            let tasks = waited.iter().map(u64::to_string).collect::<Vec<_>>().join(", ");
            return Ok((scratchcrew_base::prompts::note(&self.config.worker_dir, "waited", &tasks)?, format!("tasks {tasks}, which it waited for,")));
        }
        Ok((scratchcrew_base::prompts::note(&self.config.worker_dir, "base-moved", &moved.to_string())?, format!("the fixed task {moved}")))
    }

    /// Merges the work that other tasks merged into the work tree `tree` of task `n`: the next start
    /// of the tree, and the files with conflict markers. None if no such work came since its start.
    fn bring_merged_work(&self, n: u64, tree: &Path) -> Result<Option<(String, Vec<String>)>> {
        // A task that merged before compares with its own last merge, as its next merge does, so its
        // earlier change does not count as the work of others.
        let theirs = git::current(&self.repo)?;
        let base = match self.state.of(n).merged.clone() {
            Some(merged) => merged,
            None => self.start_of(n, tree)?,
        };
        if self.state.of(n).base_moved.is_none() && git::same_files(&self.repo, &theirs, &base)? {
            return Ok(None);
        }
        git::merge_into_worktree(&git::Tree::of(&self.repo, tree)?, &theirs, &base).map(Some)
    }

    pub(super) fn start_check(&mut self, n: u64) -> Result<()> {
        let commands = self.checks_of(n);
        anyhow::ensure!(!commands.is_empty(), "no check");
        let tree = self.state.of(n).worktree.clone().context("the worker named no work tree")?;
        // The check runs on what the merge of the change will give. A task that this one builds on
        // and that changed after its review has its own note.
        if let Some((theirs, files)) = self.bring_merged_work(n, &tree)? {
            let (note, what) = match self.state.of(n).base_moved {
                Some(moved) => self.moved_note(n, moved)?,
                None => (scratchcrew_base::prompts::note(&self.config.worker_dir, "merged-work", "")?, "the work of other tasks".to_string()),
            };
            self.task(n).merged_work = true;
            self.log(&format!(
                "task {n}: merged {what} into its work tree before its check{}",
                if files.is_empty() { String::new() } else { format!(", with a conflict in {}", files.join(" ")) }
            ));
            let notes = self.notes.clone();
            let task = self.task(n);
            let before = task.state;
            let effect = task.base_merged(theirs, files, &note, &notes);
            if task.state != State::Checking {
                self.after(n, before, effect);
                return Ok(());
            }
        }
        let (_, out, _, _) = self.files(n, "check");
        let log = File::create(&out)?;
        let child = Command::new(&self.exe)
            .arg("check")
            .arg("--role")
            .arg(&self.state.of(n).role)
            .args([&self.repo, &tree])
            .arg("--")
            .args(&commands)
            .current_dir(&tree)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .process_group(0)
            .spawn()
            .with_context(|| format!("cannot run {}", self.exe.display()))?;
        self.log(&format!("task {n}: the check runs: {}", self.check_line(n)));
        let job = Job { kind: Kind::Check, pid: child.id(), ticks: None, started: now(), worker: None, err: out.clone(), out, result: None, new_worker: false, stopped: false };
        self.keep(n, child, job);
        Ok(())
    }

    pub(super) fn start_review(&mut self, n: u64, model: Option<String>) -> Result<()> {
        let (k, out, err, result) = self.files(n, "review");
        let id = format!("w-{}-r{k}", scratchcrew_base::clock::now_secs());
        let task = self.state.of(n).clone();
        let commit = task.merged.clone().context("the task has no merged change")?;
        // The merged change is one commit on the start of the task, which the merge recorded.
        let start = task.start.clone().context("the task has no start commit")?;
        let review_task = self.dir.join(format!("task-{n}-{k}-review-task.md"));
        std::fs::write(&review_task, self.review_text(n, &task)?)?;
        let env: Vec<(&str, String)> = vec![
            ("RESULT", result.display().to_string()),
            ("SCRATCHCREW_WORKER_ID", id.clone()),
            ("SCRATCHCREW_WORKER", task.worker.clone().unwrap_or_default()),
            ("START_COMMIT", commit),
            ("CHANGE_BASE", start),
            // A ticket names files next to the plan, such as research notes, and the review checks the change against them.
            (
                scratchcrew_sandbox::sandbox::READ,
                scratchcrew_sandbox::named::read_for_reader(std::env::var(scratchcrew_sandbox::sandbox::READ).ok().as_deref(), &[&self.plan_file], &home_folder()),
            ),
        ];
        let child = self.spawn_delegate(REVIEW_ROLE, &review_task, model, &env, &out, &err)?;
        self.log(&format!("task {n}: review {} starts as {id}", task.reviews + 1));
        let job = Job { kind: Kind::Review, pid: child.id(), ticks: None, started: now(), worker: Some(id), out, err, result: Some(result), new_worker: false, stopped: false };
        self.keep(n, child, job);
        Ok(())
    }

    pub(super) fn review_text(&self, n: u64, task: &Task) -> Result<String> {
        let in_plan = review_task::from_plan(&self.plan_file, n, self.checklist.as_deref());
        let parts = review_task::Parts {
            merged: true,
            of_plan: true,
            chain: self.chain(n),
            join: in_plan.join,
            fixes: in_plan.fixes,
            checklist: in_plan.checklist,
            earlier: task.review.as_deref().map(report_text),
            answers: scratchcrew_worker::ask::read_for_task(&self.config.worker_dir, &self.plan_file.with_extension("answers.md"), Some(&self.plan_text), Some(n))?,
            task: plan::section(&self.plan_text, n),
            report: task.report.as_deref().map(report_text).unwrap_or_default(),
            check: task.passed_check.as_deref().map(|out| review_task::Check::new(self.check_line(n), &tail(out, CHECK_LINES), review_task::Ended::Passed)),
        };
        let text = review_task::text(&review_task::template(&self.config.worker_dir)?, &parts);
        if !task.handed_over {
            return Ok(text);
        }
        // The ticket still names its first role, so the reviewer must hear who did the work.
        Ok(format!("{text}\n\n{}\n", scratchcrew_base::prompts::note(&self.config.worker_dir, "handover-review", &task.role)?))
    }
}
