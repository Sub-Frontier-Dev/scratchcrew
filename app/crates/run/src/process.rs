//! The processes of the jobs of `scratchcrew run`: whether a job still runs, and how it stops. Each job
//! leads a process group of its own.

use super::*;

pub(super) use scratchcrew_base::procs::start_ticks;

/// True if the job runs: its leader, or another process of its group. A worker leads a group of
/// its own, and its harness or a build can outlive the leader. The one rule for `reap`, `prepare`
/// and `--done`. A job that may run counts as running, so that no second job starts beside it.
pub(super) fn job_runs(job: &Job) -> bool {
    !scratchcrew_base::procs::life(job.pid, job.ticks).gone()
}

pub(super) fn runs(job: Option<&Job>) -> bool {
    job.is_some_and(job_runs)
}

pub(super) fn kill_group(pid: u32) {
    scratchcrew_base::procs::signal_group(pid, scratchcrew_base::procs::Signal::Term);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_whose_process_ended_does_not_run() {
        let mut ended = std::process::Command::new("true").spawn().unwrap();
        let pid = ended.id();
        ended.wait().unwrap();
        let job = |pid, ticks| Job { kind: Kind::Work, pid, ticks, started: 0.0, worker: None, out: "o".into(), err: "e".into(), result: None, new_worker: false, stopped: false };
        assert!(!runs(None));
        assert!(!runs(Some(&job(pid, None))), "the process ended");
        let me = std::process::id();
        assert!(runs(Some(&job(me, start_ticks(me)))));
        assert!(!runs(Some(&job(me, Some(1)))), "the same pid with another start is another process");
        let mut leader = Command::new("sh").args(["-c", "sleep 30 >/dev/null 2>&1 & exit 0"]).process_group(0).spawn().unwrap();
        let group = leader.id();
        leader.wait().unwrap();
        assert!(runs(Some(&job(group, None))), "a process of the group still runs");
        kill_group(group);
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!runs(Some(&job(group, None))), "the whole group ended");
    }
}
