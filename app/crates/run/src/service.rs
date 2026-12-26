//! The pauses of `scratchcrew run` for its model servers, one for each endpoint of crewhand. A worker
//! whose harness got no answer in all its tries ends with `delegate::NO_SERVICE`. Then no new job of a
//! role on that endpoint starts for a while, at least as long as the server asked for, so that an
//! outage does not use up the tries of each task. A refusal for reasons of the account
//! (`delegate::ACCOUNT_REFUSED`) holds those jobs until the orchestrator decides with `--endpoint-ok`, and it
//! is one escalation. The roles on other endpoints go on. The count of such ends for one task is in `state`.

use super::*;

use admission::Queued;
use scratchcrew_base::crewhand_outcome::Server;
use state::Refusal;

/// The longest own pause. Each pause that follows another doubles up to it. A longer wait that the
/// server asks for counts.
const MOST: f64 = 900.0;

#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Pause {
    pause: f64,
    until: f64,
}

/// The pauses of the endpoints that gave no answer. A resume starts without them and asks the servers again.
#[derive(Debug)]
pub(super) struct Service {
    /// The pause after the first worker without a model server, in seconds.
    first: f64,
    pauses: BTreeMap<String, Pause>,
}

impl Service {
    pub(super) fn new(first: Duration) -> Service {
        Service { first: first.as_secs_f64(), pauses: BTreeMap::new() }
    }

    /// A worker on `endpoint` ended without a model server at the time `at`, and the server asked
    /// for a wait of `asked` seconds. Some: a new pause of that many seconds starts. None: a pause
    /// of the endpoint runs already, and this worker started before it.
    pub(crate) fn gone(&mut self, endpoint: &str, at: f64, asked: Option<u64>) -> Option<f64> {
        let pause = self.pauses.entry(endpoint.to_string()).or_default();
        if at < pause.until {
            return None;
        }
        pause.pause = if pause.pause == 0.0 { self.first } else { (pause.pause * 2.0).min(MOST) };
        let length = pause.pause.max(asked.unwrap_or(0) as f64);
        pause.until = at + length;
        Some(length)
    }

    /// A worker on `endpoint` ended well, so its model server serves again.
    pub(crate) fn answered(&mut self, endpoint: &str) {
        self.pauses.remove(endpoint);
    }

    pub(crate) fn waits(&self, endpoint: &str, at: f64) -> bool {
        self.pauses.get(endpoint).is_some_and(|pause| at < pause.until)
    }

    /// True while the pause of any endpoint runs. The run does not end then: its jobs start after it.
    pub(crate) fn any_waits(&self, at: f64) -> bool {
        self.pauses.values().any(|pause| at < pause.until)
    }
}

impl Runner<'_> {
    /// The endpoint of the jobs of `role`. None for a role that the config does not hold: the start
    /// of its job fails with that error.
    fn endpoint_of(&self, role: &str) -> Option<String> {
        Role::resolve(self.config, role).ok().map(|role| scratchcrew_worker::crewhand::endpoint_name(&role).to_string())
    }

    /// Keeps in `queue` the checks, which need no model server, and the jobs whose endpoint has no
    /// pause and no refusal.
    pub(super) fn hold_unserved(&self, queue: &mut Vec<Queued>, at: f64) {
        queue.retain(|job| job.role.as_ref().and_then(|role| self.endpoint_of(role)).is_none_or(|e| !self.service.waits(&e, at) && !self.state.refused.contains_key(&e)));
    }

    /// What the end of a job of task `n` in `role` with `exit` says about its endpoint: an end that
    /// the server served ends its pause, an end without an answer starts one, and a refusal holds
    /// the endpoint. `server` is what the harness said about the server, if it said something.
    pub(super) fn heard_of_service(&mut self, n: u64, role: &str, exit: i32, server: Option<&Server>, at: f64) {
        let Some(endpoint) = server.map(|s| s.endpoint.clone()).or_else(|| self.endpoint_of(role)) else { return };
        if exit == 0 {
            self.service.answered(&endpoint);
        } else if exit == scratchcrew_worker::delegate::NO_SERVICE {
            if let Some(pause) = self.service.gone(&endpoint, at, server.and_then(|s| s.retry_after_secs)) {
                self.say(&format!(
                    "{}: a worker on the endpoint {endpoint} got no answer of the model server in all its tries, so no new worker of the roles on it starts for {:.0} minutes. Its task goes on then, and this does not count as a try.",
                    scratchcrew_base::clock::utc_time(scratchcrew_base::clock::now_secs()),
                    (pause / 60.0).ceil()
                ));
            }
        } else if exit == scratchcrew_worker::delegate::ACCOUNT_REFUSED {
            self.refused(n, role, &endpoint, server);
        }
    }

    /// The first refusal of an endpoint is an escalation. A later one, of a job that ran at the same
    /// time, only waits for the same decision.
    fn refused(&mut self, n: u64, role: &str, endpoint: &str, server: Option<&Server>) {
        if self.state.refused.contains_key(endpoint) {
            self.log(&format!("task {n}: the endpoint {endpoint} refused its worker too, so the task waits for the decision on the endpoint"));
            return;
        }
        let message = server.map_or_else(|| "the harness named no answer of the server".to_string(), |s| s.message.clone());
        let refusal = Refusal { task: n, role: role.to_string(), http_status: server.and_then(|s| s.http_status), message };
        let text = refusal.text(endpoint);
        self.state.refused.insert(endpoint.to_string(), refusal);
        self.state.escalations += 1;
        self.say(&format!("escalation: the {text}"));
        self.notify.send(&notify::Notice::Refused { plan: &self.plan_file, endpoint, reason: &text });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn each_pause_after_another_doubles_up_to_the_longest_and_an_answer_ends_it() {
        let mut service = Service::new(Duration::from_secs(60));
        assert!(!service.waits("a", 0.0) && !service.any_waits(0.0));
        assert_eq!(service.gone("a", 1000.0, None), Some(60.0));
        assert!(service.waits("a", 1059.0) && !service.waits("a", 1060.0));
        assert_eq!(service.gone("a", 1010.0, None), None, "a second worker of the same outage starts no new pause");
        assert!(!service.waits("a", 1060.0), "and it does not make the pause longer");
        assert_eq!(service.gone("a", 1060.0, None), Some(120.0));
        let mut at = 1180.0;
        let mut pauses = Vec::new();
        for _ in 0..5 {
            let pause = service.gone("a", at, None).unwrap();
            pauses.push(pause);
            at += pause;
        }
        assert_eq!(pauses, [240.0, 480.0, 900.0, 900.0, 900.0]);
        service.answered("a");
        assert!(!service.waits("a", at - 1.0), "an answer ends the pause at once");
        assert_eq!(service.gone("a", at, None), Some(60.0), "and the next outage starts small");
    }

    #[test]
    fn each_endpoint_has_its_own_pause_which_lasts_at_least_the_wait_of_its_server() {
        let mut service = Service::new(Duration::from_secs(60));
        assert_eq!(service.gone("a", 1000.0, Some(300)), Some(300.0), "the server asks for more than the first pause");
        assert_eq!(service.gone("b", 1000.0, Some(10)), Some(60.0), "the own pause is longer than the wait of the server");
        assert!(service.waits("a", 1299.0) && !service.waits("a", 1300.0));
        assert!(!service.waits("b", 1060.0) && !service.waits("c", 1000.0), "an endpoint without an outage serves");
        assert_eq!(service.gone("a", 1300.0, Some(3600)), Some(3600.0), "a wait of the server above the longest own pause counts too");
        service.answered("b");
        assert!(service.waits("a", 1400.0) && service.any_waits(1400.0), "an answer of one endpoint ends only its own pause");
        assert!(!service.any_waits(4900.0));
    }

    #[test]
    fn a_refused_endpoint_holds_only_its_own_jobs_and_is_one_escalation_until_the_decision() {
        let dir = Folder::new("scratchcrew-service");
        let plan = dir.join("plan.md");
        std::fs::write(&plan, "## Task 1: one\n\nRole: coder\n\n## Task 2: two\n\nRole: senior\n").unwrap();
        let config: scratchcrew_config::config::Config = toml::from_str("[endpoints.paid]\nbase_url = \"http://127.0.0.1:1/v1\"\n\n[roles.senior]\nendpoint = \"paid\"\n").unwrap();
        let mut run = decide::tests::runner(&config, &plan, RunState::default());
        let job = |task, kind, role: &str| Queued { task, kind, role: (kind != Kind::Check).then(|| role.to_string()), class: Class::Work, since: 0.0, mb: 0 };
        let all = vec![job(1, Kind::Work, "coder"), job(2, Kind::Work, "senior"), job(3, Kind::Check, "senior"), job(4, Kind::Review, REVIEW_ROLE), job(5, Kind::Fix, "senior")];
        let started = |run: &Runner| {
            let mut queue = all.clone();
            run.hold_unserved(&mut queue, now());
            queue.iter().map(|q| q.task).collect::<Vec<_>>()
        };
        assert_eq!(started(&run), [1, 2, 3, 4, 5]);
        let server = Server { endpoint: "paid".into(), http_status: Some(402), message: "Insufficient credits.".into(), retry_after_secs: None };
        run.heard_of_service(2, "senior", scratchcrew_worker::delegate::ACCOUNT_REFUSED, Some(&server), now());
        assert_eq!(started(&run), [1, 3, 4], "the checks and the jobs of the other endpoint go on");
        run.heard_of_service(5, "senior", scratchcrew_worker::delegate::ACCOUNT_REFUSED, Some(&server), now());
        assert_eq!((run.state.escalations, run.state.refused["paid"].task), (1, 2), "a second refusal of the endpoint waits for the same decision");
        assert_eq!(
            run.state.refusal_lines(),
            [
                "- The endpoint paid refused a worker of task 2 (senior) for reasons of the account, with HTTP 402: Insufficient credits. The jobs of the roles on it wait, and the other roles go on. Fix the key, the credit or the plan of the endpoint, then decide with --endpoint-ok paid."
            ]
        );
        // Without an outcome of the harness, the endpoint of the role counts, and no status is named.
        run.heard_of_service(1, "coder", scratchcrew_worker::delegate::NO_SERVICE, None, now());
        assert_eq!(started(&run), [3], "the review uses the endpoint of the coder");
        run.heard_of_service(4, REVIEW_ROLE, 0, None, now());
        assert_eq!(started(&run), [1, 3, 4], "an answer of the endpoint ends its pause");
        run.decide(&Decisions { endpoints_ok: vec!["paid".into()], ..Decisions::default() }).unwrap();
        assert_eq!(started(&run), [1, 2, 3, 4, 5]);
        let again = run.decide(&Decisions { endpoints_ok: vec!["paid".into()], ..Decisions::default() }).unwrap_err();
        assert_eq!(again.to_string(), "--endpoint-ok paid: the endpoint paid refused no worker of this run");
        run.heard_of_service(2, "senior", scratchcrew_worker::delegate::ACCOUNT_REFUSED, None, now());
        assert_eq!(run.state.escalations, 2, "a refusal after the decision is a new escalation");
        assert!(run.state.refusal_lines()[0].contains("for reasons of the account: the harness named no answer of the server."), "{:?}", run.state.refusal_lines());
    }

    #[tokio::test]
    async fn a_step_that_holds_a_job_for_a_pause_does_not_end_the_run_however_soon_the_pause_ends() {
        let dir = Folder::new("scratchcrew-pause-end");
        let plan = dir.join("plan.md");
        std::fs::write(&plan, "## Task 1: one\n\nRole: coder\n\n## Task 2: two\n\nRole: coder\nDepends on: 1\n").unwrap();
        let config = scratchcrew_config::config::Config::default();
        let mut run = decide::tests::runner(&config, &plan, RunState::default());
        for n in [1, 2] {
            run.state.tasks.insert(n, state::Task::new("coder"));
        }
        std::fs::create_dir_all(&run.dir).unwrap();
        // The third pause is as long as the server asks.
        let mut end = 1000.0;
        for (asked, length) in [(None, 60.0), (None, 120.0), (Some(900), 900.0)] {
            let server = Server { endpoint: run.endpoint_of("coder").unwrap(), http_status: None, message: String::new(), retry_after_secs: asked };
            run.heard_of_service(1, "coder", scratchcrew_worker::delegate::NO_SERVICE, Some(&server), end);
            end += length;
            for at in [end - length, end - 0.05, end - 0.001] {
                assert!(!run.step(at).await.unwrap(), "the run ended {} s before the end of a pause", end - at);
                assert_eq!((run.task(1).state, run.task(1).job.is_none()), (State::Running, true), "the job waits at {at}");
            }
        }
        assert!(!run.step(end).await.unwrap(), "the job starts at the end of the pause");
        assert_eq!(run.task(1).state, State::Failed, "the runner of a test has no program to start");
        assert!(run.step(end + 1.0).await.unwrap(), "nothing is left to do");
    }
}
