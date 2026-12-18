//! The free memory as a limit of `scratchcrew run`: it measures the memory of each running job and asks
//! `free_memory::room` how many more jobs the free memory holds now. The rule itself is in
//! `free_memory`.

use super::*;

use crate::free_memory::{self, JobMemory, Room};

/// What the memory limit remembers between two looks: the peak of each running job, by task and
/// pid, the peaks of the last jobs that ended, and the free memory when no job ran.
#[derive(Debug, Default)]
pub(super) struct Memory {
    peaks: HashMap<(u64, u32), u64>,
    ended: std::collections::VecDeque<u64>,
    idle_free: Option<u64>,
    low: bool,
    /// The summary named a wait for memory already.
    said: bool,
}

impl Runner<'_> {
    pub(super) fn memory_room(&mut self) -> Option<usize> {
        let running = self.measure_jobs();
        let settings = &self.config.run;
        let memory = free_memory::memory(settings.min_free_mb);
        if running.is_empty() {
            self.memory.idle_free = memory.map(|m| m.free).or(self.memory.idle_free);
        }
        let ended: Vec<u64> = self.memory.ended.iter().copied().collect();
        let reading = free_memory::Reading {
            min_free: settings.min_free_mb,
            job_memory: settings.job_memory_mb,
            most_pressure: settings.max_memory_pressure,
            memory,
            running: &running,
            ended: &ended,
            idle_free: self.memory.idle_free,
        };
        let room = free_memory::room(&reading);
        let more = match room {
            Room::Off => usize::MAX,
            Room::Unread { more } | Room::Read { more, .. } => more,
        };
        if more == 0 {
            if !self.memory.low {
                self.say_memory_low(&room);
            }
            self.memory.low = true;
            return None;
        }
        self.memory.low = false;
        Some(more)
    }

    /// Each wait goes to the log. The summary holds the milestones of a run, so it names only the
    /// first wait.
    fn say_memory_low(&mut self, room: &Room) {
        let why = match room {
            Room::Read { now, estimate, .. } => match now.pressure.filter(|p| p.high(self.config.run.max_memory_pressure)) {
                Some(p) => format!("processes wait for memory {:.0}% of the time (all of them {:.0}%), so no new job starts until the pressure falls.", p.some, p.full),
                None => format!(
                    "{} MB free and {} MB of swap, of which half counts. scratchcrew run keeps {} MB (setting [run] min_free_mb) and counts {} MB for each new job ({}). New jobs start when more is free.",
                    now.free, now.swap, now.keep, estimate.mb, estimate.basis
                ),
            },
            Room::Unread { .. } => {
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
        for (n, task) in &self.state.tasks {
            let Some(job) = &task.job else { continue };
            let now_mb = crate::procs::resident_mb(&crate::procs::group_tree(job.pid, &table));
            let peak_mb = self.memory.peaks.get(&(*n, job.pid)).map_or(now_mb, |peak| now_mb.max(*peak));
            peaks.insert((*n, job.pid), peak_mb);
            // A start in the future or no number gives the age 0: a young job counts with the most.
            let age = Duration::try_from_secs_f64(now() - job.started).unwrap_or_default();
            running.push(JobMemory { age, now_mb, peak_mb });
        }
        let old = std::mem::replace(&mut self.memory.peaks, peaks);
        for (key, peak) in old {
            if !self.memory.peaks.contains_key(&key) {
                self.memory.ended.push_back(peak);
            }
        }
        while self.memory.ended.len() > free_memory::ENDED {
            self.memory.ended.pop_front();
        }
        running
    }
}
