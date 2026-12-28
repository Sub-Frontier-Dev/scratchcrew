# Contributing

Thank you for your interest. This page tells you how to build the project, how to test a change, and what a good pull request holds.

## Build and test

You need Linux, Rust, git, Python 3, bubblewrap, `passt` and `zstd`. The code of `scratchcrew` is in `app`:

```bash
cd app
cargo build --release
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test
```

`cargo fmt` formats the code with rustfmt, and CI refuses code that is not formatted. Clippy must show no warning.

A change of the dependencies must also pass `cargo deny check`, from [cargo-deny](https://github.com/EmbarkStudios/cargo-deny). The file `app/deny.toml` holds its rules: the licenses that fit the AGPL-3.0, the security advisories, and the sources, which are crates.io and the GitHub organization of this project.

`shellcheck` must show no warning for the shell scripts. The scripts in `worker/tests` run real workers against a fake model server, so they need no real model. They need `crewhand`, the worker harness from [crewhand](https://github.com/Sub-Frontier-Dev/crewhand). Name it with `CREWHAND_BIN` and the built `scratchcrew` with `SCRATCHCREW_BIN`. The page [development](docs/development.md#tests) says which script covers which part.

## The layout

| Folder | Content |
|---|---|
| `app` | `scratchcrew`, a Rust program. It holds the logic. The language providers of the code index are in `app/crates/providers/src`. |
| `worker` | The prompts and skills of the workers, the sandbox wrapper, the checks and the tests |
| `skills` | The skill that turns a strong agent into the orchestrator |
| `deploy` | The containers: the search page, the browsers, and the image that holds everything |
| `examples` | Settings and a small plan that you can copy |
| `docs` | The documents |

[Development](docs/development.md) explains the parts and where each kind of logic lives.

## Your pull request

The repository is public, and so is each pull request, issue and comment, for good. Put no secret, no local path, no host name and no personal data into them. This includes a log that you paste.

Fork the repository and open a pull request against `main`. CI runs on it without any secret, and leaves out no check for a fork. For a first pull request, a maintainer may have to approve the run of CI.

## A good pull request

- It does one thing. Keep a move or a refactor apart from a change of behavior.
- It fixes a cause, not one case. For a bug, add a test that fails before the fix. It holds the case that you saw and at least two other cases of the same kind.
- It has tests, and it passes the commands above.
- It updates the documents that it touches, and the help text of a command that it changes.
- A comment says why the code does something in a certain way. The code says what it does. A comment never tells history.
- Its documents are in plain English: short sentences, active voice, no semicolons and no em-dashes. Write them for a reader who does not know the project.
- It keeps the core neutral: the core knows no language, framework or build tool. Such knowledge lives only in data that names it, such as the providers.
- It has no personal names, host names, addresses, local paths or secrets, also not in its description and its commit messages.

## The version of crewhand

One line names the state of crewhand that scratchcrew needs: the dependency `crewhand-protocol` in `app/Cargo.toml`, with a `rev` for a commit, or a `tag` once a release has what is needed. scratchcrew compiles against the types of crewhand at that state. `deploy/crewhand-ref.sh` prints it. CI and the release workflow build the program crewhand at the same state, and the setup guides check it out. A change that needs a newer crewhand moves the `rev` and runs `cargo build` in `app`, so that `Cargo.lock` follows, in the same pull request.

## Releases

A release is a tag `vX.Y.Z` on `main`. The workflow `.github/workflows/release.yml` runs the checks of CI at that tag, builds the program and the container image, and publishes both. To make a release:

1. Make sure that the dependency `crewhand-protocol` in `app/Cargo.toml` names a `tag` of crewhand and no `rev`. A user of the release file takes the program crewhand from that release of crewhand.
2. Set `version` in `app/Cargo.toml` to `X.Y.Z`, run `cargo build` in `app` so that `Cargo.lock` follows, and merge that change.
3. Tag the merged commit with `vX.Y.Z` and push the tag.

The workflow refuses a tag that differs from the version in `app/Cargo.toml`, and a tag while `app/Cargo.toml` names a commit of crewhand. If you start the workflow by hand, without a tag, it builds everything and publishes nothing.

A version before 1.0.0 becomes a prerelease on GitHub. A version with a suffix, such as `1.2.0-rc.1`, becomes one too.

The release file holds the program in a folder `bin`, together with the folders `worker`, `skills`, `deploy` and `examples`. The container image has the same layout. The program takes `worker` and `deploy` from the folder above its folder `bin`. A program that you build yourself has no such folders there and takes them from the source tree. The settings `worker_dir` and `deploy_dir` name other places. `scratchcrew doctor` says if a folder is missing.

## Add a language

A new language provider is the easiest first contribution. A provider tells scratchcrew which libraries a repository uses and where their sources are. The [provider contract](docs/providers.md) lists the calls that it answers. You can start with a small program of your own in any language. To add it to this repository, write it in Rust next to the others in `app/crates/providers/src`, and test it on a small project of your language.

## Changes written with the help of AI

Such changes are welcome. Before you open the pull request, a person must read the change, understand it and test it. You answer for it as for code that you wrote yourself.

Name no AI tool as an author or co-author. A commit or a pull request has no `Co-Authored-By` line for a tool, and no line such as "Generated with". This also holds if your tool adds such a line by default. The developer who submits a change is its author and is responsible for all of it.

The file [AGENTS.md](AGENTS.md) holds the stricter rules for agents that work in this repository. They are not a duty for a human contributor, but they show what a reviewer looks for.

## License

The project is under the GNU Affero General Public License, version 3 only. If you contribute, you agree that your work uses the same license.
