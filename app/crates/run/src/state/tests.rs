use super::*;
use scratchcrew_testing::Folder;

fn notes() -> &'static Notes {
    static NOTES: std::sync::LazyLock<Notes> =
        std::sync::LazyLock::new(|| Notes::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../worker")).expect("the notes of the worker folder"));
    &NOTES
}

#[test]
fn a_worker_at_the_hard_limit_goes_on_in_its_session_once() {
    let mut task = Task { session: Some("s".into()), worktree: Some("/w".into()), ..Task::new("coder") };
    let stopped = Ended { how: How::AtLimit, why: "the hard limit".into(), ..Ended::default() };
    assert_eq!(task.worker_ended(&stopped, true, None, notes()), Effect::Wait);
    assert_eq!((task.state, task.in_session, task.tries), (State::Fix, true, 0), "the same session, no new worker");
    assert!(task.note.as_deref().is_some_and(|n| n.contains("Go on with your task") && !n.contains("hurry")));
    assert_eq!(task.worker_ended(&stopped, true, None, notes()), Effect::Wait);
    assert_eq!((task.state, task.in_session), (State::Running, false));
    let mut without = Task::new("coder");
    without.worker_ended(&stopped, true, None, notes());
    assert!(!without.in_session, "without a session, a new worker");
}

#[test]
fn a_worker_without_a_model_server_repeats_its_step_and_does_not_count() {
    let gone = |new_worker| Ended { how: How::NoService, new_worker, why: "the worker ended with status 4".into(), ..Ended::default() };
    // A new worker that never got an answer: a new worker again, and the try is given back.
    let mut fresh = Task { tries: 1, ..Task::new("coder") };
    assert_eq!(fresh.worker_ended(&gone(true), true, None, notes()), Effect::Wait);
    assert_eq!((fresh.state, fresh.in_session, fresh.tries, fresh.note.clone()), (State::Running, false, 0, None));
    // A worker with a session goes on in it.
    let mut worked = Task { session: Some("s".into()), worktree: Some("/w".into()), tries: 1, ..Task::new("coder") };
    assert_eq!(worked.worker_ended(&gone(true), true, None, notes()), Effect::Wait);
    assert_eq!((worked.state, worked.in_session, worked.tries), (State::Fix, true, 0));
    assert!(worked.note.as_deref().is_some_and(|n| n.contains("The model server gave no answer")));
    // A fix in the session of the worker was no new worker, so no try is given back.
    worked.tries = 1;
    assert_eq!(worked.worker_ended(&gone(false), true, None, notes()), Effect::Wait);
    assert_eq!((worked.state, worked.tries, worked.service_waits), (State::Fix, 1, 2));
    // After the most such ends, the next one counts like any other failure.
    let mut long = Task { tries: WORKERS, service_waits: SERVICE_WAITS, ..Task::new("coder") };
    assert_eq!(long.worker_ended(&gone(true), true, None, notes()), Effect::Escalate);
    assert_eq!(long.state, State::Failed);
}

#[test]
fn only_ends_without_a_model_server_in_a_row_count_against_a_task() {
    let gone = Ended { how: How::NoService, why: "the worker ended with status 4".into(), ..Ended::default() };
    let at_the_limit = || Task { session: Some("s".into()), worktree: Some("/w".into()), service_waits: SERVICE_WAITS, ..Task::new("coder") };
    // Each of these shows that a server answered, or is a decision on the task.
    type Step = fn(&mut Task);
    let served: [(&str, Step); 6] = [
        ("a worker that finished", |task| {
            task.worker_ended(&Ended { how: How::Done, ..Ended::default() }, true, None, notes());
        }),
        ("a worker that did not finish", |task| {
            task.worker_ended(&Ended { how: How::Unfinished, why: "no report".into(), ..Ended::default() }, true, None, notes());
        }),
        ("a review with a verdict", |task| {
            task.review_ended(Some(false), "", false, None, notes());
        }),
        ("a review without a report", |task| {
            task.review_ended(None, "", false, None, notes());
        }),
        ("a retry of the orchestrator", |task| task.retry(None, None)),
        ("a plan change", |task| task.reopen("change".into())),
    ];
    for (name, step) in served {
        let mut task = at_the_limit();
        step(&mut task);
        assert_eq!(task.service_waits, 0, "{name}");
        task.session = Some("s".into());
        assert_eq!(task.worker_ended(&gone, true, None, notes()), Effect::Wait, "after {name}, the next such end is a wait again");
        assert_eq!(task.service_waits, 1, "{name}");
    }
    // Without one of them, the count stays, and the next such end is a failure.
    let mut task = at_the_limit();
    task.check_ended(CheckEnd::Failed { status: 1 }, "make test", "1 failed", notes());
    assert_eq!(task.service_waits, SERVICE_WAITS, "a check asks no model server");
    assert!(!task.no_service());
}

#[test]
fn a_blocked_change_that_needs_another_task_waits_for_its_merge_once() {
    let waits = || Ended { how: How::Blocked { waits_for: vec![4] }, why: "its report says blocked".into(), ..Ended::default() };
    let worked = || Task { session: Some("s".into()), worktree: Some("/w".into()), tries: 1, ..Task::new("coder") };
    let mut task = worked();
    assert_eq!(task.worker_ended(&waits(), true, None, notes()), Effect::Wait);
    assert_eq!((task.state, task.waits_for.clone(), task.base_moved), (State::Waiting, vec![4], Some(4)));
    let plan = scratchcrew_plan::plan::parse_plan("## Task 1: Base\n\nDepends on: none\n\n## Task 4: Four\n\nDepends on: 1\n\n## Task 7: Seven\n\nDepends on: 1\n");
    let mut tasks = BTreeMap::from([(1, Task { ever_merged: true, ..Task::default() }), (4, Task::default()), (7, task.clone())]);
    assert!(!ready(&plan[2], &tasks, false));
    tasks.get_mut(&4).unwrap().ever_merged = true;
    assert!(ready(&plan[2], &tasks, false));
    task.state = State::Checking;
    assert_eq!(task.worker_ended(&waits(), true, None, notes()), Effect::Escalate);
    assert_eq!(task.cause, Some(Cause::Blocked));
    for (mut task, has_check, wrong) in [(Task::new("coder"), true, None), (worked(), false, None), (worked(), true, Some("the check reads a file of no task".to_string()))] {
        assert_eq!(task.worker_ended(&Ended { check_wrong: wrong, ..waits() }, has_check, None, notes()), Effect::Escalate);
    }
}

#[test]
fn each_escalation_names_its_cause() {
    let mut blocked = Task::new("coder");
    blocked.worker_ended(&Ended { how: says_blocked(), why: "no schema".into(), ..Ended::default() }, true, None, notes());
    assert_eq!(blocked.cause, Some(Cause::Blocked));
    let mut wrong = Task::new("coder");
    wrong.worker_ended(&Ended { how: says_blocked(), check_wrong: Some("the spec asks for it".into()), ..Ended::default() }, true, None, notes());
    assert_eq!(wrong.cause, Some(Cause::CheckWrong));
    let mut unfinished = Task { tries: WORKERS, ..Task::new("coder") };
    unfinished.worker_ended(&Ended { how: How::Unfinished, why: "no report".into(), ..Ended::default() }, true, None, notes());
    assert_eq!(unfinished.cause, Some(Cause::Unfinished));
    let mut failing = Task { tries: WORKERS, check_fixes: CHECK_FIXES, session: Some("s".into()), worktree: Some("/w".into()), ..Task::new("coder") };
    failing.check_ended(failed_check(), "make test", "1 failed", notes());
    assert_eq!(failing.cause, Some(Cause::CheckFailed));
    let mut reviewed = Task { reviews: REVIEWS - 1, ..Task::new("coder") };
    reviewed.review_ended(Some(true), "must fix: x", false, None, notes());
    assert_eq!(reviewed.cause, Some(Cause::Reviews));
    let mut conflict = Task::new("coder");
    conflict.merge_ended(Err("a.kt".into()), true);
    assert_eq!(conflict.cause, Some(Cause::Merge));
    assert!(Cause::CheckFailed.at_check() && Cause::CheckWrong.at_check());
    assert!(!Cause::Blocked.at_check() && !Cause::Unfinished.at_check() && !Cause::Reviews.at_check());
    reviewed.review_ended(Some(false), "", false, None, notes());
    assert_eq!((reviewed.cause, reviewed.reason.clone()), (None, None), "a task that ships has no cause");
}

#[test]
fn a_failed_check_on_the_merged_work_tells_the_worker_to_fit_its_change_to_it() {
    let mut alone = Task { session: Some("s".into()), worktree: Some("/w".into()), ..Task::new("coder") };
    alone.worker_ended(&done(), true, None, notes());
    alone.check_ended(failed_check(), "make test", "1 failed", notes());
    assert!(!alone.note.as_deref().unwrap_or_default().contains("merged while you worked"), "{:?}", alone.note);
    let mut together = Task { session: Some("s".into()), worktree: Some("/w".into()), merged_work: true, ..Task::new("coder") };
    together.worker_ended(&done(), true, None, notes());
    assert_eq!(together.check_ended(failed_check(), "make test", "PollingService.kt: unresolved reference", notes()), Effect::Wait);
    let note = together.note.clone().unwrap_or_default();
    assert!(note.contains("merged while you worked") && note.contains("change yours, not theirs") && note.contains("unresolved reference"), "{note}");
}

#[test]
fn a_check_that_the_harness_stopped_tells_the_worker_that_it_ran_too_long() {
    // A check that waits on a container, a server or input shows only its last output, which
    // says nothing of the wait. The worker of the fix, a new worker and the escalation each
    // learn that the time ran out.
    let mut fix = Task { session: Some("s".into()), worktree: Some("/w".into()), ..Task::new("coder") };
    fix.worker_ended(&done(), true, None, notes());
    assert_eq!(fix.check_ended(CheckEnd::TimedOut { minutes: 30 }, "./gradlew prepareDev", "> Task :prepareDev", notes()), Effect::Wait);
    let note = fix.note.clone().unwrap_or_default();
    assert!(note.contains("ran longer than 30 minutes") && note.contains("waits") && note.contains("> Task :prepareDev"), "{note}");
    assert!(!note.contains("did not end with exit status 0"), "{note}");
    let mut retry = Task { check_fixes: CHECK_FIXES, session: Some("s".into()), worktree: Some("/w".into()), ..Task::new("coder") };
    retry.worker_ended(&done(), true, None, notes());
    retry.check_ended(CheckEnd::TimedOut { minutes: 30 }, "make e2e", "waiting for port 8080", notes());
    assert!(retry.note.as_deref().is_some_and(|n| n.contains("ran longer than 30 minutes")), "{:?}", retry.note);
    let mut last = Task { tries: WORKERS, check_fixes: CHECK_FIXES, session: Some("s".into()), worktree: Some("/w".into()), ..Task::new("coder") };
    assert_eq!(last.check_ended(CheckEnd::TimedOut { minutes: 30 }, "make e2e", "", notes()), Effect::Escalate);
    assert!(last.reason.as_deref().is_some_and(|r| r.contains("ran longer than 30 minutes")), "{:?}", last.reason);
}

#[test]
fn a_check_that_the_worker_calls_wrong_goes_to_the_orchestrator_at_once() {
    let mut task = Task { session: Some("s".into()), worktree: Some("/w".into()), ..Task::new("coder") };
    let says = Ended { how: How::Done, check_wrong: Some("it forbids a default that the spec asks for".into()), ..Ended::default() };
    assert_eq!(task.worker_ended(&says, true, None, notes()), Effect::Wait);
    assert_eq!(task.check_ended(failed_check(), "! grep -r X src", "src/a.kt: X", notes()), Effect::Escalate);
    assert_eq!(task.state, State::Blocked);
    assert!(task.reason.as_deref().is_some_and(|r| r.contains("says that the check is wrong") && r.contains("! grep -r X src")));
    let mut plain = Task { session: Some("s".into()), worktree: Some("/w".into()), ..Task::new("coder") };
    plain.worker_ended(&done(), true, None, notes());
    assert_eq!(plain.check_ended(failed_check(), "make test", "1 failed", notes()), Effect::Wait);
    assert_eq!(plain.state, State::Fix);
    assert!(plain.note.as_deref().is_some_and(|n| n.contains("did not end with exit status 0")), "{:?}", plain.note);
    let mut blocked = Task::new("coder");
    let stops = Ended { how: says_blocked(), why: "its report says blocked".into(), check_wrong: Some("the spec asks for the word".into()), ..Ended::default() };
    assert_eq!(blocked.worker_ended(&stops, true, None, notes()), Effect::Escalate);
    assert!(blocked.reason.as_deref().is_some_and(|r| r.contains("the check is wrong: the spec asks for the word")), "{:?}", blocked.reason);
}

#[test]
fn a_conflict_goes_to_the_session_of_its_worker_twice_then_fails() {
    let mut task = Task::new("coder");
    (task.session, task.worktree) = (Some("s".into()), Some("/w".into()));
    assert!(task.can_resolve());
    assert_eq!(task.resolve("c1".into(), vec!["a.kt".into()], notes()), Effect::Wait);
    assert_eq!((task.state, task.in_session, task.start.as_deref(), task.merged.clone()), (State::Fix, true, Some("c1"), None));
    assert!(task.note.as_deref().is_some_and(|n| n.contains("a.kt") && n.contains("conflict markers")));
    assert_eq!(task.markers_left(vec!["a.kt".into()], notes()), Effect::Wait, "a second round for markers that remain");
    assert!(!task.can_resolve());
    assert_eq!(task.markers_left(vec!["a.kt".into()], notes()), Effect::Escalate);
    assert_eq!(task.state, State::Failed);

    let mut clean = Task::new("coder");
    (clean.session, clean.worktree) = (Some("s".into()), Some("/w".into()));
    assert_eq!(clean.resolve("c2".into(), vec![], notes()), Effect::Merge, "a merge without markers needs no worker");
    assert!(!Task::new("coder").can_resolve(), "without a session a new worker starts in a new work tree");
}

fn says_blocked() -> How {
    How::Blocked { waits_for: Vec::new() }
}

fn done() -> Ended {
    Ended { how: How::Done, ..Ended::default() }
}

fn failed(why: &str) -> Ended {
    Ended { how: How::Unfinished, why: why.into(), ..Ended::default() }
}

#[test]
fn a_task_goes_from_its_worker_to_the_merge_and_the_review() {
    let mut task = Task::new("coder");
    task.state = State::Running;
    task.tries = 1;
    assert_eq!(task.worker_ended(&done(), true, None, notes()), Effect::Wait);
    assert_eq!(task.state, State::Checking);
    assert_eq!(task.check_ended(CheckEnd::Passed, "make test", "", notes()), Effect::Merge);
    assert_eq!(task.merge_ended(Ok("c1".into()), true), Effect::Wait);
    assert_eq!((task.state, task.ever_merged, task.merged.as_deref()), (State::Reviewing, true, Some("c1")));
    assert_eq!(task.review_ended(Some(false), "", false, None, notes()), Effect::Final);
    assert_eq!(task.state, State::Merged);
    let mut plain = Task::new("coder");
    assert_eq!(plain.worker_ended(&done(), false, None, notes()), Effect::Merge, "a task without a check merges at once");
}

#[test]
fn a_review_with_findings_goes_back_to_the_session_then_escalates() {
    let mut task = Task { state: State::Reviewing, ever_merged: true, session: Some("s".into()), worktree: Some("/w".into()), tries: 1, ..Task::new("coder") };
    assert_eq!(task.review_ended(Some(true), "1. must fix: the count is wrong.", false, None, notes()), Effect::Wait);
    assert_eq!((task.state, task.in_session), (State::Fix, true));
    assert!(task.note.as_deref().unwrap().contains("the count is wrong"));
    assert_eq!(task.worker_ended(&done(), false, None, notes()), Effect::Merge);
    assert_eq!(task.merge_ended(Ok("c2".into()), true), Effect::Wait);
    assert_eq!(task.review_ended(Some(true), "1. must fix: still wrong.", false, None, notes()), Effect::Escalate);
    assert_eq!(task.state, State::Failed);
    assert!(task.reason.as_deref().unwrap().contains("a must fix remains after 2 reviews"));
}

#[test]
fn after_the_last_review_only_a_must_fix_escalates() {
    let mut task = Task { state: State::Reviewing, ever_merged: true, session: Some("s".into()), worktree: Some("/w".into()), tries: 1, ..Task::new("coder") };
    task.review_ended(Some(true), "1. `should fix` - the copy is not explained.", false, None, notes());
    task.merge_ended(Ok("c1".into()), true);
    assert_eq!(task.state, State::Reviewing, "the first fix gets its second review");
    assert_eq!(task.review_ended(Some(true), "1. `should fix` - an assertion passes when the key is absent.", false, None, notes()), Effect::Wait);
    assert_eq!((task.state, task.settled), (State::Fix, true), "the worker fixes it in its session");
    assert_eq!(task.worker_ended(&done(), false, None, notes()), Effect::Merge);
    assert_eq!(task.merge_ended(Ok("c2".into()), true), Effect::Final, "its fix merges without a third review");
    assert_eq!(task.state, State::Merged);
}

#[test]
fn a_review_of_work_that_the_orchestrator_accepted_goes_back_to_it_and_a_retry_starts_anew() {
    let accepted = || Task { state: State::Reviewing, ever_merged: true, accepted: true, session: Some("s".into()), worktree: Some("/w".into()), tries: 2, ..Task::new("coder") };
    for findings in ["1. `must fix` - the compose file breaks the tests.", "1. `should fix` - a name."] {
        let mut task = accepted();
        assert_eq!(task.review_ended(Some(true), findings, false, None, notes()), Effect::Escalate, "{findings}");
        assert_eq!((task.state, task.cause), (State::Failed, Some(Cause::Reviews)));
        assert!(task.reason.as_deref().is_some_and(|r| r.contains("the work that the orchestrator accepted") && r.contains(findings)), "{:?}", task.reason);
    }
    let mut shipped = accepted();
    assert_eq!(shipped.review_ended(Some(false), "Verdict: ship", false, None, notes()), Effect::Final);
    assert_eq!(shipped.state, State::Merged);
    let mut retried = accepted();
    retried.review_ended(Some(true), "must fix: x", false, None, notes());
    retried.retry(None, None);
    assert!(!retried.accepted, "a new worker's change goes through the reviews and their fixes again");
}

#[test]
fn without_a_session_a_new_worker_fixes_with_retry() {
    let mut task = Task { state: State::Reviewing, ever_merged: true, tries: 1, ..Task::new("coder") };
    task.review_ended(Some(true), "must fix: x", false, None, notes());
    assert_eq!((task.state, task.in_session, task.raise), (State::Fix, false, true));
    let mut last = Task { state: State::Reviewing, ever_merged: true, tries: 2, ..Task::new("coder") };
    assert_eq!(last.review_ended(Some(true), "must fix: x", false, None, notes()), Effect::Escalate);
}

#[test]
fn a_failed_worker_gets_one_retry_and_then_escalates() {
    let mut task = Task { state: State::Running, tries: 1, ..Task::new("coder") };
    assert_eq!(task.worker_ended(&failed("status 124"), true, None, notes()), Effect::Wait);
    assert_eq!((task.state, task.raise), (State::Running, true));
    assert!(task.note.as_deref().unwrap().contains("status 124"));
    task.tries = 2;
    assert_eq!(task.worker_ended(&failed("status 1"), true, None, notes()), Effect::Escalate);
    assert!(task.reason.as_deref().unwrap().contains("2 workers did not finish it"));
    let mut blocked = Task::new("coder");
    let end = Ended { how: says_blocked(), why: "no schema".into(), ..Ended::default() };
    assert_eq!(blocked.worker_ended(&end, true, None, notes()), Effect::Escalate);
    assert_eq!(blocked.state, State::Blocked);
}

#[test]
fn a_failed_check_goes_back_twice_then_to_a_new_worker() {
    let mut task = Task { state: State::Checking, session: Some("s".into()), worktree: Some("/w".into()), tries: 1, ..Task::new("coder") };
    task.check_ended(failed_check(), "make test", "1 failed", notes());
    assert_eq!((task.state, task.in_session, task.check_fixes), (State::Fix, true, 1));
    task.check_ended(failed_check(), "make test", "1 failed", notes());
    assert_eq!(task.check_fixes, 2);
    task.check_ended(failed_check(), "make test", "1 failed", notes());
    assert_eq!((task.state, task.in_session, task.raise), (State::Running, false, true));
    task.tries = 2;
    task.check_fixes = 2;
    assert_eq!(task.check_ended(failed_check(), "make test", "1 failed", notes()), Effect::Escalate);
}

fn failed_check() -> CheckEnd {
    CheckEnd::Failed { status: 1 }
}

fn killed(signal: i32) -> CheckEnd {
    CheckEnd::Killed { signal }
}

fn checking() -> Task {
    Task { state: State::Checking, session: Some("s".into()), worktree: Some("/w".into()), tries: 1, ..Task::new("coder") }
}

#[test]
fn a_check_that_a_signal_stopped_runs_again_without_a_worker_and_twice_in_a_row_escalates() {
    let mut task = checking();
    assert_eq!(task.check_ended(killed(9), "make test", "Killed", notes()), Effect::Wait);
    assert_eq!((task.state, task.job.clone(), task.check_kills), (State::Checking, None, 1), "the same check starts again");
    assert_eq!((task.tries, task.check_fixes, task.in_session, task.note.clone()), (1, 0, false, None), "no worker and no try");
    assert_eq!(task.check_ended(killed(15), "make test", "", notes()), Effect::Escalate);
    assert_eq!((task.state, task.cause, task.tries, task.check_fixes), (State::Failed, Some(Cause::CheckKilled), 1, 0));
    let reason = task.reason.clone().unwrap_or_default();
    assert!(reason.contains("the machine stopped the check `make test` 2 times in a row with the signal TERM") && reason.contains("says nothing about the code"), "{reason}");
    assert!(Cause::CheckKilled.at_check(), "a new check with --set-check runs on the work that is there");
}

#[test]
fn a_check_that_could_not_start_goes_to_the_orchestrator_at_once_without_a_worker_or_a_try() {
    let causes = [
        "scratchcrew-sandbox: bwrap does not work here, so the check does not run. scratchcrew doctor says how to fix it",
        "scratchcrew-sandbox: this version of pasta cannot forward the published ports of containers (it refuses \"auto\"). Update the package passt, so the check does not run",
        "scratchcrew-sandbox: the container socket of the room ended before it served, so the check does not run",
    ];
    for printed in causes {
        let mut task = Task { check_kills: 1, ..checking() };
        assert_eq!(task.check_ended(CheckEnd::CannotStart, "make test", &format!("{printed}\n"), notes()), Effect::Escalate, "{printed}");
        assert_eq!((task.state, task.cause, task.tries, task.check_fixes, task.check_kills), (State::Failed, Some(Cause::CheckCannotStart), 1, 0, 0), "{printed}");
        assert_eq!((task.in_session, task.note.clone(), task.job.clone()), (false, None, None), "no worker gets it: {printed}");
        let reason = task.reason.clone().unwrap_or_default();
        assert!(reason.contains("the check `make test` could not start") && reason.contains("says nothing about the code") && reason.contains(printed), "{reason}");
        assert!(reason.contains("--set-check") && reason.contains("--done"), "{reason}");
    }
    assert!(Cause::CheckCannotStart.at_check(), "a new check with --set-check runs on the work that is there");
}

#[test]
fn a_check_that_could_not_start_leaves_the_checks_of_the_worker_as_they_were() {
    let mut task = Task { check_fixes: 1, tries: 2, ..checking() };
    task.check_ended(CheckEnd::CannotStart, "make test", "scratchcrew-sandbox: the room is gone, so the check does not run\n", notes());
    assert_eq!((task.tries, task.check_fixes), (2, 1), "no try and no fix is used");
    let json = serde_json::to_string(&task.cause).unwrap();
    assert_eq!(json, "\"check-cannot-start\"");
}

#[test]
fn a_check_that_ends_in_another_way_after_a_kill_counts_as_before() {
    let mut passes = checking();
    passes.check_ended(killed(9), "make test", "", notes());
    assert_eq!(passes.check_ended(CheckEnd::Passed, "make test", "", notes()), Effect::Merge);
    assert_eq!(passes.check_kills, 0, "the next kill starts a new count");
    let mut fails = checking();
    fails.check_ended(killed(9), "make test", "", notes());
    assert_eq!(fails.check_ended(failed_check(), "make test", "1 failed", notes()), Effect::Wait);
    assert_eq!((fails.state, fails.in_session, fails.check_fixes, fails.check_kills), (State::Fix, true, 1, 0), "the worker fixes it in its session");
    assert!(fails.note.as_deref().is_some_and(|n| n.contains("did not end with exit status 0") && n.contains("1 failed")), "{:?}", fails.note);
    let mut slow = checking();
    slow.check_ended(killed(9), "make test", "", notes());
    slow.check_ended(CheckEnd::TimedOut { minutes: 30 }, "make test", "", notes());
    slow.state = State::Checking;
    assert_eq!(slow.check_ended(killed(9), "make test", "", notes()), Effect::Wait, "a time limit between two kills ends the row");
    let mut last = Task { tries: WORKERS, check_fixes: CHECK_FIXES, ..checking() };
    last.check_ended(killed(9), "make test", "", notes());
    assert_eq!(last.check_ended(failed_check(), "make test", "1 failed", notes()), Effect::Escalate);
    assert_eq!(last.cause, Some(Cause::CheckFailed), "the last failure after a kill escalates as a failed check");
    let mut wrong = Task { check_wrong: Some("it reads a file of no task".into()), ..checking() };
    assert_eq!(wrong.check_ended(killed(9), "make test", "", notes()), Effect::Wait, "a kill does not answer a check that the worker calls wrong");
    assert_eq!(wrong.check_ended(failed_check(), "make test", "", notes()), Effect::Escalate);
    assert_eq!(wrong.cause, Some(Cause::CheckWrong));
}

#[test]
fn a_retry_starts_a_new_count_of_kills() {
    let mut task = checking();
    task.check_ended(killed(9), "make test", "", notes());
    task.check_ended(killed(9), "make test", "", notes());
    task.retry(None, None);
    assert_eq!((task.check_kills, task.cause), (0, None));
}

#[test]
fn the_count_of_kills_survives_a_resume_and_an_old_state_loads() {
    let dir = Folder::new("scratchcrew-run-kills");
    let job =
        Job { kind: Kind::Check, pid: 1, ticks: None, started: 0.0, worker: None, out: dir.join("out"), err: dir.join("out"), result: None, new_worker: false, stopped: false };
    let mut state = RunState::default();
    state.tasks.insert(1, Task { check_kills: 1, job: Some(job), ..checking() });
    let file = dir.join("state.json");
    state.save(&file).unwrap();
    let mut loaded = RunState::load(&file).unwrap();
    let task = loaded.tasks.get_mut(&1).unwrap();
    task.recover(false);
    assert_eq!((task.job.clone(), task.state, task.check_kills), (None, State::Checking, 1), "the check runs again after the resume, and the kill before it counts");
    assert_eq!(task.check_ended(killed(9), "make test", "", notes()), Effect::Escalate);
    loaded.save(&file).unwrap();
    assert_eq!(RunState::load(&file).unwrap().tasks[&1].cause, Some(Cause::CheckKilled), "the escalation survives a resume");
    std::fs::write(
        &file,
        r#"{"plan": "/p/plan.md", "next": 3, "tasks": {"1": {"state": "fix", "role": "coder", "tries": 1, "check_fixes": 1, "cause": "check-failed", "job": null}}}"#,
    )
    .unwrap();
    let old = RunState::load(&file).unwrap();
    assert_eq!((old.tasks[&1].check_kills, old.tasks[&1].cause, old.tasks[&1].check_fixes), (0, Some(Cause::CheckFailed), 1), "a state of a version without the count loads");
}

#[test]
fn a_conflict_escalates_and_a_retry_starts_from_the_merged_work() {
    let mut task = Task { worktree: Some("/w".into()), start: Some("a".into()), tries: 1, ..Task::new("coder") };
    assert_eq!(task.merge_ended(Err("a conflict in a.txt".into()), true), Effect::Escalate);
    task.retry(Some("senior"), Some("Keep the old name."));
    assert_eq!((task.state, task.role.as_str(), task.raise, task.tries), (State::Running, "senior", false, 0));
    assert_eq!((task.worktree.clone(), task.start.clone()), (None, None));
    let note = task.note.clone().unwrap();
    assert!(note.contains("a conflict in a.txt") && note.contains("/w") && note.contains("Keep the old name."), "{note}");
}

#[test]
fn a_review_without_a_report_runs_once_more() {
    let mut task = Task { state: State::Reviewing, ever_merged: true, ..Task::new("coder") };
    assert_eq!(task.review_ended(None, "", false, None, notes()), Effect::Wait);
    assert_eq!(task.state, State::Reviewing);
    assert_eq!(task.review_ended(None, "", false, None, notes()), Effect::Escalate);
}

#[test]
fn without_task_reviews_a_task_is_done_when_its_merge_works() {
    let mut task = Task::new("coder");
    task.state = State::Running;
    task.tries = 1;
    assert_eq!(task.worker_ended(&done(), true, None, notes()), Effect::Wait);
    assert_eq!(task.check_ended(CheckEnd::Passed, "make test", "", notes()), Effect::Merge);
    assert_eq!(task.merge_ended(Ok("c1".into()), false), Effect::Final, "no review follows");
    assert_eq!((task.state, task.merged.as_deref()), (State::Merged, Some("c1")));
    let mut conflict = Task::new("coder");
    conflict.tries = 1;
    assert_ne!(conflict.merge_ended(Err("a conflict in a.kt".into()), false), Effect::Final);
    assert_ne!(conflict.state, State::Merged);
}

#[test]
fn dependents_start_when_their_dependencies_are_merged_or_when_they_are_reviewed_too() {
    let plan = |number, depends: Vec<u64>| PlanTask { number, depends, ..PlanTask::default() };
    let (base, part, join) = (plan(1, vec![]), plan(2, vec![1]), plan(4, vec![2, 3]));
    let mut tasks = BTreeMap::new();
    tasks.insert(1, Task { state: State::Running, ..Task::default() });
    tasks.insert(2, Task { state: State::Waiting, ..Task::default() });
    tasks.insert(3, Task { state: State::Running, ..Task::default() });
    assert!(ready(&base, &tasks, false) && ready(&base, &tasks, true), "a task without a dependency waits for nothing");
    assert!(!ready(&part, &tasks, false), "the base is not merged yet");
    tasks.insert(1, Task { state: State::Reviewing, ever_merged: true, ..Task::default() });
    assert!(ready(&part, &tasks, false), "the review of the base runs next to the parts");
    assert!(!ready(&part, &tasks, true), "a part that waits for reviews does not start beside the review of the base");
    tasks.insert(2, Task { state: State::Reviewing, ever_merged: true, ..Task::default() });
    assert!(!ready(&join, &tasks, false), "task 3 is not merged yet");
    tasks.insert(3, Task { state: State::Fix, ever_merged: true, ..Task::default() });
    assert!(ready(&join, &tasks, false));
    // A join that waits for reviews starts on the state that the reviews leave, after each fix.
    assert_eq!(in_review(&join, &tasks), [2, 3]);
    assert!(!ready(&join, &tasks, true), "task 2 is in its review and task 3 in the fix of its review");
    tasks.insert(2, Task { state: State::Merged, ever_merged: true, ..Task::default() });
    assert!(!ready(&join, &tasks, true) && in_review(&join, &tasks) == [3], "task 3 is still in its fix");
    tasks.insert(3, Task { state: State::Merged, ever_merged: true, ..Task::default() });
    assert!(ready(&join, &tasks, true) && in_review(&join, &tasks).is_empty());
    // A task that failed after its merge is not reviewed: the join waits for the decision of the orchestrator.
    tasks.insert(3, Task { state: State::Failed, ever_merged: true, ..Task::default() });
    assert!(ready(&join, &tasks, false) && !ready(&join, &tasks, true));
    // A task that the worker of the join waits for only has to be merged, as it names code and no review.
    tasks.insert(3, Task { state: State::Merged, ever_merged: true, ..Task::default() });
    tasks.insert(9, Task { state: State::Reviewing, ever_merged: true, ..Task::default() });
    tasks.insert(4, Task { state: State::Waiting, waits_for: vec![9], ..Task::default() });
    assert!(ready(&join, &tasks, true));
}

#[test]
fn a_fixed_base_goes_into_the_work_of_a_task_and_wins_a_conflict() {
    let checking = || Task { state: State::Checking, session: Some("s".into()), worktree: Some("/w".into()), tries: 1, base_moved: Some(1), ..Task::new("coder") };
    let mut clean = checking();
    assert_eq!(clean.base_merged("c".into(), Vec::new(), "the base wins", notes()), Effect::Wait);
    assert_eq!((clean.state, clean.base_moved, clean.start.as_deref()), (State::Checking, None, Some("c")), "the check runs on the merged work");
    let mut conflict = checking();
    conflict.base_merged("c".into(), vec!["a.kt".into()], "Task 1 changed after its review. Its change takes priority.", notes());
    assert_eq!((conflict.state, conflict.in_session), (State::Fix, true), "the worker resolves it in its session");
    let note = conflict.note.as_deref().unwrap_or_default();
    assert!(note.starts_with("Task 1 changed after its review. Its change takes priority.") && note.contains("a.kt"), "{note}");
}

#[test]
fn a_retried_task_gets_the_merged_work_into_its_tree_before_its_new_worker() {
    let stopped = || Task { state: State::Blocked, cause: Some(Cause::Blocked), reason: Some("its report says blocked".into()), base_moved: Some(1), ..with_session("coder") };
    // A task that did not merge yet, one whose merged change gets a fix, and one that goes to another role.
    for (merged, role) in [(None, None), (Some("c1"), None), (None, Some("senior"))] {
        let mut task = Task { merged: merged.map(str::to_string), ever_merged: merged.is_some(), ..stopped() };
        task.retry(role, Some("Task 1 is fixed."));
        assert!(task.refresh_tree && task.worktree.is_some(), "{merged:?} {role:?}");
        let mut conflict = task.clone();
        task.tree_refreshed("c2".into(), Vec::new(), "The merged work came in.", notes());
        assert_eq!((task.refresh_tree, task.base_moved, task.merged.clone(), task.start.as_deref()), (false, None, None, Some("c2")), "it comes in once");
        let note = task.note.as_deref().unwrap_or_default();
        assert!(note.contains("Task 1 is fixed.") && note.ends_with("The merged work came in."), "{note}");
        conflict.tree_refreshed("c2".into(), vec!["a.kt".into()], "The merged work came in.", notes());
        assert!(!conflict.in_session && conflict.conflicts == ["a.kt"], "the new worker resolves it, and the merge looks for markers that stay");
        assert!(conflict.note.as_deref().is_some_and(|n| n.contains("Task 1 is fixed.") && n.contains("conflict markers") && n.contains("a.kt")), "{:?}", conflict.note);
    }
    // After a merge conflict, the new worker starts in a new tree, which has the merged work already.
    let mut anew = Task { new_tree: true, ..stopped() };
    anew.retry(None, None);
    assert!(!anew.refresh_tree && anew.worktree.is_none());
    // A second worker without a decision of the orchestrator goes on in the tree as it is.
    let mut second = with_session("coder");
    second.worker_ended(&failed("no report"), true, None, notes());
    assert!(!second.refresh_tree);
}

#[test]
fn a_worker_that_can_do_no_more_goes_to_the_orchestrator_in_each_round_and_role() {
    let tasks = [
        ("the first worker", with_session("coder")),
        ("a fix after a failed check", Task { state: State::Fix, check_fixes: 1, in_session: true, ..with_session("coder") }),
        ("a fix after the merge", Task { state: State::Fix, ever_merged: true, reviews: 1, in_session: true, ..with_session("coder") }),
    ];
    for (name, start) in tasks {
        let mut task = start.clone();
        let end = Ended { how: says_blocked(), why: "its report says blocked".into(), ..Ended::default() };
        assert_eq!(task.worker_ended(&end, true, Some(&to_senior()), notes()), Effect::Escalate, "{name}");
        assert_eq!((task.state, task.role.as_str(), task.handed_over), (State::Blocked, "coder", false), "{name}: a stronger role has the same ticket");
        task.retry(None, None);
        assert_eq!(task.state, if start.ever_merged { State::Fix } else { State::Running }, "{name}");
        // A worker that leaves work of its ticket still gets the second worker, who can hand the task over.
        let mut unfinished = start;
        assert_eq!(unfinished.worker_ended(&failed("its report says failed"), true, Some(&to_senior()), notes()), Effect::Wait, "{name}");
        unfinished.worker_started(false, "w-2".into());
        assert_eq!(unfinished.worker_ended(&asks(), true, Some(&to_senior()), notes()), Effect::Wait, "{name}");
        assert_eq!((unfinished.role.as_str(), unfinished.handed_over), ("senior", true), "{name}");
    }
}

#[test]
fn a_chain_task_gets_a_second_review_only_for_a_must_fix() {
    let reviewed = || Task { state: State::Reviewing, ever_merged: true, session: Some("s".into()), worktree: Some("/w".into()), tries: 1, ..Task::new("senior") };
    let mut settled = reviewed();
    assert_eq!(settled.review_ended(Some(true), "1. `should fix` - a name is unclear.", true, None, notes()), Effect::Wait);
    assert!(settled.settled && settled.in_session, "the worker fixes it in its session");
    assert_eq!(settled.merge_ended(Ok("c".into()), true), Effect::Final, "its fix merges without another review");
    assert_eq!(settled.state, State::Merged);
    let mut must = reviewed();
    must.review_ended(Some(true), "1. **must fix** - the build breaks.", true, None, notes());
    assert_eq!(must.merge_ended(Ok("c".into()), true), Effect::Wait);
    assert_eq!(must.state, State::Reviewing, "a must fix gets its second review");
    let mut part = reviewed();
    part.review_ended(Some(true), "1. `should fix` - a name is unclear.", false, None, notes());
    part.merge_ended(Ok("c".into()), true);
    assert_eq!(part.state, State::Reviewing, "a task outside the chain keeps its second review");
}

#[test]
fn a_saved_state_resumes_and_lost_jobs_start_again() {
    let dir = Folder::new("scratchcrew-run-state");
    let job = |kind, result: Option<PathBuf>, new_worker| Job {
        kind,
        pid: 1,
        ticks: None,
        started: 0.0,
        worker: Some("w-1".into()),
        out: dir.join("out"),
        err: dir.join("err"),
        result,
        new_worker,
        stopped: false,
    };
    std::fs::write(dir.join("ended.json"), "{}").unwrap();
    let mut state = RunState { plan: "/p/plan.md".into(), next: 7, ..RunState::default() };
    state.tasks.insert(1, Task { state: State::Merged, ever_merged: true, ..Task::new("senior") });
    state.tasks.insert(2, Task { state: State::Running, tries: 1, job: Some(job(Kind::Work, Some(dir.join("lost.json")), true)), ..Task::new("coder") });
    state.tasks.insert(3, Task { state: State::Running, tries: 1, job: Some(job(Kind::Work, Some(dir.join("ended.json")), true)), ..Task::new("coder") });
    state.tasks.insert(4, Task { state: State::Checking, job: Some(job(Kind::Check, None, false)), ..Task::new("coder") });
    state.tasks.insert(5, Task { state: State::Reviewing, job: Some(job(Kind::Review, None, false)), ..Task::new("coder") });
    let file = dir.join("state.json");
    state.save(&file).unwrap();
    let mut loaded = RunState::load(&file).unwrap();
    assert_eq!(loaded, state);
    for (n, task) in loaded.tasks.iter_mut() {
        task.recover(*n == 5);
    }
    let t = &loaded.tasks;
    assert_eq!((t[&2].job.is_none(), t[&2].tries), (true, 0), "a lost worker starts again and does not count");
    assert!(t[&3].job.is_some(), "a worker that ended while the run was down gives its result");
    assert!(t[&4].job.is_none(), "a check runs again");
    assert!(t[&5].job.is_some(), "a review that still runs is watched again");
}

fn to_senior() -> Handover<'static> {
    Handover { to: "senior", by_worker: "The {ROLE} gave up:\n{TEXT}", by_reviews: "The {ROLE} left findings:\n{TEXT}", too_early: "Not yet. A {ROLE} takes over later." }
}

fn asks() -> Ended {
    Ended { how: How::Handover("Status: handover\n- Needs: the store".into()), why: "its report says handover".into(), ..Ended::default() }
}

fn with_session(role: &str) -> Task {
    Task { state: State::Running, tries: 1, session: Some("session-a".into()), worktree: Some("/w/t".into()), ..Task::new(role) }
}

#[test]
fn a_worker_hands_its_task_over_only_after_the_harness_saw_it_fail() {
    // The harness saw a failed check, a review with findings, or a worker that did not finish.
    let seen: [fn(&mut Task); 3] = [|t| t.check_fixes = 1, |t| t.reviews = 1, |t| t.tries = 2];
    for set in seen {
        let mut task = with_session("coder");
        set(&mut task);
        assert_eq!(task.worker_ended(&asks(), true, Some(&to_senior()), notes()), Effect::Wait);
        assert_eq!((task.role.as_str(), task.state, task.handed_over, task.in_session), ("senior", State::Running, true, false));
        assert_eq!(task.note.as_deref(), Some("The coder gave up:\nStatus: handover\n- Needs: the store"));
        assert_eq!((task.tries, task.check_fixes, task.reviews), (0, 0, REVIEWS - 1), "one new worker, and one review of its change");
    }
    // A first worker that asks at once goes on in its session, and its second request counts.
    let mut early = with_session("coder");
    assert_eq!(early.worker_ended(&asks(), true, Some(&to_senior()), notes()), Effect::Wait);
    assert_eq!((early.role.as_str(), early.state, early.in_session, early.handed_over), ("coder", State::Fix, true, false));
    assert_eq!(early.note.as_deref(), Some("Not yet. A senior takes over later."));
    assert_eq!(early.worker_ended(&asks(), true, Some(&to_senior()), notes()), Effect::Wait);
    assert_eq!((early.role.as_str(), early.handed_over), ("senior", true));
    // A merged task goes on as a fix in its work tree.
    let mut merged = Task { ever_merged: true, reviews: 1, ..with_session("frontend") };
    merged.worker_ended(&asks(), true, Some(&to_senior()), notes());
    assert_eq!((merged.role.as_str(), merged.state), ("senior", State::Fix));
}

#[test]
fn a_handover_that_no_role_can_take_goes_to_the_orchestrator() {
    let ask = |mut task: Task, handover: Option<&Handover>| {
        task.check_fixes = 1;
        let effect = task.worker_ended(&asks(), true, handover, notes());
        (effect, task.state, task.cause, task.role)
    };
    let blocked = |role: &str| (Effect::Escalate, State::Blocked, Some(Cause::Blocked), role.to_string());
    assert_eq!(ask(with_session("coder"), None), blocked("coder"), "no role is set");
    assert_eq!(ask(with_session("senior"), Some(&to_senior())), blocked("senior"), "the task has the role already");
    assert_eq!(ask(Task { handed_over: true, ..with_session("coder") }, Some(&to_senior())), blocked("coder"), "a task is handed over once");
    let nobody = Handover { to: "", ..to_senior() };
    assert_eq!(ask(with_session("coder"), Some(&nobody)), blocked("coder"), "an empty role");
    // A worker that failed to end is not asked what its report says.
    let mut crashed = Task { check_fixes: 1, ..with_session("coder") };
    crashed.worker_ended(&Ended { how: How::Unfinished, ..asks() }, true, Some(&to_senior()), notes());
    assert_eq!((crashed.role.as_str(), crashed.handed_over), ("coder", false));
}

#[test]
fn a_must_fix_after_the_last_review_goes_to_the_role_of_the_handover_once() {
    let findings = "1. must fix: the key ignores the episode (a.kt:3)";
    let reviewed = || Task { state: State::Reviewing, ever_merged: true, reviews: REVIEWS - 1, ..with_session("coder") };
    let mut task = reviewed();
    assert_eq!(task.review_ended(Some(true), findings, false, Some(&to_senior()), notes()), Effect::Wait);
    assert_eq!((task.role.as_str(), task.state, task.in_session, task.handed_over), ("senior", State::Fix, false, true));
    assert_eq!(task.note.as_deref(), Some("The coder left findings:\n1. must fix: the key ignores the episode (a.kt:3)"));
    // The change of the new worker gets one review. It fixes what that review found, also a must
    // fix, in its session, and then its check decides without another review.
    task.state = State::Reviewing;
    task.session = Some("session-senior".into());
    assert_eq!(task.review_ended(Some(true), findings, false, Some(&to_senior()), notes()), Effect::Wait);
    assert_eq!((task.state, task.role.as_str(), task.in_session, task.settled), (State::Fix, "senior", true, true));
    assert_eq!(task.worker_ended(&done(), false, None, notes()), Effect::Merge);
    assert_eq!((task.merge_ended(Ok("c2".into()), true), task.state), (Effect::Final, State::Merged));
    // Without a role for it, and for a task of that role, the orchestrator decides as before.
    let mut alone = reviewed();
    assert_eq!(alone.review_ended(Some(true), findings, false, None, notes()), Effect::Escalate);
    let mut senior = Task { role: "senior".into(), ..reviewed() };
    assert_eq!(senior.review_ended(Some(true), findings, false, Some(&to_senior()), notes()), Effect::Escalate);
    // An earlier round, and a last round with only should fix, stay with the worker.
    let mut first = Task { reviews: 0, ..reviewed() };
    first.review_ended(Some(true), findings, false, Some(&to_senior()), notes());
    assert_eq!((first.role.as_str(), first.in_session), ("coder", true));
    let mut should = reviewed();
    should.review_ended(Some(true), "1. should fix: a name (a.kt:3)", false, Some(&to_senior()), notes());
    assert_eq!((should.role.as_str(), should.settled), ("coder", true));
}

#[test]
fn a_merged_task_that_a_plan_change_reaches_gets_one_more_worker_and_one_review() {
    let mut task = Task { state: State::Merged, ever_merged: true, reviews: REVIEWS, tries: WORKERS, settled: true, merged: Some("c1".into()), ..with_session("coder") };
    task.reopen("The planner changed your task.".into());
    assert_eq!((task.state, task.tries, task.reviews, task.settled), (State::Fix, 0, REVIEWS - 1, false));
    assert_eq!(
        (task.worktree.clone(), task.session.clone(), task.merged.clone(), task.in_session),
        (None, None, None, false),
        "a new worker in a new work tree from the merged work"
    );
    assert_eq!(task.note.as_deref(), Some("The planner changed your task."));
    assert!(task.ever_merged, "its first change stays merged");
    // Its change merges, and a review with a must fix is then the last one.
    assert_eq!(task.worker_ended(&done(), false, None, notes()), Effect::Merge);
    assert_eq!(task.merge_ended(Ok("c2".into()), true), Effect::Wait);
    assert_eq!(task.review_ended(Some(true), "1. must fix: x (a.kt:1)", false, None, notes()), Effect::Escalate);
}

#[test]
fn a_session_without_its_work_tree_gets_no_fix_so_no_worker_starts_uncounted() {
    // Each step that sends findings back to a worker: the check, the review, and the merge of a base.
    type Step = fn(&mut Task) -> Effect;
    let steps: [(&str, Step); 3] = [
        ("check", |task| task.check_ended(CheckEnd::Failed { status: 1 }, "make test", "error: x", notes())),
        ("review", |task| task.review_ended(Some(true), "1. should fix: y", false, None, notes())),
        ("base", |task| task.base_merged("c".into(), vec!["a.rs".into()], "The base wins.", notes())),
    ];
    for (name, step) in steps {
        let mut whole = Task { session: Some("s".into()), worktree: Some("/w".into()), tries: 1, ..Task::new("coder") };
        assert_eq!(step(&mut whole), Effect::Wait, "{name}");
        assert!(whole.in_session && whole.goes_on_in_session(Kind::Fix), "{name}: the session gets the findings");
        // The start of a worker goes on in a session only with its work tree. The step asks the same
        // rule, so it plans a new worker, and the limit of the workers counts that one.
        let mut first = Task { session: Some("s".into()), tries: 1, ..Task::new("coder") };
        assert_eq!(step(&mut first), Effect::Wait, "{name}");
        assert!(!first.in_session && first.raise && !first.goes_on_in_session(Kind::Fix), "{name}: a new worker");
        let mut last = Task { session: Some("s".into()), tries: WORKERS, ..Task::new("coder") };
        assert_eq!(step(&mut last), Effect::Escalate, "{name}: no worker after the last one");
        assert_eq!((last.state, last.tries), (State::Failed, WORKERS), "{name}");
    }
}

#[test]
fn the_events_name_the_state_of_a_check_as_the_run_does() {
    assert_eq!(State::Checking.name(), scratchcrew_worker::events::CHECKING, "the stages read a check from the events by this name");
}
