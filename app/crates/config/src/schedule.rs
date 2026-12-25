//! Pick the model for a role. The built-in default gives each role the model that
//! the settings name. An external scheduler can answer differently, see
//! `docs/scheduler.md` for the request format.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::roles::Role;

/// The longest pause between two questions, whatever the scheduler asks for.
const MAX_PAUSE: u64 = 60;

#[derive(Debug, Serialize)]
pub struct Demand<'a> {
    pub version: u32,
    pub role: &'a str,
    pub model: &'a str,
    /// The context size that the settings give this role. A wish: the reply can name another.
    pub context_window: u32,
    pub jobs: u32,
    /// True if the work can start later, for example a nightly review.
    pub can_wait: bool,
    pub stand_ins: Vec<StandIn>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StandIn {
    pub role: String,
    pub model: String,
    pub context_window: u32,
}

#[derive(Debug, Default, Deserialize)]
pub struct Reply {
    pub model: Option<String>,
    pub context_window: Option<u32>,
    pub retry_after_secs: Option<u64>,
    pub reason: Option<String>,
}

#[derive(Debug)]
pub struct Choice {
    pub model: String,
    pub limits: Role,
    pub note: Option<String>,
}

pub async fn choose(config: &Config, name: &str, jobs: u32, can_wait: bool) -> Result<Choice> {
    let role = Role::resolve(config, name)?;
    let url = config.llm.scheduler.trim_end_matches('/');
    let own = |note: Option<String>| Choice { model: role.model.clone(), limits: role.clone(), note };
    if url.is_empty() {
        return Ok(own(None));
    }
    let stand_ins = stand_ins(config, &role)?;
    let demand = Demand {
        version: 1,
        role: &role.name,
        model: &role.model,
        context_window: role.context_window,
        jobs: jobs.max(1),
        can_wait,
        stand_ins: stand_ins.iter().map(|r| StandIn { role: r.name.clone(), model: r.model.clone(), context_window: r.context_window }).collect(),
    };
    let (client, token) = (client()?, token(config));
    let mut waited = 0;
    loop {
        let reply = match ask(&client, url, token.as_deref(), &demand).await {
            Ok(reply) => reply,
            // A broken scheduler must not stop the work. The router still knows the model.
            Err(e) => return Ok(own(Some(format!("the scheduler did not answer, so the role keeps its own model: {e:#}")))),
        };
        if let Some(model) = reply.model.filter(|m| !m.trim().is_empty()) {
            let mut limits = fitting(&role, &stand_ins, &model);
            if let Some(size) = reply.context_window.filter(|size| *size > 0) {
                limits.serve_context(size);
            }
            return Ok(Choice { model, limits, note: reply.reason });
        }
        let Some(pause) = reply.retry_after_secs else {
            return Ok(own(Some("the scheduler named no model, so the role keeps its own model".into())));
        };
        let pause = pause.clamp(1, MAX_PAUSE);
        if waited + pause > config.llm.scheduler_wait_secs {
            bail!("the scheduler had no model after {waited} seconds{}", reply.reason.map(|r| format!(": {r}")).unwrap_or_default());
        }
        tokio::time::sleep(Duration::from_secs(pause)).await;
        waited += pause;
    }
}

/// The choice for a model that is already decided, for example one that the caller
/// names, or a helper that is not announced. A scheduler is asked once, only for the
/// context size, so that it loads nothing.
pub async fn given(config: &Config, name: &str, model: &str) -> Result<Choice> {
    let role = Role::resolve(config, name)?;
    let mut choice = Choice { model: model.into(), limits: fitting(&role, &stand_ins(config, &role)?, model), note: None };
    let url = config.llm.scheduler.trim_end_matches('/');
    if url.is_empty() {
        return Ok(choice);
    }
    let demand = Demand { version: 1, role: &role.name, model, context_window: choice.limits.context_window, jobs: 0, can_wait: true, stand_ins: Vec::new() };
    match ask(&client()?, url, token(config).as_deref(), &demand).await {
        Ok(reply) if reply.model.as_deref().is_none_or(|named| named == model) => {
            if let Some(size) = reply.context_window.filter(|size| *size > 0) {
                choice.limits.serve_context(size);
            }
        }
        Ok(_) => {}
        Err(e) => choice.note = Some(format!("the scheduler gave no context size, so the settings count: {e:#}")),
    }
    Ok(choice)
}

fn stand_ins(config: &Config, role: &Role) -> Result<Vec<Role>> {
    role.stand_ins.iter().map(|n| Role::resolve(config, n)).collect()
}

fn fitting(role: &Role, stand_ins: &[Role], model: &str) -> Role {
    std::iter::once(role).chain(stand_ins).find(|r| r.model == model).unwrap_or(role).clone()
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(30)).build()?)
}

fn token(config: &Config) -> Option<String> {
    Some(config.llm.scheduler_token_env.as_str()).filter(|name| !name.is_empty()).and_then(|name| std::env::var(name).ok())
}

async fn ask(client: &reqwest::Client, url: &str, token: Option<&str>, demand: &Demand<'_>) -> Result<Reply> {
    let mut request = client.post(format!("{url}/v1/plan")).json(demand);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.context("request failed")?.error_for_status()?;
    response.json().await.context("unreadable reply")
}
