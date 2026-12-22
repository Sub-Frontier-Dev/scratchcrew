//! The memory that scratchcrew may use: that of the computer from /proc/meminfo, or less where a cgroup
//! above scratchcrew limits it, with the free swap and the memory pressure. It also owns the rule of
//! `scratchcrew run` for the jobs that it starts: as many as the free memory and a share of the free swap
//! hold, each at the typical memory of the jobs of its group, and none while the pressure is high.
//! A group is the roles whose jobs are measured together. The rule fails closed: without a reading
//! of the free memory, no job starts while another runs.

use std::path::Path;
use std::time::Duration;

/// The share of the total memory in percent that `scratchcrew run` keeps free when no setting names it.
const FREE_SHARE: u64 = 10;

fn field_mb(meminfo: &str, name: &str) -> Option<u64> {
    crate::procs::kb_field(meminfo, name).map(|kb| kb / 1024)
}

pub(crate) fn total_mb(meminfo: &str) -> Option<u64> {
    field_mb(meminfo, "MemTotal")
}

pub(crate) fn available_mb(meminfo: &str) -> Option<u64> {
    field_mb(meminfo, "MemAvailable")
}

/// The free memory in MB that `scratchcrew run` keeps: the setting, or a share of the total memory. None
/// without both. 0 turns the rule off.
pub(crate) fn min_free_mb(setting: Option<u64>, total: Option<u64>) -> Option<u64> {
    setting.or_else(|| total.map(|mb| mb * FREE_SHARE / 100))
}

/// The memory of a new job in MB until a job of its group shows its memory, without the setting
/// `job_start_mb`: a worker with its harness. What a build needs differs much between projects, so
/// the run measures it and does not guess.
const JOB_START_MB: u64 = 256;
/// The least memory in MB that a new job counts with when it comes from measured jobs. Jobs that
/// have not built yet look small, and they still build later.
const JOB_MIN_MB: u64 = 256;
/// The most memory in MB that a new job counts with when it comes from measured jobs, so that a
/// few large jobs do not hold all new jobs back. The free memory and `min_free_mb` still guard.
const JOB_MAX_MB: u64 = 8192;
/// How long a new job counts with at least the estimate of a job. Its builds grow only after its
/// start, so its own memory does not show its need yet. A job measures only after this time.
const RAMP: Duration = Duration::from_secs(300);
const SWAP_SHARE: u64 = 50;
/// The memory pressure (PSI, avg10) at which no new job starts without the setting
/// `max_memory_pressure`: the share of time in percent in which some processes waited for memory.
/// A third of it counts for the time in which all of them waited. A busy computer that swaps to
/// zram stays well below it.
const MOST_PRESSURE: f64 = 30.0;
pub(crate) const ENDED: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Free {
    pub free: u64,
    pub keep: u64,
    pub swap: u64,
    pub pressure: Option<Pressure>,
}

/// The free memory, the free swap, the memory that `scratchcrew run` keeps and the memory pressure. None
/// if meminfo does not give the free and the total memory.
pub(crate) fn memory(setting: Option<u64>) -> Option<Free> {
    let own = own_memory()?;
    Some(Free { free: own.available_mb, keep: min_free_mb(setting, Some(own.total_mb))?, swap: own.swap_mb, pressure: own.pressure })
}

/// The memory pressure of the kernel (PSI): the share of the last 10 seconds in percent in which
/// some processes, or all of them, waited for memory.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Pressure {
    pub some: f64,
    pub full: f64,
}

impl Pressure {
    fn parse(text: &str) -> Option<Pressure> {
        let avg10 = |kind: &str| {
            let line = text.lines().find(|l| l.starts_with(kind))?;
            line.split_whitespace().find_map(|f| f.strip_prefix("avg10="))?.parse::<f64>().ok()
        };
        Some(Pressure { some: avg10("some")?, full: avg10("full")? })
    }

    /// Too high for a new job to start, at the setting `most` or its default. 0 turns it off.
    pub(crate) fn high(&self, most: Option<f64>) -> bool {
        let most = most.unwrap_or(MOST_PRESSURE);
        most > 0.0 && (self.some > most || self.full > most / 3.0)
    }
}

/// The total and the free memory and the free swap in MB of one place: the computer, or a cgroup
/// with a limit, and its memory pressure.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Memory {
    pub total_mb: u64,
    pub available_mb: u64,
    pub swap_mb: u64,
    pub pressure: Option<Pressure>,
}

impl Memory {
    /// This memory, bounded by a cgroup limit if there is one. The other programs of the computer
    /// use memory outside the limit, so under a limit they do not count as used, and the pressure
    /// of the cgroup counts.
    fn within(self, limit: Option<Memory>) -> Memory {
        match limit {
            Some(l) => Memory {
                total_mb: self.total_mb.min(l.total_mb),
                available_mb: self.available_mb.min(l.available_mb),
                swap_mb: self.swap_mb.min(l.swap_mb),
                pressure: l.pressure.or(self.pressure),
            },
            None => self,
        }
    }
}

pub(crate) fn own_memory() -> Option<Memory> {
    let meminfo = crate::procs::meminfo()?;
    let swap_mb = field_mb(&meminfo, "SwapFree").unwrap_or(0);
    let pressure = std::fs::read_to_string("/proc/pressure/memory").ok().as_deref().and_then(Pressure::parse);
    let computer = Memory { total_mb: total_mb(&meminfo)?, available_mb: available_mb(&meminfo)?, swap_mb, pressure };
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").ok();
    Some(computer.within(cgroup.as_deref().and_then(|text| cgroup_limit(Path::new("/sys/fs/cgroup"), text))))
}

/// The tightest memory limit of the cgroup v2 of a process and of each cgroup above it, below
/// `root`: the limit in MB, and what is free under it in MB, without the page cache that the kernel
/// drops when it needs the memory. None without a limit, and for cgroup v1.
fn cgroup_limit(root: &Path, cgroup: &str) -> Option<Memory> {
    let own = cgroup.lines().find_map(|line| line.strip_prefix("0::"))?;
    let start = root.join(own.trim().trim_start_matches('/'));
    start.ancestors().take_while(|folder| folder.starts_with(root)).filter_map(limit_of).min_by_key(|m| m.available_mb)
}

fn limit_of(folder: &Path) -> Option<Memory> {
    const MB: u64 = 1024 * 1024;
    let number = |file: &str| std::fs::read_to_string(folder.join(file)).ok()?.trim().parse::<u64>().ok();
    let max = number("memory.max")?;
    let current = number("memory.current")?;
    let stat = std::fs::read_to_string(folder.join("memory.stat")).unwrap_or_default();
    let cache = stat.lines().find_map(|l| l.strip_prefix("inactive_file ")).and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0);
    // A cgroup without a swap limit leaves the swap of the computer.
    let swap_mb = number("memory.swap.max").map_or(u64::MAX, |max| max.saturating_sub(number("memory.swap.current").unwrap_or(0)) / MB);
    let pressure = std::fs::read_to_string(folder.join("memory.pressure")).ok().as_deref().and_then(Pressure::parse);
    Some(Memory { total_mb: max / MB, available_mb: max.saturating_sub(current.saturating_sub(cache)) / MB, swap_mb, pressure })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct JobMemory {
    pub age: Duration,
    pub now_mb: u64,
    pub peak_mb: u64,
    /// The place of its group in `Reading::groups`.
    pub group: usize,
}

/// The roles whose jobs are measured together.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Group {
    /// Its jobs only read and run no build of their own, such as a review. The settings
    /// `job_memory_mb` and `job_start_mb` are for jobs with a build and not for it.
    pub reads: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Basis {
    Setting,
    /// The typical memory of the jobs of the group: the median of the running jobs past the ramp,
    /// else of the peaks of the jobs that ended.
    Measured,
    /// No job of the group showed its memory yet: the setting `job_start_mb`, or `JOB_START_MB`.
    Default,
}

impl std::fmt::Display for Basis {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Basis::Setting => "setting [run] job_memory_mb",
            Basis::Measured => "measured on such jobs of this run",
            Basis::Default => "until such a job of this run shows its memory",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Estimate {
    pub mb: u64,
    pub basis: Basis,
}

/// The memory of a new job of one group: `fixed`, the setting for it, or the typical memory of the
/// jobs of the group, which `running` and `ended` hold, or `start` before one of them shows it. That is the median of the running jobs past the ramp,
/// each with `share`, its part of the memory outside the processes of all jobs, else the median of
/// the peaks of the jobs that ended. A peak of one job is short, and the swap and the memory
/// pressure take it, so it does not hold back all new jobs. The young jobs do not count, because
/// they look small.
fn estimate(fixed: Option<u64>, running: &[JobMemory], ended: &[u64], share: u64, start: u64) -> Estimate {
    if let Some(mb) = fixed {
        return Estimate { mb, basis: Basis::Setting };
    }
    let now: Vec<u64> = running.iter().filter(|j| j.age >= RAMP).map(|j| j.now_mb + share).collect();
    let sizes = if now.is_empty() { ended.to_vec() } else { now };
    match median(sizes) {
        Some(mb) => Estimate { mb: mb.clamp(JOB_MIN_MB, JOB_MAX_MB), basis: Basis::Measured },
        None => Estimate { mb: start, basis: Basis::Default },
    }
}

fn median(mut values: Vec<u64>) -> Option<u64> {
    values.sort_unstable();
    values.get(values.len() / 2).copied()
}

/// The memory in MB that the running jobs use outside their processes, such as a container that a
/// service runs for them: what the free memory lost since the last time when no job ran, less the
/// memory of their processes. 0 without such a time, as after a resume while jobs run.
fn outside_mb(idle_free: Option<u64>, free: u64, running: &[JobMemory]) -> u64 {
    let processes: u64 = running.iter().map(|j| j.now_mb).sum();
    idle_free.map_or(0, |idle| idle.saturating_sub(free).saturating_sub(processes))
}

/// The memory in MB that new jobs may take: the free memory and a share of the free swap above what
/// `scratchcrew run` keeps, less `growth`, what the young jobs still grow up to their estimates. 0
/// while the memory pressure is high.
fn room_mb(now: &Free, growth: u64, most_pressure: Option<f64>) -> u64 {
    if now.pressure.is_some_and(|p| p.high(most_pressure)) {
        return 0;
    }
    let room = now.free.saturating_add(now.swap.saturating_mul(SWAP_SHARE) / 100);
    room.saturating_sub(now.keep).saturating_sub(growth)
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Reading<'a> {
    pub min_free: Option<u64>,
    pub job_memory: Option<u64>,
    /// The setting `job_start_mb`.
    pub job_start: Option<u64>,
    pub most_pressure: Option<f64>,
    /// The free memory, the free swap, the memory to keep and the pressure, or None if
    /// /proc/meminfo did not give them.
    pub memory: Option<Free>,
    pub running: &'a [JobMemory],
    /// The peak of each job that ended, with the place of its group.
    pub ended: &'a [(usize, u64)],
    pub idle_free: Option<u64>,
    pub groups: &'a [Group],
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Room {
    /// A setting of 0 turned the rule off.
    Off,
    /// The free memory could not be read: no new job fits. The admission still starts one job when
    /// none runs, so that a run always goes on.
    Unread,
    /// The free memory and swap hold `mb` of new jobs, each at the estimate of its group, or the
    /// pressure stops them.
    Read { mb: u64, now: Free, estimates: Vec<Estimate> },
}

pub(crate) fn room(reading: &Reading) -> Room {
    if reading.min_free == Some(0) || reading.job_memory == Some(0) {
        return Room::Off;
    }
    let Some(now) = reading.memory else { return Room::Unread };
    if now.keep == 0 {
        return Room::Off;
    }
    let outside = outside_mb(reading.idle_free, now.free, reading.running);
    let share = outside.checked_div(reading.running.len() as u64).unwrap_or(0);
    let of_group = |place: usize, group: &Group| {
        let running: Vec<JobMemory> = reading.running.iter().filter(|j| j.group == place).copied().collect();
        let ended: Vec<u64> = reading.ended.iter().filter(|(group, _)| *group == place).map(|(_, peak)| *peak).collect();
        let (fixed, start) = if group.reads { (None, JOB_START_MB) } else { (reading.job_memory, reading.job_start.unwrap_or(JOB_START_MB)) };
        estimate(fixed, &running, &ended, share, start)
    };
    let estimates: Vec<Estimate> = reading.groups.iter().enumerate().map(|(place, group)| of_group(place, group)).collect();
    let grows = |job: &JobMemory| estimates.get(job.group).map_or(0, |estimate| estimate.mb.saturating_sub(job.now_mb));
    let growth: u64 = reading.running.iter().filter(|j| j.age < RAMP).map(grows).sum();
    Room::Read { mb: room_mb(&now, growth, reading.most_pressure), now, estimates }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    fn job(minutes: u64, now_mb: u64, peak_mb: u64) -> JobMemory {
        JobMemory { age: MINUTE * minutes as u32, now_mb, peak_mb, group: 0 }
    }

    fn measured(mb: u64) -> Estimate {
        Estimate { mb, basis: Basis::Measured }
    }

    #[test]
    fn a_cgroup_with_a_memory_limit_bounds_the_memory_of_scratchcrew() {
        let root = std::env::temp_dir().join(format!("scratchcrew-cgroup-{}", crate::config::random_hex(8)));
        let write = |folder: &str, file: &str, text: &str| {
            std::fs::create_dir_all(root.join(folder)).unwrap();
            std::fs::write(root.join(folder).join(file), text).unwrap();
        };
        // A container of 10 GiB with 2.25 GiB in use, 1 GiB of it page cache that the kernel can
        // drop, and scratchcrew in a scope without a limit of its own below it.
        write("", "memory.max", "10737418240\n");
        write("", "memory.current", "2415919104\n");
        write("", "memory.stat", "anon 1000\ninactive_file 1073741824\nactive_file 5\n");
        write("init.scope", "memory.max", "max\n");
        write("init.scope", "memory.current", "1000\n");
        let numbers = |m: Option<Memory>| m.map(|m| (m.total_mb, m.available_mb, m.swap_mb));
        assert_eq!(numbers(cgroup_limit(&root, "0::/init.scope\n")), Some((10240, 10240 - 1280, u64::MAX)), "no swap limit of its own");
        write("", "memory.swap.max", "2147483648\n");
        write("", "memory.swap.current", "1073741824\n");
        write("", "memory.pressure", "some avg10=3.00 avg60=1.00 avg300=0.00 total=1\nfull avg10=0.50 avg60=0.00 avg300=0.00 total=1\n");
        let container = cgroup_limit(&root, "0::/init.scope\n").unwrap();
        assert_eq!((container.swap_mb, container.pressure), (1024, Some(Pressure { some: 3.0, full: 0.5 })));
        // A tighter limit further down wins.
        write("init.scope/job", "memory.max", "2147483648\n");
        write("init.scope/job", "memory.current", "1073741824\n");
        write("init.scope/job", "memory.stat", "inactive_file 0\n");
        assert_eq!(numbers(cgroup_limit(&root, "0::/init.scope/job\n")).map(|n| (n.0, n.1)), Some((2048, 1024)));
        // No limit up to the root, cgroup v1, and no answer at all: the memory of the computer counts.
        std::fs::write(root.join("memory.max"), "max\n").unwrap();
        assert_eq!(cgroup_limit(&root, "0::/init.scope\n"), None);
        assert_eq!(cgroup_limit(&root, "4:memory:/user.slice\n"), None);
        assert_eq!(cgroup_limit(&root.join("gone"), "0::/\n"), None);
        // The lower one of the two counts.
        let host = Memory { total_mb: 14_000, available_mb: 3000, swap_mb: 12_000, pressure: Some(Pressure { some: 0.9, full: 0.5 }) };
        let limit = Memory { total_mb: 10240, available_mb: 8960, swap_mb: 1024, pressure: Some(Pressure { some: 0.0, full: 0.0 }) };
        assert_eq!(host.within(Some(limit)), Memory { total_mb: 10240, available_mb: 3000, swap_mb: 1024, pressure: limit.pressure });
        assert_eq!(host.within(None), host);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_memory_is_read_from_meminfo() {
        let text = "MemTotal:       10167296 kB\nMemFree: 1 kB\nMemAvailable:    2097152 kB\n";
        assert_eq!(total_mb(text), Some(9929));
        assert_eq!(available_mb(text), Some(2048));
        assert_eq!(available_mb("MemTotal: 1 kB\n"), None);
    }

    /// How many jobs of `job_mb` fit beside `running`, whose young jobs grow to `job_mb`.
    fn admit_at(now: &Free, job_mb: u64, running: &[JobMemory]) -> u64 {
        let growth: u64 = running.iter().filter(|j| j.age < RAMP).map(|j| job_mb.saturating_sub(j.now_mb)).sum();
        room_mb(now, growth, None) / job_mb
    }

    fn free(free: u64, keep: u64, swap: u64) -> Free {
        Free { free, keep, swap, pressure: Some(Pressure { some: 0.0, full: 0.0 }) }
    }

    const BUILDS: [Group; 1] = [Group { reads: false }];

    fn reading<'a>(memory: Option<Free>, running: &'a [JobMemory]) -> Reading<'a> {
        Reading { min_free: None, job_memory: None, job_start: None, most_pressure: None, memory, running, ended: &[], idle_free: None, groups: &BUILDS }
    }

    #[test]
    fn a_new_job_counts_with_the_typical_memory_of_its_group() {
        let start = JOB_START_MB;
        let default = Estimate { mb: start, basis: Basis::Default };
        assert_eq!(estimate(None, &[], &[], 0, start), default, "no job ran yet");
        assert_eq!(estimate(None, &[job(1, 40, 40), job(2, 900, 900)], &[], 0, start), default, "young jobs do not show their need");
        assert_eq!(estimate(None, &[], &[], 0, 1024), Estimate { mb: 1024, basis: Basis::Default }, "the start of the setting");
        let small = [job(6, 300, 300), job(8, 280, 280), job(20, 400, 400)];
        assert_eq!(estimate(None, &small, &[], 0, start), measured(300), "the median of the running jobs");
        let build = [job(6, 300, 300), job(7, 320, 320), job(9, 3600, 3600)];
        assert_eq!(estimate(None, &build, &[], 0, start), measured(320), "one big build does not set the size of every new job");
        assert_eq!(estimate(None, &[job(6, 10, 12), job(7, 10, 12)], &[], 0, start), measured(JOB_MIN_MB), "idle jobs still build later");
        let mixed: Vec<u64> = std::iter::repeat_n(120, 18).chain([900, 950]).collect();
        assert_eq!(estimate(None, &[], &mixed, 0, start), measured(JOB_MIN_MB), "without running jobs, the median of the ended ones");
        assert_eq!(estimate(None, &[job(9, 9000, 12_000)], &[], 0, start), measured(JOB_MAX_MB));
        assert_eq!(estimate(None, &small, &[], 3000, start), measured(3300), "each job has its share of the memory outside the processes");
        let set = Estimate { mb: 2048, basis: Basis::Setting };
        assert_eq!(estimate(Some(2048), &small, &[100], 0, start), set, "a setting wins");
    }

    #[test]
    fn the_memory_outside_the_processes_is_what_the_free_memory_lost_beyond_them() {
        let running = [job(6, 1000, 1000), job(1, 500, 500)];
        assert_eq!(outside_mb(Some(20_000), 14_000, &running), 4500);
        assert_eq!(outside_mb(Some(20_000), 19_000, &running), 0, "shared pages count twice in the processes");
        assert_eq!(outside_mb(None, 14_000, &running), 0, "no time without jobs");
    }

    #[test]
    fn jobs_start_as_far_as_the_free_memory_and_half_the_swap_hold_them() {
        assert_eq!(admit_at(&free(10_000, 1_200, 0), 1_024, &[]), 8);
        assert_eq!(admit_at(&free(10_000, 1_200, 4_096), 1_024, &[]), 10, "half of the free swap counts");
        let young = [job(0, 0, 0); 5];
        assert_eq!(admit_at(&free(10_000, 1_200, 0), 1_024, &young), 3, "jobs that just started count with the estimate");
        let grown = [job(1, 1_024, 1_024), job(2, 2_000, 2_000), job(1, 524, 524)];
        assert_eq!(admit_at(&free(10_000, 1_200, 0), 1_024, &grown), 8, "a young job counts only its growth to the estimate");
        assert_eq!(admit_at(&free(1_000, 1_200, 0), 1_024, &[job(6, 50, 50); 2]), 0, "below the memory to keep, no job fits");
        assert_eq!(room(&reading(Some(free(1_000, 0, 0)), &young)), Room::Off, "nothing to keep turns the rule off");
    }

    #[test]
    fn each_group_counts_with_its_own_jobs() {
        // Two coders with a build, a senior of the same group, and reviews that only read.
        let groups = [Group { reads: false }, Group { reads: true }];
        let review = |minutes, mb| JobMemory { group: 1, ..job(minutes, mb, mb) };
        let running = [job(10, 2_000, 2_400), job(12, 2_200, 2_600), job(8, 1_800, 1_900), review(9, 120), review(1, 40)];
        let given = Reading { groups: &groups, ..reading(Some(free(4_000, 1_024, 0)), &running) };
        let Room::Read { mb, estimates, .. } = room(&given) else { panic!("{:?}", room(&given)) };
        assert_eq!(estimates, [measured(2_000), measured(JOB_MIN_MB)], "a review does not count as a build");
        assert_eq!(mb, 4_000 - 1_024 - (JOB_MIN_MB - 40), "the young review grows only to the size of a review");
        // The peaks of ended jobs stay with their group.
        let ended = [(0, 3_000), (0, 2_800), (1, 300)];
        let fresh = Reading { ended: &ended, groups: &groups, ..reading(Some(free(4_000, 1_024, 0)), &[]) };
        let Room::Read { estimates, .. } = room(&fresh) else { panic!() };
        assert_eq!(estimates, [measured(3_000), measured(300)]);
        // The settings for a job with a build are not for a review, which is measured or starts small.
        let set = Reading { job_memory: Some(2_048), job_start: Some(1_024), ended: &[], ..fresh };
        let Room::Read { estimates, .. } = room(&set) else { panic!() };
        assert_eq!(estimates, [Estimate { mb: 2_048, basis: Basis::Setting }, Estimate { mb: JOB_START_MB, basis: Basis::Default }]);
        let Room::Read { estimates, .. } = room(&Reading { job_memory: None, ..set }) else { panic!() };
        assert_eq!(estimates[0], Estimate { mb: 1_024, basis: Basis::Default }, "the start of the setting until a job shows its memory");
    }

    #[test]
    fn the_pressure_stops_new_jobs_while_swap_takes_a_short_peak() {
        // Eight agents of about 500 MB in a container of 10 GB with 10 GB of swap. One of them
        // builds and grows to 4 GB for a while.
        let mut running = vec![job(10, 500, 500); 7];
        running.push(job(10, 4_000, 4_000));
        let quiet = reading(Some(free(2_000, 1_024, 9_000)), &running);
        let Room::Read { mb, estimates, .. } = room(&quiet) else { panic!("{:?}", room(&quiet)) };
        assert_eq!(estimates, [measured(500)], "the typical job, not the peak");
        assert_eq!(mb, 2_000 + 4_500 - 1_024, "the swap takes the peak");
        // While processes wait for memory, no job fits, whatever the numbers say.
        let busy = Free { pressure: Some(Pressure { some: 45.0, full: 12.0 }), ..free(2_000, 1_024, 9_000) };
        assert!(matches!(room(&Reading { memory: Some(busy), ..quiet }), Room::Read { mb: 0, .. }));
        assert!(Pressure::parse("some avg10=32.50 avg60=1.00 avg300=0.30 total=5\nfull avg10=0.50 avg60=0.10 avg300=0.00 total=2\n").is_some_and(|p| p.high(None)));
        // A busy laptop that swaps to zram: below the brake.
        let busy_laptop = Pressure::parse("some avg10=3.00 avg60=0.34 avg300=0.63 total=6\nfull avg10=2.10 avg60=0.24 avg300=0.57 total=6\n").unwrap();
        assert!(!busy_laptop.high(None));
        assert!(busy_laptop.high(Some(2.0)), "a lower setting");
        assert!(!Pressure { some: 99.0, full: 99.0 }.high(Some(0.0)), "0 turns the brake off");
        assert_eq!(Pressure::parse("garbage"), None);
    }

    #[test]
    fn many_small_jobs_start_where_a_fixed_estimate_of_1024_mb_held_them_back() {
        // 13 GB free in 24 GB, 2401 MB kept, 25 jobs, 10 of them younger than the ramp.
        let mut running = vec![job(2, 30, 40); 10];
        running.extend([job(12, 300, 300); 15]);
        let reading = reading(Some(free(13_000, 2_401, 0)), &running);
        let fixed = Reading { job_memory: Some(1024), ..reading };
        assert!(matches!(room(&fixed), Room::Read { mb, .. } if mb < 1024));
        // 300 MB from the running jobs: 13000 - 2401 - 10 * 270 holds 26 of them.
        assert_eq!(room(&reading), Room::Read { mb: 26 * 300 + 99, now: free(13_000, 2_401, 0), estimates: vec![measured(300)] });
    }

    #[test]
    fn the_rule_fails_closed_without_a_reading_and_a_setting_of_0_turns_it_off() {
        let running = [job(6, 300, 300)];
        let unread = reading(None, &running);
        assert_eq!(room(&unread), Room::Unread);
        assert_eq!(room(&Reading { min_free: Some(0), ..unread }), Room::Off);
        assert_eq!(room(&Reading { job_memory: Some(0), ..unread }), Room::Off);
        let full = Reading { memory: Some(free(3_000, 2_401, 0)), ..unread };
        assert_eq!(room(&full), Room::Read { mb: 599, now: free(3_000, 2_401, 0), estimates: vec![measured(300)] });
        let lost = Reading { idle_free: Some(9_000), ..full };
        let shared = measured(300 + 9_000 - 3_000 - 300);
        assert_eq!(room(&lost), Room::Read { mb: 599, now: free(3_000, 2_401, 0), estimates: vec![shared] }, "a container of the job counts");
    }

    #[test]
    fn the_free_memory_to_keep_is_the_setting_or_a_share() {
        assert_eq!(min_free_mb(Some(3000), Some(16000)), Some(3000));
        assert_eq!(min_free_mb(None, Some(16000)), Some(1600));
        assert_eq!(min_free_mb(Some(0), Some(16000)), Some(0), "0 turns the rule off");
        assert_eq!(min_free_mb(None, None), None, "no total, no rule that lets all jobs start");
    }
}
