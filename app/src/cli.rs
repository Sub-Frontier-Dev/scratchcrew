//! The commands and flags of `scratchcrew`.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

const DELEGATE_VARIABLES: &str = "\
Variables that a person may set:
  WORKTREE=DIR                   Work in this work tree of the repository, in place of a new one.
  PLAN=FILE                      The plan of the whole work. It goes in front of the task as background. A
                                 reviewer gets its outline: the line of each section and answer.
  TASK_NO=N                      Take the section \"## Task N\" of the task file as the task. The sections
                                 \"## Specification\", \"## Conventions\" and \"## Data model\" go with every task.
  CHECKLIST=FILE                 For a planner: check that the plan names each line of the checklist and that
                                 each ticket has the fields of its role. A plan with errors goes back once.
  REVIEW=1                       For a senior, coder or frontend worker: a task-reviewer reviews the change, and
                                 the same worker fixes the findings. At most two reviews. The result is under
                                 \"Review of the harness\". If the task has a line \"Check:\" with a command, the
                                 harness runs it once before the first review, and the reviewer reads its result.
  SESSION_ID=ID                  Continue a stored session of the same work folder (experimental).
  RETRY=1                        Mark a second try at a task: the worker gets the next higher effort level.
  JOBS=N                         Tell a scheduler how many workers of this role start now.
  CAN_WAIT=1                     Tell a scheduler that the work can start later.
  SCRATCHCREW_INDEX=0            Skip the code index.
  SCRATCHCREW_BUILD=0            Keep the providers from running a build tool in this repository.
  SCRATCHCREW_ASK=0              Take the tool ask_planner away. A coder, frontend or senior worker whose task
                                 comes from a plan has it. Its answers go into PLAN.answers.md, which goes with
                                 every later task of the plan.
  SCRATCHCREW_ASK_SECONDS=N      The time limit of one answer of the planner to ask_planner (900).
  SCRATCHCREW_EVENTS=FILE        The event log for \"scratchcrew dash\". \"none\" writes no log.
  SCRATCHCREW_QUICK_END=N        A worker that ends within N seconds (120) without a report starts again, with
                                 three starts in all. One that ends later without a report goes on in its session.
  SCRATCHCREW_TIMEOUT=TIME       A hard limit for the worker, such as 45m. Else the role decides.
  SCRATCHCREW_WORKTREES=DIR      The folder of the new work trees (~/.cache/scratchcrew-worktrees).
  CREWHAND_BIN, SCRATCHCREW_URL  The program crewhand, and the address of the scratchcrew server.
  SCRATCHCREW_CONFIG_DIR=DIR     The folder of scratchcrew.toml and of the token of the server (~/.config/scratchcrew).

Variables that \"scratchcrew run\" sets for its workers:
  RESULT=FILE                    Write the result of the worker here, as JSON.
  TASK_NOTE=FILE                 Its text goes below the task.
  SCRATCHCREW_WORKER_ID=ID       The id of the worker in the event log.
  START_COMMIT=SHA               A new work tree starts from this commit.
  CHANGE_BASE=SHA                The commit that the change starts from, for the checks of the harness.
  RESUME_LATER=1                 The session goes on after a wait, so a long history is compacted at the end of
                                 the turn (compact_at_end_tokens of the role).
  AFTER_WAIT=1                   scratchcrew plan revise sets it for its first step: the session goes on after a
                                 wait with a new job, so a long history is compacted before the message of the
                                 turn (compact_at_end_tokens of the role).
  ASK_PLAN, ASK_TASK_NO          A session that goes on with a task of a plan, such as a fix, names the plan
                                 and the task here, and keeps the tool ask_planner.
  SCRATCHCREW_STAGE=STAGE        The stage of the worker in the event log, such as revision. scratchcrew plan
                                 make, plan revise, plan fixes and ask_planner set it for their planner.

Exit status: 0 if the worker ended well, 2 for a wrong call, such as a task that names a file that
the sandbox of the worker hides, 124 at the hard limit. At its end, a line \"scratchcrew-usage: ...\"
on the error output gives the tokens of the worker.";

#[derive(Parser)]
#[command(
    name = "scratchcrew",
    version,
    about = "Runs coding agents: web tools, the code index, the sandbox, plans, runs of plans and the choice of models",
    after_help = "Start with `scratchcrew doctor`. Run `scratchcrew COMMAND --help` for the details of a command."
)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Task,
}

#[derive(Subcommand)]
pub(crate) enum Task {
    /// Search the documentation of the languages and libraries of this repository
    Docs {
        /// A question or some words
        #[arg(required_unless_present = "section")]
        question: Vec<String>,
        /// Only the documentation of this library or language
        #[arg(long)]
        library: Option<String>,
        /// Print one whole section, by the id in an earlier answer
        #[arg(long)]
        section: Option<String>,
    },
    /// Run one call of a provider of the code index. scratchcrew starts this itself, see
    /// `docs/providers.md`.
    #[command(hide = true)]
    Provider {
        name: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        arguments: Vec<String>,
    },
    /// Check that this computer and the settings are ready
    ///
    /// Prints one line for each check: ok, warn or FAIL, and for a problem the fix. It changes nothing
    /// except for a short test of the sandbox. Exit status 1 if a check failed.
    Doctor,
    /// Show which parts answer
    ///
    /// Also shows what the review settings of scratchcrew.toml turn on.
    Status,
    /// Start the web search and the browser containers
    Up,
    /// Stop the containers
    Down,
    /// Run the MCP server for the workers
    ///
    /// It runs until you stop it.
    Serve,
    /// Print the address of the MCP server
    ///
    /// The address comes from scratchcrew.toml. The workers connect to it.
    Url,
    /// Print the token that clients send
    Token {
        /// Print the token of a worker instead. It opens only the code index of the
        /// repository of this folder.
        #[arg(long)]
        repo: Option<PathBuf>,
    },
    /// Make, revise and check plans
    Plan {
        #[command(subcommand)]
        action: PlanAction,
    },
    /// Run the tasks of a plan with workers
    ///
    /// Starts the workers, checks, merges, reviews and fixes, until each task is done or needs a
    /// decision. Run it inside the repository.
    Run(RunArgs),
    /// Wait until the run of a plan ends, or without a plan until the steps that run have ended
    ///
    /// With a plan it prints the summary of the stop. It also returns when a new escalation waits for a
    /// decision while the run goes on, and prints it, and when the run still runs after MINUTES, so that the caller can look at the workers.
    ///
    /// Without a plan it waits for each `scratchcrew delegate`, `scratchcrew plan make`, `scratchcrew plan revise` and `scratchcrew plan fixes` that runs
    /// at the call and that no worker started, and prints which of them ended. Use it in place of a sleep.
    Wait {
        /// The plan that scratchcrew run runs
        plan: Option<PathBuf>,
        /// The longest wait in minutes
        #[arg(long, default_value_t = 30)]
        minutes: u64,
    },
    /// Start one worker in the repository of this folder
    ///
    /// It builds the code index, makes a work tree for a worker that writes, starts the worker and
    /// prints its report. A worker that writes first prints "worktree: PATH". If the model server
    /// did not take back the earlier reasoning of the worker, a last line says so.
    #[command(after_long_help = DELEGATE_VARIABLES)]
    Delegate(scratchcrew_worker::delegate::Call),
    /// Run one check command in the work tree WORK of the repository REPO, in the sandbox of a worker
    /// of the role ROLE that writes. `scratchcrew run` and the facts of `scratchcrew plan make` call it
    #[command(hide = true)]
    Check(scratchcrew_worker::delegate::shell::Check),
    /// Bring the changes of a worker into this repository
    ///
    /// The changes stay in the work tree, without a commit.
    Take {
        /// The work tree that the worker printed
        worktree: std::path::PathBuf,
    },
    /// List the workers that run now
    ///
    /// Shows the role, task, time, last answer, requests and each command that runs. A worker that
    /// waits for a worker that it started, such as its task-reviewer, names that worker. A worker whose
    /// process runs, but whose session has no new record for 30 minutes, is quiet, and the line names
    /// the tool call that is open or that it waits for the model. SCRATCHCREW_QUIET=N sets that time in
    /// seconds. Only a worker whose process is gone without an end is lost. Use it before you judge a
    /// worker that runs long.
    Workers {
        /// All workers of the event log, also those that ended
        #[arg(long)]
        all: bool,
        /// Print only the time and the output tokens of each stage of the run in this folder: research,
        /// planning, plan review, revision, coding, code review and the final review. A worker belongs to
        /// the run if its task file or its plan lies in the folder, or if such a worker started it
        #[arg(long, value_name = "RUN_FOLDER", conflicts_with = "all")]
        stages: Option<PathBuf>,
    },
    /// Look into one worker, or step in
    ///
    /// Shows its last messages and the commands that it runs. With --end-command or --note, it ends
    /// a hung command, or stops the turn of the worker and continues its session with a note.
    Worker {
        /// The id of the worker, as scratchcrew workers shows it
        id: String,
        /// How many of its last messages to show
        #[arg(long, default_value_t = scratchcrew_worker::inspect::MESSAGES)]
        messages: usize,
        /// End the commands that the worker runs now. It sees them fail and goes on
        #[arg(long, conflicts_with = "note")]
        end_command: bool,
        /// Stop the turn of the worker and continue its session with this note, such as for a loop
        #[arg(long)]
        note: Option<String>,
    },
    /// Serve a web page about the workers of a run
    ///
    /// It shows their roles, models, tokens and speeds, and their states as scratchcrew workers does.
    /// SCRATCHCREW_QUIET=N sets the quiet time in seconds there too.
    Dash(DashArgs),
    /// Build the code graphs of a repository and its libraries
    Index(IndexArgs),
    /// List the projects of the code index that scratchcrew made, or remove some
    ///
    /// Graphs that scratchcrew did not make stay. See docs/code-index.md.
    Clean {
        /// Remove the libraries that no indexed repository lists, and the graphs of repositories
        /// and work trees whose folder is gone
        #[arg(long)]
        unused: bool,
        /// Remove this library: group:artifact[:version], name@version, "name version", or a name
        /// for all its versions. A library that a repository lists stays without --force.
        #[arg(long)]
        library: Vec<String>,
        /// Remove this source repository: https://host/owner/repo[@REF], without a ref all refs
        #[arg(long)]
        source: Vec<String>,
        /// Also remove a named library that a repository lists
        #[arg(long)]
        force: bool,
        /// Say what would go, and remove nothing
        #[arg(long)]
        dry_run: bool,
    },
    /// Say where types and annotations are defined
    ///
    /// It looks in the repository and in its indexed libraries.
    Find { names: Vec<String> },
    /// Search the repository of this folder for a name
    ///
    /// Searches all its projects: definitions first, then text. Any case, and a part of a name is
    /// enough.
    Lookup {
        name: String,
        /// scratchcrew runs this for workers: as for scratchcrew index --for-worker
        #[arg(long)]
        for_worker: bool,
    },
    /// List the libraries of the build whose names hold all words
    ///
    /// It also lists the libraries of the platforms of the build.
    Artifacts { words: Vec<String> },
    /// Install the graph program of the code index
    ///
    /// The graph program is codebase-memory-mcp.
    Graph {
        #[command(subcommand)]
        action: GraphAction,
    },
    /// Print the model for a role
    ///
    /// It asks the scheduler first, if one is set.
    Model(Ask),
    /// Run the scheduler of the model servers
    ///
    /// A proxy in front of the model servers that decides what to load.
    Scheduler {
        /// Settings file. Default: scheduler.toml in the scratchcrew settings folder.
        #[arg(long)]
        config: Option<std::path::PathBuf>,
    },
    /// Print a .gitignore from the templates of github/gitignore
    ///
    /// Prints the named templates in their order, then those of common editors and systems. A later
    /// template can take back a rule of an earlier one, so name the language first and the build tool
    /// last.
    Gitignore {
        /// List the names of all templates
        #[arg(long)]
        list: bool,
        /// Leave out the templates of editors and systems
        #[arg(long)]
        no_global: bool,
        /// Template names, such as Python or Global/Vim, in any case
        names: Vec<String>,
    },
    // The commands below are steps that scripts and hooks call, so --help hides them.
    /// Print the change of a work tree that the checks of the harness judge, as JSON: the commit
    /// that it starts from, its files, the lines that it wrote in each, and the new output folders
    #[command(hide = true)]
    Change {
        /// The work tree of the worker, or the copy of a reviewer
        work: PathBuf,
        /// The checkout of the repository
        #[arg(long)]
        repo: PathBuf,
        /// The commit that the change starts from. Default: the commit that the work tree was made
        /// from, or else the last commit that it shares with the repository
        #[arg(long)]
        base: Option<String>,
    },
    /// The tool ask_planner of a worker of crewhand: the call as JSON on standard input, the answer as text
    #[command(hide = true)]
    Ask(AskArgs),
    /// The hooks of a worker of crewhand: a tool call as JSON on standard input, the answer as JSON
    #[command(hide = true)]
    Hook {
        #[command(subcommand)]
        action: HookAction,
    },
    /// The view of the sandbox of the commands of a worker, from the variables that `scratchcrew delegate` sets
    #[command(hide = true)]
    Sandbox {
        #[command(subcommand)]
        action: SandboxAction,
    },
    /// Print a note for each download of library code in a command that the code index does better.
    /// Nothing while scratchcrew refuses index jobs
    #[command(hide = true)]
    FetchHint {
        /// The shell command of a worker
        command: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum PlanAction {
    /// Check the form of a plan
    ///
    /// Exit status 3 if it has errors.
    Check {
        plan: PathBuf,
        /// The checklist: each of its lines C1, C2 and so on must be named in the plan
        checklist: Option<PathBuf>,
        /// The report of the plan review: each of its must fix findings needs a row in the section
        /// `## Review findings` of the plan, with the task that fixes it and the test that proves it
        #[arg(long)]
        review: Option<PathBuf>,
        /// What to print: the findings, or the section below a plan
        #[arg(long, value_enum, default_value_t = scratchcrew_plan::plan_check::Form::Report)]
        form: scratchcrew_plan::plan_check::Form,
    },
    /// Make the plan for a goal in steps
    ///
    /// The size of the checklist sets the form of the plan. If one coder task holds all its lines,
    /// the goal is one part, and one step of the planner writes a plan of one task. If that task does
    /// not fit, the planner goes on with the form of several parts. In that form the planner writes
    /// the skeleton of the plan, scratchcrew measures it and sends the numbers back, then the planner
    /// writes the tickets. The line `- form:` below the plan names the form and why. Run it in the
    /// repository. The output is the report of the planner, as `scratchcrew delegate planner` gives it.
    Make {
        goal: PathBuf,
        /// The checklist of the goal
        #[arg(long)]
        checklist: PathBuf,
        /// A file of research notes. Its text goes into the first step of the planner, after the goal.
        /// Give it once for each file
        #[arg(long, value_name = "FILE")]
        notes: Vec<PathBuf>,
    },
    /// Revise a plan after its plan review
    ///
    /// The planner of the plan gets the report in its session, or a new planner gets the plan, and
    /// writes only the sections that change and the section `## Review findings`. Run it in the
    /// repository. The output is the revised plan with its plan check. Exit status 3 if a must fix
    /// of the review still has no row with a task and a test.
    Revise {
        plan: PathBuf,
        /// The report of the plan review
        review: PathBuf,
        /// The checklist of the goal
        #[arg(long)]
        checklist: Option<PathBuf>,
    },
    /// Print a plan without the working steps of its tickets
    ///
    /// The output has each section that is no task as it is, and of each task what it must reach:
    /// its role, its goal, its acceptance criteria, its check and what it depends on. For a reader
    /// who compares a result with the plan.
    Brief { plan: PathBuf },
    /// Write the plan of the fix tasks for the findings of a review
    ///
    /// If the report has few findings that name their files, the output is a plan of one task:
    /// one worker fixes them in one session. For a larger report, the planner writes the fix tasks,
    /// and the plan gets the plan check and the rounds of corrections of `scratchcrew plan make`. The
    /// reason is on standard error. Run it in the repository, then run the plan with
    /// `scratchcrew run`. Exit status 3 if the plan is not fit to run: it still has errors after the
    /// corrections, which are below the plan, or the planner is blocked and asks a question. For work
    /// without a plan, such as the one task of a small goal, leave out --plan and give --check.
    Fixes {
        /// The report of the review
        report: PathBuf,
        /// The plan whose work the review read
        #[arg(long)]
        plan: Option<PathBuf>,
        /// The command that proves the work. Default: the checks of the tasks of the plan whose files
        /// the findings name, and then the check of its last task that has one. The one task runs it, and for a
        /// larger report the last fix task does, after all others. Without
        /// --plan, it is needed
        #[arg(long)]
        check: Option<String>,
    },
}

/// The arguments of `scratchcrew ask`.
#[derive(Args)]
pub(crate) struct AskArgs {
    /// The folder of the harness files of scratchcrew
    #[arg(long)]
    pub(crate) worker_dir: PathBuf,
    /// The repository, where the planner starts
    #[arg(long)]
    pub(crate) repo: PathBuf,
    #[arg(long)]
    pub(crate) plan: PathBuf,
    /// The task file of the worker
    #[arg(long)]
    pub(crate) task: PathBuf,
    #[arg(long)]
    pub(crate) answers: PathBuf,
    #[arg(long)]
    pub(crate) role: String,
    #[arg(long)]
    pub(crate) task_no: Option<String>,
    /// The time limit of one answer
    #[arg(long)]
    pub(crate) seconds: u64,
    /// The most questions of the worker
    #[arg(long, default_value_t = 3)]
    pub(crate) most: u32,
    /// The run folder of the worker, which holds the count of its questions
    #[arg(long)]
    pub(crate) run: PathBuf,
}

#[derive(Subcommand)]
pub(crate) enum GraphAction {
    /// Download a release for this system, check its SHA-256 against the checksums of the
    /// release, and install the program
    Install {
        /// The version. Default: the one that scratchcrew was tested with
        #[arg(long)]
        version: Option<String>,
        /// The folder of the program. Default: ~/.local/bin
        #[arg(long)]
        dir: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
pub(crate) enum HookAction {
    /// The code index before a command: refuse the first read of a library by hand once, {"decision": ...}
    BeforeTool {
        /// The folder of the harness files of scratchcrew, for the text of the refusal
        #[arg(long)]
        worker_dir: PathBuf,
        /// The run folder of the worker, which holds the state of the notes
        #[arg(long)]
        run: PathBuf,
        /// The repository of the work tree, which names its git folder
        #[arg(long)]
        repo: PathBuf,
    },
    /// The notes of the code index after a tool call: {"note": ...}, or nothing
    AfterTool {
        /// The folder of the harness files of scratchcrew, for the texts of the notes
        #[arg(long)]
        worker_dir: PathBuf,
        /// The run folder of the worker, which holds the state of the notes and their counts
        #[arg(long)]
        run: PathBuf,
        /// The repository of the work tree, which names its git folder
        #[arg(long)]
        repo: PathBuf,
        /// The sandbox wrapper, if a build of the index may run the build tool in it
        #[arg(long)]
        runner: Option<PathBuf>,
    },
    /// The note with the answers of the planner that change the task of the worker: {"note": ...}, or nothing
    Answers {
        /// The folder of the harness files of scratchcrew, for the text of the note
        #[arg(long)]
        worker_dir: PathBuf,
        /// The run folder of the worker, which holds the count of the answers that it saw
        #[arg(long)]
        run: PathBuf,
        /// The file with the answers of the planner to the workers of the plan
        #[arg(long)]
        answers: PathBuf,
        /// The number of the task of the worker
        #[arg(long)]
        task: u64,
        /// The role of the worker, which gets the answers to its own questions as tool results
        #[arg(long)]
        role: String,
    },
    /// The note after a run of lookups of the main agent: {"note": ...}, or nothing
    Lookups {
        /// The folder of the harness files of scratchcrew, for the text of the note
        #[arg(long)]
        worker_dir: PathBuf,
        /// The run folder of the worker, which holds the count and names the helpers
        #[arg(long)]
        run: PathBuf,
    },
    /// The note after a command that failed on the closed way to the web: {"note": ...}, or nothing
    Web {
        /// The folder of the harness files of scratchcrew, for the signs and the text of the note
        #[arg(long)]
        worker_dir: PathBuf,
    },
}

#[derive(Subcommand)]
pub(crate) enum SandboxAction {
    /// Print the hidden folders and the folders that come back, one per line
    View,
    /// Print each path that the sandbox hides. Exit status 3 if there is one.
    Check { paths: Vec<PathBuf> },
    /// The before_tool hook of a worker: read a tool call as JSON on standard input, {"tool": ...,
    /// "arguments": {...}, "cwd": ...}, check each path that it names, and answer {"decision":
    /// "allow"} or {"decision": "deny", "reason": ...}
    Call {
        /// The worker folder, for the text of a refusal that names a copy of the code index
        #[arg(long)]
        worker_dir: Option<PathBuf>,
    },
    /// Give the commands a network namespace of their own that lasts until the process PID ends,
    /// and print the process that holds it. Print nothing if they share the network of the computer
    Net {
        #[arg(long, value_name = "PID")]
        until: u32,
    },
    /// Run one command of a worker in bwrap: the arguments of the bwrap profile of the harness,
    /// then -- and the command. The mounts follow the view, and the command runs in the network
    /// and with the memory limit of the worker. Exit status 126 if it cannot start
    Run {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, value_name = "PROFILE")]
        given: Vec<String>,
    },
    /// The room of a worker that writes: make it, run a command with its variables, or remove it
    Room {
        #[command(subcommand)]
        action: RoomAction,
    },
}

#[derive(Subcommand)]
pub(crate) enum RoomAction {
    /// Make the room of a worker in the work folder WORK, and print its folder tmp, the SCRATCHCREW_TMP of
    /// its commands
    Make {
        work: PathBuf,
        /// Only the container socket, for a worker that reads: no caches, and no SCRATCHCREW_TMP
        #[arg(long)]
        containers_only: bool,
    },
    /// Run a command with the variables of the room whose folder tmp is TMP
    Env {
        tmp: PathBuf,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true, value_name = "COMMAND")]
        command: Vec<std::ffi::OsString>,
    },
    /// Remove the room whose folder tmp is TMP. A folder that is no room stays
    Remove { tmp: PathBuf },
    /// Serve the container socket of the room whose folder tmp is TMP until the room is gone. The
    /// room starts it by itself
    Containers { tmp: PathBuf },
    /// Serve PORT in the network of this process for port CONTAINER of a container or pod of the
    /// room whose folder tmp is TMP, until the room or the thing is gone. The container socket of
    /// the room starts it in the network of the room
    Forward { tmp: PathBuf, kind: String, id: String, port: u16, container: u16 },
    /// Wait until each PORT of the loopback accepts a connection in the network of this process,
    /// for at most 5 seconds. Exit status 1 names the ports that did not. The container socket of
    /// a room runs it in the network of the room after a container starts
    Reach { ports: Vec<u16> },
}

#[derive(Args)]
pub(crate) struct Ask {
    pub(crate) role: String,
    /// How many workers of this role are about to start
    #[arg(long, default_value_t = 1)]
    pub(crate) jobs: u32,
    /// The work can start later
    #[arg(long)]
    pub(crate) can_wait: bool,
}

#[derive(Args)]
pub(crate) struct IndexArgs {
    /// A folder of the repository. Default: the current folder.
    pub(crate) path: Option<std::path::PathBuf>,
    /// Also index this library, and build it again if it is indexed. A library that
    /// the build does not use, or has only as signatures, comes from its package
    /// registry: group:artifact[:version], name@version, or "name version".
    #[arg(long)]
    pub(crate) library: Vec<String>,
    /// With --library: ask only this provider for a library from its package registry, such as
    /// jvm or node. Without it, the providers of the languages of the repository answer
    #[arg(long, requires = "library")]
    pub(crate) provider: Option<String>,
    /// With --library: print what became of each library in place of the text, as one JSON object
    /// {"libraries": [{"name", "reached": {"outcome": "held", "projects"} or {"outcome": "not_here"
    /// or "failed", "reason"}}]}. "not_here" means that no sources of it are on this computer. The
    /// notes of a worker read it
    #[arg(long, requires = "library", conflicts_with = "docs")]
    pub(crate) json: bool,
    /// Index a public source repository at a tag, branch or commit, as its own
    /// project: https://host/owner/repo[@REF]. Without a ref, the default branch.
    #[arg(long, conflicts_with_all = ["library", "build", "build_in", "path"])]
    pub(crate) source: Option<String>,
    /// With --source: index only this folder of the repository, such as core/runtime
    #[arg(long, requires = "source")]
    pub(crate) folder: Option<String>,
    /// With --source: the repository of the current folder moves to this ref for good, so
    /// its lookup searches it in place of the ref that it used before
    #[arg(long, requires = "source")]
    pub(crate) upgrade: bool,
    /// Let the providers run the build tool here to get libraries. This runs project files.
    #[arg(long)]
    pub(crate) build: bool,
    /// Let them run it in this other work tree of the repository
    #[arg(long, conflicts_with = "build")]
    pub(crate) build_in: Option<std::path::PathBuf>,
    /// Index the related libraries of the last index: other modules of the direct
    /// libraries and the libraries that they use. scratchcrew starts this in the background.
    #[arg(long, conflicts_with_all = ["library", "build", "build_in", "source"])]
    pub(crate) related: bool,
    /// Download and index the documentation of the languages and direct libraries of the last index,
    /// or only that of each --library. scratchcrew starts this in the background.
    #[arg(long, conflicts_with_all = ["source", "related"])]
    pub(crate) docs: bool,
    /// scratchcrew runs this for workers: the providers run in the sandbox of a worker that writes in the
    /// work tree. Without it, as by hand, they run as they are
    #[arg(long)]
    pub(crate) for_worker: bool,
    /// Build only if the list of libraries does not fit the folder any more: a build file changed, or a file
    /// that a library is made from, such as a patch, or the code uses other names from outside. The notes of
    /// a worker run it
    #[arg(long, conflicts_with_all = ["library", "source", "related", "docs", "build"])]
    pub(crate) if_outdated: bool,
    /// scratchcrew runs this at the start of a worker: take over the graph and the list of libraries
    /// that exist for the files of the folder, build only the rest, and write what was taken over
    /// into this file
    #[arg(long, conflicts_with_all = ["library", "source", "related", "docs", "build"])]
    pub(crate) start: Option<std::path::PathBuf>,
}

#[derive(Args)]
pub(crate) struct RunArgs {
    /// The plan of the planner
    pub(crate) plan: PathBuf,
    /// The checklist of the goal. Each review gets the lines that its task names.
    #[arg(long)]
    pub(crate) checklist: Option<PathBuf>,
    /// The most workers at once. Default: the sum of the `parallel` settings of the roles of a
    /// plan, and no limit if one of them has none. The setting `parallel` of a role caps that role.
    #[arg(long)]
    pub(crate) jobs: Option<u32>,
    /// The most check commands at once
    #[arg(long, default_value_t = 2)]
    pub(crate) checks: u32,
    /// Stop a check command after this many minutes
    #[arg(long, default_value_t = scratchcrew_worker::delegate::shell::CHECK_MINUTES)]
    pub(crate) check_minutes: u64,
    /// A check of the whole project, such as a linter, that runs after the Check of each task, in
    /// the same sandbox and before the merge. The run keeps it: a --resume without it keeps it, and
    /// a --resume with it replaces it. An empty COMMAND removes it
    #[arg(long, value_name = "COMMAND")]
    pub(crate) project_check: Option<String>,
    /// Go on with the run of this plan, after a crash or after decisions. While the run runs, it
    /// hands the decisions to the running run, which applies them on its next step
    #[arg(long)]
    pub(crate) resume: bool,
    /// Give a failed or blocked task one more try: N, or N:ROLE for another role
    #[arg(long, value_name = "N[:ROLE]", requires = "resume")]
    pub(crate) retry: Vec<String>,
    /// Accept task N as it is
    #[arg(long, value_name = "N", requires = "resume")]
    pub(crate) done: Vec<u64>,
    /// Text for the next worker of task N
    #[arg(long, value_name = "N=FILE", requires = "resume")]
    pub(crate) note: Vec<String>,
    /// A new check command for task N, in place of the one of the plan. A task that stopped at
    /// its check runs the new one on its work
    #[arg(long, value_name = "N=COMMAND", requires = "resume")]
    pub(crate) set_check: Vec<String>,
    /// The endpoint NAME, which refused a worker for reasons of the account, may serve again: the
    /// jobs of the roles on it start
    #[arg(long, value_name = "NAME", requires = "resume")]
    pub(crate) endpoint_ok: Vec<String>,
    /// For the test scripts: how long the run waits between two looks at its jobs
    #[arg(long, hide = true, value_name = "MS", default_value_t = 1000, value_parser = clap::value_parser!(u64).range(1..))]
    pub(crate) poll_ms: u64,
    /// For the test scripts: the pause of an endpoint after the first worker without an answer
    #[arg(long, hide = true, value_name = "SECONDS", default_value_t = 60, value_parser = clap::value_parser!(u64).range(1..))]
    pub(crate) first_pause: u64,
}

#[derive(Args)]
pub(crate) struct DashArgs {
    /// Address to listen on
    #[arg(long, default_value = "127.0.0.1:8899")]
    pub(crate) listen: String,
    /// The event log of the workers. Default: SCRATCHCREW_EVENTS, or ~/.local/state/scratchcrew/events.jsonl.
    #[arg(long)]
    pub(crate) events: Option<PathBuf>,
    /// The sessions folder of the workers. Default: ~/.scratchcrew/sessions.
    #[arg(long)]
    pub(crate) sessions: Option<PathBuf>,
    /// The address of scratchcrew scheduler, for the state of the models
    #[arg(long)]
    pub(crate) scheduler: Option<String>,
    /// The stream log of the orchestrator, for its turns and tokens
    #[arg(long)]
    pub(crate) orchestrator: Option<PathBuf>,
    /// Show only workers that started after this time, in seconds since 1970
    #[arg(long)]
    pub(crate) since: Option<f64>,
    /// The counts of the web cache. Default: web-cache.json in the state folder of scratchcrew.
    #[arg(long)]
    pub(crate) web_cache: Option<PathBuf>,
}
