# Development

This page is for people who change scratchcrew. It shows the parts, how a worker starts, where each kind of logic lives, and how to test a change. Read [CONTRIBUTING.md](../CONTRIBUTING.md) first. It is the short version of this page. The page [concepts](concepts.md) explains the words of the project, such as plan, ticket and role.

## The parts

| Part | Content |
|---|---|
| `app/` | `scratchcrew`, a Rust program. It holds the logic: the start of a worker, plans, reports, settings, the sandbox view, merges, the task runner, the code index and the web tools. |
| `worker/` | The prompts and skills of the workers, the sandbox wrapper, the checks, and the tests |
| `app/crates/providers/src/` | One [provider](providers.md) for each language, for the [code index](code-index.md) |
| `skills/orchestrate/` | The skill that turns a strong agent into the orchestrator |
| `deploy/` | The containers for the search page and the browsers, and the image that holds everything |
| `examples/` | Settings and a small plan that you can copy |

The worker harness `crewhand` is a separate project: [crewhand](https://github.com/Sub-Frontier-Dev/crewhand). It runs one agent for one task. scratchcrew writes its configuration, and crewhand knows nothing of scratchcrew.

## How a worker starts

```text
scratchcrew run  ->  scratchcrew delegate  ->  crewhand
```

1. `scratchcrew run` starts one process of `scratchcrew delegate` for each task, as `TASK_NO=N scratchcrew delegate ROLE plan.md`. A person or an orchestrator can start one too.
2. `scratchcrew delegate` chooses the model, writes the models, the prompts and the helpers into a run folder, and cuts the section of the task out of the plan.
3. It makes a work tree for a worker that writes and for a reviewer, unless the caller names one. Then it builds the code index and sets up the sandbox.
4. It writes the whole configuration of crewhand into the run folder, with the hooks, the command tools and the limits, and runs crewhand with the task on standard input. If a model breaks off without a report, it starts again or goes on in its session. If the length limit cut the report, the model goes on in its session and writes the report again. If no whole report comes, the worker fails, and its report is the longest part that came, below the line `Status: partial`.
5. When crewhand ends, `scratchcrew delegate` makes sure that the report has a status line. It runs the scripts of `worker/checks` on the change of a worker that writes, and the review loop if the caller asks for it. Then it keeps the change under a ref of your repository, and writes the result file and an event.

The code is in `app/crates/worker/src/delegate`. The file `mod.rs` holds the order of the steps, and the first doc comment of each other file says which part it does. `scratchcrew delegate --help` lists the variables that set up a worker.

## Where each kind of logic lives

Each kind of logic has one home. Put it there.

| Logic | Home |
|---|---|
| Parsing or deciding: plans, reports, settings, the sandbox view, merges, task states | The [crate](#the-crates) in `app/crates` that owns it |
| The command line: the commands, their flags and their help texts | `app/src` |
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
| `base` | before_tool, child_text, clock, closed_folders, code_marks, crewhand_outcome, engine, exit, flock, free_memory, git, gitignore, guard, paths, procs, prompts, run_dir, scope, shared_files, steps, thinking, vars | none |
| `testing` | testing | base |
| `plan` | design, label, plan, plan_check, plan_fix, plan_marks, report, skeleton, texts | base |
| `config` | config, roles, schedule, user_hooks | base, plan |
| `sched` | sched | base |
| `web` | browser, fetch, reach, search | base, config |
| `webcache` | source_fetch, webcache | base, config |
| `sandbox` | cache_layout, fence, luarocks, named, nuget, own_cache, python, room, rubygems, sandbox, sandbox_containers, sandbox_net, sandbox_run, tree_folders | base, config |
| `index` | index, lookups, web_note | base, config, web, sandbox |
| `providers` | providers | base, config, web, sandbox, index |
| `docs` | docs | base, config, web, index, providers |
| `setup` | setup | base, config, index, providers, docs |
| `serve` | server | base, config, web, webcache, index, docs, setup |
| `worker` | ask, change, crewhand, delegate, events, harness, inspect, plan_change, replay, review_task, stages, take, workers | base, plan, config, web, webcache, sandbox, index, setup |
| `planning` | plan_facts, plan_fixes, plan_make, plan_revise | base, plan, config, sandbox, worker |
| `run` | run | base, plan, config, sandbox, index, setup, worker |
| `ops` | container_program, ctl, dash, doctor | base, plan, config, webcache, sandbox, index, setup, worker, run |
| `skill-eval` | skill_eval | base, plan, config, worker, run |
| `binary` | cli, commands, offline | base, plan, config, sched, web, webcache, sandbox, index, providers, docs, setup, serve, worker, planning, run, ops, skill-eval |

The version, the Rust version, the lints and the version of each crate from outside are set once, in `app/Cargo.toml`. Each crate takes them with `workspace = true`.

`app/tests/crate_order.rs` holds this table and tests it. The table there is the source, and a test fails if the table here differs. Cargo refuses a cycle between crates. The test refuses a dependency that is no cycle but that the table does not allow. Its message names the manifest and the two crates. If you get this message, move what the crate needs into a crate that it may use, or let the caller pass the value in. A new module goes into the crate whose responsibility it shares.

A crate shows only what another crate uses: the lint `unreachable_pub` is on for each crate, and an item for its own crate is `pub(crate)`. The first doc comment of each `lib.rs` says what the crate is for, which rule it owns and who uses it.

The worker crate has a cycle inside it: `ask`, `delegate`, `harness` and `crewhand` use each other, because a worker can start a planner. A cycle inside one crate is allowed.

## Roles and prompts

`worker/prompts/roles.toml` lists, for each role, the prompt files, the skills that it can load, its code tools, and whether its file tools can write. When `scratchcrew delegate` starts a worker, it does this with them:

1. It joins the prompt files into the persona of the configuration of crewhand. An entry `skill:NAME` puts the body of that skill into the prompt, so the role never has to load its main skill. HTML comments are notes for maintainers, and `scratchcrew` removes them.
2. It links the skills of the role into a folder of the run folder and adds that folder to the skill list of crewhand. It writes nothing into your repository.
3. For a role with helpers, it adds one tool for each helper role, such as `start_scout`, and a text that tells when to use each. Each helper role gets its own prompt and skills.
4. It gives the worker the set of code tools that the entry `code` of the role names: `full` (the default), `basic`, `short` or `none`.

The files of `worker/prompts` reach these roles:

| File | Roles |
|---|---|
| `<role>.md` | That role, if the file exists |
| `shared.md` | Every role |
| `standards.md` | The planner, the writers and the reviewers. One list of rules for the code. |
| `standards-plan.md` | The planner, the senior and the reviewers. The rules for the data model and the checks. A coder gets them through its ticket. |
| `change.md` | The coder, the frontend worker and the senior |
| `reviewer.md`, `findings.md` | Every reviewer. How to review, and the form of a finding. |
| `review-plan.md` | The reviewers of a plan |
| `review-iteration.md` | The reviewer of an iteration. If the setting `iteration_runs_product` is on, its task also holds `review-run.md`. |
| `final-reviewer.md`, `review-run.md` | The final reviewer. Its task also says what the review checks against: the plan, or the task file of work without a plan. |
| `task-review.md` | The task of a `task-reviewer`. `scratchcrew` fills it. |
| `fix-ticket.md` | The one task that `scratchcrew plan fixes` writes for a small set of review findings. `scratchcrew` fills it. |
| `plan-fixes.md` | The planner of `scratchcrew plan fixes` for a larger set of review findings: the step that writes the fix tasks. `scratchcrew` fills it. |
| `plan-one-part.md`, `plan-one-part-split.md`, `plan-notes.md` | The planner of `scratchcrew plan make` for a goal of one part: the step that writes the plan of one task, the step that goes on with the skeleton when that task does not fit, and the frame of each file of research notes. `scratchcrew` fills them. |
| `code-index.md` | Every role that plans, researches or reviews, and the senior. The coder and the frontend worker get `code-index-coder.md`, and the scout gets `code-index-small.md`. |
| `helpers.md` | Every role with helpers |
| `handover.md` | The coder and the frontend worker: when and how to hand a task over to a stronger role. |
| `helper-facts.md` | The scout, the researcher and the code researcher. A helper reports facts with their sources, and the worker that asked decides. |

Put a rule into the one file that reaches exactly the roles that need it. Search `worker/prompts`, `worker/skills` and `skills/orchestrate` for the rule first. Two texts of one rule drift apart.

Workers read the skills in the folders `.agents/skills` and `.scratchcrew/skills` of the repository. They do not read `.claude/skills`. Text that code sends to a model, such as a review task or a note, is also a file in `worker/prompts`.

### Add a role

1. Write the prompt file `worker/prompts/NAME.md`.
2. Add a table `[NAME]` to `roles.toml` with its files and skills. The file tools of a role can only read, unless its table says `files = "write"`.
3. Add the name to the list of built-in roles in `app/crates/config/src/roles.rs`. If the role takes the settings of another role when `scratchcrew.toml` has no table for it, name that other role there.
4. Add the stage of the role to the table `OF_ROLE` in `app/crates/worker/src/stages.rs`. The event log names the stage of each worker.
5. Add the name to the role table of the page [concepts](concepts.md#roles) and to the skill [orchestrate](../skills/orchestrate/SKILL.md).
6. Run `cargo test`. Its tests make sure that each built-in role has a stage and a prompt with the report rules.

## Notes, hooks and checks

Some rules need no model. They know no language or framework.

| Mechanism | What it does |
|---|---|
| Notes of crewhand | Ask the model to go on after an answer that reached the length limit, and tell it when its planned time is over and how full its context window is |
| `before_tool` hook `scratchcrew sandbox call` | Gives the file tools the view of the sandbox: it refuses a call that names a path which the sandbox hides |
| `before_tool` hook `scratchcrew hook before-tool` | Refuses the first command of a worker that reads a library by hand, names the way through the code index, and brings the library into the index. The same command runs when the worker sends it again. If the index cannot answer for the library, the command runs at once. |
| `after_tool` hook `scratchcrew hook after-tool` | The notes of the [code index](code-index.md#during-a-task) |
| `after_tool` hook `scratchcrew hook lookups` | After a long run of lookups, asks a worker with helpers to give the rest of the question to a helper |
| `after_tool` hook `scratchcrew hook answers` | Gives a worker the answers of the planner that change its task and that came during its work |
| Command tool `scratchcrew ask` | Gives a worker the tool `ask_planner` |
| The code tools of `scratchcrew serve` | Refuse the graph projects of other repositories. If an answer depends on a file that the graph program could parse only in part, they add a note with the lines to read. |
| The web tools of `scratchcrew serve` | While the same failure of several sites or searches shows that the [web does not answer](web-tools.md#when-the-web-does-not-answer), they answer at once. The first message of a worker names such tools. |
| `after_tool` hook `scratchcrew hook web` | While the way to the web is closed, adds a note after a command whose output shows a failed request |
| The run hook of the user, `run` of `[hooks]` | A program that hears of each escalation, each merged task and the end of a run. It runs beside the run with a time limit, and a failure is a warning. |
| Hooks of the user, `[[hooks.worker]]` | The hooks of crewhand that a user adds for the workers of some roles. They come before the hooks of scratchcrew, and the `before_tool` hook of the sandbox judges each call that they correct. |
| `worker/checks/comments.py` | Flags a change with many comments, comments that tell history or name a task or a line of the checklist, and a name or a text of the code that holds a line of the checklist |
| `worker/checks/copies.py` | Flags copied code. It needs [jscpd](https://github.com/kucherenko/jscpd), and finds nothing without it. |
| `scratchcrew plan check` | Checks the form of a plan: the fields of each ticket, the dependencies, the checklist lines and the width |
| The report gate of `scratchcrew delegate` | Asks a worker once more for a report without a status line |

The scripts of `worker/checks` only advise. A worker that writes gets their findings once before it ends, and fixes the ones that are right. What remains stands below its report, and a reviewer gets the findings of the change in front of its task. A hook that guards a safety rule fails closed: if it fails, crewhand denies the call. A hook that only adds a note fails open: if it fails, the worker goes on without the note.

## Tests

In `app`:

```bash
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The tests of `app` use fake search, web and browser servers.

The file `app/crates/providers/lists.jsonl` holds the libraries that each [provider](providers.md) lists for the small projects in `app/tests/provider_rules/beds.rs`. If a provider lists or names these libraries in another way, a test fails. If you want the change, write the file again and commit it with your change:

```sh
SCRATCHCREW_WRITE_LISTS=1 cargo test --test provider_rules
```

The index keeps the list of libraries of each repository, and it uses a kept list only as long as this file stays the same. So a changed file replaces the kept lists on each computer, and any other change of the code keeps them. If your change concerns a kind of library that no project there has, add this kind to a project first.

The scripts in `worker/tests` run real workers of crewhand against a fake model server, `fake_model.py`, so they need no real model. They need `crewhand` (name it with `CREWHAND_BIN`), git, Python 3, bubblewrap and a built `scratchcrew` (name it with `SCRATCHCREW_BIN`).

A script that needs two tasks of a run in a certain order names the event, not a number of seconds. The goal of the task holds `RUN-AFTER=FILE TEXT`, and the worker writes only when that file in the test folder holds the text. The file is the log of the run, or a file that the script writes.

`scratchcrew run` has two flags for these scripts, which `--help` does not show. `--poll-ms` sets how many milliseconds the run waits between two looks at its jobs. The variable `quick` of `run-lib.sh` gives the scripts a short wait. `--first-pause` sets the first pause of an endpoint: how many seconds the run starts no new job there after the first worker that got no answer from its model server.

| Changed part | Scripts |
|---|---|
| `scratchcrew plan make`, `scratchcrew plan fixes`, the skeleton | `planner.sh` |
| `worker/checks` | `checks.sh` |
| The sandbox, the fence, the room, the network, the keys | `sandbox.sh`, `sandbox-room.sh`, `sandbox-net.sh`, `sandbox-keys.sh`, `sandbox-workers.sh` |
| `scratchcrew delegate` | `worker-rules.sh`, `review-loop.sh`, `review-base.sh`, `task-files.sh`, `reasoning-replay.sh` |
| `scratchcrew workers`, `scratchcrew worker` and the states of the workers | `worker-rules.sh`, `review-loop.sh`, `reasoning-replay.sh` |
| `scratchcrew run` | `run.sh` and the other `run-*.sh` scripts |
| `scratchcrew ask` | `ask-planner.sh` |
| The web cache | `web-cache.sh` |

Run `shellcheck` on each changed shell script. A test never makes the kernel stop a process, and never fills the memory or the disk.

The skill `skills/orchestrate` has scenario tests in `skills/orchestrate/eval`. They put a real model into one situation of a run, with a stand-in of `scratchcrew`, and grade what it does. CI does not run them, because they need a real model. Their program, `skill-eval`, is in `app/crates/skill-eval/src`. The contract test there compares the outputs of the stand-in with those of the real `scratchcrew`, and `cargo test` runs it. See [the scenario tests](../skills/orchestrate/eval/README.md).

## The files that parts exchange

| File | Written by | Read by |
|---|---|---|
| The run folder of a worker, with the configuration of crewhand | `scratchcrew delegate` | crewhand, the hooks |
| The result file of a worker, as JSON. The variable `RESULT` names it. | `scratchcrew delegate` | `scratchcrew run` |
| `plan.run/state.json`, `summary.md` and `log.txt` | `scratchcrew run` | `scratchcrew wait`, `scratchcrew dash`, the orchestrator |
| `plan.answers.md`, the answers of the planner | `scratchcrew ask` | Later workers of the same plan |
| `plan.starts`, the commit that each task starts from | `scratchcrew delegate` | The review of a join |
| The event log, one JSON line for each event | `scratchcrew delegate`, `scratchcrew run` | `scratchcrew dash`, `scratchcrew workers`, `scratchcrew worker`, `scratchcrew run` |
| The sessions of the workers, as compressed JSON lines | crewhand | `scratchcrew dash`, `scratchcrew workers` |
| The lines of a provider, one JSON object for each library | A provider | `scratchcrew index` |
| The settings of the sandbox, as JSON | `scratchcrew delegate`, and `scratchcrew check`, which `scratchcrew run` starts | `scratchcrew sandbox` |

The format of each file is a typed struct in the module that owns it.
