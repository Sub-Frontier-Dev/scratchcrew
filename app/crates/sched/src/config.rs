//! Settings of the scheduler, from `scheduler.toml`.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SchedConfig {
    pub listen: String,
    pub token_env: String,
    pub rules: Rules,
    pub nodes: BTreeMap<String, Node>,
    pub models: BTreeMap<String, Model>,
}

/// The numbers that steer the decisions. All times are in seconds.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rules {
    /// A model stays at least this long without a request before it can be unloaded.
    /// Agents pause between requests while their tools run.
    pub idle_grace_secs: u64,
    /// A model stays loaded at least this long, so that two models do not swap all the time.
    pub min_stay_secs: u64,
    /// After this wait, a request goes first, even if other models stay busy.
    pub max_wait_secs: u64,
    /// The same wait for a swap that loads or unloads a `heavy` model.
    pub heavy_max_wait_secs: u64,
    pub demand_ttl_secs: u64,
    /// An announced job count ends after the model was used and then idle this long.
    pub done_after_idle_secs: u64,
    /// Above 1.0, the wanted model is preferred over a loaded stand-in.
    pub stand_in_factor: f64,
    pub queue_timeout_secs: u64,
    pub load_timeout_secs: u64,
    pub retry_after_failure_secs: u64,
    pub poll_secs: u64,
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            idle_grace_secs: 20,
            min_stay_secs: 60,
            max_wait_secs: 300,
            heavy_max_wait_secs: 900,
            demand_ttl_secs: 900,
            done_after_idle_secs: 120,
            stand_in_factor: 1.0,
            queue_timeout_secs: 1800,
            load_timeout_secs: 900,
            retry_after_failure_secs: 30,
            poll_secs: 5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// A llama-swap instance. The scheduler loads and unloads models there.
    LlamaSwap,
    /// Any OpenAI-compatible address whose models are always ready.
    Always,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub kind: Kind,
    /// Address without `/v1`, for example `http://127.0.0.1:9292`.
    pub url: String,
    #[serde(default)]
    pub api_key_env: String,
    /// What the node offers, in your own units, for example `vram_mb = 16000`.
    #[serde(default)]
    pub capacity: BTreeMap<String, u64>,
}

/// How costly it is to swap a model. A swap counts as the highest class that it touches.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Class {
    Hot,
    #[default]
    Normal,
    /// Costly: also wait until the models in the way have no announced work left.
    Heavy,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    #[serde(default)]
    pub swap: Class,
    /// Longest wait of a swap that touches this model. Default: from the rules, by class.
    pub max_wait_secs: Option<u64>,
    /// First guess of the load time. The scheduler measures the real time.
    #[serde(default = "sixty")]
    pub load_secs: f64,
    #[serde(default = "two_minutes")]
    pub job_secs: f64,
    #[serde(default = "one")]
    pub parallel: u32,
    /// Context size that one request gets. The scheduler tells it to `scratchcrew`.
    pub context_window: Option<u32>,
    pub at: Vec<Place>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    pub node: String,
    /// Name of the model on that node. Default: the model name.
    pub id: Option<String>,
    #[serde(default)]
    pub needs: BTreeMap<String, u64>,
    #[serde(default)]
    pub keep: bool,
    pub load_secs: Option<f64>,
    pub job_secs: Option<f64>,
    pub parallel: Option<u32>,
    pub context_window: Option<u32>,
}

fn sixty() -> f64 {
    60.0
}
fn two_minutes() -> f64 {
    120.0
}
fn one() -> u32 {
    1
}

impl Default for SchedConfig {
    fn default() -> Self {
        SchedConfig { listen: "127.0.0.1:8900".into(), token_env: String::new(), rules: Rules::default(), nodes: BTreeMap::new(), models: BTreeMap::new() }
    }
}

impl SchedConfig {
    /// The node of a name that a place of a model gave. `check` refuses a place at a node that the config does not have.
    pub fn node(&self, name: &str) -> &Node {
        self.nodes.get(name).expect("check holds each place to a node of the config")
    }

    pub fn load(path: &Path) -> Result<SchedConfig> {
        let text = std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("bad {}", path.display()))
    }

    pub fn parse(text: &str) -> Result<SchedConfig> {
        let config: SchedConfig = toml::from_str(text)?;
        config.check()?;
        Ok(config)
    }

    fn check(&self) -> Result<()> {
        ensure!(!self.models.is_empty(), "no [models.NAME] table");
        for (name, model) in &self.models {
            ensure!(!model.at.is_empty(), "model {name} has no place");
            ensure!(model.parallel > 0, "model {name}: parallel must be 1 or more");
            for place in &model.at {
                let Some(node) = self.nodes.get(&place.node) else {
                    bail!("model {name} names the unknown node {}", place.node);
                };
                if node.kind == Kind::Always {
                    continue;
                }
                for (pool, need) in &place.needs {
                    let Some(have) = node.capacity.get(pool) else {
                        bail!("model {name} needs {pool}, but node {} has no such capacity", place.node);
                    };
                    let kept: u64 = self
                        .models
                        .iter()
                        .filter(|(other, _)| *other != name)
                        .flat_map(|(_, m)| &m.at)
                        .filter(|p| p.keep && p.node == place.node)
                        .filter_map(|p| p.needs.get(pool))
                        .sum();
                    ensure!(need + kept <= *have, "model {name} can never load on node {}: it needs {need} {pool}, kept models use {kept} of {have}", place.node);
                }
            }
        }
        Ok(())
    }
}
