// The limit of AGENTS.md for a function. clippy.toml holds the number. A test may be longer.
#![cfg_attr(not(test), deny(clippy::too_many_lines))]

use anyhow::Result;
use clap::Parser;

use scratchcrew_config::config::Config;
use scratchcrew_index::index;
use scratchcrew_ops::ctl;

mod cli;
mod commands;
mod offline;

use cli::{Cli, GraphAction, PlanAction, Task};
use commands::build_index;
use offline::without_settings;
use scratchcrew_worker::delegate;

/// Print the text of a command.
fn out(text: String) -> Result<()> {
    print!("{text}");
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| // The parser warns for each small fault of a page, and a documentation has thousands.
            "scratchcrew=info,html5ever=error,warn".into()),
        )
        .with_writer(std::io::stderr)
        // The output often goes to another process, a log or a note, where color codes are noise.
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()) && std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty()))
        .init();
    let cli = Cli::parse();
    // The doctor reads the settings file itself, so that it can say what is wrong with it.
    if matches!(cli.command, Task::Doctor) {
        std::process::exit(scratchcrew_ops::doctor::run_checks().await);
    }
    if let Some(done) = without_settings(&cli.command) {
        std::process::exit(done?);
    }
    // A step holds its lock until the process ends, so that `scratchcrew wait` sees its end.
    let is_step = matches!(&cli.command, Task::Delegate(_) | Task::Plan { action: PlanAction::Make { .. } | PlanAction::Revise { .. } | PlanAction::Fixes { .. } });
    let _step = is_step.then(|| scratchcrew_base::steps::begin(&step_name())).and_then(|begun| {
        begun.unwrap_or_else(|e| {
            eprintln!("scratchcrew: `scratchcrew wait` will not see this step: {e:#}");
            None
        })
    });
    with_settings(cli.command).await
}

/// The command line of this process as a caller typed it, without the folder of the program.
fn step_name() -> String {
    let words: Vec<String> = std::env::args().skip(1).collect();
    format!("scratchcrew {}", words.join(" "))
}

/// The commands that read scratchcrew.toml.
async fn with_settings(task: Task) -> Result<()> {
    let dir = scratchcrew_base::paths::config_dir()?;
    let config = Config::load(&dir)?;
    match task {
        Task::Artifacts { words } => out(commands::by_hand(&config)?.artifacts(&index::work_tree(".".as_ref())?, &words)?),
        Task::Clean { unused, library, source, force, dry_run } => {
            let wanted = index::clean::Wanted { unused, libraries: library, sources: source, force };
            out(commands::by_hand(&config)?.clean(&wanted, dry_run).await?)
        }
        Task::Workers { all: _, stages: Some(folder) } => out(scratchcrew_worker::stages::of_run_folder(&folder)?),
        Task::Workers { all, stages: None } => out(scratchcrew_worker::inspect::list(all)?),
        Task::Worker { id, messages, end_command, note } => out(match (end_command, note) {
            (true, _) => scratchcrew_worker::inspect::end_command(&id)?,
            (false, Some(note)) => scratchcrew_worker::inspect::note(&config.worker_dir, &id, &note)?,
            (false, None) => scratchcrew_worker::inspect::show(&id, messages)?,
        }),
        Task::Gitignore { list, no_global, names } => {
            let dir = scratchcrew_base::gitignore::folder(&config.worker_dir);
            out(if list { scratchcrew_base::gitignore::names(&dir)?.join("\n") + "\n" } else { scratchcrew_base::gitignore::compose(&dir, &names, !no_global)? })
        }
        Task::Find { names } => out(commands::by_hand(&config)?.find(&index::work_tree(".".as_ref())?, &names).await?),
        Task::Docs { question, library, section } => out(commands::docs(&config, &question.join(" "), library.as_deref(), section.as_deref()).await?),
        Task::Lookup { name, for_worker } => out(commands::lookup(&config, &name, for_worker).await?),
        Task::Delegate(call) => std::process::exit(delegate::run(&config, &call).await?),
        Task::Check(check) => std::process::exit(delegate::shell::run(&config, &check)?),
        Task::Take { worktree } => commands::take(&config, &worktree).await,
        Task::Run(args) => commands::run(&config, args).await,
        Task::Model(ask) => out(delegate::models::pick(&config, &ask.role, ask.jobs, ask.can_wait).await?.model + "\n"),
        Task::Scheduler { config: file } => commands::scheduler(&dir, file).await,
        Task::Dash(args) => commands::dash(args).await,
        Task::Index(args) => build_index(&config, args).await,
        Task::Graph { action: GraphAction::Install { version, dir } } => out(commands::install_graph(version, dir).await?),
        Task::Up => ctl::up(&config).await,
        Task::Down => ctl::down(&config).await,
        Task::Status => ctl::status(&config).await,
        Task::Token { repo } => out(commands::token(&dir, repo.as_deref())? + "\n"),
        Task::Url => {
            println!("{}", config.mcp_url());
            Ok(())
        }
        Task::Serve => commands::serve(&config, &dir).await,
        Task::Plan { action: action @ (PlanAction::Make { .. } | PlanAction::Revise { .. } | PlanAction::Fixes { .. }) } => commands::plan(&config, action),
        // `main` and without_settings run these before the settings load.
        #[expect(clippy::unreachable, reason = "main asks without_settings first, and it runs each of these commands")]
        Task::Doctor
        | Task::Wait { .. }
        | Task::Plan { .. }
        | Task::Sandbox { .. }
        | Task::Hook { .. }
        | Task::Ask(_)
        | Task::Change { .. }
        | Task::Provider { .. }
        | Task::FetchHint { .. } => unreachable!("without_settings runs the commands that need no settings"),
    }
}
