# Development

This page is for people who change scratchcrew. It shows the parts, how a worker starts, where each kind of logic lives, and how to test a change. Read [CONTRIBUTING.md](../CONTRIBUTING.md) first for the short version.

## The parts

| Part | Content |
|---|---|
| `app/` | `scratchcrew`, a Rust program. It holds the logic: the start of a worker, plans, reports, settings, the sandbox view, merges, the task runner, the code index and the web tools. |
| `worker/` | The prompts and skills of the workers, the sandbox wrapper, the checks, and the tests |
| `app/crates/providers/src/` | One [provider](providers.md) for each language, for the [code index](code-index.md) |
| `skills/orchestrate/` | The skill that turns a strong agent into the orchestrator |
| `deploy/` | The containers for the search page and the browsers |
| `examples/` | Settings that you can copy |

The worker harness `crewhand` is a separate project: [crewhand](https://github.com/Sub-Frontier-Dev/crewhand). It runs one agent for one task. scratchcrew writes its configuration, and crewhand knows nothing of scratchcrew.

## How a worker starts

```text
scratchcrew run  ->  scratchcrew delegate  ->  crewhand
```

1. `scratchcrew run` starts one process of `scratchcrew delegate` for each task, as `TASK_NO=N scratchcrew delegate ROLE plan.md`. A person or an orchestrator can start one too.
2. `scratchcrew delegate` chooses the model and writes the configuration of crewhand into a run folder: the models, the prompts, the helpers, the hooks, the command tools and the limits.
3. It makes a work tree for the worker, builds the code index, cuts the section of the task out of the plan, and sets up the sandbox.
4. It runs crewhand with the task on standard input. A model that breaks off without a report starts again or goes on in its session. A model whose report the length limit cut goes on in its session and writes it again. If no whole report comes, the worker fails, and its report is the longest part that came, below the line `Status: partial`.
5. When crewhand ends, it checks that the report has a status line, runs the review loop if it was asked to, writes the result file and an event, and keeps the change of the worker under a ref of your repository.

The code is in `app/crates/worker/src/delegate`, with one file for each of these steps. `scratchcrew delegate --help` lists the variables that set up a worker.

## Where each kind of logic lives

Each kind of logic has one home. Put it there.

| Logic | Home |
|---|---|
| Parsing or deciding: plans, reports, settings, the sandbox view, merges, task states | `app/src` |
| The start of one worker, its turns and its result | `app/crates/worker/src/delegate` |
| A rule that acts inside the loop of a worker | A hook or a command tool of crewhand. It is a `scratchcrew` command that the configuration of crewhand names. |
| The configuration of crewhand | `app/crates/worker/src/crewhand.rs` and `app/crates/worker/src/harness.rs` |
| Text that a model reads | A file in `worker/prompts`. The code fills placeholders in the file. |
| Knowledge of a language, a framework or a build tool | Data that names it: the providers, and the lists of toolchains and caches of the sandbox |

Prompts, checks, the plan format and all control flow stay neutral. The same change must work for a Lua project and for a Kotlin project.

Each rule, parser, format and default exists in one place. The module that owns a rule says so in its first doc comment. Data that passes between processes is JSON of one typed struct. A check that guards files, the sandbox or a limit fails closed: a missing or unknown value gives the safe answer.

## The crates

The folder `app` is a Cargo workspace. Each crate is one responsibility: a group of modules in `app/crates/NAME`, with the name `scratchcrew-NAME`. A crate uses the crates that its row allows, and no other. So a change of the run loop cannot reach into the rules of a plan, the code index knows no language and no documentation, and no cycle goes through the whole program. The row `binary` is the package of the folder `app` itself. It holds the command line and builds the program `scratchcrew`.

| Crate | Modules | May use |
|---|---|---|
| `base` | before_tool, clock, code_marks, crewhand_outcome, exit, flock, free_memory, git, gitignore, guard, paths, procs, prompts, run_dir, scope, shared_files, steps, thinking, vars | none |
| `testing` | testing | base |
| `plan` | design, label, plan, plan_check, plan_fix, plan_marks, report, skeleton, texts | base |
| `config` | config, roles, schedule, user_hooks | base, plan |
| `sched` | sched | base |
| `web` | browser, fetch, reach, search | base, config |
| `webcache` | source_fetch, webcache | base, config |
| `sandbox` | cache_layout, fence, named, own_cache, room, sandbox, sandbox_containers, sandbox_net, sandbox_run | base, config |
| `index` | index, lookups, web_note | base, config, web, sandbox |
| `providers` | providers | base, config, web, index |
| `docs` | docs | base, config, web, index, providers |
| `setup` | setup | base, config, index, providers, docs |
| `serve` | server | base, config, web, webcache, index, docs, setup |
| `worker` | ask, change, crewhand, delegate, events, harness, inspect, plan_change, replay, review_task, stages, take, workers | base, plan, config, web, webcache, sandbox, index, setup |
| `planning` | plan_facts, plan_fixes, plan_make, plan_revise | base, plan, config, sandbox, worker |
| `run` | run | base, plan, config, sandbox, index, setup, worker |
| `ops` | ctl, dash, doctor | base, plan, config, webcache, sandbox, index, setup, worker, run |
| `skill-eval` | skill_eval | base, plan, config, worker, run |
| `binary` | cli, commands, offline | base, plan, config, sched, web, webcache, sandbox, index, providers, docs, setup, serve, worker, planning, run, ops, skill-eval |

The version, the Rust version, the lints and the version of each crate from outside are set once, in `app/Cargo.toml`. Each crate takes them with `workspace = true`.

`app/tests/crate_order.rs` holds this table and tests it. The table there is the source, and a test fails if the table here differs. Cargo refuses a cycle between crates. The test refuses a dependency that is no cycle but that the table does not allow. Its message names the manifest and the two crates. Then move what the crate needs into a crate that it may use, or let the caller pass the value in. A new module goes into the crate whose responsibility it shares.

A crate shows only what another crate uses: the lint `unreachable_pub` is on for each crate, and an item for its own crate is `pub(crate)`. The first doc comment of each `lib.rs` says what the crate is for, which rule it owns and who uses it.

The worker crate has a cycle inside it: `ask`, `delegate`, `harness` and `crewhand` use each other, because a worker can start a planner. A cycle inside one crate is allowed.

## Roles and prompts

`worker/prompts/roles.toml` lists, for each role, the prompt files, the skills that it can load, its code tools, and whether its file tools can write. The start of a worker does this with them:

1. It joins the prompt files into the persona of the configuration of crewhand. An entry `skill:NAME` puts the body of that skill into the prompt, so a role never depends on loading its main skill. HTML comments are notes for maintainers, and `scratchcrew` removes them.
2. It links the skills of the role into a temporary folder and adds that folder to the skill list of the harness. Nothing is written into your repository.
3. For a role with helpers, it adds one tool for each helper role, such as `start_scout`, and a text that tells when to use each. Each helper role gets its own prompt and skills.
4. It switches the code tools on or off, as the entry `code` of the role says.

The files of `worker/prompts` reach these roles:

| File | Roles |
|---|---|
| `<role>.md` | That role |
| `shared.md` | Every role |
| `standards.md` | The planner, the writers and the reviewers. One list of rules for the code. |
| `standards-plan.md` | The planner, the senior and the reviewers. The rules for the data model and the checks. A coder gets them through its ticket. |
| `change.md` | The coder, the frontend worker and the senior |
| `reviewer.md`, `findings.md` | Every reviewer. How to review, and the form of a finding. |
| `review-plan.md` | The reviewers of a plan |
| `review-iteration.md` | The reviewer of an iteration. If the setting `iteration_runs_product` is on, its task also holds `review-run.md`. |
| `final-reviewer.md`, `review-run.md` | The final reviewer. Its task also says what the review checks against: the plan, or the task file of work without a plan. |
| `task-review.md` | The task of a `task-reviewer`, filled by `scratchcrew` |
| `fix-ticket.md` | The one task that `scratchcrew plan fixes` writes for a small set of review findings, filled by `scratchcrew` |
| `plan-fixes.md` | The planner of `scratchcrew plan fixes` for a larger set of review findings: the step that writes the fix tasks. Filled by `scratchcrew` |
| `plan-one-part.md`, `plan-one-part-split.md`, `plan-notes.md` | The planner of `scratchcrew plan make` for a goal of one part: the step that writes the plan of one task, the step that goes on with the skeleton when that task does not fit, and the frame of each file of research notes. Filled by `scratchcrew` |
| `code-index.md` | Every role that plans, researches or reviews, and the senior. The coder and the frontend worker get `code-index-coder.md`, and the scout gets `code-index-small.md`. |
| `helpers.md` | Every role with helpers |
| `handover.md` | The coder and the frontend worker: when and how to hand a task over to a stronger role. |
| `helper-facts.md` | The scout, the researcher and the code researcher. A helper reports facts with their sources, and the worker that asked decides. |

Put a rule into the one file that reaches exactly the roles that need it. Search `worker/prompts`, `worker/skills` and `skills/orchestrate` for the rule first. Two texts of one rule drift apart.

Workers read the folders `.agents/skills` and `.scratchcrew/skills`. They do not read `.claude/skills`. Text that code sends to a model, such as a review task or a note, is also a file in `worker/prompts`.

### Add a role

1. Write the prompt file `worker/prompts/NAME.md`.
2. Add a table `[NAME]` to `roles.toml` with its files and skills. The file tools of a role can only read, unless its table says `files = "write"`.
3. Add the name to the list of built-in roles in `app/crates/config/src/roles.rs`. Say there which role it takes its settings from when `scratchcrew.toml` has no table for it.
4. Add the name to the role table in the [concepts](concepts.md#roles) page, and the skill [orchestrate](../skills/orchestrate/SKILL.md).
5. Run `cargo test`. It checks that each built-in role has a prompt that holds the report rules.

## Notes, hooks and checks

Some rules need no model. They know no language or framework.

| Mechanism | What it does |
|---|---|
| Notes of crewhand | Ask the model to go on when an answer reached the length limit, and tell it when its planned time passed and how full its context window is |
| `before_tool` hook `scratchcrew sandbox call` | Gives the file tools the view of the sandbox, and refuses graph projects of other repositories |
| `before_tool` hook `scratchcrew hook before-tool` | Refuses the first read of a library by hand once, names the way through the code index, and brings the library into the index. A read that the index cannot answer runs at once. |
| `after_tool` hook `scratchcrew hook after-tool` | The notes of the [code index](code-index.md#during-a-task) |
| `after_tool` hook `scratchcrew hook lookups` | After a long run of lookups, asks a worker with helpers to give the rest of the question to a helper |
| `after_tool` hook `scratchcrew hook answers` | Gives a worker of a task the answers of the planner that change its task and that came while it worked |
| Command tool `scratchcrew ask` | Gives a worker the tool `ask_planner` |
| The code tools of `scratchcrew serve` | Add a note to an answer that depends on a file that the graph program could parse only in part, with the lines to read |
| The web tools of `scratchcrew serve` | Answer at once while the same failure of several sites or searches shows that the [web does not answer](web-tools.md#when-the-web-does-not-answer). The first message of a worker names such tools. |
| `after_tool` hook `scratchcrew hook web` | While the way to the web is closed, adds a note after a command whose output shows a failed request |
| The run hook of the user, `run` of `[hooks]` | A program that hears of each escalation, each merged task and the end of a run. It runs beside the run with a time limit, and a failure is a warning. |
| Hooks of the user, `[[hooks.worker]]` | The hooks of crewhand that a user adds for the workers of some roles. They come before the hooks of scratchcrew, and the `before_tool` hook of the sandbox judges each call that they correct. |
| `worker/checks/comments.py` | Flags a change with many comments, comments that tell history or name a task or a line of the checklist, and a name or a text of the code that holds a line of the checklist |
| `worker/checks/copies.py` | Flags copied code, with [jscpd](https://github.com/kucherenko/jscpd) if it is installed |
| `scratchcrew plan check` | Checks the form of a plan: the fields of each ticket, the dependencies, the checklist lines and the width |
| The report gate of `scratchcrew delegate` | Asks a worker once more for a report without a status line |

The checks only advise. A worker that writes gets their findings once before it ends, and fixes the ones that are right. What remains stands below its report, and a reviewer gets the findings of the change in front of its task. A hook that guards a safety rule fails closed: if it fails, crewhand denies the call. A hook that only adds a note fails open.

## Tests

In `app`:

```bash
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The tests of `app` use fake search, web and browser servers.

The scripts in `worker/tests` run real workers of crewhand against a fake model server, `fake_model.py`, so they need no real model. They need `crewhand` (name it with `CREWHAND_BIN`), git, python3, bubblewrap and a built `scratchcrew` (name it with `SCRATCHCREW_BIN`).

A script that needs two tasks of a run in a certain order names the event, not a number of seconds. The goal of the task holds `RUN-AFTER=FILE TEXT`, and the worker writes only when that file in the test folder holds the text. The file is the log of the run, or a file that the script writes.

`scratchcrew run` has two options for these scripts, which `--help` does not show. `--poll-ms` sets the wait between two looks at the jobs, and `run-lib.sh` gives the scripts a short one in `quick`. `--first-pause` sets the seconds of the first pause without a model server.

| Changed part | Scripts |
|---|---|
| `scratchcrew plan make`, `scratchcrew plan fixes`, the skeleton | `planner.sh` |
| `worker/checks` | `checks.sh` |
| The sandbox, the fence, the room, the network, the keys | `sandbox.sh`, `sandbox-room.sh`, `sandbox-net.sh`, `sandbox-keys.sh`, `sandbox-workers.sh` |
| `scratchcrew delegate` | `worker-rules.sh`, `review-loop.sh`, `review-base.sh` |
| `scratchcrew workers`, `scratchcrew worker` and the states of the workers | `worker-rules.sh`, `review-loop.sh` |
| `scratchcrew run` | `run.sh` and the other `run-*.sh` scripts |
| `scratchcrew ask` | `ask-planner.sh` |
| The web cache | `web-cache.sh` |

Run `shellcheck` on each changed shell script. A test never makes the kernel stop a process, and never fills the memory or the disk.

The skill `skills/orchestrate` has scenario tests in `skills/orchestrate/eval`. They put a real model into one situation of a run, with a stand-in of `scratchcrew`, and check what it does. They need a real model, so they do not run in CI. Their program, `skill-eval`, and its contract test with the real outputs are in `app/crates/skill-eval/src`, and `cargo test` runs the contract test. See [the scenario tests](../skills/orchestrate/eval/README.md).

## The files that parts exchange

| File | Written by | Read by |
|---|---|---|
| The run folder of a worker, with the configuration of crewhand | `scratchcrew delegate` | crewhand, the hooks |
| The result file of a worker, as JSON, named by `RESULT` | `scratchcrew delegate` | `scratchcrew run` |
| `plan.run/state.json`, `summary.md` and `log.txt` | `scratchcrew run` | `scratchcrew wait`, `scratchcrew dash`, the orchestrator |
| `plan.answers.md` and `plan.starts` | `scratchcrew delegate`, `scratchcrew ask` | Later workers of the same plan |
| The event log, one JSON line for each event | `scratchcrew delegate`, `scratchcrew run` | `scratchcrew dash` |
| The sessions of the workers, as compressed JSON lines | crewhand | `scratchcrew dash`, `scratchcrew workers` |
| The lines of a provider, one JSON object for each library | A provider | `scratchcrew index` |
| The settings of the sandbox, as JSON | `scratchcrew delegate`, `scratchcrew run` | `scratchcrew sandbox` |

The format of each file is a typed struct in the module that owns it.
