//! Which queued jobs of `scratchcrew run` start now. The rule: the queue in its order, the cap of each
//! role, the cap of all workers, the most check commands at once, and the jobs that the free memory
//! admits. It decides only, with no effect, so that a table test reaches each case.

use std::collections::HashMap;

use super::state::Kind;

#[derive(Debug, Clone, PartialEq)]
pub struct Queued {
    pub task: u64,
    pub kind: Kind,
    pub role: String,
    /// The order of the queue: a lower class starts first, then the job that waits longest, then
    /// a lower task number.
    pub class: u8,
    /// Since when the job waits, in seconds since 1970. A review of a task that merged earlier
    /// starts before the review of a task with a lower number that merged later.
    pub since: f64,
}

#[derive(Debug, Clone, Default)]
pub struct Running {
    pub workers: u32,
    pub checks: u32,
    pub by_role: HashMap<String, u32>,
}

#[derive(Debug, Clone)]
pub struct Limits {
    pub jobs: u32,
    pub checks: u32,
    pub roles: HashMap<String, u32>,
    /// New jobs that the free memory admits now, checks included.
    pub memory: usize,
}

pub fn choose(mut queue: Vec<Queued>, mut running: Running, limits: &Limits) -> Vec<Queued> {
    queue.sort_by(|a, b| a.class.cmp(&b.class).then(a.since.total_cmp(&b.since)).then(a.task.cmp(&b.task)));
    let mut chosen = Vec::new();
    for job in queue {
        if chosen.len() >= limits.memory {
            break;
        }
        if job.kind == Kind::Check {
            if running.checks < limits.checks.max(1) {
                running.checks += 1;
                chosen.push(job);
            }
            continue;
        }
        let cap = limits.roles.get(&job.role).copied().unwrap_or(limits.jobs).clamp(1, limits.jobs.max(1));
        let now = running.by_role.entry(job.role.clone()).or_default();
        if running.workers < limits.jobs.max(1) && *now < cap {
            *now += 1;
            running.workers += 1;
            chosen.push(job);
        }
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(task: u64, kind: Kind, role: &str, class: u8) -> Queued {
        Queued { task, kind, role: role.into(), class, since: 0.0 }
    }

    #[test]
    fn of_one_class_the_job_that_waits_longest_starts_first() {
        let review = |task: u64, since: f64| Queued { since, ..job(task, Kind::Review, "task-reviewer", 3) };
        let queue = vec![review(19, 300.0), review(24, 100.0), review(18, 200.0)];
        let chosen = choose(queue, Running::default(), &limits(8, 8));
        assert_eq!(tasks(&chosen), vec![24], "the review of the task that merged first");
        let tie = vec![review(9, 50.0), review(4, 50.0)];
        assert_eq!(tasks(&choose(tie, Running::default(), &limits(8, 8))), vec![4], "the same time: the lower number");
    }

    fn limits(jobs: u32, memory: usize) -> Limits {
        Limits { jobs, checks: 1, roles: HashMap::from([("coder".into(), 3), ("task-reviewer".into(), 1)]), memory }
    }

    fn tasks(chosen: &[Queued]) -> Vec<u64> {
        chosen.iter().map(|q| q.task).collect()
    }

    #[test]
    fn jobs_start_in_the_order_of_the_queue_within_each_cap() {
        let queue = vec![
            job(5, Kind::Work, "coder", 2),
            job(2, Kind::Fix, "coder", 1),
            job(3, Kind::Check, "", 0),
            job(4, Kind::Check, "", 0),
            job(6, Kind::Work, "coder", 2),
            job(7, Kind::Work, "coder", 2),
            job(8, Kind::Review, "task-reviewer", 3),
            job(9, Kind::Review, "task-reviewer", 3),
        ];
        assert_eq!(tasks(&choose(queue.clone(), Running::default(), &limits(10, usize::MAX))), [3, 2, 5, 6, 8]);
        assert_eq!(tasks(&choose(queue.clone(), Running::default(), &limits(2, usize::MAX))), [3, 2, 5]);
        let busy = Running { workers: 2, checks: 1, by_role: HashMap::from([("coder".into(), 2)]) };
        assert_eq!(tasks(&choose(queue.clone(), busy, &limits(10, usize::MAX))), [2, 8]);
        // The memory admits two new jobs, checks included, before the scheduler learns the count.
        assert_eq!(tasks(&choose(queue.clone(), Running::default(), &limits(10, 2))), [3, 2]);
        assert!(choose(queue, Running::default(), &limits(10, 0)).is_empty());
    }

    #[test]
    fn a_role_without_a_cap_takes_the_cap_of_all_workers() {
        let queue: Vec<Queued> = (1..=6).map(|n| job(n, Kind::Work, "senior", 2)).collect();
        assert_eq!(choose(queue, Running::default(), &limits(4, usize::MAX)).len(), 4);
    }
}
