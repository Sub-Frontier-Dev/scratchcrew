# Getting started

This guide installs scratchcrew and starts a first worker. A worker is an AI agent that does one task in a sandbox. After that, the guide shows how to start larger work by talking to a lead agent, which is a coding agent that starts and leads the workers for you.

You need:

- A computer with Linux, in any distribution. Windows is not supported. macOS does not work, because the sandbox of the workers uses features of the Linux kernel.
- Models that can call tools, behind an address that speaks the OpenAI chat completions API. The address can belong to a local server such as vLLM, llama.cpp or Ollama, or to a service such as OpenRouter.
- For work that is larger than one small task, a lead agent. The other pages call it the orchestrator. This guide uses [Claude Code](https://code.claude.com/docs), which led our runs. Any strong agent that can load a skill can lead. You can start a single worker without a lead agent.

## Choose a way to install

Both ways work on any Linux distribution. We recommend our container. It has a Fedora base with Podman inside it. It is easy to use, and we tested this setup extensively. You can start it with Docker or Podman, so your computer needs neither Fedora nor Podman.

| | [In a container](container.md) | [Directly on your system](#install-without-a-container) |
|---|---|---|
| We recommend it | yes | if you use scratchcrew every day and know your system |
| You install | Docker or Podman, and git | the packages in the table below, and Rust or the built programs of a release |
| Works with SELinux (Fedora, RHEL) | yes | only with a weaker network setup |
| What a worker can reach if it breaks out of its sandbox | the container | your user account |
| Real browsers for web pages | yes, with an AMD or Intel graphics card and [one more option](container.md#real-browsers) | yes, with an AMD or Intel graphics card |

If you take the container, do the steps of [that page](container.md) now. Then continue with [Settings](#settings), and type all commands in the shell of the container.

## Install without a container

1. Install the packages. The table gives commands for some distributions as examples. On another system, install the same programs with its package manager.

   | System | Command |
   |---|---|
   | Fedora | `sudo dnf install git gcc jq zstd python3 bubblewrap passt podman podman-compose` |
   | Debian, Ubuntu | `sudo apt install git build-essential jq zstd python3 bubblewrap passt podman podman-compose` |
   | Arch | `sudo pacman -S git base-devel jq zstd python bubblewrap passt podman podman-compose` |

   This is what the packages are for:

   | Package | Needed for |
   |---|---|
   | bubblewrap | The sandbox of each command. Without it, no command runs. |
   | passt | The separate network of each worker. Without it, no worker starts. |
   | git, zstd, Python 3.11 or newer | The copies of your repository for the workers, the session files and the helper scripts |
   | gcc, build-essential or base-devel, and jq | The build in step 3 |
   | Podman with podman-compose | `scratchcrew up`, which starts the search service and the browsers. Without a search service, workers have no web search. |

   You can leave Podman out. If the tests of your project start containers, Docker works for them too. For the web search, see [Web search without Podman](web-tools.md#web-search-without-podman).

   The steps 2 and 3 build both programs. In their place, you can take the built programs of a release. See [Install the programs of a release](#install-the-programs-of-a-release).

2. If `cargo --version` gives no answer or a version before 1.100.1, install [Rust](https://rustup.rs). The build needs Rust 1.100.1 or newer, so an older package of your system is not enough.

3. Get and build scratchcrew and [crewhand](https://github.com/Sub-Frontier-Dev/crewhand), the program that the workers run in:

   ```bash
   git clone https://github.com/Sub-Frontier-Dev/scratchcrew
   git clone https://github.com/Sub-Frontier-Dev/crewhand
   git -C crewhand checkout "$(scratchcrew/deploy/crewhand-ref.sh)"
   cargo install --locked --path crewhand
   cargo build --release --locked --manifest-path scratchcrew/app/Cargo.toml
   mkdir -p ~/.local/bin
   ln -sfn "$PWD/scratchcrew/app/target/release/scratchcrew" ~/.local/bin/scratchcrew
   ```

   Do not move or delete the folder `scratchcrew`. The program reads its prompts and scripts from there.

4. Make sure that both programs answer:

   ```bash
   scratchcrew --version
   crewhand --version
   ```

   If the shell does not find them, add `~/.local/bin` and `~/.cargo/bin` to your `PATH`.

On Ubuntu 24.04 and newer, the system can block the sandbox with the message `Operation not permitted`. On Fedora and other systems with SELinux, the network of the workers does not start. For both problems, [Troubleshooting](troubleshooting.md) has a solution.

### Install the programs of a release

Each release has built programs for Linux on x86-64. They need glibc 2.39 or newer, as in Ubuntu 24.04, Debian 13 and Fedora 40. With them you need no Rust and no build. In the commands below, VERSION is the number of the release without the `v`, such as `0.1.0`.

1. Open the page [Releases](https://github.com/Sub-Frontier-Dev/scratchcrew/releases) of scratchcrew. Download the file `scratchcrew-VERSION-x86_64-unknown-linux-gnu.tar.gz` and the file with `.sha256` at its end. In the folder of the download, check the file and unpack it:

   ```bash
   sha256sum -c scratchcrew-VERSION-x86_64-unknown-linux-gnu.tar.gz.sha256
   mkdir -p ~/.local/share ~/.local/bin
   tar -xzf scratchcrew-VERSION-x86_64-unknown-linux-gnu.tar.gz -C ~/.local/share
   ln -sfn ~/.local/share/scratchcrew-VERSION-x86_64-unknown-linux-gnu/bin/scratchcrew ~/.local/bin/scratchcrew
   ```

   Do not copy the program out of its folder, and do not move or delete the folder. The program reads its prompts and scripts from the folders beside its folder `bin`. The link in `~/.local/bin` is enough.

2. The file `crewhand.ref` in the unpacked folder names the release of crewhand that this release was built and tested with, such as `v0.1.0`. Open the page [Releases](https://github.com/Sub-Frontier-Dev/crewhand/releases) of crewhand and download the two files of that release. Their names hold the number without the `v`. In the folder of the download, check the file and unpack it:

   ```bash
   sha256sum -c crewhand-VERSION-x86_64-unknown-linux-gnu.tar.gz.sha256
   tar -xzf crewhand-VERSION-x86_64-unknown-linux-gnu.tar.gz -C ~/.local/share
   ln -sfn ~/.local/share/crewhand-VERSION-x86_64-unknown-linux-gnu/crewhand ~/.local/bin/crewhand
   ```

3. Continue with step 4 of [Install without a container](#install-without-a-container), which makes sure that both programs answer.

In the rest of this guide, the folder of scratchcrew is `~/.local/share/scratchcrew-VERSION-x86_64-unknown-linux-gnu`. It holds the folders `examples` and `skills` that later steps name.

To update, stop `scratchcrew serve` first. Then do the same steps with the files of the new release. The commands set both links anew. After that, run `scratchcrew up` again and start `scratchcrew serve` again. If you made the link to the skill `orchestrate`, run its `ln -sfn` command from [Connect your lead agent](#connect-your-lead-agent) again with the new folder. Then delete the folder of the old release.

## Settings

The configuration of scratchcrew is the file `~/.config/scratchcrew/scratchcrew.toml`.

1. Copy one of the example files to that place. In the container, the examples are in `/opt/scratchcrew/examples`. With the programs of a release, they are in the folder `examples` of the unpacked folder, so write that folder in place of `scratchcrew/examples` in the command.

   ```bash
   mkdir -p ~/.config/scratchcrew
   cp scratchcrew/examples/scratchcrew-local.toml ~/.config/scratchcrew/scratchcrew.toml
   ```

   | Example file | For |
   |---|---|
   | `scratchcrew-local.toml` | One server and one model for all workers |
   | `scratchcrew-openrouter.toml` | OpenRouter, with a model for each role, which is the kind of work that a worker does, such as planner, coder or reviewer |
   | `scratchcrew-litellm.toml` | A LiteLLM router in front of several servers |
   | `scratchcrew-recommended.toml` | Hosted models with the settings that we recommend for whole runs |

2. Open `~/.config/scratchcrew/scratchcrew.toml` in an editor. Set `base_url` to the address of your models. Replace each placeholder for a model, such as `your-model` or `vendor/model-name`, with the name of a model that your server lists.

3. Make sure that `context_window` is right for each role. This setting is the number of tokens that your server really gives to one request. It belongs to the table of a role, such as `[roles.coder]`, and a role without it uses 131,072 tokens. Ollama, for example, gives a small size unless you raise it, and a worker quickly fills that size. We recommend 128,000 tokens or more.

4. Decide if you want real browsers. The web tools can use them to read pages, and they need an AMD or Intel graphics card. In the container, they also need [one more option](container.md#real-browsers). If you do not want them or do not have such a card, make sure that the line `browsers = []` is at the top of the file. Of the example files, only `scratchcrew-local.toml` has this line. Without the line, `scratchcrew up` starts two browsers, and it stops with an error if it finds no such card.

5. Put the key of your model service into the variable that `api_key_env` names. In `scratchcrew-local.toml`, that is `LLM_API_KEY`. If your local server needs no key, any text works.

   ```bash
   export LLM_API_KEY=your-key
   ```

   Put this line into `~/.bashrc` too, so that each new shell has the key.

[Configuration](configuration.md) explains every setting. You do not need that page yet.

## Start the services

The command `scratchcrew up` needs Podman, which our container has inside. In an installation without Podman, leave this command out and see [Web search without Podman](web-tools.md#web-search-without-podman).

```bash
scratchcrew graph install   # once: installs the program that indexes code
scratchcrew up              # starts the search service, and the browsers if you use them
scratchcrew serve           # serves the tools of the workers and keeps running, so leave this shell open
```

Open a second shell for all other commands. For the container, `podman exec -it scratchcrew bash --login` opens one. With Docker, write `docker` in place of `podman`.

Then make sure that the whole setup is ready:

```bash
scratchcrew doctor
```

The command prints one line for each part of the setup. The line says `ok`, `warn` or `FAIL`, and for a problem it also says how to fix it. The search service needs some seconds after its first start. When no line says `FAIL`, continue with the next section.

## Your first worker

Go to a git repository with at least one commit. Write a small task into a file, and give it to a worker. `code-researcher` is the role of the worker. A worker of this role only reads:

```bash
cd ~/projects/my-app
mkdir -p ~/scratchcrew-run
echo "What does this project do, and how do I run its tests? Name the files that show it." > ~/scratchcrew-run/question.md
scratchcrew delegate code-researcher ~/scratchcrew-run/question.md
```

The first start takes longer, because scratchcrew builds an index of your code. When the worker ends, scratchcrew prints its report. If the worker finished the task, the report begins with `Status: done`.

Then start a worker that writes, with the role `coder`:

```bash
echo "Add a short section 'Development' to the README that says how to run the tests." > ~/scratchcrew-run/task.md
scratchcrew delegate coder ~/scratchcrew-run/task.md
```

The first line of the output names the folder where the worker made its change:

```text
worktree: /home/you/.cache/scratchcrew-worktrees/coder-44f04f
```

The files of your own repository did not change. Look at the change. If you like it, take it. Use the folder that your worker printed:

```bash
git -C /home/you/.cache/scratchcrew-worktrees/coder-44f04f diff
scratchcrew take /home/you/.cache/scratchcrew-worktrees/coder-44f04f
git diff --staged
```

`scratchcrew take` stages the change in your repository, and you commit it yourself. After that, you do not need the folder of the worker anymore. `git worktree remove --force FOLDER` deletes it.

## Connect your lead agent

If your work is larger than one small task, let Claude Code lead. You do this setup once. The commands install Claude Code, connect it to the server that `scratchcrew serve` runs, and add the skill `orchestrate`. A skill is a folder with instructions for an agent, and this one tells the agent how to lead the workers. In the last line, replace `/path/to/scratchcrew` with the folder of scratchcrew:

```bash
curl -fsSL https://claude.ai/install.sh | bash
claude mcp add --scope user --transport http scratchcrew http://127.0.0.1:8890/mcp \
  --header "Authorization: Bearer $(scratchcrew token)" --header "X-Scratchcrew-Agent: claude-code"
mkdir -p ~/.claude/skills
ln -sfn /path/to/scratchcrew/skills/orchestrate ~/.claude/skills/orchestrate
```

In the container, the folder is `/opt/scratchcrew`. With the programs of a release, it is the unpacked folder.

The skill has the open [Agent Skills](https://agentskills.io) format, so other agents can load it too. To use another agent, link the skill into the skill folder of that agent, or into `~/.agents/skills`, the folder that agents share.

## Start work by talking

Start `claude` in your repository, type `/orchestrate`, and say what you want:

```text
> /orchestrate
> Add an export of the order list as a CSV file, with the same columns as the page.
```

You write no file for this. `/orchestrate` loads the skill for the rest of the session, and Claude Code becomes the orchestrator. Then it does these steps:

1. It asks you about the decisions that are yours. It writes what you want into the file `spec.md` and shows you the text, so that you can correct it before the work starts.
2. It collects facts with research workers.
3. It writes a goal file and a checklist of the requirements. A worker with the role planner then writes the plan, which cuts the work into tasks.
4. It gives the plan to a reviewer, and then starts `scratchcrew run`, which starts a worker for each task.
5. It decides what the run asks. At the end, it tells you what changed and what is still open.

For a small goal, such as one fix, it skips steps 3 and 4 and gives the task to one worker. A reviewer still reads the change, and the final review still runs, unless you turned them off.

If you already have a specification, name its path in your message, such as `Build what docs/export.md describes`. You do not need a specification to start.

You can continue to talk to Claude Code while the workers work. For example, ask how far the run is, or why a task failed.

Start with a small feature that you can describe in half a page, because a full run can take hours and starts many workers. [Running a plan](running-a-plan.md) explains each step and shows how to do the steps by hand. While it runs, `scratchcrew workers` and `scratchcrew dash` show [what the workers do](monitoring.md).

## Where to go next

- [Concepts](concepts.md): the roles and the idea behind them
- [Configuration](configuration.md): more models, limits, and which reviews run
- [Isolation](isolation.md): what workers can reach on your computer
- [Troubleshooting](troubleshooting.md): what to do when a part does not work
