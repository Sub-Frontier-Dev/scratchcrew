//! Properties of `admit` that hold for each queue, each set of running jobs and each set of limits.

use proptest::prelude::*;

use super::*;

const ROLES: [&str; 3] = ["coder", "senior", "task-reviewer"];

fn job() -> impl Strategy<Value = (Kind, Option<String>, Class)> {
    let role = |at: usize| ROLES.get(at).map(|role| (*role).to_string());
    prop_oneof![
        Just((Kind::Check, None, Class::Check)),
        (0..2usize).prop_map(move |at| (Kind::Fix, role(at), Class::Urgent)),
        (0..2usize).prop_map(move |at| (Kind::Work, role(at), Class::Work)),
        any::<bool>().prop_map(move |blocks| (Kind::Review, role(2), if blocks { Class::Urgent } else { Class::Review })),
    ]
}

/// A queue as the run loop builds it: each task at most once.
fn queue() -> impl Strategy<Value = Vec<Queued>> {
    let jobs = proptest::collection::vec((job(), 0..4u32, 0..3000u64), 0..14);
    jobs.prop_map(|jobs| jobs.into_iter().zip(1u64..).map(|(((kind, role, class), since, mb), task)| Queued { task, kind, role, class, since: f64::from(since), mb }).collect())
}

fn running() -> impl Strategy<Value = Running> {
    (proptest::collection::vec(0..3u32, ROLES.len()), 0..3u32).prop_map(|(counts, checks)| Running {
        workers: counts.iter().sum(),
        checks,
        by_role: ROLES.iter().zip(&counts).filter(|(_, count)| **count > 0).map(|(role, count)| ((*role).to_string(), *count)).collect(),
    })
}

fn limits() -> impl Strategy<Value = Limits> {
    let memory = prop_oneof![
        Just(Room::Off),
        Just(Room::Unread),
        (0..6000u64).prop_map(|mb| Room::Read { mb, now: scratchcrew_base::free_memory::Free { free: mb, keep: 0, swap: 0, pressure: None }, estimates: Vec::new() }),
    ];
    let roles = proptest::collection::vec(proptest::option::of(0..5u32), ROLES.len());
    (0..7u32, 0..4u32, roles, memory).prop_map(|(jobs, checks, caps, memory)| Limits {
        jobs,
        checks,
        roles: ROLES.iter().zip(caps).filter_map(|(role, cap)| Some(((*role).to_string(), cap?))).collect(),
        memory,
    })
}

fn room(limits: &Limits) -> u64 {
    match &limits.memory {
        Room::Off => u64::MAX,
        Room::Unread => 0,
        Room::Read { mb, .. } => *mb,
    }
}

fn role_cap(limits: &Limits, role: &str) -> u32 {
    limits.roles.get(role).copied().unwrap_or(limits.jobs).clamp(1, limits.jobs.max(1))
}

proptest! {
    #[test]
    fn the_chosen_jobs_come_from_the_queue_and_none_starts_twice(queue in queue(), running in running(), limits in limits()) {
        let chosen = admit(queue.clone(), running, &limits).jobs;
        let mut tasks: Vec<u64> = chosen.iter().map(|job| job.task).collect();
        tasks.sort_unstable();
        tasks.dedup();
        prop_assert_eq!(tasks.len(), chosen.len());
        prop_assert!(chosen.iter().all(|job| queue.contains(job)));
    }

    #[test]
    fn no_new_job_passes_a_cap(queue in queue(), running in running(), limits in limits()) {
        let chosen = admit(queue, running.clone(), &limits).jobs;
        let checks = chosen.iter().filter(|job| job.role.is_none()).count();
        let workers = chosen.len() - checks;
        prop_assert!(checks == 0 || u64::from(running.checks) + checks as u64 <= u64::from(limits.checks.max(1)));
        prop_assert!(workers == 0 || u64::from(running.workers) + workers as u64 <= u64::from(limits.jobs.max(1)));
        for role in ROLES {
            let new = chosen.iter().filter(|job| job.role.as_deref() == Some(role)).count();
            let before = running.by_role.get(role).copied().unwrap_or(0);
            prop_assert!(new == 0 || u64::from(before) + new as u64 <= u64::from(role_cap(&limits, role)), "{role}");
        }
    }

    #[test]
    fn the_new_jobs_fit_into_the_memory_but_for_the_one_job_of_an_idle_run(queue in queue(), running in running(), limits in limits()) {
        let idle = running.workers + running.checks == 0;
        let chosen = admit(queue, running, &limits).jobs;
        // An idle run starts its first job whatever its size is. That job takes its memory first.
        let free = if idle { 1 } else { 0 };
        let first: u64 = chosen.iter().take(free).map(|job| job.mb).sum();
        let others: u128 = chosen.iter().skip(free).map(|job| u128::from(job.mb)).sum();
        prop_assert!(others <= u128::from(room(&limits).saturating_sub(first)));
    }

    #[test]
    fn an_idle_run_with_a_queue_starts_a_job(queue in queue(), limits in limits()) {
        let admitted = admit(queue.clone(), Running::default(), &limits);
        prop_assert_eq!(admitted.jobs.is_empty(), queue.is_empty());
    }

    #[test]
    fn the_order_in_which_the_queue_is_given_changes_nothing(queue in queue().prop_shuffle(), running in running(), limits in limits()) {
        let mut sorted = queue.clone();
        sorted.sort_by_key(|job| job.task);
        let (given, same) = (admit(queue, running.clone(), &limits), admit(sorted, running, &limits));
        prop_assert_eq!((given.jobs, given.held), (same.jobs, same.held));
    }

    #[test]
    fn a_job_stays_in_the_queue_only_for_the_memory_or_for_a_cap(queue in queue(), running in running(), limits in limits()) {
        let admitted = admit(queue.clone(), running.clone(), &limits);
        let chosen = |role: Option<&str>| admitted.jobs.iter().filter(|job| job.role.as_deref() == role).count() as u64;
        let workers = u64::from(running.workers) + admitted.jobs.iter().filter(|job| job.role.is_some()).count() as u64;
        let left: Vec<&Queued> = queue.iter().filter(|job| !admitted.jobs.contains(job)).collect();
        prop_assert!(!admitted.held || !left.is_empty(), "held names a job that waits for the memory");
        for job in left {
            let full = match job.role.as_deref() {
                None => u64::from(running.checks) + chosen(None) >= u64::from(limits.checks.max(1)),
                Some(role) => workers >= u64::from(limits.jobs.max(1)) || u64::from(running.by_role.get(role).copied().unwrap_or(0)) + chosen(Some(role)) >= u64::from(role_cap(&limits, role)),
            };
            prop_assert!(full || admitted.held, "task {} waits without a reason", job.task);
        }
    }
}
