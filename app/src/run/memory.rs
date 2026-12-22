//! The free memory as a limit of `scratchcrew run`: it measures the memory of each running job and asks
//! `free_memory::room` how many more jobs the free memory holds now. The rule itself is in
//! `free_memory`.

use super::*;

use crate::free_memory::{self, JobMemory, Room};

/// What the memory limit remembers between two looks: the groups of roles, the peak of each
/// running job, by task and pid, with its group, the peaks of the last jobs of each group that
/// ended, and the free memory when no job ran.
#[derive(Debug, Default)]
pub(super) struct Memory {
    groups: Vec<Vec<String>>,
    peaks: HashMap<(u64, u32), (usize, u64)>,
    ended: HashMap<usize, std::collections::VecDeque<u64>>,
    idle_free: Option<u64>,
    low: bool,
    /// The summary named a wait for memory already.
    said: bool,
}

/// The memory that new jobs may take now, and what a job of each group counts with.
#[derive(Debug)]
pub(super) struct MemoryRoom {
    /// None for no limit.
    pub mb: Option<u64>,
    room: Room,
}

impl Runner<'_> {
    /// The place of the group of `role` among the groups: the one of the setting that names it,
    /// else a group of its own.
    pub(super) fn memory_group(&mut self, role: &str) -> usize {
        if self.memory.groups.is_empty() {
            self.memory.groups = self.config.run.memory_groups.clone();
        }
        let groups = &mut self.memory.groups;
        groups.iter().position(|group| group.iter().any(|r| r == role)).unwrap_or_else(|| {
            groups.push(vec![role.to_string()]);
            groups.len() - 1
        })
    }

    /// The role whose memory a job of `kind` of the task `n` shows: a review reads, and each other
    /// job runs the build of the role of the task.
    pub(super) fn memory_role(&self, n: u64, kind: Kind) -> String {
        match kind {
            Kind::Review => REVIEW_ROLE.to_string(),
            Kind::Check | Kind::Work | Kind::Fix => self.state.tasks[&n].role.clone(),
        }
    }

    pub(super) fn memory_room(&mut self) -> MemoryRoom {
        let running = self.measure_jobs();
        // A queued review must find its group, also before the first review ran.
        self.memory_group(REVIEW_ROLE);
        let settings = &self.config.run;
        let memory = free_memory::memory(settings.min_free_mb);
        if running.is_empty() {
            self.memory.idle_free = memory.map(|m| m.free).or(self.memory.idle_free);
        }
        let ended: Vec<(usize, u64)> = self.memory.ended.iter().flat_map(|(group, peaks)| peaks.iter().map(|peak| (*group, *peak))).collect();
        let writes = |group: &Vec<String>| group.iter().any(|role| crate::plan::ROLES.contains(&role.as_str()));
        let groups: Vec<free_memory::Group> = self.memory.groups.iter().map(|group| free_memory::Group { reads: !writes(group) }).collect();
        let reading = free_memory::Reading {
            min_free: settings.min_free_mb,
            job_memory: settings.job_memory_mb,
            job_start: settings.job_start_mb,
            most_pressure: settings.max_memory_pressure,
            memory,
            running: &running,
            ended: &ended,
            idle_free: self.memory.idle_free,
            groups: &groups,
        };
        let room = free_memory::room(&reading);
        let mb = match &room {
            Room::Off => None,
            Room::Unread => Some(0),
            Room::Read { mb, .. } => Some(*mb),
        };
        MemoryRoom { mb, room }
    }

    /// The memory in MB that a new job of `group` counts with.
    pub(super) fn job_mb(&self, room: &MemoryRoom, group: usize) -> u64 {
        match &room.room {
            Room::Read { estimates, .. } => estimates.get(group).map_or(0, |estimate| estimate.mb),
            Room::Off | Room::Unread => 0,
        }
    }

    /// Says once per wait that a job stays in the queue because of the memory: `held`.
    pub(super) fn memory_held(&mut self, held: bool, room: &MemoryRoom) {
        if held && !self.memory.low {
            self.say_memory_low(&room.room);
        }
        self.memory.low = held;
    }

    /// Each wait goes to the log. The summary holds the milestones of a run, so it names only the
    /// first wait.
    fn say_memory_low(&mut self, room: &Room) {
        let why = match room {
            Room::Read { now, estimates, .. } => match now.pressure.filter(|p| p.high(self.config.run.max_memory_pressure)) {
                Some(p) => format!("processes wait for memory {:.0}% of the time (all of them {:.0}%), so no new job starts until the pressure falls.", p.some, p.full),
                None => {
                    let of_group =
                        |(group, estimate): (&Vec<String>, &free_memory::Estimate)| format!("{} MB for a new job of {} ({})", estimate.mb, group.join(", "), estimate.basis);
                    let counts: Vec<String> = self.memory.groups.iter().zip(estimates).map(of_group).collect();
                    format!(
                        "{} MB free and {} MB of swap, of which half counts. scratchcrew run keeps {} MB (setting [run] min_free_mb) and counts {}. A job starts when that much is free.",
                        now.free,
                        now.swap,
                        now.keep,
                        counts.join(", ")
                    )
                }
            },
            Room::Unread => {
                "scratchcrew run cannot read the free memory from /proc/meminfo, so it starts no job while another runs. The setting [run] min_free_mb = 0 turns this limit off."
                    .to_string()
            }
            Room::Off => return,
        };
        self.log(&format!("waiting for memory: {why}"));
        if !self.memory.said {
            let time = crate::clock::utc_time(crate::clock::now_secs());
            self.say(&format!("{time}: waiting for memory: {why} The log names each later wait."));
            self.memory.said = true;
        }
    }

    /// The memory of each running job now, with its peak. A job that ended passes its peak to the
    /// list of ended jobs.
    fn measure_jobs(&mut self) -> Vec<JobMemory> {
        let table = crate::procs::table();
        let mut peaks = HashMap::new();
        let mut running = Vec::new();
        let jobs: Vec<(u64, u32, f64, Kind)> = self.state.tasks.iter().filter_map(|(n, task)| task.job.as_ref().map(|job| (*n, job.pid, job.started, job.kind))).collect();
        for (n, pid, started, kind) in jobs {
            let group = self.memory_group(&self.memory_role(n, kind));
            let now_mb = crate::procs::resident_mb(&crate::procs::group_tree(pid, &table));
            let peak_mb = self.memory.peaks.get(&(n, pid)).map_or(now_mb, |(_, peak)| now_mb.max(*peak));
            peaks.insert((n, pid), (group, peak_mb));
            // A start in the future or no number gives the age 0: a young job counts with the most.
            let age = Duration::try_from_secs_f64(now() - started).unwrap_or_default();
            running.push(JobMemory { age, now_mb, peak_mb, group });
        }
        let old = std::mem::replace(&mut self.memory.peaks, peaks);
        for (key, (group, peak)) in old {
            if !self.memory.peaks.contains_key(&key) {
                let ended = self.memory.ended.entry(group).or_default();
                ended.push_back(peak);
                while ended.len() > free_memory::ENDED {
                    ended.pop_front();
                }
            }
        }
        running
    }
}
