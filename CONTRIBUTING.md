# Contributing

Thank you for your interest. This page tells you how to build the project, how to test a change, and what a good pull request looks like.

## Build and test

You need Linux, Rust, git, Python 3, bubblewrap, `passt` and `zstd`. The code of `scratchcrew` is in `app`:

```bash
cd app
cargo build --release
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
```

The code is formatted with rustfmt, and CI checks it. Clippy must show no warning.

A change of the dependencies must also pass `cargo deny check`, from [cargo-deny](https://github.com/EmbarkStudios/cargo-deny). The file `app/deny.toml` holds its rules: the licenses that fit the AGPL-3.0, the security advisories, and crates.io as the only source.

The shell scripts need `shellcheck` with no warning. The scripts in `worker/tests` run real workers against a fake model server, so they need no real model. They need `crewhand`, the worker harness from [crewhand](https://github.com/Sub-Frontier-Dev/crewhand). Name it with `CREWHAND_BIN` and the built `scratchcrew` with `SCRATCHCREW_BIN`. The page [development](docs/development.md#tests) says which script covers which part.

## The layout

| Folder | Content |
|---|---|
| `app` | `scratchcrew`, a Rust program. It holds the logic. The language providers of the code index are in `app/src/providers`. |
| `worker` | The prompts and skills of the workers, the sandbox wrapper, the checks and the tests |
| `skills` | The skill that turns a strong agent into the orchestrator |
| `deploy` | The containers: the search page, the browsers, and the image that holds everything |
| `examples` | Settings and a small plan that you can copy |
| `docs` | The documents |

[Development](docs/development.md) explains the parts and where each kind of logic lives.

## A good pull request

- It does one thing. Keep a move or a refactor apart from a change of behavior.
- It fixes a cause, not one case. For a bug, add a test that fails before the fix. It holds the case that you saw and at least two other cases of the same kind.
- It has tests, and it passes the commands above.
- It updates the documents that it touches, and the help text of a command that it changes.
- A comment says why something is done in a certain way. The code says what. A comment never tells history.
- Documents are plain English: short sentences, active voice, no semicolons and no em-dashes. They are written for a reader who does not know the project.
- The core knows no language, framework or build tool. Such knowledge lives only in data that names it, such as the providers.
- It has no personal names, host names, addresses, local paths or secrets.

## Add a language

A new language provider is the easiest first contribution. A provider tells scratchcrew which libraries a repository uses and where their sources are. The [provider contract](docs/providers.md) lists the calls that it answers. You can start with a small program of your own in any language. To add it to this repository, write it in Rust next to the others in `app/src/providers`, and test it on a small project of your language.

## Changes written with the help of AI

They are welcome. Before you open the pull request, a person must have read the change, understood it and tested it. You answer for it as for code that you wrote yourself.

Name no AI tool as an author or co-author. A commit or a pull request has no `Co-Authored-By` line for a tool, and no line such as "Generated with". This also holds if your tool adds such a line by default. The developer who submits a change is its author and is responsible for all of it.

The file [AGENTS.md](AGENTS.md) holds the stricter rules for agents that work in this repository. They are not a duty for a human contributor, but they show what a reviewer looks for.

## License

The project is under the GNU Affero General Public License, version 3 only. By contributing, you agree that your work uses the same license.
