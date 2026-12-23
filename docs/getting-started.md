# Getting started

This guide takes you from nothing to a first worker, and then to work that you start by talking to a lead agent. Each step says how to see that it worked.

You need:

- A computer with Linux. Windows is not supported. macOS does not work, because the sandbox of the workers uses features of the Linux kernel.
- Models that can call tools, behind an address that speaks the OpenAI chat completions API. That can be a local server such as vLLM, llama.cpp or Ollama, or a service such as OpenRouter.
- For real work with plans: a lead agent that takes the role of the orchestrator. This guide uses [Claude Code](https://code.claude.com/docs), which led our runs. Any strong agent that can load a skill can lead. You can try a single worker without one.

## Choose a way to install

| | [In a container](container.md) | [Directly on your system](#install-without-a-container) |
|---|---|---|
| We recommend it | yes | if you use scratchcrew every day and know your system |
| You install | Podman and git | a handful of packages and Rust |
| Works with SELinux (Fedora, RHEL) | yes | only with a weaker network setup |
| Workers could reach, if they broke out of their sandbox | the container | your user account |
| Real browsers for web pages | yes, with an AMD or Intel graphics card and [one more option](container.md#real-browsers) | yes, with an AMD or Intel graphics card |

If you take the container, do the steps of [that page](container.md) now. Then go on with [Settings](#settings), and type all commands in the shell of the container.

## Install without a container

1. Install the packages.

   | System | Command |
   |---|---|
   | Fedora | `sudo dnf install git gcc zstd python3 bubblewrap passt podman podman-compose` |
   | Debian, Ubuntu | `sudo apt install git build-essential zstd python3 bubblewrap passt podman podman-compose` |
   | Arch | `sudo pacman -S git base-devel zstd python bubblewrap passt podman podman-compose` |

   What they are for:

   | Package | Needed for |
   |---|---|
   | bubblewrap | The sandbox of each command. Without it, no command runs. |
   | passt | The own network of each worker. Without it, no worker starts. |
   | git, zstd, Python 3.11 or newer | Work trees, session files and helper scripts |
   | Podman with podman-compose | The search service and the browsers. Without them, workers have no web search. |

2. Install [Rust](https://rustup.rs), if `cargo --version` does not answer. The build needs Rust 1.100.1 or newer, so an older package of your system is not enough.

3. Get and build both programs:

   ```bash
   git clone https://github.com/Sub-Frontier-Dev/scratchcrew
   git clone https://github.com/Sub-Frontier-Dev/crewhand
   git -C crewhand checkout "$(scratchcrew/deploy/crewhand-ref.sh)"
   cargo install --locked --path crewhand
   cargo build --release --locked --manifest-path scratchcrew/app/Cargo.toml
   mkdir -p ~/.local/bin
   ln -s "$PWD/scratchcrew/app/target/release/scratchcrew" ~/.local/bin/scratchcrew
   ```

   Keep the folder `scratchcrew` where it is. `scratchcrew` reads its prompts and scripts from there.

4. Check that both answer:

   ```bash
   scratchcrew --version
   crewhand --version
   ```

   If the shell does not find them, add `~/.local/bin` and `~/.cargo/bin` to your `PATH`.

On Ubuntu 24.04 and newer, the system can block the sandbox with the message `Operation not permitted`. On Fedora and other systems with SELinux, the network of the workers does not start. [Troubleshooting](troubleshooting.md) has the fix for both.

## Settings

1. Copy one of the example files. In the container, the examples are in `/opt/scratchcrew/examples`.

   ```bash
   mkdir -p ~/.config/scratchcrew
   cp scratchcrew/examples/scratchcrew-local.toml ~/.config/scratchcrew/scratchcrew.toml
   ```

   | File | For |
   |---|---|
   | `scratchcrew-local.toml` | One server and one model for all roles |
   | `scratchcrew-openrouter.toml` | OpenRouter, with a model for each role |
   | `scratchcrew-litellm.toml` | A LiteLLM router in front of several servers |
   | `scratchcrew-recommended.toml` | Hosted models with the settings that we recommend for whole runs |

2. Open `~/.config/scratchcrew/scratchcrew.toml` in an editor. Set `base_url` to the address of your models and `model` to the name of a model. Set `context_window` to the size that your server really gives to one request. Ollama, for example, uses a small size unless you raise it, and a worker quickly fills that up. We recommend 128,000 tokens or more.

3. Put the key of your model service into the variable that `api_key_env` names. A local server without a key accepts any text.

   ```bash
   export LLM_API_KEY=your-key
   ```

   Put this line into `~/.bashrc` to keep it.

[Configuration](configuration.md) explains every setting. You do not need it yet.

## Start the services

```bash
scratchcrew graph install   # once: installs the program that indexes code
scratchcrew up              # starts the search service
scratchcrew serve           # keeps running, so leave this shell open
```

Open a second shell for everything else. In the container, that is `podman exec -it scratchcrew bash --login`.

Now let scratchcrew check the whole setup:

```bash
scratchcrew doctor
```

Each line says `ok`, `warn` or `FAIL`, and a problem comes with its fix. The search service needs some seconds after its first start. Go on when nothing says `FAIL`.

## Your first worker

Go to a git repository with at least one commit. Write a small task into a file, and give it to a worker that only reads:

```bash
cd ~/projects/my-app
mkdir -p ~/scratchcrew-run
echo "What does this project do, and how do I run its tests? Name the files that show it." > ~/scratchcrew-run/question.md
scratchcrew delegate code-researcher ~/scratchcrew-run/question.md
```

The first start builds an index of your code and takes longer. Then you get a report that begins with `Status: done`.

Now a worker that writes:

```bash
echo "Add a short section 'Development' to the README that says how to run the tests." > ~/scratchcrew-run/task.md
scratchcrew delegate coder ~/scratchcrew-run/task.md
```

The first line of the output names the folder where the worker made its change:

```text
worktree: /home/you/.cache/scratchcrew-worktrees/coder-44f04f
```

Your own checkout has not changed. Look at the result, and take it if you like it:

```bash
git -C /home/you/.cache/scratchcrew-worktrees/coder-44f04f diff
scratchcrew take /home/you/.cache/scratchcrew-worktrees/coder-44f04f
git diff --staged
```

`scratchcrew take` stages the change. You commit it yourself. The folder of the worker is then no longer needed: `git worktree remove --force FOLDER` deletes it.

## Connect your lead agent

For more than one small task, let Claude Code lead. You do this setup once. Install Claude Code, and connect it to scratchcrew:

```bash
curl -fsSL https://claude.ai/install.sh | bash
claude mcp add --scope user --transport http scratchcrew http://127.0.0.1:8890/mcp \
  --header "Authorization: Bearer $(scratchcrew token)" --header "X-Scratchcrew-Agent: claude-code"
mkdir -p ~/.claude/skills
ln -s /path/to/scratchcrew/skills/orchestrate ~/.claude/skills/orchestrate
```

In the container, the path in the last line is `/opt/scratchcrew/skills/orchestrate`.

The skill has the open [Agent Skills](https://agentskills.io) format, so another agent can load it too. Link it into the skill folder of that agent, or into `~/.agents/skills`, the folder that agents share.

## Start work by talking

Start `claude` in your repository, type `/orchestrate`, and say what you want:

```text
> /orchestrate
> Add an export of the order list as a CSV file, with the same columns as the page.
```

You write no file for this. `/orchestrate` switches the orchestration mode on for the rest of the session, and Claude Code becomes the orchestrator. Then it does these steps:

1. It asks you about the decisions that are yours. It writes what you want into a file `spec.md` and shows it to you, so that you can correct it before the work starts.
2. It collects facts with research workers.
3. It writes the goal file and the checklist, and has a planner write the plan.
4. It has the plan reviewed, and starts `scratchcrew run`.
5. It decides what the run asks, and tells you at the end what changed and what is still open.

If you already have a specification, name its path in your message, such as `Build what docs/export.md describes`. You do not need one.

You can go on talking to Claude Code while the workers work. Ask how far the run is, or why a task failed.

Start small: a feature that you could describe in half a page. A full run can take hours and starts many workers. [Running a plan](running-a-plan.md) explains each step and shows how to do the same by hand. While it runs, `scratchcrew workers` and `scratchcrew dash` show [what the workers do](monitoring.md).

## Where to go next

- [Concepts](concepts.md): the roles and the idea behind them
- [Configuration](configuration.md): more models, limits, and which reviews run
- [Isolation](isolation.md): what workers can reach on your computer
- [Troubleshooting](troubleshooting.md)
