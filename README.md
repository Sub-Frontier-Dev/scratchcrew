# scratchcrew

`scratchcrew` runs coding work with several AI models: one strong model leads, and smaller models do the work.

You tell a coding agent, such as Claude Code, what you want to build. This agent is the lead agent. It has a plan written and reviewed, and `scratchcrew` runs that plan with a team of AI workers. Each worker gets one task and its own sandbox, which limits what it can reach on your computer. A worker that writes code also gets its own copy of your repository. When a worker is done, scratchcrew runs the test command of the task and merges the change if the command passes. Then a reviewer, which can run on another model, reads the change, and scratchcrew sends problems back to the worker. The lead agent decides the hard cases and asks you for the decisions that are yours. You can also lead yourself, with the same commands.

The models can run on your own graphics card, on a server, or at a service such as OpenRouter.

## What it is built for

`scratchcrew` aims at code that you can keep. So it spends tokens, the units of text that a model service charges for, on a plan, on checks and on reviews. It may spend more than you expect.

It is built for small models, the kind that run on your own graphics card. They write good code when the ticket, which is the text of one task, is exact and when another model reads their work. The defaults assume such models, so they review a lot.

You can use larger models too. With them you need less review and less planning, and you can turn both down in the settings: [Tuning for your models](docs/models/tuning.md). You do not need an expensive computer either: [Example setups](docs/models/setups.md).

## Is this for you?

scratchcrew fits these cases:

- Your project is too large for one agent session.
- You run small or local models, and you want tests and reviews for their code.
- You want to use your own or cheaper models for most of the work, and an expensive one only for the plan, the reviews and the decisions.
- You want to see and limit what AI agents do on your computer.

If you want small, quick edits, use a normal coding assistant. scratchcrew also does not fit if you want a product fast and do not care what the code looks like.

## How it works

```text
  You
   │  say what you want
   ▼
  Lead agent ──────── leads: approves the plan, decides hard cases
   │
   ▼
  scratchcrew ────────────── starts workers, runs checks, merges, asks for reviews
   │
   ├── planner        turns the goal into small, exact tasks
   ├── coders         many at once, each in its own sandbox
   ├── researchers    look things up in code, libraries and the web
   └── reviewers      read each change
   │
   ▼
  staged changes in your repository. You commit.
```

The planner, the coders, the researchers and the reviewers are roles, and each role can use a different model. For example, a large model plans and reviews, and small models write code and look things up. [Concepts](docs/concepts.md) explains the roles and the way from a goal to merged code.

## What you get

- A task counts as done when its own test command passes and a reviewer reads its change. Problems go back to the worker that made them.
- The expensive model reads short reports and makes decisions. Cheap or local models read and write the code.
- Each worker runs in a sandbox. It does not see your home folder, your keys or your other projects, and it has its own network. [Isolation](docs/isolation.md) says exactly what is closed and what stays open.
- Workers can look things up. They get an index of your code and of the libraries in the versions that you use, so they guess less.
- You can stop a run, change a decision and continue the run. scratchcrew keeps the work of a failed task.
- The core knows no programming language, so your project can use any language. The code index covers Rust, Java, Kotlin, JavaScript, TypeScript, Python, Go, C#, PHP, Lua, Ruby, C and C++, and you can add another.

## What to expect

The project is young. This is what we know so far:

- In our tests, a team of workers gave better reviewed code than one agent alone with the same plan.
- It was not faster. Planning, checks and reviews take time, and a full run of a small service takes hours. Many workers run at the same time, and we want that to save time too, but it does not yet.
- The first code comes late. For a whole service, the research, the plan and its reviews take an hour or more. You get that time back when many workers start at once from exact tickets.
- A cheap model for the coders lowers the cost less than you may expect, because the reviewers read as much as the coders, and so do the seniors, which are the workers for hard tasks. Almost all input is context, which is the earlier text of a session that a worker sends again with each request. So a model server with a prompt cache, which keeps the text that it already read, matters more than the price of output. The lead agent reads its own long context again at each step, and in our runs it cost about as much as all workers together. So a subscription fits the lead agent better than a price for each token.
- Give your first run one feature, not a whole service. You then see each step in minutes, and you learn what a run costs with your models.
- The result depends on the models. The planner and the reviewers need a strong model. Small models write good code from exact tickets. We hardly tested very small models. [Models](docs/models/README.md) says what we saw.
- Any strong agent that can load a skill, a folder with instructions for agents, can lead. Our runs used Claude Code, so that is the lead agent that we know best.
- The settings and the file formats can still change.

## Requirements

- Linux, in any distribution. Windows is not supported. macOS does not work.
- Docker or Podman, to run [our container](docs/container.md). We recommend this way. The container has a Fedora base with Podman inside it. It is easy to use, and we tested this setup extensively. Your computer needs neither Fedora nor Podman. Our tests used Podman to start the container, so the Docker commands are less proven.
- You can also [install scratchcrew directly](docs/getting-started.md#install-without-a-container), without a container. Workers then need no container program, unless the tests of your project start containers. Docker or Podman works for that. Only `scratchcrew up`, which starts the web search and the browsers, needs Podman. [Web search without Podman](docs/web-tools.md#web-search-without-podman) shows the other way.
- Models that can call tools and have room for long conversations, behind an address that speaks the OpenAI chat completions API.
- An agent that can load a skill, if you do not want to lead yourself.

The workers run in [crewhand](https://github.com/Sub-Frontier-Dev/crewhand), our small agent program. The container and the build from source install it too. With the built programs of a release, you take crewhand from its own release.

## Start

Follow [Getting started](docs/getting-started.md) once. It takes you step by step to a first worker, and it connects your lead agent.

After that, you start the agent in your repository and tell it what you want:

```text
$ claude
> /orchestrate
> Add an export of the order list as a CSV file, with the same columns as the page.
```

`/orchestrate` loads the skill that tells the agent how to lead. You write no goal file and no plan. The agent asks you what only you can decide, writes the files and starts the workers. If you already have a specification, name its path in your message.

## Documents

| Page | What it answers |
|---|---|
| [Getting started](docs/getting-started.md) | How do I install it, run a first task and start work with my lead agent? |
| [Run in a container](docs/container.md) | How do I run everything in one container? |
| [Concepts](docs/concepts.md) | What are the roles, plans and reviews? |
| [Running a plan](docs/running-a-plan.md) | What happens in a run, and how do I do the steps by hand? |
| [Models](docs/models/README.md) | Which model fits which role, and what did we see in tests? |
| [Tuning for your models](docs/models/tuning.md) | How much review and planning do my models need? |
| [Example setups](docs/models/setups.md) | Which models fit which hardware, also on a small budget? |
| [Configuration](docs/configuration.md) | Which settings are there? |
| [Isolation](docs/isolation.md) | What can a worker reach on my computer? |
| [Monitoring](docs/monitoring.md) | What are my workers doing? |
| [Code index](docs/code-index.md) | How do workers look up code and libraries? |
| [Web tools](docs/web-tools.md) | How do workers search and read the web? |
| [Scheduler](docs/scheduler.md) | What if my models do not all fit into memory? |
| [Troubleshooting](docs/troubleshooting.md) | Why does it not work? |
| [Development](docs/development.md) | How is it built, and how do I change it? |

If you want to help, read [CONTRIBUTING.md](CONTRIBUTING.md). If you find a security problem, read [SECURITY.md](SECURITY.md).

## License

GNU Affero General Public License, version 3 only. See [LICENSE](LICENSE).
