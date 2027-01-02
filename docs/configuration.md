# Configuration

scratchcrew reads its settings from one file, `scratchcrew.toml`. The file is optional, because scratchcrew has a default for what it does not name. If the file holds a setting that scratchcrew does not know, scratchcrew stops with an error, so you see a typo in the name of a setting. It does not report a typo in the NAME of a table `[roles.NAME]`. The settings of that table then have no effect.

The file is in `~/.config/scratchcrew/`. The environment variable `SCRATCHCREW_CONFIG_DIR` names another folder. The same folder holds the token that clients send, in the file `token`.

You bring the models. scratchcrew does not install or start them. Any OpenAI-compatible address works: a local server such as Ollama, vLLM, llama.cpp or LM Studio, a router such as LiteLLM, or a service such as OpenRouter.

scratchcrew runs each worker in [crewhand](https://github.com/Sub-Frontier-Dev/crewhand), a program that sends the requests to the model and runs the tools that the model calls. [Concepts](concepts.md) explains the other words of this page, such as role, ticket, join and orchestrator.

## The smallest file

One server and one model for every role:

```toml
[llm]
base_url = "http://127.0.0.1:11434/v1"
model = "your-model"
```

Change the model name to the name that your server lists. Then set the environment variable that holds the key of the server. The setting `api_key_env` names this variable, and its default is `LLM_API_KEY`. A local server that needs no key accepts any value.

The folder [examples](../examples) holds more files that you can copy:

| File | For |
|---|---|
| `scratchcrew-local.toml` | One server on this computer, one model for every role |
| `scratchcrew-openrouter.toml` | A hosted service, with a model for each role |
| `scratchcrew-litellm.toml` | A LiteLLM router in front of several servers |
| `scratchcrew-recommended.toml` | Hosted models with the settings that we recommend for whole runs: a model, an effort and a time for each role, two plan reviewers, lean tests, and the limits of the workers. When the first run works, start here. |
| `scheduler.toml` | The settings of `scratchcrew scheduler`. See [scheduler](scheduler.md). |

## Recipes

### Several models

Each role asks for a model. The `model` of its table `[roles.NAME]` counts first, then the `model` of `[llm]`. Without both, the role name is the model name, for a router that offers models under role names.

Every role can use the same model. You gain the most from two or three sizes: a large model for the planner and the reviewers, and a small fast model for the coders. See the table of roles in [concepts](concepts.md#roles).

```toml
[llm]
base_url = "http://127.0.0.1:4000/v1"

[roles.planner]
model = "large-model"
context_window = 200000

[roles.coder]
model = "small-model"
parallel = 4
```

Set `parallel` of a role to the number of requests that its server can serve at once. If the server serves fewer requests, it runs them in turn. Each request can then push the cached prompts of the others out, so every worker gets slow. Set `context_window` to the context of one request slot of the server, and not of the whole server.

A worker can start helpers, which are agents that read for it. A worker and its helpers can use different servers, as [the next recipe](#two-servers) shows. They then do not wait for each other. For each server, crewhand takes the smallest `parallel` of the roles of this worker and its helpers that use it. If two names of `[endpoints]` point at the same server, set `parallel` for the roles of both.

If one of these roles has no table of its own, it takes the settings of another role:

| Role | Takes the settings of |
|---|---|
| `code-researcher` | `researcher` |
| `plan-reviewer`, `task-reviewer`, `final-reviewer` | `reviewer` |
| `reviewer-alternative` | `senior` |

If neither its own table nor `[llm]` names a `model`, a role of this table uses the name of the role in the second column as its model name.

### Two servers

`[llm]` is the server of every role. A table `[endpoints.NAME]` adds another server, and a role names it with `endpoint`. So the senior can use a hosted model while the coders use a local router.

```toml
[endpoints.hosted]
base_url = "https://example.com/v1"
api_key_env = "HOSTED_KEY"

[roles.senior]
endpoint = "hosted"
model = "large-model"
```

A worker and its helpers send each request to the server of their own role. If a role names an endpoint that the file does not hold, scratchcrew refuses to start a worker of that role.

### Effort

Effort is how long a model thinks before it answers. You set one level for each role. No agent chooses it.

```toml
[roles.coder]
effort = "medium"
efforts = { medium = "medium", high = "high" }
```

The names on the left are the levels of crewhand: `minimal`, `low`, `medium`, `high`, `xhigh` and `max`. The words on the right are what your model knows. If you start a second try at a task with `RETRY=1`, the worker gets the next higher level that `efforts` names. So if you want more effort for a second try, set `effort` below the highest level.

Some models ignore the effort name. A server that knows the field `thinking_token_budget` can limit the thinking in tokens. Name a budget for each of the four levels in `[llm]`, and each request carries the budget of the level that the role has. The levels `xhigh` and `max` have no budget, and only the server of `[llm]` gets one, not a server of `[endpoints]`. If your server does not know the field, leave `thinking_budgets` out.

```toml
[llm]
thinking_budgets = { minimal = 500, low = 1000, medium = 3000, high = 6000 }
```

### Fewer reviews to save tokens

A review reads much and writes little. Each request carries the change, the ticket, the code around it and the plan, so a review costs mostly input tokens. These settings reduce the reviews:

```toml
[plan]
second_reviewer = false
review_rounds = 2

[review]
task_reviews = false
final_review = true
```

Plan reviews decide most of a run, so keep at least one round. If your plans have small, clear tasks and most task reviews find nothing to fix, turn off the task reviews. A fault then waits for the review of the whole change. By default, the final review is the one review that runs the whole product. Turn it off only for a small product, or if you run the product yourself.

### A model that is not always loaded

If you have more models than your machines can hold at once, add a scheduler. See [scheduler](scheduler.md).

### Roles that need containers

The commands of a worker run in a sandbox without your container socket. A role whose tests start containers needs the socket. scratchcrew finds the socket by `DOCKER_HOST`, or without that variable at the usual place of Docker or Podman:

```toml
[sandbox]
containers = ["coder"]
```

The setting holds for each command that runs in the sandbox of the role:

- The commands of its workers.
- The build tool that the [code index](code-index.md) runs when one of its workers starts.
- The check of its tasks.
- The commands that prove the facts of a plan (its section `## Facts to prove`) for its tasks.

Name only the roles that need it, because a container can read and change every file of your user. See [isolation](isolation.md).

If the setting does not name a role, scratchcrew tells each worker of that role at its start that its commands have no container service. The worker then reads the code in place of a build or a test that runs in a container. So a role that only reads, such as a researcher, stays a role that only reads.

### Large outputs and files

A worker reads the output of a tool call whole up to `inline_output_bytes`. A longer output stays in a file, and the worker reads a digest (the first and last lines, and the lines with errors) and the path of the file. A `read` of a file without a line limit gives the first `read_bytes` bytes. Each later request of a worker carries all that it read, so it costs less to read a long file in parts.

```toml
[worker]
inline_output_bytes = 8192
read_bytes = 16384
```

### A fix in the same session

After a review, `scratchcrew run` sends the findings into the session of the worker that made the change. By then, the prompt cache of the server no longer holds the history, so the server reads the whole history again at full price. To compact a history is to replace its older messages with a summary. With `compact_at_end_tokens` in the table of a role, its worker compacts a history of more tokens right after its answer, while the cache still holds it. Set it for the roles whose work a reviewer reads, such as `coder`, `frontend` and `senior`, and for `planner`.

The planner cannot know that a review follows its plan. So `scratchcrew plan revise` applies the same limit at the start of the revision: the planner compacts a longer history before it reads the findings. Without that, the planner compacts a history just below the context window in the middle of the revision, and then it thinks and reads again. The setting needs a crewhand that knows `compaction.start_above_tokens`.

### Reasoning in the history

A model that reasons sends its reasoning in a field of its answer. With `reasoning_history = "keep"`, each request sends the reasoning of earlier answers back. `"drop"` leaves it out and makes each request smaller. Some APIs ask for the reasoning when a request has tools, and fail or give worse answers without it. `reasoning_field` names the field that the reasoning goes back in: `reasoning_content`, `reasoning` or `reasoning_text`. The word `thinking` sends it as parts of the message, the form of Mistral. A list, such as `["reasoning_content", "reasoning"]`, sends it in each field, for a router whose servers read different fields.

### Hooks of your own for workers

A hook is a program of yours that crewhand runs at a point in the work of a worker: before or after a tool call, after an answer, before or after a compaction, and at the start or the end of a run. The file `docs/hooks.md` of crewhand describes each event, the JSON that the program gets, and its answer. Add one table for each hook:

```toml
[[hooks.worker]]
event = "after_compact"
command = ["~/.config/scratchcrew/hooks/restate-task"]
roles = ["coder", "senior"]

[[hooks.worker]]
event = "before_tool"
command = ["~/.config/scratchcrew/hooks/fix-paths"]
tools = ["read", "write", "edit"]
timeout_secs = 10
```

crewhand runs your hooks before the hooks of scratchcrew. A `before_tool` hook can deny a call or correct its arguments. It cannot get a call past the sandbox, because crewhand asks the sandbox hook of scratchcrew about each corrected call, and that hook judges the arguments that run.

A hook of yours runs outside the sandbox, with all the rights of your user. It can read your keys and change every file that you can change. So it must be a program that you trust, and no worker must be able to change it:

- Keep the programs in a folder that no worker can write. The folder `~/.config/scratchcrew/hooks` is a good place: the commands of a worker do not see it, and the file tools of a worker write only in its work tree and its own `/tmp`. scratchcrew refuses a relative path, because such a path starts in the work tree.
- Do not put a program into the repository, `/tmp`, or a folder of `write` in `[sandbox]`. A worker can change those, and a merge brings its change into the repository.
- A program that reads files of the repository, or runs a tool of it, runs what a worker wrote. Treat such input as untrusted.
- `scratchcrew.toml` itself is safe in the normal setup: the commands of a worker see it read-only, and the file tools cannot write it. With `hide_home = false`, the commands see it read-only too.

## Reference

In `[sandbox]` and `[hooks]`, a path that starts with `~/` starts in your home folder. `deploy_dir` and `worker_dir` need full paths.

### Top level

| Setting | Default | Meaning |
|---|---|---|
| `listen` | `127.0.0.1:8890` | Address of the MCP server of `scratchcrew serve`, which gives the workers their web tools and code tools. Keep it on `127.0.0.1`. |
| `searxng_url` | `http://127.0.0.1:8888` | Address of SearXNG, the search server of the web tools |
| `gpu` | `"auto"` | The graphics card of the browsers: `"auto"`, `"amd"`, `"intel"` or a render node such as `"/dev/dri/renderD128"`. `"auto"` takes an AMD card first, then an Intel card. scratchcrew does not support NVIDIA cards. In a container, only the nodes that you passed to it count. |
| `spoof_webgl` | `false` | Report a fixed Intel graphics card to web pages |
| `browser_sandbox` | `true` | Keep the sandbox of Chromium. `false` removes a safety wall. |
| `site_isolation` | `true` | Keep each site in its own browser process. `false` removes a safety wall. |
| `allow_hosts` | `[]` | Private or local hosts that agents can open, as `"host"` or `"host:port"`. The code index can then also get packages from them if a build file names them, but [without a login](code-index.md#logins). |
| `browsers` | two browsers | The list of browsers, each with the addresses `mcp` and `viewer`. Your list replaces the default, so name all browsers. `[]` starts none. |
| `lease_idle_secs` | `300` | An idle browser goes to the next agent after this time |
| `lease_wait_secs` | `90` | How long an agent waits for a free browser |
| `challenge_hold_secs` | `900` | How long a browser stays reserved for a person who solves a challenge |
| `challenge_settle_secs` | `8` | How long scratchcrew waits before it reads a page with a challenge again |
| `search_min_interval_ms` | `1500` | The shortest time between two searches |
| `search_engine_tiers` | `[]` | Groups of SearXNG engine names, such as `[["duckduckgo", "bing"], ["brave"]]`. scratchcrew tries the next group when an earlier group returns no results because its engines failed, and skips a failed group for a short time. Name only engines that your SearXNG server enables. `[]` uses the default engines of SearXNG. |
| `notify` | `true` | Show a desktop notice when a person must solve a challenge |
| `deploy_dir`, `worker_dir` | the folders `deploy` and `worker` of a release file or of the container image, else those of the source tree that the program was built in | Where the files of the containers and the files of the workers are. If you move these folders, set them. |

After you change `gpu`, `spoof_webgl`, `browser_sandbox` or `site_isolation`, run `scratchcrew up` again. After you change another setting of this table, restart `scratchcrew serve`.

### `[llm]`

The server of every role that names no endpoint of its own.

| Setting | Default | Meaning |
|---|---|---|
| `base_url` | `http://127.0.0.1:4000/v1` | The address before `/chat/completions` |
| `api_key_env` | `LLM_API_KEY` | The environment variable that holds the key |
| `model` | none | The model of each role that names none |
| `scheduler` | none | Address of a [scheduler](scheduler.md) |
| `scheduler_token_env` | none | The environment variable that holds the token of the scheduler |
| `scheduler_wait_secs` | `900` | How long to wait when the scheduler says that a model is not ready |
| `thinking_budgets` | none | A table with `minimal`, `low`, `medium` and `high`, in tokens. It must name all four. |
| `headers` | none | More HTTP headers, such as a `User-Agent` that a server asks for |
| `extra_body` | none | Fields for each request body, such as `provider = { order = ["NAME"] }` for a router that must send all requests of a model to one provider, so that its prompt cache holds |
| `session_header` | none | A header that gets the session of each request, for a server that routes by session. A list, such as `["x-session-affinity", "x-session-id"]`, names several headers that each get it. |
| `session_body_fields` | none | Fields of each request body that get the session, such as `["prompt_cache_key"]`, for a server that reads a cache key there. crewhand refuses a field that the request already uses. |
| `session_scope` | `"own"` | Whose session a helper of a worker names: `"own"`, or `"root"` for the session of the worker that started it, so that a router keeps a worker and its helpers on one server. The file `docs/config.md` of crewhand says what each choice does to the prompt cache. |
| `record_headers` | none | Headers of each answer, such as the id of a request, that the session of a worker records. They help to find out which server answered. |
| `send_store` | `true` | Each request says `"store": false`, so that the server keeps no copy of the conversation. If your server refuses a field that it does not know, set `send_store` to `false`. |
| `idle_timeout_secs` | 300 for `https`, else 1500 | How long a stream can send nothing before the worker asks again. A server behind a scheduler gets the longer value, because a request can wait for its model. |

### `[endpoints.NAME]`

Another model server. It takes `base_url`, `api_key_env`, `headers`, `extra_body`, `session_header`, `session_body_fields`, `session_scope`, `record_headers`, `send_store` and `idle_timeout_secs`, with the same meaning as in `[llm]`. `base_url` and `api_key_env` have no default here. A scheduler does not change the default of `idle_timeout_secs` here.

### `[roles.NAME]`

Every setting is optional. The names are `planner`, `senior`, `coder`, `frontend`, `researcher`, `code-researcher`, `scout`, `reviewer`, `plan-reviewer`, `reviewer-alternative`, `task-reviewer` and `final-reviewer`.

| Setting | Default | Meaning |
|---|---|---|
| `model` | the `model` of `[llm]`, else the role name | The model name. See [several models](#several-models). |
| `endpoint` | the server of `[llm]` | The model server, by the NAME of its table `[endpoints.NAME]` |
| `context_window` | `131072` | The context size of one request slot, in tokens. A scheduler can answer with another size. |
| `max_tokens` | none | The longest answer, in tokens. Without it, a request names no limit. If a scheduler answers with a context size, scratchcrew cuts `max_tokens` to at most half of that size. |
| `effort` | none | The level of [effort](#effort). Without `efforts`, a request carries the name of the level as it is. |
| `efforts` | none | Levels of crewhand, mapped to the words of the model. If the table does not hold a level, a request with that level carries no word. |
| `parallel` | none | How many workers of this role `scratchcrew run` runs at once. Without it, every ready task starts at once. |
| `stand_ins` | none | Other roles whose model can do this work, best first. Only a scheduler uses them. |
| `helper_roles` | `scout`, `researcher`, `code-researcher` | The helpers that a planner, a senior or a reviewer can start. `[]` takes them away from this role. Other roles start none. `helpers = false` in `[worker]` takes them away from all roles. |
| `hand_over_to` | `senior` for `coder` and `frontend`, else none | The role that takes over a task that a worker of this role cannot finish: when the worker reports `Status: handover`, and when a `must fix` remains after the reviews of the task. It must be `senior`, `coder` or `frontend`. `""` or any other word turns it off, and such a task goes to the orchestrator. |
| `max_helpers` | `8` | How many helpers one worker can have at the same time. The count is for each worker. `0` means none. |
| `time_limit_minutes` | `45` | The planned time of one task. After this time, a note tells the worker the time. The setting does not stop the worker. |
| `hard_limit_minutes` | none | Stop a worker after this time. Its session stays, so that it can continue. |
| `reasoning_history` | `"keep"` | `"keep"` or `"drop"`. See [reasoning in the history](#reasoning-in-the-history). |
| `reasoning_field` | the field that the server used | The field that the reasoning goes back in, or a list of fields that each get it |
| `max_tokens_field` | `"max_completion_tokens"` | The request field of `max_tokens`: `"max_tokens"` or `"max_completion_tokens"`. If your server ignores the default field, set the other one, so that `max_tokens` has an effect. |
| `compact_at_end_tokens` | none | A worker compacts a longer history at the end of a turn that a wait follows, and at the start of a plan revision. See [a fix in the same session](#a-fix-in-the-same-session). |

crewhand compacts a long history before the context window is full. For this, scratchcrew keeps one eighth of the window free, but at least 6,144 and at most 65,536 tokens.

If a model server does not answer, a worker asks again for about five minutes. If the server refuses the account, with HTTP status 401, 402 or 403, the worker ends at once, and `scratchcrew run` starts no worker of the roles on that server until you allow it again. See [when a model server refuses the account](running-a-plan.md#when-a-model-server-refuses-the-account).

### `[plan]`

The plan decides most of a run, so reviewers read it before any worker starts.

| Setting | Default | Meaning |
|---|---|---|
| `second_reviewer` | `false` | A `reviewer-alternative` reviews each plan beside the `plan-reviewer`, on another model, so that the two reviews find different faults. It doubles the tokens of a plan review. With `false`, scratchcrew refuses to start a `reviewer-alternative`. |
| `second_reviewer_every_round` | `false` | The `reviewer-alternative` also reviews each later round. Later rounds mostly find what the fixes broke, so a second model finds less there. The setting needs `second_reviewer`. |
| `review_rounds` | `5` | The most rounds of review and revision of one plan. `scratchcrew plan revise` refuses one more. `0` allows no revision. |
| `tests` | `"full"` | How many tests a change gets. With `"full"`, the planner and the reviewers ask for the tests that they find right for the specification. With `"lean"`, a change gets the tests of the behavior that it changes, in the form of the tests that the project has. The planner then plans no new test tooling, such as a fake of a server or a test against a real service, unless the specification demands it, and no reviewer asks for more. Tests are most of what the workers of a small change write, so `"lean"` makes a run shorter. |

`scratchcrew status` prints these settings, and the orchestrator follows them.

### `[review]`

| Setting | Default | Meaning |
|---|---|---|
| `task_reviews` | `true` | A `task-reviewer` reviews the change of each task right after its check passes, while its worker can still fix it. With `false`, a task is done when its check passes, and scratchcrew refuses to start a `task-reviewer`. |
| `final_review` | `true` | One `final-reviewer` builds and runs the product after the last iteration. It is also the step that runs the commands of the user documentation, because the worker that writes the document runs none. With `false`, the run ends after its last iteration, only an iteration review with `iteration_runs_product` runs those commands, and scratchcrew refuses to start a `final-reviewer`. |
| `iteration_runs_product` | `false` | The review of each iteration also builds and runs the product. With `false`, it reads the merged change against the plan and the specification, and only the final review runs the product. If the faults of your product show mostly when it starts, set it to `true`. An example is a product that runs in containers. |
| `iteration_review` | `"auto"` | When a `reviewer` reads the merged change of a plan. `"auto"` leaves this review out for a plan of at most 8 tasks, which goes to the final review. The two reviews read the same change of a small plan, and each brings a round of fixes. Without a final review, `"auto"` keeps it. `"always"` runs it for every plan, and `"never"` runs it for none. |
| `wait_for_review` | `"joins"` | Which tasks start only when each task that they depend on is merged and reviewed. A fix after a review changes code that later tasks already built on. `"joins"` lets a join wait, so that it proves the state that the reviews leave, and each other task starts when its dependencies are merged. `"all"` lets every task wait. Choose it if your models make mistakes when the code that they build on changes. Each level of the plan then waits for the reviews of the level before it and for their fixes, so it starts later. `"none"` lets every task start at the merge. Without `task_reviews`, no task waits. |
| `direct_fixes` | `6` | The most `must fix` and `should fix` findings of a review that one worker fixes in one session. `scratchcrew plan fixes` writes the plan of that one task. For a larger report, or one whose findings name no file of the repository, the command starts the planner, which cuts the report into fix tasks. `0` sends every report to the planner. |

### `[docs]`

Where the [documentation](code-index.md#documentation) of a library can come from.

| Setting | Default | Meaning |
|---|---|---|
| `context7` | `"off"` | What scratchcrew can ask the service [context7](code-index.md#context7) about a library that no other source describes: `"off"`, `"sites"` for the address of its documentation, or `"full"` also for answers |
| `context7_key_env` | `"CONTEXT7_API_KEY"` | Name of the environment variable with a key for context7. The key is optional. |

### `[worker]`

| Setting | Default | Meaning |
|---|---|---|
| `inline_output_bytes` | `2048` | The most bytes of one tool output that a worker reads whole. From 1024 to 64000. |
| `read_bytes` | `8192` | The most bytes that a `read` without a line limit gives. `0` turns the limit off. |
| `command_wait_secs` | none | The most seconds that a worker waits for one command. The command then goes on in the background, and the worker reads its output so far. A worker can ask for a wait of up to ten minutes, so a test that hangs can cost that long. From 1 to 600. Without the setting, the limit of crewhand holds, which is 600. The setting needs a crewhand that knows `limits.command_wait_ms`. |
| `read_call_bytes` | none | The most bytes that one `read` call for several files gives. The answer names the files to read in another call. Without it, each file of a call gives up to `read_bytes`. The setting needs a crewhand that knows `tool_output.read_call_bytes`. |
| `helpers` | `true` | `false` takes the helpers away from every role. Each worker then does its reading itself, in its own context and on its own model. To take the helpers from one role only, set `helper_roles = []` in the table of that role. |

### `[run]`

Each job of `scratchcrew run` can start builds, test servers and containers. If the kernel runs out of memory, it kills processes, and a worker loses its work. So `scratchcrew run` looks at the free memory before it starts a job. It also stops new jobs while the memory pressure of the kernel is high. It never stops a job that runs, and when no job runs, one always starts.

By default, `scratchcrew run` measures how much memory a new job counts with. It takes the typical memory of the jobs of the same group that run now or ran earlier in this run. By default, the roles that write code are one group, because they run the same builds and tests of one project. A review is a group of its own: it mostly reads, so it counts with little memory and does not wait for the memory of a build. Until a job of a group shows its memory, a new job of that group counts with 256 MB. A job that does not fit waits, and a smaller job behind it starts.

| Setting | Default | Meaning |
|---|---|---|
| `min_free_mb` | 10% of the memory | The free memory that `scratchcrew run` keeps. `0` turns the whole memory rule off, also `max_memory_pressure`. |
| `job_memory_mb` | measured | The memory of one job with a build. Without it, `scratchcrew run` measures the jobs of the run. `0` turns the whole memory rule off, as `min_free_mb = 0` does. |
| `job_start_mb` | `256` | The memory that a new job with a build counts with until a job of its group shows its memory |
| `memory_groups` | `[["coder", "frontend", "senior"]]` | The roles whose jobs `scratchcrew run` measures together. A role that no group names is a group of its own. |
| `max_memory_pressure` | `30` | The memory pressure of the kernel, in percent of the last 10 seconds. While some processes wait for memory for a larger share of that time, or all of them for more than a third of that share, no new job starts. `0` turns this limit off. |
| `fix_merged_after_plan_change` | `false` | What happens when an answer of the planner changes a task that is already merged. With `false`, `scratchcrew wait` asks the orchestrator to decide. With `true`, the run gives the task one more worker by itself, and checks, merges and reviews its change again. That is a whole new round of work for a task that was done, so set it to `true` only if you want a run to follow each plan change without you. |

To limit the memory of each command of one worker, use `memory_max_mb` of `[sandbox]`.

### `[sandbox]`

The sandbox of the commands of workers. [Isolation](isolation.md) explains what a command sees.

| Setting | Default | Meaning |
|---|---|---|
| `hide_home` | `true` | Hide the home folder and the runtime folder. `false` shows the whole computer read-only, and `read`, `write` and `hide` then have no effect. The commands see a `/tmp` of their own with both values. |
| `read` | `[]` | More files and folders that the commands can read, such as `"~/.m2/settings.xml"`. An entry `"-PATH"` removes an entry of the defaults. |
| `write` | `[]` | More folders that the commands of a worker that writes can change. An entry `"FOLDER=PLACE"` shows FOLDER at PLACE. |
| `hide` | `[]` | More folders to hide, in the same way as the home folder |
| `containers` | `[]` | Roles whose commands get the socket of the container service |
| `memory_max_mb` | `0` | The most memory of each command, in MB. `0` means no limit. |
| `host_network` | `[]` | Roles whose commands share the network of the computer. Other roles get a network of their own. |
| `host_ports` | `[]` | TCP ports on the loopback of the computer that the commands of every role reach |
| `containers_keep_user` | `true` | On a Podman service without root, your user has the same id inside each container that a worker makes, as with Docker. `false` leaves the users as Podman maps them. See [isolation](isolation.md). |

These environment variables do the same for one call. The variables `SCRATCHCREW_SANDBOX_READ`, `SCRATCHCREW_SANDBOX_WRITE` and `SCRATCHCREW_SANDBOX_HIDE` add to the lists of the settings. Separate their entries with `:`. Each other variable wins over its setting.

| Variable | Meaning |
|---|---|
| `SCRATCHCREW_SANDBOX_HOME=0` | Show the whole computer read-only |
| `SCRATCHCREW_SANDBOX_READ` | More files and folders to read |
| `SCRATCHCREW_SANDBOX_WRITE` | More folders to write |
| `SCRATCHCREW_SANDBOX_HIDE` | More folders to hide |
| `SCRATCHCREW_SANDBOX_CONTAINERS=1` | Give the commands the socket of the container service. `0` or any other value keeps it from them. |
| `SCRATCHCREW_SANDBOX_HOST_NETWORK=1` | Share the network of the computer. With `0` or any other value, the commands keep a network of their own. |

### `[web_cache]`

An optional caching proxy for the commands of workers. Before you turn it on, read [the trade-off](web-tools.md#the-web-cache).

| Setting | Default | Meaning |
|---|---|---|
| `enabled` | `false` | Turn the proxy on |
| `listen` | `127.0.0.1:8891` | Address of the proxy. Keep it on `127.0.0.1`. |
| `max_age_hours` | `24` | How long a stored answer stays valid |
| `max_entry_mb` | `64` | The largest answer that the proxy stores. A larger one passes through. |
| `max_total_mb` | `2048` | The most space of all stored answers. Above it, the proxy deletes the oldest answers first. |
| `refuse_source_downloads` | `true` | Refuse downloads of library code by `curl`, `wget` and scripts, and name the `code_index` call instead |

### `[hooks]`

Programs of yours. They run outside the sandbox with the rights of your user. Before you add one, read [hooks of your own for workers](#hooks-of-your-own-for-workers).

| Setting | Default | Meaning |
|---|---|---|
| `run` | `[]` | A program and its arguments, as a list. `scratchcrew run` gives it one JSON object for each escalation, each refusal of the account by a model server, each merged task and the end of the run. See [a notice when the run needs you](running-a-plan.md#a-notice-when-the-run-needs-you). |

`[[hooks.worker]]` adds one hook of crewhand to workers:

| Setting | Default | Meaning |
|---|---|---|
| `event` | required | `before_tool`, `after_tool`, `after_answer`, `before_compact`, `after_compact`, `run_start` or `run_end` |
| `command` | required | The program and its arguments, as a list. The program is a full path, a path that starts with `~/`, or a name that `PATH` finds. |
| `roles` | `[]` | The roles whose workers get the hook. An empty list means every role. Their helpers get it too. |
| `tools` | `[]` | For `before_tool` and `after_tool`: glob patterns of the tool names that the hook sees, such as `"mcp__*"`. An empty list means all tools. |
| `timeout_secs` | `30` | After this time, crewhand stops the program. If crewhand stops a `before_tool` hook, it denies the call. |

## Environment variables

These variables change where scratchcrew keeps its files and how it behaves.

| Variable | Meaning |
|---|---|
| `SCRATCHCREW_CONFIG_DIR` | The folder of `scratchcrew.toml`. Default `~/.config/scratchcrew`, or `scratchcrew` below `XDG_CONFIG_HOME`. |
| `SCRATCHCREW_CACHE_DIR` | The folder for what scratchcrew can make again, such as the code index. Default `~/.cache/scratchcrew`, or `scratchcrew` below `XDG_CACHE_HOME`. |
| `SCRATCHCREW_STATE_DIR` | The folder for state that scratchcrew cannot make again, such as the key of the web cache. Default `~/.local/state/scratchcrew`, or `scratchcrew` below `XDG_STATE_HOME`. |
| `CREWHAND_BIN` | The program crewhand. Without it, `crewhand` must be on `PATH`. |
| `SCRATCHCREW_WORKER_HOME` | The folder where crewhand keeps the sessions of the workers and reads skills and instruction files. Default `~/.scratchcrew`. |
| `SCRATCHCREW_WORKTREES` | The folder of the work trees of the workers. Default `~/.cache/scratchcrew-worktrees`. |
| `SCRATCHCREW_EVENTS` | The file of the event log of the workers. Default `~/.local/state/scratchcrew/events.jsonl`, or `scratchcrew/events.jsonl` below `XDG_STATE_HOME`. `none` writes no log. |
| `SCRATCHCREW_URL` | The address of the MCP server that workers use. Default `http://LISTEN/mcp`, with the setting `listen` as LISTEN. |
| `SCRATCHCREW_TIMEOUT` | A hard time limit for one worker, as the program `timeout` takes it, such as `90m`. It wins over `hard_limit_minutes` of the role. |
| `SCRATCHCREW_ASK=0` | Take the tool `ask_planner` away from the workers of a plan |
| `SCRATCHCREW_ASK_SECONDS` | The time limit of one answer of the planner to `ask_planner`. Default 900. |
| `SCRATCHCREW_QUICK_END` | If a worker ends within this many seconds without a report, scratchcrew starts it again. scratchcrew starts a worker at most three times in all. Default 120. |
| `SCRATCHCREW_GRAPH_BIN` | The graph program of the [code index](code-index.md) |
| `SCRATCHCREW_INDEX=0` | Build no code index |
| `SCRATCHCREW_BUILD=0` | Never let a provider run a build tool |
| `SCRATCHCREW_INDEX_DOCS` | The most [documentations](code-index.md#documentation) for a repository. Default 100. `0` turns them off. |
| `SCRATCHCREW_DOCS_WAIT` | How many seconds a question about a library waits for its documentation. Default 110, which fits the limit of a tool call of a worker. |
| `SCRATCHCREW_INDEX_RELATED` | The most related libraries for each set of direct libraries. Default 40. `0` turns them off. The [libraries that others bring](code-index.md#libraries-that-bring-others) are not part of this number. |
| `SCRATCHCREW_INDEX_BIG_JOBS` | How many large index jobs run at once. Default 1. |
| `SCRATCHCREW_INDEX_MEMORY_MB` | The memory limit of the graph program. Default 60% of the memory. `0` turns it off. |
| `SCRATCHCREW_SOURCE_MAX_FILES` | The most files of a source repository that scratchcrew indexes whole. Default: two files for each MB of the memory limit of the graph program. |
| `SCRATCHCREW_GRADLE`, `SCRATCHCREW_MVN`, `SCRATCHCREW_GO`, `SCRATCHCREW_DOTNET`, `SCRATCHCREW_ILSPY`, `SCRATCHCREW_RUBY` | The program that a language provider runs, if it is not on `PATH` |
| `SCRATCHCREW_M2` | The local repository of Maven that the code index uses, if it is not `~/.m2/repository`. The index tells Maven this folder, so a `localRepository` of the Maven settings file does not count for it. |

Other variables go with one call of `scratchcrew delegate`:

| Variable | Meaning |
|---|---|
| `JOBS` | How many workers of this role start together. Only a scheduler uses it. |
| `CAN_WAIT=1` | The work can start later. Only a scheduler uses it. |
| `RETRY=1` | A second try at a task. The worker gets the next higher effort level. |
| `REVIEW=1` | For a `senior`, `coder` or `frontend` worker: a `task-reviewer` reviews the change, and the same worker fixes the findings. scratchcrew runs at most two reviews. If the task has a `Check` line, scratchcrew runs that check once before the first review, and the reviewer reads its result. |
| `PLAN=FILE` | The plan of the whole work, as background for the task |
| `TASK_NO=N` | Take the section `## Task N` of the task file as the task |
| `SESSION_ID=ID` | Continue a stored session of the same work folder (experimental) |
| `WORKTREE=DIR` | Work in this work tree of the repository, in place of a new one |
| `CHECKLIST=FILE` | For a planner: scratchcrew checks that the plan names each line of the checklist and that each ticket has the fields of its role. A plan with errors goes back to the planner once. |

The package registries that the language providers use have variables too. They are in the [provider contract](providers.md#libraries-from-a-package-registry).
