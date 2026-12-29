---
name: harness-change
description: Where a change of the harness goes, how to move logic out of shell into scratchcrew, and which checks prove it. Use before you change the start of a worker (app/crates/worker/src/delegate), worker/sandbox, worker/checks or the config of crewhand that scratchcrew writes, and before you add a scratchcrew command that a hook or a script calls.
---

# Changing the harness

The harness is what surrounds crewhand: `scratchcrew delegate` starts one worker, the sandbox hides the home folder, hooks and command tools act inside the loop of a worker, and checks read the result. The logic of all of these belongs in `scratchcrew`. Read the section "Where code goes" of `AGENTS.md` first. This skill gives the method.

## 1. Find the one home

Answer these questions in order. Stop at the first yes.

1. Does the change parse text, JSON, TOML, YAML or Markdown? Does it decide between cases, hold a list or a default, or compute a value? Then it goes into the crate of `app/crates` that owns its kind, as the table of crates in `docs/development.md` shows. A step of the start or the end of a worker goes into `app/crates/worker/src/delegate`.
2. Does it change the config of crewhand? Then it goes into `app/crates/worker/src/crewhand.rs`, or into `app/crates/worker/src/harness.rs`, which decides the hooks and command tools of a worker.
3. Does it react to a tool call or a message inside the loop of a worker? Then it is a hook or a command tool of crewhand: a `scratchcrew` command that the config names, as `scratchcrew sandbox call`, `scratchcrew hook after-tool` and `scratchcrew ask` are. crewhand keeps no copy of the rule.
4. Does it only start a process, set a variable, make a folder or pass a file? Then it is shell. It is one line or a few, and it calls `scratchcrew` for the rest.

Then search for an existing home. Search for the key words of the rule in `app`, `worker` and `docs`: field names, file names, variable names and constants. If the rule exists, call it. If it exists twice, remove the second copy first. Then make your change once.

## 2. Move logic out of shell or Python

Use this method when your change touches a block that parses or decides. Copy the pattern of `scratchcrew plan check` (`app/crates/plan/src/plan_check`) and `scratchcrew sandbox` (`app/crates/sandbox/src/sandbox.rs`).

1. Write down what the old code does, as inputs and outputs. Turn its existing tests, such as the cases of a script in `worker/tests`, into Rust unit tests first.
2. Write a module with one job. Its first doc comment names the rule that it owns and each user of it.
3. Add a subcommand in `app/src/cli.rs`, in a group that fits, such as `scratchcrew plan ...`, `scratchcrew sandbox ...` or a new group for reports. Keep the logic in the module. `cli.rs` only declares the arguments, and `main.rs` and `offline.rs` only call the module and print.
4. Give the result as JSON of one serde struct, or as one value per line. Give the exit status a named constant, as `plan_check::ERRORS` does.
5. Replace the old block with one call of the command. Delete the old code in the same commit. Keep no fallback copy "for safety", because the copies then drift apart. `scratchcrew plan check` shows the form.
6. Run the end-to-end script in `worker/tests` that covered the old block. It must pass without a change to its expectations.

A process start of `scratchcrew` costs a few milliseconds. This is fine once per worker. Some answers cannot change while a worker runs. For such an answer, a hook that runs on each tool call can read it from the run folder, which `scratchcrew delegate` fills once. Measure before you add a cache.

## 3. Rules for shell

- Each script starts with `set -euo pipefail` and passes `shellcheck` without a new warning. A `# shellcheck disable` names the reason on the same line.
- Quote every expansion. Pass arguments in arrays, never in a string that the shell splits again.
- `|| true` hides a failure. Use it only where a failure is expected and harmless, and say why in a comment.
- Under `pipefail`, `cmd | head` can fail because `head` closes the pipe. Read the whole output, or let `scratchcrew` do the cut.
- No program of another language inside the script: no heredoc of Python or JavaScript, and no awk program over one line.
- No JSON or YAML built with `printf` and inserted paths or values. No JSON read with grep or sed. The config of crewhand comes from `scratchcrew delegate`.
- No new text protocol between processes. Examples are a first line such as `worktree: PATH`, a marker in an HTML comment, `KEY=VALUE` lines and a list joined with `:`. Each breaks on a value that holds its separator, and each needs a parser on each side. Put the value into the result file of a worker, or into the JSON output of a `scratchcrew` command.
- No text for a model in a script: no `printf`, `echo` or heredoc that writes a task, a note or a correction. `scratchcrew` builds it from a file in `worker/prompts`, as `app/crates/worker/src/review_task.rs` does.
- No copy of a name or a list that `scratchcrew` owns: the files of the run folder, the variables of a worker, the roles, an exit status. Ask `scratchcrew` for it.
- The environment variables of `scratchcrew delegate` are its interface (`app/crates/worker/src/delegate/settings.rs`). A new variable needs a reason that no existing one covers. List it in the help text in `app/src/cli.rs` and in the doc that describes it. If no nested worker may inherit it, add it to `harness::WORKER_VARS`.

## 4. Rules for hooks and command tools

- A hook or a command tool is a `scratchcrew` command. It reads the JSON of crewhand on standard input and answers in the JSON of crewhand, through serde structs (`docs/hooks.md` of crewhand). `scratchcrew sandbox call` shows the form.
- The config names the command with absolute paths, from `app/crates/worker/src/harness.rs`. Never build the command line in a script.
- Decide on purpose what happens when the command gives no answer. crewhand denies a call when a `before_tool` hook fails, so a safety rule there fails closed. An `after_tool` hook only adds a note, and its failure leaves the call as it was.

## 5. Safety checks fail closed

The sandbox, the fence, the folder rules and the limits of `scratchcrew run` guard the computer and its secrets. Such a check that misses one member of a class is open to that member. Use this method for each check that guards something.

1. Name what is safe, and refuse all else. A list of the dangerous cases always misses one: a new key of a tool, a new shared folder, a new form of a path. The fence counts each string as a path unless its key names a text.
2. Check the object that the program will use, not its name. Resolve a link and check its target. Read a path in each form: `~`, relative, with `..`, as `file://`.
3. Cover the whole class of a guarded folder. The folder of a task file can be the home folder or a folder that holds it. It can be a shared system folder, such as `/tmp` or the runtime folder of the user. It can be the top of a checkout. Keep the list as a `const` in `scratchcrew`.
4. Give a missing, unknown or unreadable value the safe answer. A role without a setting gets a finite default as a named constant, not "no limit". A value that does not parse is an error. A tree nested deeper than the limit is refused.
5. Test the members that no run shows: an unknown key, a link, each special folder, a missing setting, a value too deep.

## 6. Stay neutral

Search your diff for names of languages, frameworks, build tools and package managers. Examples are gradle, maven, npm, cargo, kotlin, pytest and quarkus. Each hit must be data in `app/crates/providers/src` or in the lists of toolchains and caches of the sandbox. A hit in a prompt, a check, the plan format or a branch of control flow breaks the rule. The same change must work for a Lua project and for a Kotlin project.

## 7. Prove it

| Changed part | Commands |
|---|---|
| `app` | `cargo test` and `cargo clippy --all-targets` in `app` |
| any shell script | `shellcheck` on the script |
| `app/crates/plan/src/report.rs`, `worker/checks` | `worker/tests/checks.sh` |
| `app/crates/planning/src/plan_make.rs`, `app/crates/plan/src/skeleton.rs`, the plan check of a planner | `worker/tests/planner.sh` |
| `worker/sandbox`, `app/crates/sandbox/src/fence.rs`, `app/crates/sandbox/src/sandbox.rs`, `app/crates/sandbox/src/sandbox_run.rs`, `app/crates/sandbox/src/room.rs`, `app/crates/sandbox/src/sandbox_net.rs` | `worker/tests/sandbox.sh`, `worker/tests/sandbox-room.sh`, `worker/tests/sandbox-net.sh`, `worker/tests/sandbox-keys.sh` and `worker/tests/sandbox-workers.sh` |
| `app/crates/worker/src/delegate` | `worker/tests/worker-rules.sh`, `worker/tests/reasoning-replay.sh`, `worker/tests/review-loop.sh`, `worker/tests/review-base.sh` and `worker/tests/sandbox-workers.sh` |
| `scratchcrew run` | `worker/tests/run.sh` and the other `run-*.sh` scripts in that folder |
| `app/crates/worker/src/ask.rs` | `worker/tests/ask-planner.sh` |
| the web cache | `worker/tests/web-cache.sh` |

The scripts use the fake model server `worker/tests/fake_model.py`, so they need no real model. They share their setup through `lib.sh`, `run-lib.sh` and `sandbox-lib.sh`. `model.sh` starts the fake model on a port that the server picks itself, and gives `free_port` for other servers, so that scripts can run at the same time. A new script starts its servers through it and uses no fixed port. A new behavior in the loop of a worker needs a case for the fake model.

Rules for the test scripts:

- A test of a limit reads the limit, for example from the scope of a waiting command, and checks that a command under it runs. It never exceeds the limit. Otherwise the kernel stops the process, and the desktop and other programs on the computer feel each such stop.
- No test fills the memory or the disk, and no test starts more heavy processes at once than a run of one worker does.
- The size limits of shell hold for test scripts. Split a script over 150 lines into one file for each part, with the shared setup in one file, before you add a case.
- `fake_model.py` is a Python helper. Port it to `scratchcrew` before you add more than a small change.

Then update the doc of the part: `docs/isolation.md`, `docs/running-a-plan.md`, `docs/configuration.md`, the table of notes, hooks and checks in `docs/development.md`, and `README.md`.

## 8. Check the diff

Run these searches before you commit. Each hit needs a reason that the rules above allow.

- In the added lines of shell: `printf` with `{` or `:`, a heredoc, `awk`, `sed` and `grep` on a JSON file. Also `paste -sd`, `<!--`, `KEY=` lines in a file that another program reads, and a sentence in quotes. Each is a format, a parser or prompt text in shell.
- In the whole diff: a literal file name of the run folder or of the cache, such as `stop-note` or `.lock`, outside the type that owns it.
- `wc -l` on each changed script, against the limits in `AGENTS.md`.
