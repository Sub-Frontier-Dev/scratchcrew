//! The models of one worker and its helpers, and the files of its run folder that follow from its
//! role: the models part of the config of crewhand, the skills and the settings of the sandbox.

use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::config::Config;
use crate::prompts::{self, Persona};
use crate::roles::Role;
use crate::run_dir::RunDir;
use crate::schedule::{self, Choice};
use crate::{crewhand, ctl};

/// The worker that needs a model.
pub(super) struct Demand<'a> {
    pub role: &'a str,
    /// The model that the caller names. A scheduler is asked only for its context size.
    pub model: Option<String>,
    /// How many workers of this role are about to start.
    pub jobs: u32,
    pub can_wait: bool,
    /// A second try at a task gets the next higher effort level.
    pub retry: bool,
    /// The session can go on after a wait, such as a check or a review, so a long history is
    /// compacted at the end of the turn (`compact_at_end_tokens` of the role).
    pub resume_later: bool,
}

pub(super) struct Chosen {
    pub hard_limit_minutes: Option<u32>,
    /// The search server answered at the start.
    pub search_answered: bool,
}

/// The model of a role, from the scheduler or the settings.
pub async fn pick(config: &Config, role: &str, jobs: u32, can_wait: bool) -> Result<Choice> {
    Ok(noted(role, schedule::choose(config, role, jobs, can_wait).await?))
}

async fn fixed(config: &Config, role: &str, model: &str) -> Result<Choice> {
    Ok(noted(role, schedule::given(config, role, model).await?))
}

fn noted(role: &str, choice: Choice) -> Choice {
    if let Some(note) = &choice.note {
        eprintln!("{role}: {note}");
    }
    choice
}

struct Models {
    main: Choice,
    helpers: Vec<crewhand::Helper>,
    most: u32,
}

async fn choose(config: &Config, demand: &Demand<'_>, role: &Role) -> Result<Models> {
    let mut main = match &demand.model {
        Some(model) => fixed(config, demand.role, model).await?,
        None => pick(config, demand.role, demand.jobs, demand.can_wait).await?,
    };
    if demand.retry {
        match (main.limits.raise_effort(), &main.limits.effort) {
            (true, Some(level)) => eprintln!("{}: second try with effort {level}", demand.role),
            _ => eprintln!("{}: the settings name no higher effort, so the second try keeps the level", demand.role),
        }
    }
    let (names, most) = role.helpers.clone().unwrap_or_default();
    let mut helpers: Vec<crewhand::Helper> = Vec::new();
    for name in names {
        // Only the usual helper is announced, so that a scheduler loads no model for nothing.
        let choice = if helpers.is_empty() { pick(config, &name, most, false).await? } else { fixed(config, &name, &Role::resolve(config, &name)?.model).await? };
        helpers.push((name, choice));
    }
    Ok(Models { main, helpers, most })
}

/// Links the skills `show` into a folder of the run folder, with stubs for those in `hide`.
fn skills(worker_dir: &Path, run: &RunDir, name: &str, show: &[String], hide: &[String]) -> Result<Option<PathBuf>> {
    if show.is_empty() && hide.is_empty() {
        return Ok(None);
    }
    let dir = run.0.join(name);
    prompts::skill_folder(worker_dir, &dir, show, hide)?;
    Ok(Some(dir))
}

/// Chooses the models of a worker and fills its run folder.
pub(super) async fn prepare(config: &Config, demand: &Demand<'_>, worker_dir: &Path, run: &RunDir) -> Result<Chosen> {
    let role = Role::resolve(config, demand.role)?;
    // The caller sees at once that the search server is stopped, and the worker reads it in its first message.
    let search_answered = ctl::search_answers(config).await;
    if !search_answered {
        eprintln!("warning: the search server at {} does not answer a search, so web_search of this worker fails. Start it with: scratchcrew up", config.searxng_url);
    }
    let models = choose(config, demand, &role).await?;
    let persona = prompts::load(worker_dir, &role.name)?;
    let main_skills = skills(worker_dir, run, "skills", &persona.skills, &[])?;
    let mut loaded: Vec<(Persona, Option<PathBuf>)> = Vec::new();
    for (name, _) in &models.helpers {
        let helper = prompts::load(worker_dir, name)?;
        // A helper sees the skills of the worker too, unless a stub hides them.
        let show: Vec<String> = helper.skills.iter().filter(|s| !persona.skills.contains(s)).cloned().collect();
        let hide: Vec<String> = persona.skills.iter().filter(|s| !helper.skills.contains(s)).cloned().collect();
        let dir = skills(worker_dir, run, &format!("helper-skills-{name}"), &show, &hide)?;
        loaded.push((helper, dir));
    }
    std::fs::write(run.code_tools(), crewhand::code_tools(&persona, &loaded))?;
    let part = crewhand::models(&crewhand::Models {
        config,
        main: &models.main,
        helpers: &models.helpers,
        most: models.most,
        persona: &persona,
        main_skills: main_skills.as_deref(),
        loaded: &loaded,
        planned_minutes: role.time_limit_minutes.unwrap_or(crewhand::PLANNED_MINUTES),
        worker_dir,
        resume_later: demand.resume_later,
    })?;
    crewhand::write(&run.crewhand_models(), &part)?;
    Ok(Chosen { hard_limit_minutes: role.hard_limit_minutes, search_answered })
}
