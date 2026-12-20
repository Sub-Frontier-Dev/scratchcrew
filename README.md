# scratchcrew

Let one strong AI model lead, and let smaller models do the work.

You tell a lead agent, such as Claude Code, what you want to build. The agent has a plan written and reviewed, and `scratchcrew` runs that plan with a team of AI workers. Each worker gets one task, its own copy of your repository and its own sandbox. scratchcrew runs the tests of each task, has another model review the change, sends problems back, and merges what passes. The lead agent decides the hard cases and asks you for the decisions that are yours. You can also lead yourself, with the same commands.

The models can run anywhere: on your own graphics card, on a server, or at a service such as OpenRouter.

## What it is built for

`scratchcrew` is opinionated. It aims at code that you can keep, not at a product that only looks done. So it spends tokens on a plan, on checks and on reviews, and it may spend more than you expect.

It is built for small models, the kind that run on your own graphics card. They write good code when the ticket is exact and when another model reads their work. The defaults assume such coders, so they review a lot.

Use it with whatever models you can use. With larger models you need less of this, and the settings let you turn it down: [Tuning for your models](docs/models/tuning.md). You do not need an expensive machine either: [Example setups](docs/models/setups.md).

## Is this for you?

It fits if you

- have a project that is too large for one agent session,
- run small or local models and want their code checked and reviewed,
- want to use your own or cheaper models for most of the work, and an expensive one only where it matters,
- want to see and limit what AI agents do on your computer.

It does not fit if you want quick small edits. Use a normal coding assistant for those. It does not fit either if you want a product fast and do not care what the code looks like.

## How it works

```text
  You
   │  say what you want
   ▼
  Lead agent ──────── leads: approves the plan, decides hard cases
   │
   ▼
  scratchcrew run ────────── starts workers, runs checks, merges, asks for reviews
   │
   ├── planner        turns the goal into small, exact tasks
   ├── coders         many at once, each in its own sandbox
   ├── researchers    look things up in code, libraries and the web
   └── reviewers      another model reads each change
   │
   ▼
  staged changes in your repository. You commit.
```

Each role can use another model. A large one plans and reviews, small ones write code and look things up. [Concepts](docs/concepts.md) explains the roles and the way from a goal to merged code.

## What you get

- **Work that was checked.** A task counts as done when its own test command passes and a second model has read the change. Problems go back to the worker that made them.
- **Little use of the expensive model.** It reads short reports and makes decisions. Cheap or local models read and write the code.
- **Workers in a sandbox.** They do not see your home folder, your keys or your other projects, and each has its own network. [Isolation](docs/isolation.md) says exactly what is closed and what stays open.
- **Workers that look things up.** They get an index of your code and of the libraries in the versions that you use, so they guess less.
- **Runs that survive.** You can stop a run, change a decision and go on. Work of a failed task is kept.
- **Any language.** The core knows no language. The code index covers Rust, Java, Kotlin, JavaScript, TypeScript, Python, Go and C#, and you can add another.

## What to expect

The project is young, and we want to be open about where it stands.

- In our tests, a team of workers gave better reviewed code than one agent alone with the same plan.
- It was not faster. Planning, checks and reviews take time, and a full run of a small service takes hours. Workers run side by side, and we want that to pay off in time too, but it does not yet.
- Plan for the time before the first code. For a whole service, the research, the plan and its reviews take an hour or more. That time pays back when many workers start at once from exact tickets.
- Plan for where the tokens go. The reviewers and the seniors read as much as the coders, so a cheap coder model lowers the cost less than you may expect. Almost all input is context that a worker reads again, so a model server with a prompt cache matters more than the price of output. The lead agent reads its own long context again at each step, and in our runs it cost about as much as all workers together. A subscription fits the lead better than a price for each token.
- Start small. Give your first run one feature, not a whole service. You see each step in minutes, and you learn what a run costs with your models.
- The result depends on the models. The planner and the reviewers need a strong one. Small models write good code from exact tickets, and very small ones are hardly tested. [Models](docs/models/README.md) says what we saw.
- Any strong agent can lead. The instructions are a normal agent skill. Our runs used Claude Code, so that is the lead that we know best.
- Settings and file formats can still change.

## Requirements

- Linux. Windows is not supported. macOS does not work.
- Podman. We recommend to run everything in [the Fedora container](docs/container.md) that comes with the project. You can also [install it directly](docs/getting-started.md#install-without-a-container).
- Models that can call tools, with an OpenAI-compatible address and room for long conversations.
- A lead agent that can load a skill, if you want one to lead. Our runs used Claude Code.

The workers run in [crewhand](https://github.com/Sub-Frontier-Dev/crewhand), our small agent program. The setup guide installs it.

## Start

Follow [Getting started](docs/getting-started.md) once. It leads you step by step to a first worker and connects your lead agent.

After that, you start work by talking to the agent in your repository:

```text
$ claude
> /orchestrate
> Add an export of the order list as a CSV file, with the same columns as the page.
```

You write no goal file and no plan. The agent asks you what only you can decide, writes the files and starts the workers. If you already have a specification, name its path in your message.

## Documents

| Page | What it answers |
|---|---|
| [Getting started](docs/getting-started.md) | How do I install it, run a first task and start work with my lead agent? |
| [Run in a container](docs/container.md) | How do I keep it all in one place? |
| [Concepts](docs/concepts.md) | What are the roles, plans and reviews? |
| [Running a plan](docs/running-a-plan.md) | What happens in a run, and how do I do the steps by hand? |
| [Models](docs/models/README.md) | Which model fits which role, and what did we see in tests? |
| [Tuning for your models](docs/models/tuning.md) | How much review and planning do my models need? |
| [Example setups](docs/models/setups.md) | Which models on which hardware, also on a small budget? |
| [Configuration](docs/configuration.md) | Which settings are there? |
| [Isolation](docs/isolation.md) | What can a worker reach on my computer? |
| [Monitoring](docs/monitoring.md) | What are my workers doing? |
| [Code index](docs/code-index.md) | How do workers look up code and libraries? |
| [Web tools](docs/web-tools.md) | How do workers search and read the web? |
| [Scheduler](docs/scheduler.md) | What if my models do not all fit into memory? |
| [Troubleshooting](docs/troubleshooting.md) | Why does it not work? |
| [Development](docs/development.md) | How is it built, and how do I change it? |

Want to help? Read [CONTRIBUTING.md](CONTRIBUTING.md). Found a hole in the sandbox? Read [SECURITY.md](SECURITY.md).

## License

GNU Affero General Public License, version 3 only. See [LICENSE](LICENSE).
