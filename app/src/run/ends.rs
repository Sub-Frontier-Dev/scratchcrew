//! The ends of the jobs of `scratchcrew run`: it reaps each process that ended, reads what the job left,
//! and hands the end of a worker, a check or a review to the step of its task in `state`.

use super::*;

impl Runner<'_> {
    pub(super) fn reap(&mut self) -> Result<()> {
        let numbers: Vec<u64> = self.state.tasks.keys().copied().collect();
        for n in numbers {
            let Some(job) = self.state.of(n).job.clone() else { continue };
            // None: the job runs. Some(None): its process is gone, and it was no child of this run.
            let ended = match self.children.get_mut(&n) {
                Some(child) => child.try_wait()?.map(Some),
                None => (!job_runs(&job)).then_some(None),
            };
            let Some(status) = ended else {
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
            let code = status.and_then(|s| s.code());
            match job.kind {
                Kind::Work | Kind::Fix => self.worker_ended(n, &job, code),
                Kind::Check => self.check_ended(n, &job, status),
                Kind::Review => self.review_ended(n, &job, code),
            }
        }
        Ok(())
    }

    fn worker_ended(&mut self, n: u64, job: &Job, code: Option<i32>) {
        let outcome = job.result.as_deref().and_then(Outcome::read);
        if code.is_none() && outcome.is_none() {
            // A worker of a run before, or one that a signal stopped, left no result.
            self.recover_lost(n, job);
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
        self.heard_of_service(n, &role, exit, outcome.server.as_ref());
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
            no_service: crate::delegate::unserved(exit),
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

    fn check_ended(&mut self, n: u64, job: &Job, status: Option<std::process::ExitStatus>) {
        let Some(status) = status else {
            // Only the run that started a check gets its exit status, as `state::lost` says.
            self.task(n).recover(false);
            self.log(&format!("task {n}: the check ended without its exit status, so it runs again"));
            return;
        };
        let output = tail(&job.out, CHECK_LINES);
        let end = CheckEnd::of(status, job.stopped.then_some(self.options.check_minutes), &output);
        let command = self.check_line(n);
        let task = self.task(n);
        task.passed_check = (end == CheckEnd::Passed).then(|| job.out.clone());
        let before = task.state;
        let effect = task.check_ended(end, &command, &output);
        let again = if matches!((end, &effect), (CheckEnd::Killed { .. }, Effect::Wait)) { ", which says nothing about the code, so it runs again on the same work" } else { "" };
        self.log(&format!("task {n}: the check {end}{again}"));
        self.after(n, before, effect);
    }

    fn review_ended(&mut self, n: u64, job: &Job, code: Option<i32>) {
        let outcome = job.result.as_deref().and_then(Outcome::read).unwrap_or_default();
        let exit = code.or(outcome.exit).unwrap_or(-1);
        self.heard_of_service(n, REVIEW_ROLE, exit, outcome.server.as_ref());
        if crate::delegate::unserved(exit) && self.task(n).no_service() {
            self.task(n).job = None;
            self.log(&format!("task {n}: the model server did not serve the review, so it starts again when its endpoint serves"));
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
}
