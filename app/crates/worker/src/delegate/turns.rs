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
    /// The length limit of the model cut the report, and its rest did not arrive. False for a turn
    /// without a text: a model that only reasoned up to the limit was still at work.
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

    /// True if a turn that broke off starts over with the same prompt: a quick end, while tries are
    /// left. A turn that a note of the orchestrator stopped goes on in its session. So does one with a
    /// cut report: the work is done, and the same prompt would lead to the same long report.
    fn starts_over(&self, tries: u32, quick_end: Duration, stopped_by_note: bool) -> bool {
        !self.cut && !stopped_by_note && tries < STARTS && self.time < quick_end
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
        let cut = outcome.as_ref().is_some_and(|o| o.report_cut && !o.report.trim().is_empty());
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

/// True if an answer that ended well is only the rest of a cut report and no report of its own: a
/// part came before it, and it has no Status line. A tool call written as text is none, because
/// the worker must hear that its call did not run.
fn is_rest(part: &str, status: i32, answer: &str) -> bool {
    !part.is_empty() && status == 0 && !report::has_status(answer) && call_as_text(answer).is_none()
}

/// The note that asks a session to go on. A worker that wrote a part of its report has done its
/// work, also if it then gave nothing, so it is asked for the report and not sent back to the
/// task. After a rest that was whole, no length limit cut the last answer.
fn asks_again(part: &str, rest: bool) -> &'static str {
    match (part.is_empty(), rest) {
        (true, _) => "resume",
        (false, true) => "report-gate",
        (false, false) => "report-cut",
    }
}

/// The part of a report that says more: the longer one, and the later one of two of the same
/// length. A part of only white space is none.
fn longer(earlier: String, later: String) -> String {
    let later = if later.trim().is_empty() { String::new() } else { later };
    if earlier.trim().len() > later.trim().len() { earlier } else { later }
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
    /// The folder of the notes.
    worker_dir: &'a Path,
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
            if !turn.starts_over(tries, settings.quick_end, harness.run.stop_note().exists()) {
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
        Ok(Session { harness, role, worker_dir: &worker.worker_dir, id, status: turn.status, report: turn.report, cut: turn.cut, server: turn.server, replay: turn.replay })
    }

    /// Sends one more message to the session. Its answer becomes the report, and a cut one is asked
    /// for again. False: there is no session, or the turn ended with an error.
    pub(crate) fn go_on(&mut self, message: &str) -> Result<bool> {
        Ok(self.send(message)? || (self.cut && self.resume()?))
    }

    fn send(&mut self, message: &str) -> Result<bool> {
        let Some(id) = &self.id else { return Ok(false) };
        let turn = self.harness.turn(&format!("{message}\n"), Some(id))?;
        let status = if turn.status == 0 && turn.report.trim().is_empty() { NO_REPORT } else { turn.status };
        (self.status, self.report, self.cut, self.server) = (status, turn.report, turn.cut, turn.server);
        self.replay = turn.replay.or(self.replay.take());
        Ok(self.status == 0)
    }

    /// Asks the session until it has a report, or until the tries are used up.
    pub(crate) fn keep_going(&mut self, worker: &Worker) -> Result<()> {
        self.ask_until_whole()?;
        if self.cut {
            // Each reader of the report finds this Status line first, not the one of the cut report.
            self.report = note(&worker.worker_dir, "report-not-whole", &self.report)? + "\n";
        }
        Ok(())
    }

    fn ask_until_whole(&mut self) -> Result<()> {
        self.resume()?;
        self.nudge()?;
        self.ask_for_report()
    }

    /// A malformed tool call ends crewhand with an error, also after a long time of real work. A note of
    /// the orchestrator (`scratchcrew worker ID --note`) stops a turn too, and is then the next message.
    /// A worker whose report was cut writes it again. True if the last turn ended well. A model can
    /// go on where its answer stopped, in place of writing the report again. So a rest counts as
    /// one more part, and if no turn brings a whole report, the longest part stays.
    fn resume(&mut self) -> Result<bool> {
        let (mut part, mut rest) = (String::new(), false);
        for resume in 1..=RESUMES {
            let turn = Turn { status: self.status, report: self.report.clone(), cut: self.cut, time: Duration::ZERO, server: None, replay: None };
            if self.status == 0 || self.id.is_none() || !turn.broke_off() {
                break;
            }
            eprintln!("the {} worker ended with status {} and no {}, so its session goes on (resume {resume} of {RESUMES})", self.role, self.status, turn.lacks());
            part = longer(part, turn.report);
            let message = match self.harness.run.take_stop_note() {
                Some(note) => note,
                None => note(self.worker_dir, asks_again(&part, rest), "")?,
            };
            self.send(&message)?;
            rest = is_rest(&part, self.status, &self.report);
            if rest {
                (self.status, self.cut) = (NO_REPORT, true);
            }
        }
        if self.cut || self.report.trim().is_empty() {
            let last = std::mem::take(&mut self.report);
            self.report = longer(part, last);
            self.cut = !self.report.is_empty();
        }
        Ok(self.status == 0)
    }

    fn nudge(&mut self) -> Result<()> {
        for nudge in 1..=NUDGES {
            let Some(name) = call_as_text(&self.report).filter(|_| self.status == 0) else { return Ok(()) };
            eprintln!("the {} worker wrote a tool call as text (nudge {nudge} of {NUDGES})", self.role);
            let message = note(self.worker_dir, "tool-as-text", name)?;
            if !self.go_on(&message)? {
                return Ok(());
            }
        }
        Ok(())
    }

    /// A late message, such as a note on the result of a helper, can come after the report. The
    /// worker gets one chance to repeat it.
    fn ask_for_report(&mut self) -> Result<()> {
        if self.status != 0 || self.report.trim().is_empty() || report::has_status(&self.report) {
            return Ok(());
        }
        eprintln!("the {} worker ended without a Status line, so it is asked for its report again", self.role);
        let before = self.report.clone();
        let message = note(self.worker_dir, "report-gate", "")?;
        let answered = self.go_on(&message)?;
        // A part of the report says more than the message before it, which is no report.
        if !self.cut && (!answered || self.report.trim().is_empty()) {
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
        let half = ended(r#"{"status":"completed","report":"Status: done\n\n## Task 1","report_cut":true}"#, 0);
        assert_eq!((half.status, half.report.as_str(), half.cut, half.broke_off(), half.lacks()), (NO_REPORT, "Status: done\n\n## Task 1\n", true, true, "whole report"));
        let only_reasoned = ended(r#"{"status":"completed","report":"","report_cut":true}"#, 0);
        assert_eq!((only_reasoned.cut, only_reasoned.broke_off(), only_reasoned.lacks()), (false, true, "report"), "a model that only reasoned did not report");
        let quick = Duration::from_secs(120);
        assert!(only_reasoned.starts_over(1, quick, false) && !only_reasoned.starts_over(STARTS, quick, false) && !only_reasoned.starts_over(1, quick, true));
        assert!(!only_reasoned.starts_over(1, Duration::ZERO, false), "a late end goes on in its session");
        assert!(!half.starts_over(1, quick, false), "a cut report goes on in its session");
        let whole = ended(r#"{"status":"completed","report":"Status: done"}"#, 0);
        assert_eq!((whole.status, whole.cut, whole.broke_off()), (0, false, false), "an outcome without the field");
        let late = Turn { status: LIMIT_REACHED, ..ended(r#"{"status":"completed","report":"half","report_cut":true}"#, 0) };
        assert!(!late.broke_off(), "the hard limit stays a real result");
    }

    /// The end of one scripted turn: its report, and whether it is cut. None: a turn that fails.
    type Scripted = Option<(&'static str, bool)>;

    /// A session whose turns end as `turns` say, in their order. `ask` drives it after its first turn.
    /// Gives its status, its report and the messages that it got.
    fn scripted(turns: &[Scripted], ask: impl Fn(&mut Session)) -> (i32, String, bool, Vec<String>) {
        let folder = Folder::new("scratchcrew-session");
        for (n, turn) in turns.iter().enumerate() {
            let outcome = match turn {
                Some((report, cut)) => serde_json::json!({"status": "completed", "report": report, "report_cut": cut}),
                None => serde_json::json!({"status": "malformed", "report": ""}),
            };
            std::fs::write(folder.join(format!("turn-{n}")), outcome.to_string()).unwrap();
        }
        let script = "n=$(ls | grep -c '^message-'); cat >message-$n; cat turn-$n; ! grep -q malformed turn-$n";
        let launch = Launch { program: "sh".into(), args: vec!["-c".into(), script.into()], resume: "--resume".into() };
        let run_folder = Folder::new("scratchcrew-session-run");
        let (vars, run, left) = (Vars::default(), RunDir(run_folder.to_path_buf()), Leftovers::default());
        let harness = Harness { launch: &launch, vars: &vars, work: &folder, run: &run, limit: None, left: &left };
        let worker_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker");
        let mut session =
            Session { harness: &harness, role: "coder", worker_dir: &worker_dir, id: Some("s".into()), status: 0, report: String::new(), cut: false, server: None, replay: None };
        session.send("the task").unwrap();
        ask(&mut session);
        let messages = (1..turns.len()).filter_map(|n| std::fs::read_to_string(folder.join(format!("message-{n}"))).ok()).collect();
        (session.status, session.report.clone(), session.cut, messages)
    }

    #[test]
    fn a_cut_report_is_asked_for_again_wherever_it_comes_and_its_longest_part_stays() {
        let (half, whole) = (Some(("Status: done\n\nHalf", true)), Some(("Status: done\n\nWhole", false)));
        let (most, rest, whole_rest) = (Some(("Status: done\n\nLines 1 to 9", true)), Some(("Line 9", true)), Some(("Line 9", false)));
        let (empty, call, no_status) = (Some(("", false)), Some(("<function name=\"bash\">", false)), Some(("The helper agrees.", false)));
        let cases: [(&str, &[Scripted], i32, &str, bool); 17] = [
            ("a cut report and then only reasoning", &[half, Some(("", true)), whole], 0, "Status: done\n\nWhole\n", false),
            ("the first report", &[half, whole], 0, "Status: done\n\nWhole\n", false),
            ("each report", &[half, half, half, half], NO_REPORT, "Status: done\n\nHalf\n", true),
            ("a cut report and then nothing", &[half, empty, empty, empty], NO_REPORT, "Status: done\n\nHalf\n", true),
            ("a cut report and then errors", &[half, None, None, None], 1, "Status: done\n\nHalf\n", true),
            ("the answer to a nudge", &[call, half, whole], 0, "Status: done\n\nWhole\n", false),
            ("the answer of the report gate", &[no_status, half, whole], 0, "Status: done\n\nWhole\n", false),
            ("each answer of the report gate", &[no_status, half, half, half, half], NO_REPORT, "Status: done\n\nHalf\n", true),
            ("a cut report and then only its rest", &[most, rest, rest, rest], NO_REPORT, "Status: done\n\nLines 1 to 9\n", true),
            ("a rest between two longer parts", &[half, rest, most, rest], NO_REPORT, "Status: done\n\nLines 1 to 9\n", true),
            ("a longer part at the end", &[rest, half, half, most], NO_REPORT, "Status: done\n\nLines 1 to 9\n", true),
            ("a cut report, its rest and then errors", &[most, rest, None, None], 1, "Status: done\n\nLines 1 to 9\n", true),
            ("a rest that is whole, and then the report", &[most, whole_rest, whole], 0, "Status: done\n\nWhole\n", false),
            ("only rests that are whole", &[most, whole_rest, whole_rest, whole_rest], NO_REPORT, "Status: done\n\nLines 1 to 9\n", true),
            ("a rest that is whole, and then errors", &[most, whole_rest, None, None], 1, "Status: done\n\nLines 1 to 9\n", true),
            ("a rest that is whole at the last question", &[most, rest, rest, whole_rest], NO_REPORT, "Status: done\n\nLines 1 to 9\n", true),
            ("a tool call as text after a cut report", &[half, call, whole], 0, "Status: done\n\nWhole\n", false),
        ];
        for (name, turns, status, report, cut) in cases {
            let (got_status, got_report, got_cut, messages) = scripted(turns, |session| session.ask_until_whole().unwrap());
            assert_eq!((got_status, got_report.as_str(), got_cut), (status, report, cut), "{name}");
            assert_eq!(messages.len(), turns.len() - 1, "{name}: each turn ran");
            let after_cut = turns.iter().position(|turn| turn.is_some_and(|(_, cut)| cut)).unwrap();
            assert!(messages[after_cut].starts_with("Your report reached the length limit"), "{name}: {}", messages[after_cut]);
        }
        let (.., messages) = scripted(&[most, whole_rest, whole], |session| session.ask_until_whole().unwrap());
        assert!(messages[1].starts_with("Your last message is not your report"), "no limit cut a rest that is whole: {}", messages[1]);
        let (.., messages) = scripted(&[half, call, whole], |session| session.ask_until_whole().unwrap());
        assert!(messages[1].contains("bash"), "the worker hears that its call did not run: {}", messages[1]);
    }

    #[test]
    fn only_an_answer_without_a_status_line_after_a_part_is_a_rest() {
        let part = "Status: done\n\nLines 1 to 9\n";
        for (part, status, answer, rest) in [
            (part, 0, "Line 9\n", true),
            (part, 0, "I cannot write it in fewer words.\n", true),
            (part, 0, "Status: done\n\nWhole\n", false),
            (part, 0, "<function name=\"bash\">", false),
            (part, NO_REPORT, "Line 9\n", false),
            (part, 1, "", false),
            ("", 0, "Line 9\n", false),
            ("", 0, "The helper agrees.\n", false),
        ] {
            assert_eq!(is_rest(part, status, answer), rest, "{part:?} {status} {answer:?}");
        }
    }

    #[test]
    fn a_session_is_asked_again_by_what_it_wrote_before() {
        assert_eq!(asks_again("", false), "resume");
        assert_eq!(asks_again("", true), "resume");
        assert_eq!(asks_again("Status: done\n\nHalf\n", false), "report-cut");
        assert_eq!(asks_again("Status: done\n\nHalf\n", true), "report-gate");
    }

    #[test]
    fn the_longer_part_stays_and_the_later_one_of_two_of_the_same_length() {
        let longer = |earlier: &str, later: &str| longer(earlier.into(), later.into());
        assert_eq!(longer("Lines 1 to 9\n", "Line 9\n"), "Lines 1 to 9\n");
        assert_eq!(longer("Line 9\n", "Lines 1 to 9\n"), "Lines 1 to 9\n");
        assert_eq!(longer("Line 8\n", "Line 9\n"), "Line 9\n", "the later one of the same length");
        assert_eq!(longer("Line 9", "Line 9  \n\n"), "Line 9  \n\n", "white space at the ends does not count");
        assert_eq!(longer("Line 9\n", " \n\t\n"), "Line 9\n", "white space is no part");
        assert_eq!(longer("", " \n"), "");
        assert_eq!(longer("", ""), "");
    }

    #[test]
    fn a_worker_that_only_reasoned_up_to_the_limit_goes_on_with_its_task() {
        let (reasoned, empty, whole) = (Some(("", true)), Some(("", false)), Some(("Status: done\n\nWhole", false)));
        for (turns, status, report) in
            [(vec![reasoned, reasoned, whole], 0, "Status: done\n\nWhole\n"), (vec![reasoned, empty, whole], 0, "Status: done\n\nWhole\n"), (vec![reasoned; 4], NO_REPORT, "")]
        {
            let (got_status, got_report, cut, messages) = scripted(&turns, |session| session.ask_until_whole().unwrap());
            assert_eq!((got_status, got_report.as_str(), cut), (status, report, false), "{turns:?}");
            assert_eq!(messages.len(), turns.len() - 1);
            assert!(messages.iter().all(|message| message.starts_with("The harness stopped after your last message")), "{messages:?}");
        }
    }

    /// As the review loop and the automatic checks do: a message, and the earlier report if no new one comes.
    #[test]
    fn a_cut_answer_to_a_review_is_asked_for_again_before_the_earlier_report_stays() {
        let (first, half, fixed) = (Some(("Status: done\n\nFirst", false)), Some(("Status: done\n\nHalf", true)), Some(("Status: done\n\nFixed", false)));
        let rest = Some(("The rest of it.", false));
        for (turns, report) in [
            (vec![first, half, fixed], "Status: done\n\nFixed\n"),
            (vec![first, half, half, half, half], "Status: done\n\nFirst\n"),
            (vec![first, half, rest, fixed], "Status: done\n\nFixed\n"),
            (vec![first, half, rest, rest, rest], "Status: done\n\nFirst\n"),
        ] {
            let (status, got, cut, _) = scripted(&turns, |session| {
                let before = session.report.clone();
                if !session.go_on("Fix the findings.").unwrap() {
                    session.keep(before);
                }
            });
            assert_eq!((status, got.as_str(), cut), (0, report, false));
        }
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
