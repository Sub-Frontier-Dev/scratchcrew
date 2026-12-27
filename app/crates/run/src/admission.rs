//! Which queued jobs of `scratchcrew run` start now. The rule: the queue in its order, the cap of each
//! role, the cap of all workers, the most check commands at once, and the jobs that the free memory
//! admits. It decides only, with no effect, so that a table test reaches each case.

use std::collections::HashMap;

use super::state::Kind;
use scratchcrew_base::free_memory::Room;

/// The order of the queue. An earlier class starts first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Class {
    Check,
    /// A fix, or the review of a task that other tasks wait for: the base, a join, and a task whose
    /// review a waiting task needs before it starts.
    Urgent,
    Work,
    Review,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Queued {
    pub task: u64,
    pub kind: Kind,
    /// The role of the worker. None for a check, which is a command and no worker.
    pub role: Option<String>,
    /// The order of the queue: the class first, then the job that waits longest, then a lower
    /// task number.
    pub class: Class,
    /// Since when the job waits, in seconds since 1970. A review of a task that merged earlier
    /// starts before the review of a task with a lower number that merged later.
    pub since: f64,
    /// The memory in MB that the job counts with: the estimate of its group.
    pub mb: u64,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Running {
    pub workers: u32,
    pub checks: u32,
    pub by_role: HashMap<String, u32>,
}

#[derive(Debug, Clone)]
pub(crate) struct Limits {
    pub jobs: u32,
    pub checks: u32,
    pub roles: HashMap<String, u32>,
    /// The memory that new jobs may take now, checks included.
    pub memory: Room,
}

/// The jobs that start now, and whether a job stays in the queue only because of the memory.
#[derive(Debug, Default)]
pub(crate) struct Admitted {
    pub jobs: Vec<Queued>,
    pub held: bool,
}

#[cfg(test)]
pub(crate) fn choose(queue: Vec<Queued>, running: Running, limits: &Limits) -> Vec<Queued> {
    admit(queue, running, limits).jobs
}

/// A job that does not fit into the memory waits, and a smaller job behind it can start: a review
/// that only reads does not wait for the memory of a build. One job always starts when none runs,
/// so that a run goes on.
pub(crate) fn admit(mut queue: Vec<Queued>, mut running: Running, limits: &Limits) -> Admitted {
    queue.sort_by(|a, b| a.class.cmp(&b.class).then(a.since.total_cmp(&b.since)).then(a.task.cmp(&b.task)));
    let idle = running.workers + running.checks == 0;
    let mut left = match &limits.memory {
        Room::Off => u64::MAX,
        Room::Unread => 0,
        Room::Read { mb, .. } => *mb,
    };
    let mut chosen: Vec<Queued> = Vec::new();
    let mut held = false;
    for job in queue {
        if job.mb > left && !(idle && chosen.is_empty()) {
            held = true;
            continue;
        }
        let before = chosen.len();
        match &job.role {
            None => {
                if running.checks < limits.checks.max(1) {
                    running.checks += 1;
                    chosen.push(job);
                }
            }
            Some(role) => {
                let cap = limits.roles.get(role).copied().unwrap_or(limits.jobs).clamp(1, limits.jobs.max(1));
                let now = running.by_role.entry(role.clone()).or_default();
                if running.workers < limits.jobs.max(1) && *now < cap {
                    *now += 1;
                    running.workers += 1;
                    chosen.push(job);
                }
            }
        }
        if let Some(started) = chosen.get(before) {
            left = left.saturating_sub(started.mb);
        }
    }
    Admitted { jobs: chosen, held }
}

#[cfg(test)]
mod properties;

#[cfg(test)]
mod tests {
    use super::*;

    fn job(task: u64, kind: Kind, role: &str, class: Class) -> Queued {
        Queued { task, kind, role: (kind != Kind::Check).then(|| role.to_string()), class, since: 0.0, mb: 1 }
    }

    #[test]
    fn of_one_class_the_job_that_waits_longest_starts_first() {
        let review = |task: u64, since: f64| Queued { since, ..job(task, Kind::Review, "task-reviewer", Class::Review) };
        let queue = vec![review(19, 300.0), review(24, 100.0), review(18, 200.0)];
        let chosen = choose(queue, Running::default(), &limits(8, 8));
        assert_eq!(tasks(&chosen), vec![24], "the review of the task that merged first");
        let tie = vec![review(9, 50.0), review(4, 50.0)];
        assert_eq!(tasks(&choose(tie, Running::default(), &limits(8, 8))), vec![4], "the same time: the lower number");
    }

    fn read(mb: u64) -> Room {
        Room::Read { mb, now: scratchcrew_base::free_memory::Free { free: mb, keep: 0, swap: 0, pressure: None }, estimates: Vec::new() }
    }

    fn limits(jobs: u32, memory: u64) -> Limits {
        Limits { jobs, checks: 1, roles: HashMap::from([("coder".into(), 3), ("task-reviewer".into(), 1)]), memory: read(memory) }
    }

    fn tasks(chosen: &[Queued]) -> Vec<u64> {
        chosen.iter().map(|q| q.task).collect()
    }

    #[test]
    fn jobs_start_in_the_order_of_the_queue_within_each_cap() {
        let queue = vec![
            job(5, Kind::Work, "coder", Class::Work),
            job(2, Kind::Fix, "coder", Class::Urgent),
            job(3, Kind::Check, "", Class::Check),
            job(4, Kind::Check, "", Class::Check),
            job(6, Kind::Work, "coder", Class::Work),
            job(7, Kind::Work, "coder", Class::Work),
            job(8, Kind::Review, "task-reviewer", Class::Review),
            job(9, Kind::Review, "task-reviewer", Class::Review),
        ];
        assert_eq!(tasks(&choose(queue.clone(), Running::default(), &limits(10, u64::MAX))), [3, 2, 5, 6, 8]);
        assert_eq!(tasks(&choose(queue.clone(), Running::default(), &limits(2, u64::MAX))), [3, 2, 5]);
        let busy = Running { workers: 2, checks: 1, by_role: HashMap::from([("coder".into(), 2)]) };
        assert_eq!(tasks(&choose(queue.clone(), busy, &limits(10, u64::MAX))), [2, 8]);
        // The memory admits two new jobs, checks included, before the scheduler learns the count.
        assert_eq!(tasks(&choose(queue.clone(), Running::default(), &limits(10, 2))), [3, 2]);
        assert_eq!(tasks(&choose(queue.clone(), Running::default(), &limits(10, 0))), [3], "one job starts when none runs, so that a run goes on");
        let one = Running { workers: 1, checks: 0, by_role: HashMap::from([("senior".into(), 1)]) };
        assert!(choose(queue, one, &limits(10, 0)).is_empty());
    }

    #[test]
    fn a_small_job_starts_while_a_job_that_does_not_fit_waits_for_memory() {
        let sized = |task, kind, role, class, mb| Queued { mb, ..job(task, kind, role, class) };
        let queue =
            vec![sized(5, Kind::Work, "coder", Class::Work, 2_000), sized(6, Kind::Work, "coder", Class::Work, 2_000), sized(8, Kind::Review, "task-reviewer", Class::Review, 256)];
        let one = Running { workers: 1, checks: 0, by_role: HashMap::from([("senior".into(), 1)]) };
        let limits = |mb| Limits { memory: read(mb), ..limits(10, 0) };
        let admitted = admit(queue.clone(), one.clone(), &limits(2_500));
        assert_eq!((tasks(&admitted.jobs), admitted.held), (vec![5, 8], true), "the second build waits, the review does not");
        let admitted = admit(queue.clone(), one.clone(), &limits(300));
        assert_eq!((tasks(&admitted.jobs), admitted.held), (vec![8], true));
        let admitted = admit(queue.clone(), one.clone(), &limits(5_000));
        assert_eq!((tasks(&admitted.jobs), admitted.held), (vec![5, 6, 8], false));
        let admitted = admit(queue.clone(), one.clone(), &Limits { memory: Room::Off, ..limits(0) });
        assert_eq!((tasks(&admitted.jobs), admitted.held), (vec![5, 6, 8], false), "the rule is off: no limit");
        let admitted = admit(queue.clone(), one, &Limits { memory: Room::Unread, ..limits(0) });
        assert_eq!((tasks(&admitted.jobs), admitted.held), (vec![], true), "a memory that cannot be read admits nothing while a job runs");
        let admitted = admit(queue.clone(), Running::default(), &Limits { memory: Room::Unread, ..limits(0) });
        assert_eq!((tasks(&admitted.jobs), admitted.held), (vec![5], true), "and one job when none runs");
        // A cap holds a job, not the memory: nothing to say about memory.
        let full = Running { workers: 3, checks: 0, by_role: HashMap::from([("coder".into(), 3), ("task-reviewer".into(), 1)]) };
        let admitted = admit(queue, full, &limits(50_000));
        assert_eq!((tasks(&admitted.jobs), admitted.held), (vec![], false));
    }

    #[test]
    fn a_role_without_a_cap_takes_the_cap_of_all_workers() {
        let queue: Vec<Queued> = (1..=6).map(|n| job(n, Kind::Work, "senior", Class::Work)).collect();
        assert_eq!(choose(queue, Running::default(), &limits(4, u64::MAX)).len(), 4);
    }
}
