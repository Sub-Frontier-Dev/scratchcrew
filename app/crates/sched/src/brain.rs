//! The decisions of the scheduler. This part does no network work: it gets events
//! and the current time, and answers which models to load and unload.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use super::config::{Class, Kind, Rules, SchedConfig};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum State {
    Off,
    Loading,
    Ready,
    Unloading,
}

#[derive(Debug, Clone)]
pub struct Spot {
    pub model: String,
    pub node: String,
    pub id: String,
    needs: BTreeMap<String, u64>,
    keep: bool,
    always: bool,
    load_secs: f64,
    job_secs: f64,
    parallel: u32,
    class: Class,
    max_wait: Duration,
    context_window: Option<u32>,
    pub state: State,
    since: Instant,
    last_used: Instant,
    used: bool,
    pub in_flight: u32,
    /// Takes no new requests, so that it becomes free for a model that waited too long.
    draining: bool,
    failed: Option<(Instant, String)>,
}

#[derive(Debug, Clone)]
struct Waiter {
    model: String,
    since: Instant,
}

#[derive(Debug, Clone)]
struct Announced {
    jobs: u32,
    can_wait: bool,
    at: Instant,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StandIn {
    pub model: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Demand {
    pub model: String,
    #[serde(default = "one")]
    pub jobs: u32,
    #[serde(default)]
    pub can_wait: bool,
    #[serde(default)]
    pub stand_ins: Vec<StandIn>,
}

fn one() -> u32 {
    1
}

#[derive(Debug, PartialEq)]
pub struct Answer {
    pub model: Option<String>,
    pub reason: String,
}

struct Plan {
    /// Time of the swap, the swap back and the jobs.
    secs: f64,
    hot: bool,
}

#[derive(Debug, PartialEq, Clone)]
pub struct Swap {
    pub unload: Vec<usize>,
    pub load: usize,
}

#[derive(Debug, PartialEq)]
pub enum Take {
    Go(usize),
    Wait,
    Failed(String),
}

pub struct Brain {
    rules: Rules,
    capacity: BTreeMap<String, BTreeMap<String, u64>>,
    pub spots: Vec<Spot>,
    waiting: BTreeMap<u64, Waiter>,
    /// For each model with a request that gave up: since when it waited, and when it left.
    gave_up: BTreeMap<String, (Instant, Instant)>,
    announced: BTreeMap<String, Announced>,
    next_ticket: u64,
}

/// A client that gave up asks again within this time, if at all.
const ASKS_AGAIN: Duration = Duration::from_secs(120);

fn secs(value: u64) -> Duration {
    Duration::from_secs(value)
}

impl Brain {
    /// The spot at an index of this brain. The list of spots is made once and never gets shorter.
    pub(super) fn spot(&self, at: usize) -> &Spot {
        self.spots.get(at).expect("the index of a spot comes from the list of this brain")
    }

    fn spot_mut(&mut self, at: usize) -> &mut Spot {
        self.spots.get_mut(at).expect("the index of a spot comes from the list of this brain")
    }

    pub fn new(config: &SchedConfig, now: Instant) -> Brain {
        let mut spots = Vec::new();
        for (name, model) in &config.models {
            for place in &model.at {
                let always = config.node(&place.node).kind == Kind::Always;
                spots.push(Spot {
                    model: name.clone(),
                    node: place.node.clone(),
                    id: place.id.clone().unwrap_or_else(|| name.clone()),
                    needs: place.needs.clone(),
                    keep: place.keep,
                    always,
                    load_secs: place.load_secs.unwrap_or(model.load_secs),
                    job_secs: place.job_secs.unwrap_or(model.job_secs),
                    parallel: place.parallel.unwrap_or(model.parallel).max(1),
                    class: model.swap,
                    context_window: place.context_window.or(model.context_window),
                    max_wait: secs(model.max_wait_secs.unwrap_or(match model.swap {
                        Class::Heavy => config.rules.heavy_max_wait_secs,
                        Class::Hot | Class::Normal => config.rules.max_wait_secs,
                    })),
                    state: if always { State::Ready } else { State::Off },
                    since: now,
                    last_used: now,
                    used: false,
                    in_flight: 0,
                    draining: false,
                    failed: None,
                });
            }
        }
        Brain {
            rules: config.rules.clone(),
            capacity: config.nodes.iter().map(|(n, node)| (n.clone(), node.capacity.clone())).collect(),
            spots,
            waiting: BTreeMap::new(),
            gave_up: BTreeMap::new(),
            announced: BTreeMap::new(),
            next_ticket: 0,
        }
    }

    pub fn knows(&self, model: &str) -> bool {
        self.spots.iter().any(|s| s.model == model)
    }

    /// The context size that a request for this model can count on. A request can go to
    /// any of its places, so the smallest one counts.
    pub fn context_window(&self, model: &str) -> Option<u32> {
        self.spots.iter().filter(|s| s.model == model).filter_map(|s| s.context_window).min()
    }

    fn of<'a>(&'a self, model: &'a str) -> impl Iterator<Item = (usize, &'a Spot)> + 'a {
        self.spots.iter().enumerate().filter(move |(_, s)| s.model == model)
    }

    fn queued(&self, model: &str) -> u32 {
        u32::try_from(self.waiting.values().filter(|w| w.model == model).count()).unwrap_or(u32::MAX)
    }

    fn oldest_wait(&self, model: &str, now: Instant) -> Option<Duration> {
        self.waiting.values().filter(|w| w.model == model).map(|w| now.saturating_duration_since(w.since)).max()
    }

    fn free(&self, node: &str, pool: &str, without: &[usize]) -> i128 {
        let have = self.capacity.get(node).and_then(|c| c.get(pool)).copied().unwrap_or(0) as i128;
        let used: i128 = self
            .spots
            .iter()
            .enumerate()
            .filter(|(i, s)| s.node == node && !s.always && s.state != State::Off && !without.contains(i))
            .filter_map(|(_, s)| s.needs.get(pool))
            .map(|n| *n as i128)
            .sum();
        have - used
    }

    fn fits(&self, spot: usize, without: &[usize]) -> bool {
        let s = self.spot(spot);
        s.needs.iter().all(|(pool, need)| self.free(&s.node, pool, without) >= *need as i128)
    }

    fn room(&self, spot: usize, allowed: &[usize]) -> Option<Vec<usize>> {
        let mut chosen = Vec::new();
        for &victim in allowed {
            if self.fits(spot, &chosen) {
                break;
            }
            let target = self.spot(spot);
            let helps = self.spot(victim).needs.iter().any(|(pool, n)| *n > 0 && self.free(&target.node, pool, &chosen) < *target.needs.get(pool).unwrap_or(&0) as i128);
            if helps {
                chosen.push(victim);
            }
        }
        if !self.fits(spot, &chosen) {
            return None;
        }
        for i in (0..chosen.len()).rev() {
            let mut fewer = chosen.clone();
            fewer.remove(i);
            if self.fits(spot, &fewer) {
                chosen = fewer;
            }
        }
        Some(chosen)
    }

    fn victims(&self, spot: usize) -> Vec<usize> {
        let node = &self.spot(spot).node;
        let mut list: Vec<usize> = self.spots.iter().enumerate().filter(|(_, s)| s.node == *node && s.state == State::Ready && !s.keep && !s.always).map(|(i, _)| i).collect();
        // First the lowest class, then those that nobody announced work for, then the cheap
        // ones to load again, then the ones that were idle for the longest time.
        list.sort_by(|&a, &b| {
            let (x, y) = (self.spot(a), self.spot(b));
            x.class
                .cmp(&y.class)
                .then(self.announced.contains_key(&x.model).cmp(&self.announced.contains_key(&y.model)))
                .then(x.load_secs.total_cmp(&y.load_secs))
                .then(x.last_used.cmp(&y.last_used))
        });
        list
    }

    fn swap_plan(&self, model: &str, jobs: u32) -> Option<Plan> {
        let extra = jobs + self.queued(model);
        self.of(model)
            .filter(|(_, s)| s.failed.is_none())
            .filter_map(|(i, s)| {
                let victims = if self.fits(i, &[]) { Vec::new() } else { self.room(i, &self.victims(i))? };
                let victims: Vec<&Spot> = victims.iter().map(|&v| self.spot(v)).collect();
                let busy_wait = victims.iter().filter(|v| v.in_flight > 0).map(|v| v.job_secs).fold(0.0, f64::max);
                // What gets unloaded must be loaded again later. That time counts too.
                let reload: f64 = victims.iter().map(|v| v.load_secs).sum();
                let work = (extra as f64 / s.parallel as f64).ceil() * s.job_secs;
                Some(Plan { secs: busy_wait + s.load_secs + reload + work, hot: s.class == Class::Hot && victims.iter().all(|v| v.class == Class::Hot) })
            })
            // A hot swap needs no comparison, so it wins. Else the fastest place wins.
            .min_by(|a, b| b.hot.cmp(&a.hot).then(a.secs.total_cmp(&b.secs)))
    }

    fn loaded_cost(&self, model: &str, jobs: u32, now: Instant) -> Option<f64> {
        let planned = self.announced.get(model).map_or(0, |a| a.jobs);
        self.of(model)
            .filter(|(_, s)| matches!(s.state, State::Ready | State::Loading) && !s.draining)
            .map(|(_, s)| {
                let eta = match s.state {
                    State::Loading => (s.load_secs - now.saturating_duration_since(s.since).as_secs_f64()).max(0.0),
                    State::Off | State::Ready | State::Unloading => 0.0,
                };
                let ahead = planned.max(s.in_flight + self.queued(model));
                eta + ((jobs + ahead) as f64 / s.parallel as f64).ceil() * s.job_secs
            })
            .min_by(f64::total_cmp)
    }

    pub fn announce(&mut self, demand: &Demand, now: Instant) -> Answer {
        let wanted = demand.model.as_str();
        if !self.knows(wanted) {
            return Answer { model: None, reason: format!("the scheduler does not know the model {wanted}") };
        }
        // A question for the context size only: nothing to load or to remember.
        if demand.jobs == 0 {
            return Answer { model: Some(wanted.to_string()), reason: "only the context size was asked".into() };
        }
        let jobs = demand.jobs;
        let loaded = self.loaded_cost(wanted, jobs, now);
        let (chosen, reason) = if demand.can_wait {
            (wanted.to_string(), "the work can wait for the wanted model".to_string())
        } else if loaded.is_some() {
            (wanted.to_string(), format!("{wanted} is loaded"))
        } else {
            let swap = self.swap_plan(wanted, jobs);
            let best = demand.stand_ins.iter().filter_map(|s| Some((s.model.as_str(), self.loaded_cost(&s.model, jobs, now)?))).min_by(|a, b| a.1.total_cmp(&b.1));
            match (swap, best) {
                (Some(Plan { hot: true, .. }), _) => (wanted.to_string(), format!("{wanted} swaps in hot")),
                (Some(Plan { secs, .. }), Some((name, cost))) if cost * self.rules.stand_in_factor < secs => {
                    (name.to_string(), format!("{name} is loaded: about {cost:.0} s there, about {secs:.0} s with a swap to {wanted} and back"))
                }
                (None, Some((name, _))) => (name.to_string(), format!("{wanted} cannot load now, {name} is loaded")),
                (Some(Plan { secs, .. }), Some((name, cost))) => {
                    (wanted.to_string(), format!("loading {wanted} pays off: about {secs:.0} s with the swap back, against {cost:.0} s on {name}"))
                }
                _ => (wanted.to_string(), format!("{wanted} will load")),
            }
        };
        let entry = self.announced.entry(chosen.clone()).or_insert(Announced { jobs: 0, can_wait: true, at: now });
        entry.jobs = entry.jobs.saturating_add(jobs);
        entry.can_wait &= demand.can_wait;
        entry.at = now;
        Answer { model: Some(chosen), reason }
    }

    pub fn arrive(&mut self, model: &str, now: Instant) -> u64 {
        // A client that gave up and asks again keeps its waiting time. Else a client
        // with a short time limit never waits long enough for a swap.
        let since = match self.gave_up.remove(model) {
            Some((since, left)) if now.saturating_duration_since(left) < ASKS_AGAIN => since,
            _ => now,
        };
        self.next_ticket += 1;
        self.waiting.insert(self.next_ticket, Waiter { model: model.to_string(), since });
        self.next_ticket
    }

    /// The request is gone. It is still queued only if its client gave up.
    pub fn leave(&mut self, ticket: u64, now: Instant) {
        let Some(waiter) = self.waiting.remove(&ticket) else { return };
        let since = self.gave_up.get(&waiter.model).map_or(waiter.since, |(since, _)| waiter.since.min(*since));
        self.gave_up.insert(waiter.model, (since, now));
    }

    pub fn take(&mut self, ticket: u64, now: Instant) -> Take {
        let Some(model) = self.waiting.get(&ticket).map(|w| w.model.clone()) else {
            return Take::Failed("the request is no longer queued".into());
        };
        let ready = self.of(&model).filter(|(_, s)| s.state == State::Ready && !s.draining).min_by_key(|(_, s)| s.in_flight * 1000 / s.parallel).map(|(i, _)| i);
        if let Some(i) = ready {
            self.waiting.remove(&ticket);
            self.gave_up.remove(&model);
            let spot = self.spot_mut(i);
            spot.in_flight += 1;
            spot.used = true;
            spot.last_used = now;
            return Take::Go(i);
        }
        let failures: Vec<&str> = self.of(&model).filter_map(|(_, s)| s.failed.as_ref().map(|f| f.1.as_str())).collect();
        if failures.len() == self.of(&model).count() {
            let text = failures.join(", ");
            self.waiting.remove(&ticket);
            return Take::Failed(format!("{model} did not load: {text}"));
        }
        Take::Wait
    }

    pub fn finished(&mut self, spot: usize, now: Instant) {
        let spot = self.spot_mut(spot);
        spot.in_flight = spot.in_flight.saturating_sub(1);
        spot.last_used = now;
    }

    fn forget(&mut self, now: Instant) {
        let rules = self.rules.clone();
        let spots = &self.spots;
        let waiting = &self.waiting;
        self.announced.retain(|model, a| {
            // While requests wait, the announcement stays: it says whether they can wait.
            if waiting.values().any(|w| w.model == *model) {
                return true;
            }
            if now.saturating_duration_since(a.at) >= secs(rules.demand_ttl_secs) {
                return false;
            }
            // Work counts as done after the model served requests since the announcement
            // and then stayed idle.
            let busy = spots.iter().any(|s| s.model == *model && s.in_flight > 0);
            let last = spots.iter().filter(|s| s.model == *model && s.used && s.last_used >= a.at).map(|s| s.last_used).max();
            busy || last.is_none_or(|t| now.saturating_duration_since(t) < secs(rules.done_after_idle_secs))
        });
        let retry = secs(rules.retry_after_failure_secs);
        for spot in &mut self.spots {
            if spot.failed.as_ref().is_some_and(|(at, _)| now.saturating_duration_since(*at) >= retry) {
                spot.failed = None;
            }
        }
    }

    /// How long a request for `target` waits before it may push out `victim` by time alone.
    /// The more patient of the two models counts.
    fn patience(&self, target: usize, victim: usize, can_wait: bool) -> Duration {
        let base = self.spot(target).max_wait.max(self.spot(victim).max_wait);
        // Work that can wait gets four times as long. The wait always ends before the
        // request gives up.
        let wait = if can_wait { base * 4 } else { base };
        wait.min(secs(self.rules.queue_timeout_secs) * 3 / 4)
    }

    pub fn loading(&self, model: &str) -> bool {
        self.of(model).any(|(_, s)| s.state == State::Loading)
    }

    pub fn wanted(&self, ticket: u64) -> Option<&str> {
        self.waiting.get(&ticket).map(|w| w.model.as_str())
    }

    pub fn pump(&mut self, now: Instant) -> Vec<Swap> {
        self.forget(now);
        for spot in &mut self.spots {
            spot.draining = false;
        }

        let candidates = self.candidates(now);

        let mut swaps = Vec::new();
        let mut blocked = BTreeSet::new();
        for (model, queued, wait, patient) in candidates {
            let urgent = queued > 0;
            let places: Vec<usize> = self.of(&model).filter(|(_, s)| s.state == State::Off && s.failed.is_none() && !blocked.contains(&s.node)).map(|(i, _)| i).collect();
            // A free place needs no unload. Announced work may use it before requests arrive.
            if let Some(&i) = places.iter().find(|&&i| self.fits(i, &[])) {
                swaps.push(self.start(Swap { unload: Vec::new(), load: i }, now));
                continue;
            }
            if !urgent {
                continue;
            }
            let plan = places.iter().find_map(|&i| self.swap_into(i, wait, patient, now));
            if let Some(swap) = plan {
                swaps.push(self.start(swap, now));
            } else {
                // A request waited too long. Close the door of one node, so that its busy
                // models run empty.
                let overdue = |i: usize| {
                    let victims = self.victims(i).into_iter().filter(|&v| wait >= self.patience(i, v, patient));
                    self.room(i, &victims.collect::<Vec<_>>())
                };
                if let Some((i, victims)) = places.iter().find_map(|&i| Some((i, overdue(i)?))) {
                    for v in victims {
                        self.spot_mut(v).draining = true;
                    }
                    blocked.insert(self.spot(i).node.clone());
                }
            }
        }
        swaps
    }

    /// The models that wait for a place and have none that is ready or loads, the most pressing first.
    fn candidates(&self, now: Instant) -> Vec<(String, u32, Duration, bool)> {
        let names: BTreeSet<String> = self.waiting.values().map(|w| w.model.clone()).chain(self.announced.keys().cloned()).collect();
        let mut candidates: Vec<(String, u32, Duration, bool)> = names
            .into_iter()
            .filter(|m| !self.of(m).any(|(_, s)| matches!(s.state, State::Ready | State::Loading)))
            .map(|m| {
                let queued = self.queued(&m);
                let wait = self.oldest_wait(&m, now).unwrap_or_default();
                let patient = self.announced.get(&m).is_some_and(|a| a.can_wait);
                (m, queued, wait, patient)
            })
            .collect();
        // Real requests first, then the ones that waited too long, then urgent work,
        // then the model with the most work.
        candidates.sort_by(|a, b| {
            let key = |c: &(String, u32, Duration, bool)| {
                let planned = self.announced.get(&c.0).map_or(0, |x| x.jobs);
                let overdue = self.of(&c.0).any(|(i, _)| c.2 >= self.patience(i, i, c.3));
                (c.1 > 0, c.1 > 0 && overdue, !c.3, c.1.max(planned), c.2)
            };
            key(b).cmp(&key(a))
        });
        candidates
    }

    /// The swap that loads the model of place `i`, with the models that may leave their places for it now.
    fn swap_into(&self, i: usize, wait: Duration, patient: bool, now: Instant) -> Option<Swap> {
        let allowed: Vec<usize> = self
            .victims(i)
            .into_iter()
            .filter(|&v| {
                let s = self.spot(v);
                if s.in_flight > 0 {
                    return false;
                }
                if wait >= self.patience(i, v, patient) {
                    return true;
                }
                let rested =
                    now.saturating_duration_since(s.last_used) >= secs(self.rules.idle_grace_secs) && now.saturating_duration_since(s.since) >= secs(self.rules.min_stay_secs);
                let heavy = self.spot(i).class.max(s.class) == Class::Heavy;
                let wanted = self.queued(&s.model) > 0 || ((patient || heavy) && self.announced.contains_key(&s.model));
                rested && !wanted
            })
            .collect();
        self.room(i, &allowed).map(|unload| Swap { unload, load: i })
    }

    fn start(&mut self, swap: Swap, now: Instant) -> Swap {
        for &v in &swap.unload {
            self.spot_mut(v).state = State::Unloading;
            self.spot_mut(v).since = now;
        }
        self.spot_mut(swap.load).state = State::Loading;
        self.spot_mut(swap.load).since = now;
        swap
    }

    pub fn unloaded(&mut self, spot: usize, ok: bool, now: Instant) {
        let s = self.spot_mut(spot);
        s.state = if ok { State::Off } else { State::Ready };
        s.since = now;
        s.used = false;
    }

    pub fn loaded(&mut self, spot: usize, result: Result<Duration, String>, now: Instant) {
        let s = self.spot_mut(spot);
        s.since = now;
        s.used = false;
        match result {
            Ok(took) => {
                s.state = State::Ready;
                s.last_used = now;
                // Learn the real load time, and keep some memory of earlier loads.
                s.load_secs = (s.load_secs + took.as_secs_f64()) / 2.0;
            }
            Err(reason) => {
                s.state = State::Off;
                s.failed = Some((now, reason));
            }
        }
    }

    /// Take over what a node reports, for loads and unloads that others caused.
    /// `asked` is the time of the question: newer changes are not overwritten.
    pub fn observe(&mut self, node: &str, ready: &BTreeSet<String>, asked: Instant, now: Instant) {
        for s in self.spots.iter_mut().filter(|s| s.node == node && !s.always && s.since <= asked) {
            let there = ready.contains(&s.id);
            match s.state {
                State::Off if there => {
                    s.state = State::Ready;
                    s.since = now;
                    s.last_used = now;
                }
                State::Ready if !there && s.in_flight == 0 => {
                    s.state = State::Off;
                    s.since = now;
                    s.used = false;
                }
                State::Off | State::Loading | State::Ready | State::Unloading => {}
            }
        }
    }

    pub fn status(&self, now: Instant) -> Value {
        let spots: Vec<Value> = self
            .spots
            .iter()
            .map(|s| {
                json!({"model": s.model, "node": s.node, "id": s.id,
                    "state": format!("{:?}", s.state).to_lowercase(),
                    "seconds_in_state": now.saturating_duration_since(s.since).as_secs(),
                    "in_flight": s.in_flight, "queued": self.queued(&s.model),
                    "load_secs": s.load_secs.round(),
                    "swap": format!("{:?}", s.class).to_lowercase(),
                    "failed": s.failed.as_ref().map(|f| &f.1)})
            })
            .collect();
        let announced: Vec<Value> = self.announced.iter().map(|(m, a)| json!({"model": m, "jobs": a.jobs, "can_wait": a.can_wait})).collect();
        json!({"spots": spots, "announced": announced})
    }
}
