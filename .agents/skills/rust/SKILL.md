---
name: rust
description: Rust rules for the scratchcrew binary in app. They cover errors with anyhow, panics, enums and structs in place of strings and JSON values, and modules with one job. They also cover decisions apart from effects, processes and locks, prompt text, tests, clippy, layout and the searches to run on a diff. Use before you write, change or review Rust in app.
---

# Rust in `app`

`scratchcrew` is one crate in edition 2024. It has a library (`src/lib.rs`) and a binary (`src/main.rs`) with `clap` derive. It uses tokio, axum, rmcp, reqwest, serde, serde_json, toml and anyhow. Read `app/Cargo.toml` before you add a crate.

These rules take the parts of the [Microsoft Pragmatic Rust Guidelines](https://microsoft.github.io/rust-guidelines) that fit one application crate. The guideline ids are in brackets. Read a guideline there when a rule here is not enough.

## Errors

- A function that can fail returns `anyhow::Result` [M-APP-ERROR]. Add context at each call of the file system, the network or a process: `.with_context(|| format!("cannot read the note {}", file.display()))`. Refuse bad input with `bail!`.
- An error message is lower case and plain English. It names the object that failed. If the user can act, it names the next step, as the messages in `app/src/index/source.rs` do.
- A caller that acts by the kind of failure gets an enum of the kinds. Never match on the text of an error. The crate has no `thiserror` yet. Add it for such an enum, and say why in the commit.
- Do not drop an error. `let _ =` and `.ok()` are only for side work whose failure is harmless, such as one line of the event log. A comment says why the failure is harmless.
- A value of a setting or a file that does not parse is an error. `.ok()` or `filter_map(.. .ok())` on such a parse drops it without a word, and a default then looks like a real value.
- Check first, then act. Write a file, send a signal or change state only after each check of the command passed. A command that fails leaves no trace.
- For a child process, check the exit status, and put its error output into the context.

## Panics

- No `unwrap()` outside tests, also not in `main.rs`.
- `expect` is only for an invariant that this code itself made true. Its message states the invariant, such as `expect("each task of the plan has a state")` [M-PANIC-ON-BUG, M-PANIC-MESSAGE]. Input, files, the network, processes and the environment never reach an `expect`.
- A shape where the case cannot happen beats an `expect`. Look a value up once and pass the reference on. Do not call `map.get_mut(&n).expect(..)` again in each method. If your diff adds a second `expect` with the same message, or a message such as "checked" that names no invariant, change the shape.
- `v[i]` and `s[a..b]` panic too. On data from outside, use `get`. A byte index into a `str` panics inside a character that is not ASCII. `plan.rs` uses `rest.get(..name.len())` for this reason.
- A poisoned `Mutex` is no reason to stop. Use `lock().unwrap_or_else(|poisoned| poisoned.into_inner())`, as `browser.rs` does. `lock().ok()?` is wrong too: it drops the data without a word.

## Types over strings

- A value with a fixed set of cases is an enum with serde names [M-STRONG-TYPES]. Examples are a role, a verdict, the status of a report and the state of a task. `State` in `run/state.rs` and `Code` in `prompts.rs` show the form. A `String` field whose doc comment lists its allowed words is a missing enum. If you change such a field, make it an enum.
- A comparison of our own data with a word is a missing enum: `== "senior"`, `contains("done")`, `starts_with("blocked")`. So is a list of strings in a `const` that code matches against.
- A reason that code reads later is an enum, not text. The text for a person comes from the enum. `Cause` in `run/state.rs` shows the form. Free text loses the reason, and the next step has to guess it.
- `serde_json::Value` and `json!` belong only at the border, in the line that reads or writes the bytes. A value that code passes on, stores or matches is a struct with `Serialize` and `Deserialize`. `WorkerView` in `workers.rs` and `Event` in `events.rs` show the form. A reader that accepts one field as a string or a number is a sign of an untyped writer. Fix the writer.
- A serde enum gets its words from serde. Do not write a second `fn name` that repeats them.
- A path is a `Path` or a `PathBuf`. Join it with `join`, never with `format!`.
- A time span is a `Duration`. Ids of two kinds that must not mix get a newtype each.
- Parse at the border. Settings, files and the output of other programs become typed structs at once, with serde. Our own file formats use `#[serde(deny_unknown_fields)]`, as `Recipe` in `prompts.rs` does. Inner code gets the struct and never the text.
- Output for shell scripts and hooks is a `#[derive(Serialize)]` struct, printed with serde_json, or one plain value per line. The struct is the format. The doc of the command describes it.

## Modules

- One module has one job. Its first `//!` comment names the job, the rule that it owns and the users of that rule [M-MODULE-DOCS]. `sandbox.rs` and `plan.rs` show the form.
- `main.rs` parses the arguments and calls one function of the library. Logic lives in the library, where tests reach it.
- Split a file over 1000 lines or a function over 60 lines by job before you add to it. Do the split in a commit of its own. clippy refuses a function over 60 lines outside tests, and CI refuses a file over 1000 lines.
- Make an item `pub` only if another module uses it. Before you write `pub`, search for the name outside its file. Only other modules of the library use it: `pub(crate)`. Only its own file uses it: private. `pub` is for items that `main.rs` or `app/tests` use.
- A limit, a field name or an exit status is a rule. It exists once, as a `pub const` of the module that owns it. `plan::FIELDS` and `exit::NO` show the form. A module doc names the constant, not its value.
- One question has one function. Before you write a predicate or a helper, search for one that answers the same question: whether a job runs, the time now, the home folder, a value of `/proc`, a signal to a process group, a call of git. `procs.rs` owns `/proc` and the signals. `git.rs` owns git. A second helper that differs in one detail splits the class, and a later fix reaches only one half.
- One type owns the layout of each folder that `scratchcrew` keeps, and names each file and folder in it. `index::cache::Layout`, `run_dir::RunDir` and `events::path` show the form. A `format!("{name}.lock")`, a `join("stop-note")` or a second default path outside that type is a copy.

## Decisions apart from effects

- A choice between cases is a pure function of plain inputs, with a table test. The caller gathers the inputs, calls the function and acts on the result. `run/admission.rs` and `inspect::own_tree` show the form.
- A function that reads files, starts processes or awaits, and also decides, has no unit test for its decision. If you fix a bug in such a function, first move the decision out. Pass a process tree, a clock or a call of the planner in as a value or a closure.
- A `match` on an enum of this crate names each variant. It has no `_` arm, also not in the dispatch of subcommands. Then the compiler names each place that a new variant must reach. A `_` arm is fine on outside data, such as a string or a number.
- A missing setting gets a finite default as a named `const`, and the doc of the setting names it. `u32::MAX`, `None` as "no limit", or a guessed value for an empty cell hides the gap. A rule that guards safety fails closed. See `.agents/skills/harness-change/SKILL.md`.

## Processes and files that jobs share

- Find a process by an id that the harness recorded, not by a guess from command lines. A pid can be reused, so record its start time with it, as the start event in `events.rs` does. A walk of the tree of a worker stops at a nested worker, which has its own `scratchcrew delegate`.
- Never delete a lock file. Else a job that holds the old file and a job that opens a new one both hold the lock. Open a lock file without truncating it.
- Open, take and look at a file lock only through `app/src/flock.rs`: `flock::open`, `flock::Held` and `flock::held_elsewhere`. `Held` unlocks when it is dropped. A close alone leaves the lock with each copy of the handle that a child of another thread holds until it starts its program, and a second job then sees a job that has ended.
- Hold a lock for the whole work that it guards, also for the removal at the end. A temporary or download folder of a project takes the lock of that project. Its lock name comes from the type that owns the layout.
- Test each lock with a second handle that holds it, and check that the other side waits or skips.

## Processes, git and async

- Start a program with `Command::new(program).args(..)`. Never build a shell line from values. The only shell line is the `Check` command of a task, because the plan gives it as a shell line.
- Run git through the helpers of the module that already does it, such as `git.rs`. Add a step there and do not write a second wrapper.
- In async code, use `tokio::process` and `tokio::fs`, or `spawn_blocking` for long work that blocks. Do not hold a `std::sync::Mutex` guard across an `.await`. A file lock and a `sleep` block too.
- Work that must finish does not run as a spawned task of a runtime that ends with the command. The runtime drops the task, and `kill_on_drop` stops its child. Wait for it, or start it as its own process.

## Text for models

- No prompt text in Rust. A text that a model reads is a file in `worker/prompts` with placeholders. `plan_make::prompt` and `review_task.rs` read such files. A sentence in a Rust string escapes the checks of the prompt build, and a search of `worker/prompts` does not find it.
- A format that code reads back from a model, such as the columns of a table, is a `const` in Rust. The const fills the placeholder in the prompt, as `skeleton::COLUMNS` fills `{COLUMNS}`. The code reads the table by the names of its header row, not by position.
- Read a labeled line of model text, such as `Status:` or `Check wrong:`, with `label.rs`. Do not write another reader of `Label: value`.
- Text that `scratchcrew` adds for a model, such as a finding, follows `.agents/skills/worker-prompts/SKILL.md`: no capitals for stress and no history.

## Tests

- Unit tests sit in `#[cfg(test)] mod tests` at the end of the file that they test. Tests of a whole command or server go into `app/tests`, with the fake servers that those files use.
- A test gives an input and checks the output. Write the expected value by hand, from the specification or a real sample. Never compute it with the code under test [M-TAUTOLOGICAL-TESTS].
- A test of a parser of model text holds the real variants that models write: bold field names, dashes in place of colons, quotes, missing lines and text that is not ASCII. It also holds sentences that only name the label, deny it or quote it in code marks. A bug in such a parser adds its sample and the other variants of its class.
- Test the cases that a normal run does not reach. Examples are a missing setting and its default, an unknown key and a nested instance of the same kind. Others are a link to another file and a restart. Tests that pass prove nothing about a path that no test takes.
- A test makes its folder with `std::env::temp_dir()` and a name from `config::random_hex`, and removes it at the end, as `run/state.rs` does.
- `unwrap()` is fine in tests.

## Lints and layout

- `cargo clippy --all-targets` shows no new warning. Fix the cause. If a lint is wrong in one place, put `#[expect(clippy::name, reason = "...")]` on the smallest item. Do not use `#[allow]` on a whole module [M-LINT-OVERRIDE-EXPECT].
- The table `[lints.clippy]` in `app/Cargo.toml` holds the rules of this skill that clippy can check, each as `deny`: no `unwrap`, no panic macro, no catch-all arm on an enum, no `#[allow]`, a reason on each `#[expect]`. `app/clippy.toml` lets tests use `unwrap`, `expect` and `panic!`. A match on an enum of another crate, such as `serde_json::Value`, names its variants too.
- The code is formatted with rustfmt (`app/rustfmt.toml`, width 180), and CI checks it. Run `cargo fmt` before you commit.
- Comments follow `AGENTS.md`: they say why, never what and never history. A module has a doc comment (`//!`) of at most about five lines that names the rule that it owns and its users. Error texts tell no history either. Evidence from experiments goes into the commit message, not into a comment or a document.
- After you move, insert or split a function, read the doc comment above each changed item. A comment that now sits above the wrong item is a common slip of an edit.

## Check the diff

Run these searches on `git diff -U0 -- app` before you commit. Each hit needs a reason that the rules above allow.

| Search the added lines for | It can mean |
|---|---|
| `serde_json::Value`, `json!(` | an untyped value past the border |
| `== "`, `.contains("`, `starts_with("` on a field | a missing enum |
| `_ =>` | a catch-all arm on an enum of this crate |
| `.ok()`, `let _ =`, `.ok()?` | a dropped error, without a comment why |
| `.expect(` | a repeated lookup, or a message without an invariant |
| `"lock"`, `".done"`, a file or folder name in quotes | a layout name outside its owner |
| `remove_file` on a lock | a deleted lock file |
| `.lock()`, `try_lock` on a `File` outside `flock.rs` | a lock that only a close frees |
| `Command::new("git")`, `/proc`, `kill` | a second wrapper |
| a sentence in a string literal | prompt text in Rust |
| a number literal that is a limit or an exit status | a second copy of a rule |
| `pub ` on a new item | an item that only its module uses |

Then count: `wc -l` on each changed file, and the lines of each function that you changed. Over the limits of the section "Modules", split first.

## Crates

- Look up the API of a crate at the version in `Cargo.lock` before you call it: in the code index, or in the source of the crate in the cargo registry. Do not write a signature from memory.
- Add a crate only if the standard library and the crates of `Cargo.toml` cannot do the job. Name the reason in the commit. Its license must allow the use in an AGPL-3 program, such as MIT, Apache-2.0, BSD or MPL-2.0.

## Sources

- [Microsoft Pragmatic Rust Guidelines](https://microsoft.github.io/rust-guidelines), MIT license. A version for agents is at `agents/all.txt` on that site. We took no text, only the ids above. We left out its rules for libraries and workspaces of many crates, because `scratchcrew` is one application crate.
- [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/), for names and the newtype pattern (C-NEWTYPE).
- [Clippy lints](https://rust-lang.github.io/rust-clippy/master/), for the meaning of a warning.
