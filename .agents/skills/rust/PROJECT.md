# The Rust rules in scratchcrew

`SKILL.md` in this folder holds the rules. It is shared with the repository crewhand. This file names what belongs to scratchcrew alone: the crate, the home of each rule and one example of each form.

## The crates

The folder `app` is a Cargo workspace in edition 2024. Its package `scratchcrew` is the command line: `src/main.rs` with `clap` derive, and the modules `cli`, `commands` and `offline`. Each other crate is one responsibility, in `app/crates/NAME`, with the name `scratchcrew-NAME`. `app/tests/crate_order.rs` holds which crate may use which, and `docs/development.md` shows that table. A crate from outside is named once, in `[workspace.dependencies]` of `app/Cargo.toml`, and a crate of the workspace takes it with `workspace = true`. Read that table before you add a crate. The lint tables are `[workspace.lints]` in `app/Cargo.toml`, and `app/clippy.toml` holds what tests may do. The settings of rustfmt are in `app/rustfmt.toml`. Run `cargo fmt --all`.

A crate has a small public surface. Its `lib.rs` names its modules and says in its first doc comment what the crate is for, which rule it owns and who uses it. An item that only its own crate uses is `pub(crate)`: the lint `unreachable_pub` of the workspace holds that.

## Homes

| Question | Home |
|---|---|
| A value of `/proc`, a signal to a process group, whether a job runs | `procs.rs` of `scratchcrew-base` |
| A call of git | `git.rs` of `scratchcrew-base` |
| A folder of scratchcrew on the computer, the home folder, a random name | `paths.rs` of `scratchcrew-base`. It is the one reader of HOME. |
| A file lock | `flock.rs` of `scratchcrew-base`: `flock::open`, `flock::Held` and `flock::held_elsewhere` |
| The layout of a folder that `scratchcrew` keeps | `cache_layout::Layout`, `run_dir::RunDir` and `events::path` |
| A labeled line of model text, such as `Status:` or `Check wrong:` | `label.rs`. Do not write another reader of `Label: value`. |
| A script that a test writes and runs, and the folder of a test | the crate `scratchcrew-testing`: `script` and `Folder`. A name of a folder comes from `paths::random_hex`. |
| A text that a model reads | a file in `worker/prompts` with placeholders. `plan_make::prompt` and `review_task.rs` read such files. |

## Examples of each form

- An error message that names the next step: the messages in `app/crates/index/src/index/source.rs`.
- An invariant in an `expect`: `expect("each task of the plan has a state")`.
- A byte index that cannot panic: `plan.rs` uses `rest.get(..name.len())`.
- A poisoned lock that does not stop the program: `browser.rs`.
- Enums in place of strings: a role, a verdict, the status of a report and the state of a task. `State` in `run/state` and `Code` in `prompts.rs` show the form.
- A reason as an enum: `Cause` in `run/state`.
- A typed struct in place of a JSON value: `WorkerView` in `workers.rs` and `Event` in `events.rs`. For the data of crewhand, the types of the crate `crewhand-protocol`: `workers/session.rs` reads each line of a session file into its `Line` and `Head`.
- An own file format with `deny_unknown_fields`: `Recipe` in `prompts.rs`.
- A module doc that names its rule: `sandbox.rs` and `plan.rs`.
- Named constants: `plan::FIELDS` and `exit::NO`.
- A pure decision with a table test: `run/admission.rs` and `inspect::own_tree`.
- A format that code reads back from a model: `skeleton::COLUMNS` fills `{COLUMNS}`.
- A pid with its start time: the start event in `events.rs`.
- A test that makes and removes its folder: the tests of `run/state`.

## What holds for scratchcrew alone

- The crate has no `thiserror` yet. Add it for an enum of the kinds of a failure, and say why in the commit.
- Side work whose failure is harmless is, for example, one line of the event log.
- `pub` is for items that `main.rs` or the tests in `app/tests` use.
- The only shell line is the `Check` command of a task, because the plan gives it as a shell line.
- A walk of the process tree of a worker stops at a nested worker, which has its own `scratchcrew delegate`.
- A rule that guards safety follows `.agents/skills/harness-change/SKILL.md`.
- Text that `scratchcrew` adds for a model, such as a finding, follows `.agents/skills/worker-prompts/SKILL.md`.
- Tests of a whole command or server go into `app/tests`, with the fake servers that those files use.
- The doc of a command describes the struct that it prints for shell scripts and hooks.

## More searches on a diff

Run them on `git diff -U0 -- app`.

| Search the added lines for | It can mean |
|---|---|
| `"lock"`, `".done"`, a file or folder name in quotes | a layout name outside its owner |
| `.lock()`, `try_lock` on a `File` outside `flock.rs` | a lock that only a close frees |
| `Command::new("git")`, `/proc`, `kill` | a second wrapper beside `git.rs` and `procs.rs` |
