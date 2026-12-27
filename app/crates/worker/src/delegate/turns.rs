//! The turns of one worker: each start of crewhand, and what follows when one gives no usable report. A
//! model that breaks off starts again or goes on in its session, so that no work is lost.

use std::fs::File;
use std::path::Path;
use std::process::{Child, Command, ExitStatus};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use regex::Regex;

use super::stop::{GRACE, Leftovers};
use super::{Worker, session};
use crate::harness::Launch;
use crewhand_protocol::run::Exit;
use scratchcrew_base::crewhand_outcome::{self, ReplaySummary, Server};
use scratchcrew_base::procs;
use scratchcrew_base::prompts::note;
use scratchcrew_base::run_dir::RunDir;
use scratchcrew_base::vars::Vars;
use scratchcrew_plan::report;

/// The status of a worker that its hard limit stopped. crewhand gives the same one for its own limit.
pub const LIMIT_REACHED: i32 = Exit::TimedOut.code();
/// The status of crewhand when the model server gave no answer in all its tries. The session stays.
pub const NO_SERVICE: i32 = Exit::NoService.code();
/// The status of crewhand when the model server refused the request for reasons of the account. The
/// session stays.
pub const ACCOUNT_REFUSED: i32 = Exit::Refused.code();
/// The status of crewhand for a config that it refuses.
const CONFIG_REFUSED: i32 = Exit::Usage.code();
/// The status when crewhand itself cannot start, as a shell gives it.
const NO_HARNESS: i32 = 127;
/// The status of a worker whose harness ended well, but without a whole report.
const NO_REPORT: i32 = 3;

const STARTS: u32 = 3;
const RESUMES: u32 = 3;
const NUDGES: u32 = 2;
const BEFORE_NEXT_START: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(50);

/// How crewhand runs for this worker.
pub(super) struct Harness<'a> {
    pub launch: &'a Launch,
    pub vars: &'a Vars,
    pub work: &'a Path,
    pub run: &'a RunDir,
    pub limit: Option<Duration>,
    pub left: &'a Leftovers,
}

#[derive(Debug, Clone, PartialEq)]
struct Turn {
    status: i32,
    report: String,
    /// The length limit of the model cut the report, and its rest did not arrive.
    cut: bool,
    time: Duration,
    server: Option<Server>,
    replay: Option<ReplaySummary>,
}

impl Turn {
    /// True for an end that another try can mend. The hard limit, a refused config, a missing
    /// harness and a model server that does not serve are real results: the harness tried the
    /// server often already, or the server refused the account, and the caller decides when to go on.
    fn broke_off(&self) -> bool {
        !matches!(self.status, LIMIT_REACHED | CONFIG_REFUSED | NO_HARNESS) && !unserved(self.status) && (self.cut || self.report.trim().is_empty())
    }

    /// What the turn lacks, for the lines on standard error.
    fn lacks(&self) -> &'static str {
        if self.cut { "whole report" } else { "report" }
    }
}

/// True for a status of crewhand whose model server did not serve the turn: no answer in all
/// tries, or a refusal for reasons of the account. Such an end is no fault of the task.
pub fn unserved(status: i32) -> bool {
    matches!(status, NO_SERVICE | ACCOUNT_REFUSED)
}

pub fn status_of(status: ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

impl Harness<'_> {
    /// One turn: crewhand reads `input`, in `session` if it is given, and its output is the report.
    fn turn(&self, input: &str, session: Option<&str>) -> Result<Turn> {
        self.left.hold();
        let (given, report) = (self.run.input(), self.run.report());
        std::fs::write(&given, input).with_context(|| format!("cannot write {}", given.display()))?;
        let mut command = Command::new(&self.launch.program);
        self.vars.give(&mut command);
        command.args(self.launch.args(session)).current_dir(self.work).stdin(File::open(&given)?).stdout(File::create(&report)?);
        let started = Instant::now();
        let status = match command.spawn() {
            Ok(child) => self.wait(child)?,
            Err(error) => {
                eprintln!("cannot start the harness {}: {error}", self.launch.program);
                NO_HARNESS
            }
        };
        self.left.hold();
        let output = std::fs::read(&report).with_context(|| format!("cannot read {}", report.display()))?;
        let outcome = crewhand_outcome::read(&String::from_utf8_lossy(&output));
        let status = crewhand_outcome::status_with(status, outcome.as_ref());
        let cut = outcome.as_ref().is_some_and(|o| o.report_cut);
        // A part of a report can say done, so it never comes with the status of a turn that ended well.
        let status = if cut && status == 0 { NO_REPORT } else { status };
        let (report, error, session, server, replay) = outcome.map(|o| (o.report, o.error, o.session_id, o.server, o.reasoning_replay)).unwrap_or_default();
        if let Some(error) = &error {
            // The error output of the worker names the cause, as crewhand says it without JSON.
            eprintln!("crewhand: {error}. The session {} stays.", session.as_deref().unwrap_or("(none)"));
        }
        // As in the text output of crewhand, the report ends with a newline, and the sections after it start there.
        let report = if report.is_empty() { report } else { format!("{report}\n") };
        Ok(Turn { status, report, cut, time: started.elapsed(), server, replay })
    }

    fn wait(&self, mut child: Child) -> Result<i32> {
        let Some(limit) = self.limit else { return Ok(status_of(child.wait()?)) };
        let Some(status) = wait_until(&mut child, Instant::now() + limit)? else {
            // crewhand stops its commands itself. Only one that hangs is stopped with all below it.
            procs::signal(&[child.id()], "TERM");
            if wait_until(&mut child, Instant::now() + GRACE)?.is_none() {
                procs::signal(&procs::tree(child.id(), &procs::children()), "KILL");
                child.wait()?;
            }
            return Ok(LIMIT_REACHED);
        };
        Ok(status_of(status))
    }
}

/// The status of a process that ends before `deadline`.
fn wait_until(child: &mut Child, deadline: Instant) -> Result<Option<ExitStatus>> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        std::thread::sleep(POLL);
    }
}

/// The name of a tool that the report calls in plain text. A small model sometimes writes a call
/// like this, and the server leaves it in the answer.
fn call_as_text(report: &str) -> Option<&str> {
    static CALL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"<function name=(?:["']([^"'\n]*))?"#).expect("a valid pattern"));
    CALL.captures(report).map(|found| found.get(1).map_or("", |name| name.as_str()))
}

/// The session of a worker, with the status and the report of its last turn.
pub(super) struct Session<'a> {
    harness: &'a Harness<'a>,
    role: &'a str,
    pub id: Option<String>,
    pub status: i32,
    pub report: String,
    /// The report is not whole, and `status` is an error.
    pub cut: bool,
    /// What the model server said when it did not serve the last turn.
    pub server: Option<Server>,
    /// Whether the model server took back the earlier reasoning, over the whole session, as the
    /// last turn that names it says.
    pub replay: Option<ReplaySummary>,
}

impl<'a> Session<'a> {
    /// The first turn. A model can stop within seconds, mid thought, with no report and no error.
    /// Such a quick end starts again.
    pub(crate) fn start(harness: &'a Harness<'a>, worker: &'a Worker<'a>, sessions: &Path, mark: Option<&str>, input: &str) -> Result<Session<'a>> {
        let (role, settings) = (worker.role(), worker.settings);
        let mut tries = 1;
        let turn = loop {
            let mut turn = harness.turn(input, settings.session.as_deref())?;
            if !turn.broke_off() {
                break turn;
            }
            eprintln!("the {role} worker ended without a {} after {} s with status {} (try {tries} of {STARTS})", turn.lacks(), turn.time.as_secs(), turn.status);
            // A turn that a note of the orchestrator stopped goes on in its session.
            if tries == STARTS || turn.time >= settings.quick_end || harness.run.stop_note().exists() {
                if turn.status == 0 {
                    turn.status = NO_REPORT;
                }
                break turn;
            }
            tries += 1;
            std::thread::sleep(BEFORE_NEXT_START);
        };
        let id = settings.session.clone().or_else(|| session::find(sessions, mark?));
        match (&id, mark) {
            (Some(id), Some(_)) => worker.event(crate::events::Event::Session { id: worker.id.clone(), session: id.clone() }),
            // Without the session, the steps that continue it do not run.
            (None, _) => eprintln!(
                "warning: the session of this worker was not found in {}, so the review loop, the report gate and the token count do not run. scratchcrew reads the sessions with the program zstd.",
                sessions.display()
            ),
            (Some(_), None) => {}
        }
        Ok(Session { harness, role, id, status: turn.status, report: turn.report, cut: turn.cut, server: turn.server, replay: turn.replay })
    }

    /// Sends one more message to the session. Its answer becomes the report. False: there is no
    /// session, or the turn ended with an error.
    pub(crate) fn go_on(&mut self, message: &str) -> Result<bool> {
        let Some(id) = &self.id else { return Ok(false) };
        let turn = self.harness.turn(&format!("{message}\n"), Some(id))?;
        (self.status, self.report, self.cut, self.server) = (turn.status, turn.report, turn.cut, turn.server);
        self.replay = turn.replay.or(self.replay.take());
        Ok(self.status == 0)
    }

    /// Asks the session until it has a report, or until the tries are used up.
    pub(crate) fn keep_going(&mut self, worker: &Worker) -> Result<()> {
        self.resume(worker)?;
        self.nudge(worker)?;
        self.ask_for_report(worker)?;
        if self.cut {
            // Each reader of the report finds this Status line first, not the one of the cut report.
            self.report = note(&worker.worker_dir, "report-not-whole", &self.report)? + "\n";
        }
        Ok(())
    }

    /// A malformed tool call ends crewhand with an error, also after a long time of real work. A note of
    /// the orchestrator (`scratchcrew worker ID --note`) stops a turn too, and is then the next message.
    /// A worker whose report was cut writes it again.
    fn resume(&mut self, worker: &Worker) -> Result<()> {
        for resume in 1..=RESUMES {
            let turn = Turn { status: self.status, report: self.report.clone(), cut: self.cut, time: Duration::ZERO, server: None, replay: None };
            if self.status == 0 || self.id.is_none() || !turn.broke_off() {
                return Ok(());
            }
            eprintln!("the {} worker ended with status {} and no {}, so its session goes on (resume {resume} of {RESUMES})", self.role, self.status, turn.lacks());
            let message = match worker.run.take_stop_note() {
                Some(note) => note,
                None => note(&worker.worker_dir, if self.cut { "report-cut" } else { "resume" }, "")?,
            };
            self.go_on(&message)?;
            if self.status == 0 && self.report.trim().is_empty() {
                self.status = NO_REPORT;
            }
        }
        Ok(())
    }

    fn nudge(&mut self, worker: &Worker) -> Result<()> {
        for nudge in 1..=NUDGES {
            let Some(name) = call_as_text(&self.report).filter(|_| self.status == 0) else { return Ok(()) };
            eprintln!("the {} worker wrote a tool call as text (nudge {nudge} of {NUDGES})", self.role);
            let message = note(&worker.worker_dir, "tool-as-text", name)?;
            if !self.go_on(&message)? {
                return Ok(());
            }
        }
        Ok(())
    }

    /// A late message, such as a note on the result of a helper, can come after the report. The
    /// worker gets one chance to repeat it.
    fn ask_for_report(&mut self, worker: &Worker) -> Result<()> {
        if self.status != 0 || self.report.trim().is_empty() || report::has_status(&self.report) {
            return Ok(());
        }
        eprintln!("the {} worker ended without a Status line, so it is asked for its report again", self.role);
        let before = self.report.clone();
        let message = note(&worker.worker_dir, "report-gate", "")?;
        if !self.go_on(&message)? || self.report.trim().is_empty() {
            self.keep(before);
        }
        Ok(())
    }

    /// Takes an earlier report back, after a message that brought no better one.
    pub(crate) fn keep(&mut self, report: String) {
        (self.status, self.report, self.cut, self.server) = (0, report, false, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scratchcrew_testing::Folder;

    #[test]
    fn only_an_end_without_a_result_is_tried_again() {
        let turn = |status, report: &str| Turn { status, report: report.into(), cut: false, time: Duration::ZERO, server: None, replay: None }.broke_off();
        for (status, report) in [(0, ""), (0, " \n\t\n"), (1, ""), (143, "")] {
            assert!(turn(status, report), "{status} {report:?}");
        }
        for (status, report) in [(0, "Status: done"), (1, "half a report"), (LIMIT_REACHED, ""), (CONFIG_REFUSED, ""), (NO_HARNESS, ""), (NO_SERVICE, ""), (ACCOUNT_REFUSED, "")] {
            assert!(!turn(status, report), "{status} {report:?}");
        }
    }

    #[test]
    fn a_turn_with_a_cut_report_is_no_good_end_and_is_tried_again() {
        let ended = |outcome: &str, exit: i32| sh(&format!("printf '%s' '{outcome}'; exit {exit}"), None);
        for (report, kept) in [("Status: done\\n\\n## Task 1", "Status: done\n\n## Task 1\n"), ("", "")] {
            let turn = ended(&format!(r#"{{"status":"completed","report":"{report}","report_cut":true}}"#), 0);
            assert_eq!((turn.status, turn.report.as_str(), turn.cut, turn.broke_off(), turn.lacks()), (NO_REPORT, kept, true, true, "whole report"), "{report:?}");
        }
        let whole = ended(r#"{"status":"completed","report":"Status: done"}"#, 0);
        assert_eq!((whole.status, whole.cut, whole.broke_off()), (0, false, false), "an outcome without the field");
        let late = Turn { status: LIMIT_REACHED, ..ended(r#"{"status":"completed","report":"half","report_cut":true}"#, 0) };
        assert!(!late.broke_off(), "the hard limit stays a real result");
    }

    #[test]
    fn a_tool_call_in_plain_text_is_found_by_its_name() {
        assert_eq!(call_as_text("I look.\n<function name=\"bash\">\n<function name=\"read\">"), Some("bash"));
        assert_eq!(call_as_text("<function name='web_search'>"), Some("web_search"));
        assert_eq!(call_as_text("<function name=bash>"), Some(""), "a name without quotes is a call too");
        assert_eq!(call_as_text("Status: done\nThe function name is bash."), None);
    }

    fn sh(script: &str, limit: Option<Duration>) -> Turn {
        let folder = Folder::new("scratchcrew-turn");
        let launch = Launch { program: "sh".into(), args: vec!["-c".into(), script.into()], resume: "--resume".into() };
        let (vars, run, left) = (Vars::default(), RunDir(folder.to_path_buf()), Leftovers::default());
        Harness { launch: &launch, vars: &vars, work: &folder, run: &run, limit, left: &left }.turn("the task", None).unwrap()
    }

    #[test]
    fn a_turn_gives_the_report_and_the_server_of_the_outcome_and_the_status_of_the_harness() {
        let turn = sh("printf '{\"status\":\"completed\",\"report\":\"got %s\"}' \"$(cat)\"; exit 0", None);
        assert_eq!((turn.status, turn.report.as_str(), turn.server), (0, "got the task\n", None));
        let refused = r#"printf '{"status":"refused","report":"","error":"no credit","session_id":"s-1","server":{"endpoint":"paid","http_status":402,"message":"Insufficient credits","retry_after_secs":null}}'; exit 5"#;
        let turn = sh(refused, None);
        let server = Server { endpoint: "paid".into(), http_status: Some(402), message: "Insufficient credits".into(), retry_after_secs: None };
        assert_eq!((turn.status, turn.report.as_str(), turn.server), (ACCOUNT_REFUSED, "", Some(server)));
        assert_eq!(sh("kill -TERM $$", None).status, 143, "a signal is an error status");
        assert_eq!(sh("printf '{\"status\":\"completed\",\"report\":\"in time\"}'", Some(Duration::from_secs(30))).report, "in time\n");
        assert_eq!(sh("echo plain text; exit 4", None).report, "", "an output that is no outcome is no report");
        let dropped =
            r#"printf '{"status":"completed","report":"done","reasoning_replay":{"verdict":"not-counted","counted_steps":1,"not_counted_steps":9,"turns_to_not_counted":1}}'"#;
        let replay = ReplaySummary { verdict: scratchcrew_base::crewhand_outcome::ReplayVerdict::NotCounted, counted_steps: 1, not_counted_steps: 9, turns_to_not_counted: 1 };
        assert_eq!(sh(dropped, None).replay, Some(replay), "the verdict on the replay of reasoning");
        assert_eq!(sh("printf '{\"status\":\"completed\",\"report\":\"x\"}'", None).replay, None, "an outcome without it");
        let unknown = sh("printf '{\"status\":\"paused\",\"report\":\"half\"}'; exit 0", None);
        assert_eq!((unknown.status, unknown.report.as_str()), (1, "half\n"), "a status that this version does not know is a failed turn with its report");
    }

    #[test]
    fn the_hard_limit_ends_a_turn_and_keeps_what_it_wrote() {
        let turn = sh("printf '{\"status\":\"completed\",\"report\":\"early\"}'; exec sleep 30", Some(Duration::from_millis(400)));
        assert_eq!((turn.status, turn.report.as_str()), (LIMIT_REACHED, "early\n"));
        assert!(turn.time < Duration::from_secs(8), "{:?}", turn.time);
    }
}
