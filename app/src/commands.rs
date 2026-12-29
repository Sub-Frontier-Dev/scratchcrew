//! The steps of the commands that need the settings of scratchcrew.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use tokio_util::sync::CancellationToken;

use scratchcrew_config::config;
use scratchcrew_config::config::Config;
use scratchcrew_index::index::{self, Indexer};
use scratchcrew_sched::config::SchedConfig;
use scratchcrew_sched::serve::Scheduler;
use scratchcrew_serve as server;
use scratchcrew_worker::take as staging;

use crate::cli::PlanAction;

pub(crate) async fn build_index(config: &Config, args: crate::cli::IndexArgs) -> Result<()> {
    let crate::cli::IndexArgs { path, library, provider, json, source, folder, upgrade, build, build_in, related, docs, for_worker, if_outdated, start } = args;
    let source = source.map(|s| (s, folder, upgrade));
    if !index::enabled() {
        eprintln!("SCRATCHCREW_INDEX=0 turns the code index off, so scratchcrew index builds none");
        return Ok(());
    }
    // The room of a worker that writes sets this. There only the build tool runs, and no graph is made. The hook of
    // the worker starts that build after a command, and no person asks for it.
    let has_graph = std::env::var_os("SCRATCHCREW_NO_GRAPH").is_none();
    let indexer = Arc::new(Indexer { providers_for_workers: for_worker, builds_at_once: build && has_graph, ..scratchcrew_setup::index(config)? });
    if has_graph {
        indexer.require()?;
    }
    let path = path.unwrap_or_else(|| ".".into());
    if docs {
        let tree = index::work_tree(&path)?;
        if library.is_empty() {
            print!("{}", scratchcrew_docs::Docs::of(indexer.clone()).index_docs(&tree).await?);
        }
        for library in &library {
            print!("{}", scratchcrew_docs::Docs::of(indexer.clone()).index_asked(&tree, library).await?);
        }
        return Ok(());
    }
    if related {
        print!("{}", indexer.index_related(&index::work_tree(&path)?).await?);
        return Ok(());
    }
    if let Some((source, folder, upgrade)) = source {
        return index_source(&indexer, &source, folder.as_deref(), upgrade).await;
    }
    let tree = index::work_tree(&path)?;
    // SCRATCHCREW_BUILD=0 keeps the providers from running a build tool, also when the call asks for one.
    let build_in = match (index::build_allowed(), build) {
        (false, _) => None,
        (true, true) => Some(tree.clone()),
        (true, false) => build_in.map(|p| index::work_tree(&p)).transpose()?,
    };
    if !has_graph {
        print!("{}", indexer.resolve(&tree, build_in.as_deref()).await);
        return Ok(());
    }
    if if_outdated && !indexer.is_outdated(&tree).await {
        return Ok(());
    }
    if json {
        return print_outcomes(&library, indexer.build_from(&tree, &library, provider.as_deref(), build_in.as_deref()).await);
    }
    let catalog = match start {
        Some(record) => {
            let (catalog, start) = indexer.start(&tree, build_in.as_deref()).await?;
            std::fs::write(&record, serde_json::to_string(&start)?).with_context(|| format!("cannot write {}", record.display()))?;
            catalog
        }
        None => indexer.build_from(&tree, &library, provider.as_deref(), build_in.as_deref()).await?,
    };
    print!("{}", catalog.text(&scratchcrew_base::prompts::Parts::load(&config.worker_dir, index::Catalog::TEXTS)?));
    if !for_worker {
        eprint!("{}", closed_folders_note(&tree, &indexer.closed_folders(&tree).await));
    }
    Ok(())
}

/// One line for the user on the folders that the index does not have.
fn closed_folders_note(tree: &Path, folders: &[PathBuf]) -> String {
    const MOST: usize = 3;
    let Some(more) = folders.len().checked_sub(1) else { return String::new() };
    let names: Vec<String> = folders.iter().take(MOST).map(|folder| folder.strip_prefix(tree).unwrap_or(folder).display().to_string()).collect();
    let rest = if more >= MOST { format!(" and {} more", folders.len() - MOST) } else { String::new() };
    format!("Not in the index, because you have no right to read them: {}{rest}\n", names.join(", "))
}

/// `scratchcrew index --library NAME --json`.
fn print_outcomes(asked: &[String], built: Result<index::Catalog>) -> Result<()> {
    let outcomes = match built {
        Ok(catalog) => index::asked::Outcomes { libraries: catalog.asked },
        Err(e) => index::asked::Outcomes::of_error(asked, &e),
    };
    println!("{}", serde_json::to_string(&outcomes)?);
    Ok(())
}

/// `scratchcrew index --source`: a public source repository as its own project.
async fn index_source(indexer: &Indexer, source: &str, folder: Option<&str>, upgrade: bool) -> Result<()> {
    if std::env::var_os("SCRATCHCREW_NO_GRAPH").is_some() {
        println!("No graphs are made in this sandbox. Call the code_index tool of the web server with source: {source}");
        return Ok(());
    }
    let home = index::work_tree(".".as_ref()).and_then(|t| index::git_home(&t)).ok();
    print!("{}", indexer.index_source_for(home.as_deref(), source, folder, upgrade).await?);
    Ok(())
}

pub(crate) async fn stop_on_signal(cancel: CancellationToken) {
    use tokio::signal::unix::{SignalKind, signal};
    let Ok(mut term) = signal(SignalKind::terminate()) else { return };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
    cancel.cancel();
}

pub(crate) fn indexer(config: &Config) -> Result<Arc<Indexer>> {
    Ok(Arc::new(scratchcrew_setup::index(config)?))
}

/// The code index of a command line that a person runs: its providers run as they are. A command
/// that scratchcrew runs for workers says so with --for-worker.
pub(crate) fn by_hand(config: &Config) -> Result<Arc<Indexer>> {
    for_worker(config, false)
}

fn for_worker(config: &Config, for_worker: bool) -> Result<Arc<Indexer>> {
    Ok(Arc::new(Indexer { providers_for_workers: for_worker, ..scratchcrew_setup::index(config)? }))
}

pub(crate) async fn take(config: &Config, worktree: &Path) -> Result<()> {
    let here = std::env::current_dir()?;
    print!("{}", staging::take(&here, worktree)?);
    // The next workers start from these changes, so the index follows a new library.
    let files = staging::changed_files(&here, worktree).unwrap_or_default();
    let indexer = indexer(config)?;
    let tree = index::work_tree(&here)?;
    let patterns = indexer.build_file_patterns(&tree).await;
    match indexer.after_change(&tree, &patterns, &files).await {
        Some(Ok(catalog)) => {
            println!("The change can bring other libraries, so the code index was built again.");
            print!("{}", catalog.change_text(&scratchcrew_base::prompts::Parts::load(&config.worker_dir, index::Catalog::TEXTS)?));
        }
        Some(Err(e)) => println!("The change can bring other libraries, and the code index failed: {e:#}\nRun: scratchcrew index --build"),
        None if files.iter().any(|f| scratchcrew_index::index::provider::is_build_file(&patterns, f)) => println!("A build file changed. Run now: scratchcrew index --build"),
        None => {}
    }
    Ok(())
}

pub(crate) async fn run(config: &Config, cli: crate::cli::RunArgs) -> Result<()> {
    let crate::cli::RunArgs { plan, checklist, jobs, checks, check_minutes, project_check, resume, retry, done, note, set_check, endpoint_ok, poll_ms, first_pause } = cli;
    let home = scratchcrew_base::paths::home().ok().map(|h| h.to_string_lossy().into_owned());
    let texts = scratchcrew_plan::texts::Texts::built_in();
    if let Some(hidden) = project_check.as_deref().and_then(|command| scratchcrew_plan::plan_check::hidden_in_a_check(command, home.as_deref(), &texts)) {
        anyhow::bail!("--project-check: {hidden}");
    }
    let options = scratchcrew_run::Options {
        plan,
        checklist,
        jobs,
        checks,
        check_minutes,
        project_check,
        resume,
        decisions: scratchcrew_run::decide::Decisions::from_args(&retry, done, &note, &set_check, endpoint_ok, &texts)?,
        poll: std::time::Duration::from_millis(poll_ms),
        first_pause: std::time::Duration::from_secs(first_pause),
    };
    let status = scratchcrew_run::run(config, options).await?;
    std::process::exit(status)
}

pub(crate) async fn scheduler(dir: &Path, file: Option<PathBuf>) -> Result<()> {
    let settings = SchedConfig::load(&file.unwrap_or_else(|| dir.join("scheduler.toml")))?;
    let listen = settings.listen.clone();
    let scheduler = Scheduler::new(settings)?;
    let listener = tokio::net::TcpListener::bind(&listen).await.with_context(|| format!("cannot listen on {listen}"))?;
    tracing::info!("scheduler at http://{listen}/v1");
    let cancel = CancellationToken::new();
    tokio::spawn(stop_on_signal(cancel.clone()));
    scratchcrew_sched::serve::serve(scheduler, listener, cancel).await
}

pub(crate) async fn dash(cli: crate::cli::DashArgs) -> Result<()> {
    let crate::cli::DashArgs { listen, events, sessions, scheduler, orchestrator, since, web_cache } = cli;
    let events = events.or_else(scratchcrew_worker::events::path);
    let sessions = sessions.or_else(scratchcrew_worker::workers::sessions_folder).context("no sessions folder: set HOME or SCRATCHCREW_WORKER_HOME")?;
    let dash = scratchcrew_ops::dash::Dash::new(scratchcrew_ops::dash::Sources {
        events,
        sessions,
        scheduler,
        orchestrator,
        since,
        web_cache: web_cache.or_else(|| Some(scratchcrew_base::paths::state_dir().ok()?.join(scratchcrew_webcache::webcache::stats::FILE))),
        quiet: scratchcrew_worker::workers::quiet_after()?,
    });
    let listener = tokio::net::TcpListener::bind(&listen).await.with_context(|| format!("cannot listen on {listen}"))?;
    tracing::info!("dashboard at http://{listen}/");
    let cancel = CancellationToken::new();
    tokio::spawn(stop_on_signal(cancel.clone()));
    scratchcrew_ops::dash::serve(dash, listener, cancel).await
}

pub(crate) async fn serve(config: &Config, dir: &Path) -> Result<()> {
    let token = config::load_or_create_token(dir)?;
    let app = server::App::new(config, token)?;
    // The downloads of this process, such as those of the documentation, obey the same way to the web.
    scratchcrew_web::reach::serve(app.web.clone());
    let listener = tokio::net::TcpListener::bind(&config.listen).await.with_context(|| format!("cannot listen on {}", config.listen))?;
    tracing::info!("MCP server at http://{}/mcp", config.listen);
    // The daemon of the graph program starts now in the scope with the memory limit, before
    // a worker starts it somewhere else.
    let graph = scratchcrew_setup::index(config)?;
    if index::enabled() {
        // The graph tools of every worker need the program, so the server does not start without it.
        graph.require()?;
        match graph.memory.ensure_daemon(&graph.tool, &graph.layout().state()) {
            index::memory::Daemon::Limited(_) => tracing::info!("the graph program runs with a memory limit"),
            daemon @ (index::memory::Daemon::Outside(_)
            | index::memory::Daemon::Unlimited
            | index::memory::Daemon::NoScope
            | index::memory::Daemon::NotStarted(_)
            | index::memory::Daemon::Unlocked(_)) => {
                if let Some(warning) = index::memory::warning(&daemon) {
                    tracing::warn!("{warning}");
                }
            }
        }
    }
    // The probe at each worker start sees only the health page, so one JSON search runs here.
    if !scratchcrew_web::search::json_works(config).await {
        tracing::warn!(
            "the search server at {} does not answer a search in JSON, so web_search of the workers fails. Check its settings (search.formats) and its limiter",
            config.searxng_url
        );
    }
    let cancel = CancellationToken::new();
    tokio::spawn(stop_on_signal(cancel.clone()));
    let proxy = if config.web_cache.enabled {
        let listen = &config.web_cache.listen;
        let proxy_listener = tokio::net::TcpListener::bind(listen).await.with_context(|| format!("cannot listen on {listen}"))?;
        let graph_tool = index::Indexer::from_env(Default::default())?.tool;
        let options = scratchcrew_webcache::webcache::Options::from_config(config, graph_tool, index::memory::refuses_jobs)?;
        tracing::info!("web cache proxy at http://{listen}");
        // A failed proxy stops only itself. Workers that start later get no proxy then.
        let stop = cancel.child_token();
        Some(tokio::spawn(async move {
            if let Err(e) = scratchcrew_webcache::webcache::serve(options, proxy_listener, stop).await {
                tracing::error!("{e:#}");
            }
        }))
    } else {
        None
    };
    let served = server::serve(app, listener, cancel).await;
    if let Some(proxy) = proxy {
        #[expect(clippy::let_underscore_must_use, reason = "the result of the server is the result of the command, and the proxy only has to end")]
        let _ = proxy.await;
    }
    served
}

/// Answer a question from the documentation of the repository in this folder, or print one section.
pub(crate) async fn docs(config: &Config, question: &str, library: Option<&str>, section: Option<&str>) -> Result<String> {
    let indexer = for_worker(config, false)?;
    if let Some(section) = section {
        return scratchcrew_docs::Docs::of(indexer).docs_section(section).await;
    }
    let tree = index::work_tree(Path::new("."))?;
    let home = index::git_home(&tree)?;
    let catalogs = indexer.lookup_catalogs(Some(&tree), &home);
    scratchcrew_docs::Docs::of(indexer).search_docs(&catalogs, &home, question, library, scratchcrew_docs::SHOWN).await
}

pub(crate) async fn find(config: &Config, names: &[String]) -> Result<String> {
    let indexer = by_hand(config)?;
    let tree = index::work_tree(".".as_ref())?;
    let answer = indexer.find(&tree, names).await?;
    let texts = scratchcrew_base::prompts::Parts::load(&config.worker_dir, index::Catalog::TEXTS)?;
    let mut catalogs = indexer.lookup_catalogs(Some(&tree), &index::git_home(&tree)?);
    indexer.go_on(&mut catalogs);
    let other = index::Catalog::other_builds_in(&catalogs, &answer, &texts);
    Ok(answer + &other + &index::Catalog::not_searched(&catalogs, &texts).unwrap_or_default())
}

pub(crate) async fn lookup(config: &Config, name: &str, for_worker: bool) -> Result<String> {
    let indexer = self::for_worker(config, for_worker)?;
    let tree = index::work_tree(".".as_ref())?;
    let home = index::git_home(&tree)?;
    let texts = scratchcrew_base::prompts::Parts::load(&config.worker_dir, index::Catalog::TEXTS)?;
    let found = indexer.lookup_in(Some(&tree), &home, name, &texts).await?;
    Ok(indexer.with_gaps(&config.worker_dir, index::gaps::Asked::Name { named: &found.named, tree: Some(&tree), home: &home }, found.text).await)
}

pub(crate) fn token(dir: &Path, repo: Option<&Path>) -> Result<String> {
    let token = config::load_or_create_token(dir)?;
    Ok(match repo {
        Some(repo) => scratchcrew_base::scope::token(&token, &index::git_home(repo)?),
        None => token,
    })
}

pub(crate) async fn install_graph(version: Option<String>, dir: Option<PathBuf>) -> Result<String> {
    let home = scratchcrew_base::paths::home()?;
    let dir = dir.unwrap_or_else(|| home.join(".local/bin"));
    let work =
        scratchcrew_sandbox::cache_layout::Layout::new(&scratchcrew_base::paths::cache_dir()?).state().join(format!("graph-install-{}", scratchcrew_base::paths::random_hex(6)));
    index::program::install(version.as_deref().unwrap_or(index::program::TESTED), &dir, &work, &home).await
}

/// The plan commands that read scratchcrew.toml: make a plan, revise it, or plan the fixes of
/// a review. A revision that is not done and a plan of fixes with errors end with the status NO.
pub(crate) fn plan(config: &Config, action: PlanAction) -> Result<()> {
    match action {
        PlanAction::Make { goal, checklist, notes } => print!("{}", scratchcrew_planning::plan_make::make(config, &goal, &checklist, &notes)?),
        PlanAction::Revise { plan, review, checklist } => {
            let revised = scratchcrew_planning::plan_revise::revise(config, &plan, &review, checklist.as_deref())?;
            print!("{}", revised.text);
            if !revised.done {
                std::process::exit(scratchcrew_base::exit::NO);
            }
        }
        PlanAction::Fixes { report, plan, check } => {
            let repository = std::env::current_dir().context("cannot read the current folder")?;
            let work = scratchcrew_planning::plan_fixes::Work::of(plan.as_deref(), check.as_deref())?;
            let fixes = scratchcrew_planning::plan_fixes::fixes(config, &repository, &report, &work)?;
            print!("{}", fixes.text);
            if !fixes.fit {
                eprintln!("scratchcrew plan fixes: the plan is not fit to run. Read the report of the planner, which can hold a question, and the lines `- error:` below it.");
                std::process::exit(scratchcrew_base::exit::NO);
            }
        }
        #[expect(clippy::unreachable, reason = "main gives only the plan commands that need the settings to this function")]
        PlanAction::Check { .. } | PlanAction::Brief { .. } => unreachable!("without_settings runs the other plan commands"),
    }
    Ok(())
}
