//! The ends of the jobs of `scratchcrew run`: it reaps each process that ended, reads what the job left,
//! and hands the end of a worker, a check or a review to the step of its task in `state`.

use super::*;

impl Runner<'_> {
    pub(super) fn reap(&mut self, at: f64) -> Result<()> {
        let numbers: Vec<u64> = self.state.tasks.keys().copied().collect();
        for n in numbers {
            let Some(job) = self.state.of(n).job.clone() else { continue };
            // None: the job runs. Some(None): its process is gone, and it was no child of this run.
            let ended = match self.children.get_mut(&n) {
                Some(child) => child.try_wait()?.map(Some),
                None => (!job_runs(&job)).then_some(None),
            };
            let Some(status) = ended else {
                if job.kind == Kind::Check && at - job.started > self.options.check_minutes as f64 * 60.0 {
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
                Kind::Work | Kind::Fix => self.worker_ended(n, &job, code, at),
                Kind::Check => self.check_ended(n, &job, status),
                Kind::Review => self.review_ended(n, &job, code, at),
            }
        }
        Ok(())
    }

    fn worker_ended(&mut self, n: u64, job: &Job, code: Option<i32>, at: f64) {
        let outcome = job.result.as_deref().and_then(Outcome::read);
        if code.is_none() && outcome.is_none() {
            // A worker of a run before, or one that a signal stopped, left no result.
            self.recover_lost(n, job);
            return;
        }
        let outcome = outcome.unwrap_or_default();
        let exit = code.or(outcome.exit).unwrap_or(-1);
        let (end, done) = self.ended(n, job, &outcome, exit);
        let started_as = self.task(n).role.clone();
        self.heard_of_replay(n, &started_as, job, &outcome);
        let (why, has_check) = (end.why.clone(), !self.checks_of(n).is_empty());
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
        let (texts, notes) = (self.handover(n), self.notes.clone());
        let task = self.task(n);
        let effect = task.worker_ended(&end, has_check, texts.as_ref().map(handover::Texts::handover).as_ref(), &notes);
        let now_role = task.role.clone();
        let waiting = (task.state == State::Waiting).then(|| task.waits_for.iter().map(u64::to_string).collect::<Vec<_>>().join(", "));
        self.log(&format!("task {n}: the worker ended with status {exit}, done {done}{}", if why.is_empty() { String::new() } else { format!(", {why}") }));
        self.heard_of_service(n, &role, exit, outcome.server.as_ref(), at);
        if now_role != role {
            self.log(&format!("task {n}: its {role} worker asked for a handover, so a {now_role} worker takes the task over"));
        }
        if let Some(tasks) = waiting {
            self.log(&format!("task {n}: waits for the merge of tasks {tasks}, then its check runs on their code"));
        }
        self.after(n, before, effect);
    }

    /// A worker whose model server dropped its earlier reasoning: `scratchcrew wait` tells the
    /// orchestrator once. The line is a hint, so a note file that cannot be read only costs the line.
    fn heard_of_replay(&mut self, n: u64, role: &str, job: &Job, outcome: &Outcome) {
        let (Some(replay), Some(worker)) = (&outcome.reasoning_replay, &job.worker) else { return };
        // A role of a running plan resolved when its job started.
        let endpoint = Role::resolve(self.config, role).ok().and_then(|role| role.endpoint);
        let server = scratchcrew_config::roles::server_table(endpoint.as_deref());
        let notes = match scratchcrew_base::prompts::Parts::load(&self.config.worker_dir, "notes.md") {
            Ok(notes) => notes,
            Err(e) => return self.log(&format!("cannot tell the orchestrator of the reasoning that the model server dropped: {e:#}")),
        };
        if let Some(line) = scratchcrew_worker::replay::line(&notes, role, &server, worker, replay) {
            self.log(&format!("task {n}: the model server of {server} did not take back the earlier reasoning of its worker {worker} in {} steps", replay.not_counted_steps));
            self.state.looks.push(line);
        }
    }

    /// What the end of a worker of task `n` says, and whether it says done: its result file first,
    /// then its report.
    fn ended(&self, n: u64, job: &Job, outcome: &Outcome, exit: i32) -> (Ended, bool) {
        let report = report_text(&job.out);
        let done = outcome.done.unwrap_or_else(|| report::report_done(&report));
        let status = outcome.status.or_else(|| report::report_status(&report));
        let how = how(exit, done, status, &report, || self.waits(n, if outcome.waits_for.is_empty() { report::waits_for(&report) } else { outcome.waits_for.clone() }));
        let why = if exit != 0 {
            format!("the worker ended with status {exit}: {}", failure(&job.err))
        } else if !done {
            match report::status_word(&report) {
                w if w.is_empty() => "its report has no Status line".to_string(),
                w if status != Some(report::Status::Blocked) && matches!(how, How::Blocked { .. }) => format!("its report says {w}, but its line `Not done:` names no work"),
                w => format!("its report says {w}"),
            }
        } else {
            String::new()
        };
        let check_wrong = outcome.check_wrong.clone().or_else(|| report::check_wrong(&report));
        (Ended { how, why, check_wrong, new_worker: job.new_worker }, done)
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
        let (command, notes) = (self.check_line(n), self.notes.clone());
        let task = self.task(n);
        task.passed_check = (end == CheckEnd::Passed).then(|| job.out.clone());
        let before = task.state;
        let effect = task.check_ended(end, &command, &output, &notes);
        let again = if matches!((end, &effect), (CheckEnd::Killed { .. }, Effect::Wait)) { ", which says nothing about the code, so it runs again on the same work" } else { "" };
        self.log(&format!("task {n}: the check {end}{again}"));
        self.after(n, before, effect);
    }

    fn review_ended(&mut self, n: u64, job: &Job, code: Option<i32>, at: f64) {
        let outcome = job.result.as_deref().and_then(Outcome::read).unwrap_or_default();
        let exit = code.or(outcome.exit).unwrap_or(-1);
        self.heard_of_service(n, REVIEW_ROLE, exit, outcome.server.as_ref(), at);
        self.heard_of_replay(n, REVIEW_ROLE, job, &outcome);
        if scratchcrew_worker::delegate::unserved(exit) && self.task(n).no_service() {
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
        let (chain, texts, notes) = (self.chain(n), self.handover(n), self.notes.clone());
        let task = self.task(n);
        let round = task.reviews + 1;
        if gave {
            task.review = Some(job.out.clone());
        }
        let (before, role) = (task.state, task.role.clone());
        let effect = task.review_ended(verdict, &review, chain, texts.as_ref().map(handover::Texts::handover).as_ref(), &notes);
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

/// How a worker ended, from its exit status, whether its report says done, and the status of the
/// report. The order decides when more than one sign holds: a report that says blocked counts
/// whatever the exit status is, and a request for a handover counts only from a worker that ended
/// well. A worker that ended well and says partial, but names no work that is left, is blocked too: a
/// new worker has the same ticket, so it could only repeat the work. A report that says failed is
/// not, as its own change can be wrong. `waits_for` gives the tasks that a blocked worker waits for.
fn how(exit: i32, done: bool, status: Option<report::Status>, report: &str, waits_for: impl FnOnce() -> Vec<u64>) -> How {
    if exit == 0 && status == Some(report::Status::Handover) {
        How::Handover(report.to_string())
    } else if status == Some(report::Status::Blocked) || (exit == 0 && status == Some(report::Status::Partial) && report::nothing_left(report)) {
        How::Blocked { waits_for: waits_for() }
    } else if scratchcrew_worker::delegate::unserved(exit) {
        How::NoService
    } else if exit == scratchcrew_worker::delegate::LIMIT_REACHED {
        How::AtLimit
    } else if exit == 0 && done {
        How::Done
    } else {
        How::Unfinished
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use report::Status;
    use scratchcrew_testing::Folder;
    use scratchcrew_worker::delegate::LIMIT_REACHED;

    #[test]
    fn each_end_of_a_worker_is_one_variant_and_the_order_of_the_signs_decides() {
        let unserved = (1..256).find(|exit| scratchcrew_worker::delegate::unserved(*exit)).expect("a status for no model server");
        let (handover, blocked) = (How::Handover("the report".into()), How::Blocked { waits_for: vec![4] });
        let table = [
            (0, true, Some(Status::Done), How::Done),
            (0, true, None, How::Done),
            (0, false, Some(Status::Partial), How::Unfinished),
            (0, false, None, How::Unfinished),
            (1, true, Some(Status::Done), How::Unfinished),
            (1, false, Some(Status::Failed), How::Unfinished),
            (0, false, Some(Status::Handover), handover.clone()),
            (0, true, Some(Status::Handover), handover),
            (1, false, Some(Status::Handover), How::Unfinished),
            (unserved, false, Some(Status::Handover), How::NoService),
            (LIMIT_REACHED, false, Some(Status::Handover), How::AtLimit),
            (0, false, Some(Status::Blocked), blocked.clone()),
            (1, false, Some(Status::Blocked), blocked.clone()),
            (unserved, false, Some(Status::Blocked), blocked.clone()),
            (LIMIT_REACHED, true, Some(Status::Blocked), blocked),
            (unserved, false, None, How::NoService),
            (unserved, true, Some(Status::Done), How::NoService),
            (LIMIT_REACHED, false, None, How::AtLimit),
            (LIMIT_REACHED, true, Some(Status::Done), How::AtLimit),
        ];
        for (exit, done, status, expected) in table {
            assert_eq!(how(exit, done, status, "the report", || vec![4]), expected, "exit {exit}, done {done}, status {status:?}");
        }
    }

    #[test]
    fn a_worker_that_did_all_that_its_ticket_allows_is_blocked_and_one_that_names_work_is_unfinished() {
        let blocked = |waits_for: &[u64]| How::Blocked { waits_for: waits_for.to_vec() };
        let verified = "Status: partial\n\nCause: two tests of Task 3 fail on the merged work. The ticket only verifies.\nChanged: none\n\nNot done: none.\nNot checked: none";
        let table = [
            ("a task that only verifies found failures of other tasks", 0, verified, blocked(&[])),
            (
                "the check fails for a cause in the file of another task",
                0,
                "Status: partial\n\n- Changed: `src/total`\n  2. fail: the check, `src/parse` of Task 4 drops the last line.\n\n**Not done:** none (the rest is in Task 4)",
                blocked(&[]),
            ),
            ("the ticket forbids the change that would fix it", 0, "Status: partial\n\nThe ticket forbids a change of the schema.\n\nNot done: nothing", blocked(&[])),
            ("the change of the worker itself is wrong", 0, "Status: failed\n\nMy test of the total fails.\n\nNot done: none", How::Unfinished),
            ("the rest is the code of a named task", 0, "Status: partial\n\nWaits for: Task 4\n\nNot done: none", blocked(&[4])),
            ("work of the ticket is left", 0, "Status: partial\n\nNot done: criterion 2. The total is still wrong.", How::Unfinished),
            ("a list of work is left", 0, "Status: partial\n\nNot done:\n- the second command", How::Unfinished),
            ("the report does not say what is left", 0, "Status: partial\n\nThe steps ran out.", How::Unfinished),
            ("the worker ended with an error", 1, verified, How::Unfinished),
            ("the limit of the user stopped the worker", LIMIT_REACHED, verified, How::AtLimit),
            ("all is done", 0, "Status: done\n\nNot done: none", How::Done),
        ];
        for (case, exit, text, expected) in table {
            assert_eq!(how(exit, report::report_done(text), report::report_status(text), text, || report::waits_for(text)), expected, "{case}");
        }
    }

    #[test]
    fn a_worker_whose_server_dropped_its_reasoning_is_told_to_the_orchestrator_once_with_its_role_and_endpoint() {
        let dir = Folder::new("scratchcrew-replay");
        let plan = dir.join("plan.md");
        std::fs::write(&plan, "## Task 1: one\n\nRole: senior\n").unwrap();
        let config: scratchcrew_config::config::Config =
            toml::from_str("[endpoints.cloud]\nbase_url = \"http://127.0.0.1:1/v1\"\n\n[roles.senior]\nendpoint = \"cloud\"\n").unwrap();
        let mut run = super::super::decide::tests::runner(&config, &plan, RunState::default());
        let job = Job {
            kind: Kind::Work,
            pid: 1,
            ticks: None,
            started: 0.0,
            worker: Some("w-7".into()),
            out: "o".into(),
            err: "e".into(),
            result: None,
            new_worker: true,
            stopped: false,
        };
        let replay = |turns| scratchcrew_base::crewhand_outcome::ReplaySummary {
            verdict: scratchcrew_base::crewhand_outcome::ReplayVerdict::NotCounted,
            counted_steps: 0,
            not_counted_steps: 12,
            turns_to_not_counted: turns,
        };
        for quiet in [Outcome::default(), Outcome { reasoning_replay: Some(replay(0)), ..Outcome::default() }] {
            run.heard_of_replay(1, "senior", &job, &quiet);
        }
        assert!(run.state.looks.is_empty(), "no warning of crewhand, no line");
        run.heard_of_replay(1, "senior", &job, &Outcome { reasoning_replay: Some(replay(1)), ..Outcome::default() });
        let [line] = run.state.looks.as_slice() else { panic!("one line: {:?}", run.state.looks) };
        assert!(line.contains("senior") && line.contains("[endpoints.cloud]") && line.contains("w-7") && line.contains("12 steps"), "{line}");
        let news = super::super::wait::news_of(&run.state, "plan.md");
        assert!(news.contains("it asks you to look into this:") && news.contains(line.as_str()), "{news}");
    }
}
