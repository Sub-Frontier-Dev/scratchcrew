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
        let mut command = crate::delegate::command(&self.exe, role, task_file);
        // A group of its own, so that the end of the shell that runs scratchcrew run does not end the
        // worker. --resume takes a worker that still runs back.
        command.process_group(0);
        if let Some(model) = model {
            command.arg(model);
        }
        for name in crate::harness::WORKER_VARS.iter().chain([&OWN_TOO]) {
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

    pub(super) fn start_worker(&mut self, n: u64, kind: Kind, model: Option<String>) -> Result<()> {
        let (k, out, err, result) = self.files(n, if kind == Kind::Fix { "fix" } else { "work" });
        let id = format!("w-{}-r{k}", now() as u64);
        let task = self.state.tasks[&n].clone();
        // A check and a review follow the worker, and their findings go back into its session.
        let mut env: Vec<(&str, String)> = vec![("RESULT", result.display().to_string()), ("SCRATCHCREW_WORKER_ID", id.clone()), ("RESUME_LATER", "1".into())];
        let note_file = self.dir.join(format!("task-{n}-{k}-note.md"));
        let in_session = kind == Kind::Fix && task.in_session && task.session.is_some() && task.worktree.is_some();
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
        if !in_session {
            t.tries += 1;
            t.check_fixes = 0;
            t.session = None;
        }
        t.worker = Some(id.clone());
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
        let waited = &self.state.tasks[&n].waits_for;
        if waited.contains(&moved) {
            let tasks = waited.iter().map(u64::to_string).collect::<Vec<_>>().join(", ");
            return Ok((crate::prompts::note(&self.config.worker_dir, "waited", &tasks)?, format!("tasks {tasks}, which it waited for,")));
        }
        Ok((crate::prompts::note(&self.config.worker_dir, "base-moved", &moved.to_string())?, format!("the fixed task {moved}")))
    }

    pub(super) fn start_check(&mut self, n: u64) -> Result<()> {
        let commands = self.checks_of(n);
        anyhow::ensure!(!commands.is_empty(), "no check");
        let tree = self.state.tasks[&n].worktree.clone().context("the worker named no work tree")?;
        // The check runs on what the merge of the change will give: the work that other tasks
        // merged while this one worked comes into its work tree first. A task that this one
        // builds on and that changed after its review has its own note.
        // A task that merged before, and now checks a fix, compares with its own last merge, as
        // its next merge does, so its earlier change does not count as the work of others.
        let theirs = git::current(&self.repo)?;
        let base = match self.state.tasks[&n].merged.clone() {
            Some(merged) => merged,
            None => self.start_of(n, &tree)?,
        };
        let moved = self.state.tasks[&n].base_moved;
        if moved.is_some() || !git::same_files(&self.repo, &theirs, &base)? {
            let (theirs, files) = git::merge_into_worktree(&git::Tree::of(&self.repo, &tree)?, &theirs, &base)?;
            let (note, what) = match moved {
                Some(moved) => self.moved_note(n, moved)?,
                None => (crate::prompts::note(&self.config.worker_dir, "merged-work", "")?, "the work of other tasks".to_string()),
            };
            self.task(n).merged_work = true;
            self.log(&format!(
                "task {n}: merged {what} into its work tree before its check{}",
                if files.is_empty() { String::new() } else { format!(", with a conflict in {}", files.join(" ")) }
            ));
            let task = self.task(n);
            let before = task.state;
            let effect = task.base_merged(theirs, files, note);
            if task.state != State::Checking {
                self.after(n, before, effect);
                return Ok(());
            }
        }
        let (_, out, _, _) = self.files(n, "check");
        let log = File::create(&out)?;
        // The [sandbox] settings of the role of the task, such as the container socket that
        // integration tests need, hold for its check too.
        let settings = self.dir.join(format!("task-{n}-check-sandbox.json"));
        std::fs::write(&settings, self.config.sandbox.json(&self.state.tasks[&n].role))?;
        let child = Command::new(&self.exe)
            .arg("check")
            .args([&self.repo, &tree])
            .arg("--")
            .args(&commands)
            .env("SCRATCHCREW_SANDBOX_SETTINGS", &settings)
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
        let id = format!("w-{}-r{k}", now() as u64);
        let task = self.state.tasks[&n].clone();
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
            ("SCRATCHCREW_SANDBOX_READ", read_for_review(&self.plan_file, &home_folder(), std::env::var("SCRATCHCREW_SANDBOX_READ").ok().as_deref())),
        ];
        let child = self.spawn_delegate(REVIEW_ROLE, &review_task, model, &env, &out, &err)?;
        self.log(&format!("task {n}: review {} starts as {id}", task.reviews + 1));
        let job = Job { kind: Kind::Review, pid: child.id(), ticks: None, started: now(), worker: Some(id), out, err, result: Some(result), new_worker: false, stopped: false };
        self.keep(n, child, job);
        Ok(())
    }

    pub(super) fn review_text(&self, n: u64, task: &Task) -> Result<String> {
        let (join, checklist) = review_task::from_plan(&self.plan_file, n, self.checklist.as_deref());
        let parts = review_task::Parts {
            merged: true,
            chain: self.chain(n),
            join,
            checklist,
            earlier: task.review.as_deref().map(report_text),
            answers: crate::ask::read_for_task(&self.config.worker_dir, &self.plan_file.with_extension("answers.md"), Some(&self.plan_text), Some(n))?,
            task: plan::section(&self.plan_text, n),
            report: task.report.as_deref().map(report_text).unwrap_or_default(),
            check: task.passed_check.as_deref().map(|out| review_task::Check::new(self.check_line(n), &tail(out, CHECK_LINES))),
        };
        let text = review_task::text(&review_task::template(&self.config.worker_dir)?, &parts);
        if !task.handed_over {
            return Ok(text);
        }
        // The ticket still names its first role, so the reviewer must hear who did the work.
        Ok(format!("{text}\n\n{}\n", crate::prompts::note(&self.config.worker_dir, "handover-review", &task.role)?))
    }
}
