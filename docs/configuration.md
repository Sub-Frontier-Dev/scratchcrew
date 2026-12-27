# Configuration

`scratchcrew` reads one file, `scratchcrew.toml`. It is optional, and each setting has a default. A misspelled setting is an error, so a typo never goes unnoticed.

The file is in `~/.config/scratchcrew/`. The variable `SCRATCHCREW_CONFIG_DIR` names another folder. The same folder holds the token that clients send, in the file `token`.

You bring the models. scratchcrew does not install or start them. Any OpenAI-compatible address works: a local server such as Ollama, vLLM, llama.cpp or LM Studio, a router such as LiteLLM, or a service such as OpenRouter.

## The smallest file

One server and one model for every role:

```toml
[llm]
base_url = "http://127.0.0.1:11434/v1"
model = "your-model"
```

Set the variable that `api_key_env` names. It is `LLM_API_KEY` by default. A local server that needs no key accepts any value. Change the model name to the name that your server lists.

The folder [examples](../examples) holds more files that you can copy:

| File | For |
|---|---|
| `scratchcrew-local.toml` | One server on this computer, one model for every role |
| `scratchcrew-openrouter.toml` | A hosted service, with a model for each role |
| `scratchcrew-litellm.toml` | A LiteLLM router in front of several servers |
| `scratchcrew-recommended.toml` | Hosted models with the settings that we recommend for whole runs: a model, an effort and a time for each role, two plan reviewers, lean tests, and the limits of the workers. Start here when the first run works. |
| `scheduler.toml` | The settings of `scratchcrew scheduler`. See [scheduler](scheduler.md). |

## Recipes

### Several models

Each role asks for a model. The `model` of its table `[roles.NAME]` counts first, then the `model` of `[llm]`. Without both, the role name is the model name, for a router that offers models under role names.

Every role can use the same model. The design pays off most with two or three sizes: a large model for the planner and the reviewers, and a small fast model for the coders. See the table of roles in [concepts](concepts.md#roles).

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

Set `parallel` of a role to the number of requests that its server can serve at once. A server that serves fewer requests runs them in turn, and each one can push the cached prompts of the others out, so every worker gets slow. Set `context_window` to the context of one request slot of the server, and not of the whole server.

A worker and its helpers can use different servers, as the section on `[endpoints]` shows. They do not wait for each other then, and each server gets the smallest `parallel` of the roles that use it. If two names of `[endpoints]` point at the same server, set `parallel` for the roles of both.

A few roles take the settings of another role when they have no table of their own:

| Role | Takes the settings of |
|---|---|
| `code-researcher` | `researcher` |
| `plan-reviewer`, `task-reviewer`, `final-reviewer` | `reviewer` |
| `reviewer-alternative` | `senior` |

### Two servers

`[llm]` is the server of every role. A table `[endpoints.NAME]` adds another one, and a role names it with `endpoint`. So the senior can use a hosted model while the coders use a local router.

```toml
[endpoints.hosted]
base_url = "https://example.com/v1"
api_key_env = "HOSTED_KEY"

[roles.senior]
endpoint = "hosted"
model = "large-model"
```

A worker sends each request to the server of the model that asks. A role that names an endpoint that the file does not hold is refused.

### Effort

Effort is how long a model thinks before it answers. You set one level for each role. No agent chooses it.

```toml
[roles.coder]
effort = "medium"
efforts = { medium = "medium", high = "high" }
```

The names on the left are the levels of the harness: `minimal`, `low`, `medium`, `high`, `xhigh` and `max`. The words on the right are what your model knows. A second try at a task, started with `RETRY=1`, gets the next higher level that `efforts` names. So set `effort` below the highest level if a second try should get more room.

Some models ignore the effort name. A server that knows the field `thinking_token_budget` can limit the thinking in tokens. Name a budget for each level in `[llm]`, and scratchcrew sends the budget of the level that the role has. Leave `thinking_budgets` out for a server that does not know the field.

```toml
[llm]
thinking_budgets = { minimal = 500, low = 1000, medium = 3000, high = 6000 }
```

### Fewer reviews to save tokens

A review reads much and writes little. Each request carries the change, the ticket, the code around it and the plan, so a review costs mostly input tokens. These settings turn reviews down:

```toml
[plan]
second_reviewer = false
review_rounds = 2

[review]
task_reviews = false
final_review = true
```

Plan reviews decide most of a run, so keep at least one round. Turn off the task reviews if your plans have small, clear tasks and most reviews would say ship. A fault then waits for the review of the whole change. The final review is the one review that runs the whole product. Turn it off only for a small product, or when you run the product yourself.

### A model that is not always loaded

If you have more models than your machines can hold at once, add a scheduler. See [scheduler](scheduler.md).

### Roles that need containers

The commands of a worker run in a sandbox without your container socket. A role whose tests start containers needs the socket:

```toml
[sandbox]
containers = ["coder"]
```

The setting holds for each command that runs in the sandbox of the role: the commands of its workers, the build tool that the code index runs when one of its workers starts, the check of its tasks, and the commands of `## Facts to prove` for its tasks.

A container can read and change every file of your user. Give this setting only to the roles that need it. See [isolation](isolation.md).

Each worker of a role that the setting does not name learns at its start that its commands have no container service. It then reads the code in place of a build or a test that runs in a container. So a role that only reads, such as a researcher, stays a role that only reads.

### Large outputs and files

A worker reads the output of a tool call whole up to `inline_output_bytes`. A longer output stays in a file, and the worker reads a digest and the path of the file. A `read` of a file without a line limit gives the first `read_bytes` bytes. Each later request of a worker carries all that it read, so a worker should read a long file in parts.

```toml
[worker]
inline_output_bytes = 8192
read_bytes = 16384
```

### A fix in the same session

After a review, `scratchcrew run` sends the findings into the session of the worker that made the change. The prompt cache of the server is gone by then, so the first request reads the whole history at full price. With `compact_at_end_tokens` in the table of a role, its worker compacts a history of more tokens right after its answer, while the cache still holds. Set it for the roles whose work gets reviewed, such as `coder`, `frontend` and `senior`, and for `planner`.

The planner cannot know that a review follows its plan. So `scratchcrew plan revise` applies the same limit at the start of the revision: the planner compacts a longer history before it reads the findings. Without that, a history just below the window gets its summary in the middle of the revision, and the planner thinks and reads again. It needs a crewhand with `compaction.start_above_tokens`.

### Reasoning in the history

A model that reasons sends its reasoning in a field of its answer. `reasoning_history = "keep"` sends the reasoning of earlier answers back with each request. `"drop"` leaves it out and makes each request smaller. Some APIs ask for it back when a request has tools. `reasoning_field` names the field that it goes back in, such as `reasoning_content`. A list, such as `["reasoning_content", "reasoning"]`, sends it in each field, for a router whose servers read different fields.

### Hooks of your own for workers

A worker runs in [crewhand](https://github.com/Sub-Frontier-Dev/crewhand). crewhand can run a program of yours at points of the loop of a worker: before or after a tool call, after an answer, around a compaction, and at the start and the end of a run. The file `docs/hooks.md` of crewhand describes each event, the JSON that the program gets, and its answer. Add one table for each hook:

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

The hooks of a worker come before the hooks of scratchcrew. A `before_tool` hook can deny a call, or correct its arguments. It cannot get a call past the sandbox: crewhand asks the sandbox hook of scratchcrew about each corrected call, and that hook judges the arguments that run.

A hook of yours runs outside the sandbox, with all the rights of your user. It can read your keys and change every file that you can change. So it must be a program that you trust, and no worker may change it:

- Keep the programs in a folder that no worker can write. The folder `~/.config/scratchcrew/hooks` is a good place: the commands of a worker do not see it, and the file tools of a worker write only in its work tree and its own `/tmp`. scratchcrew refuses a relative path, because it would start in the work tree.
- Do not put a program into the repository, `/tmp`, or a folder of `write` in `[sandbox]`. A worker can change those, and a merge brings its change into the repository.
- A program that reads files of the repository, or runs a tool of it, runs what a worker wrote. Treat such input as untrusted.
- `scratchcrew.toml` itself is safe in the normal setup: the commands of a worker see it read-only, and the file tools cannot write outside the work tree. With `hide_home = false`, the commands see it read-only too.

## Reference

Paths with `~/` start in your home folder.

### Top level

| Setting | Default | Meaning |
|---|---|---|
| `listen` | `127.0.0.1:8890` | Address of the MCP server of `scratchcrew serve`. Keep it on `127.0.0.1`. |
| `searxng_url` | `http://127.0.0.1:8888` | Address of SearXNG |
| `gpu` | `"auto"` | `"auto"`, `"amd"`, `"intel"` or a render node such as `"/dev/dri/renderD128"`. Auto takes an AMD card first, then an Intel card. NVIDIA cards are not supported. In a container, only the nodes that you passed to it count. |
| `spoof_webgl` | `false` | Report a fixed Intel graphics card to web pages |
| `browser_sandbox` | `true` | Keep the sandbox of Chromium. `false` removes a safety wall. |
| `site_isolation` | `true` | Keep each site in its own browser process. `false` removes a safety wall. |
| `allow_hosts` | `[]` | Private or local hosts that agents may open, as `"host"` or `"host:port"` |
| `browsers` | two browsers | The list of browsers, each with `mcp` and `viewer`. A list replaces the default, so name all browsers. `[]` starts none. |
| `lease_idle_secs` | `300` | An idle browser goes to the next agent after this time |
| `lease_wait_secs` | `90` | How long an agent waits for a free browser |
| `challenge_hold_secs` | `900` | How long a browser stays reserved for a person who solves a challenge |
| `challenge_settle_secs` | `8` | The pause before a page is read again after a challenge showed |
| `search_min_interval_ms` | `1500` | The shortest time between two searches |
| `notify` | `true` | Show a desktop notice when a person must solve a challenge |
| `deploy_dir`, `worker_dir` | folders of this repository | Where the files of the containers and the files of the workers are. Set them only if you move them. |

After you change `gpu`, `spoof_webgl`, `browser_sandbox` or `site_isolation`, run `scratchcrew up` again. After other changes, restart `scratchcrew serve`.

### `[llm]`

The server of every role that names no endpoint of its own.

| Setting | Default | Meaning |
|---|---|---|
| `base_url` | `http://127.0.0.1:4000/v1` | The address before `/chat/completions` |
| `api_key_env` | `LLM_API_KEY` | The variable that holds the key |
| `model` | none | The model of each role that names none |
| `scheduler` | none | Address of a scheduler |
| `scheduler_token_env` | none | The variable that holds the token of the scheduler |
| `scheduler_wait_secs` | `900` | How long to wait when the scheduler says that a model is not ready |
| `thinking_budgets` | none | A table with `minimal`, `low`, `medium` and `high`, in tokens |
| `headers` | none | More HTTP headers, such as a `User-Agent` that a server asks for |
| `extra_body` | none | Fields for each request body, such as `provider = { order = ["NAME"] }` for a router that should send all requests of a model to one provider, so that its prompt cache holds |
| `session_header` | none | A header that gets the session of each request, for a server that routes by session. A list, such as `["x-session-affinity", "x-session-id"]`, names several headers that each get it. |
| `session_body_fields` | none | Fields of each request body that get the session, such as `["prompt_cache_key"]`, for a server that reads a cache key there. A field that the request already uses is refused. |
| `session_scope` | `"own"` | Whose session a helper of a worker names: `"own"`, or `"root"` for the session of the worker that started it, so that a router keeps a worker and its helpers on one server. The file `docs/config.md` of crewhand says what each choice does to the prompt cache. |
| `record_headers` | none | Headers of each answer, such as the id of a request, that the session of a worker records. They help to find out which server answered. |
| `send_store` | `true` | Each request says `"store": false`, so that the server keeps no copy of the conversation. Set it to `false` for a server that refuses a field that it does not know |
| `idle_timeout_secs` | 300 for `https`, else 1500 | How long a stream may send nothing before the worker asks again. A server behind a scheduler gets the longer value, because a request can wait for its model. |

### `[endpoints.NAME]`

Another model server. It takes `base_url`, `api_key_env`, `headers`, `extra_body`, `session_header`, `session_body_fields`, `session_scope`, `record_headers`, `send_store` and `idle_timeout_secs`, with the same meaning as in `[llm]`.

### `[roles.NAME]`

Every setting is optional. The names are `planner`, `senior`, `coder`, `frontend`, `researcher`, `code-researcher`, `scout`, `reviewer`, `plan-reviewer`, `reviewer-alternative`, `task-reviewer` and `final-reviewer`.

| Setting | Default | Meaning |
|---|---|---|
| `model` | `[llm]` model, else the role name | The model name |
| `endpoint` | `[llm]` | The model server, a table of `[endpoints]` |
| `context_window` | `131072` | The context size of one request slot, in tokens. A scheduler can answer with another size. |
| `max_tokens` | the limit of the harness | The longest answer. It is cut to half of the context size at most. |
| `effort` | none | The level of effort. Needs `efforts`. |
| `efforts` | none | Levels of the harness, mapped to the words of the model |
| `parallel` | none | How many workers of this role `scratchcrew run` starts at once. Without it, every ready task starts at once. |
| `stand_ins` | none | Other roles whose model can do this work, best first. A scheduler uses them. |
| `helper_roles` | `scout`, `researcher`, `code-researcher` | The helpers that a planner, a senior or a reviewer can start. `[]` takes them away from this role. Other roles start none. `helpers = false` in `[worker]` takes them away from all roles. |
| `hand_over_to` | `senior` for `coder` and `frontend`, else none | The role that takes over a task that a worker of this role cannot finish: when the worker reports `Status: handover`, and when a `must fix` remains after the reviews of the task. `""` turns it off, and such a task goes to the orchestrator. |
| `max_helpers` | `8` | How many helpers one worker can have alive. The count is for each worker. `0` means none. |
| `time_limit_minutes` | `45` | The planned time of one task. When it has passed, a note tells the worker the time. It does not stop the worker. |
| `hard_limit_minutes` | none | Stop a worker after this time. Its session stays, so that it can continue. |
| `reasoning_history` | `"keep"` | `"keep"` or `"drop"` |
| `reasoning_field` | the field of the server | The field that the reasoning goes back in, or a list of fields that each get it |
| `max_tokens_field` | the field of the harness | The request field of `max_tokens`: `"max_tokens"` or `"max_completion_tokens"`. Set it for a server that ignores the field that the harness sends, so that `max_tokens` has an effect. |
| `compact_at_end_tokens` | none | Compact a longer history at the end of a turn that a wait follows, and at the start of a plan revision |

The harness makes a long history shorter before the context window is full. For this, scratchcrew keeps one eighth of the window free, and 65,536 tokens at most.

If a model server does not answer, a worker asks again for about five minutes. If the server refuses the account, with 401, 402 or 403, the worker ends at once, and `scratchcrew run` holds the roles on that endpoint until you allow it again. See "When a model server refuses the account" in `docs/running-a-plan.md`.

### `[plan]`

The plan decides most of a run, so it gets reviews before any worker starts.

| Setting | Default | Meaning |
|---|---|---|
| `second_reviewer` | `false` | A `reviewer-alternative` reviews each plan beside the `plan-reviewer`, on another model, so that the two reviews find different faults. It doubles the tokens of a plan review. With it off, scratchcrew refuses to start a `reviewer-alternative`. |
| `second_reviewer_every_round` | `false` | The `reviewer-alternative` also reviews each later round. Later rounds mostly find what the fixes broke, so a second model finds less there. It needs `second_reviewer`. |
| `review_rounds` | `5` | The most rounds of review and revision of one plan. `scratchcrew plan revise` refuses one more. `0` allows no revision. |
| `tests` | `"full"` | How many tests a change gets. With `"full"`, the planner and the reviewers ask for the tests that they find right for the specification. With `"lean"`, a change gets the tests of the behavior that it changes, in the form of the tests that the project has. The planner then plans no new test tooling, such as a fake of a server or a test against a real service, unless the specification demands it, and no reviewer asks for more. Tests are most of what the workers of a small change write, so `"lean"` makes a run shorter. |

`scratchcrew status` prints these settings, and the orchestrator follows them.

### `[review]`

| Setting | Default | Meaning |
|---|---|---|
| `task_reviews` | `true` | A `task-reviewer` reviews the change of each task right after its check passes, while its worker can still fix it. With it off, a task is done when its check passes, and scratchcrew refuses to start a `task-reviewer`. |
| `final_review` | `true` | One `final-reviewer` builds and runs the product after the last iteration. It is also the step that runs the commands of the user documentation, because the worker that writes the document runs none. With it off, the run ends after its last iteration, only an iteration review with `iteration_runs_product` runs those commands, and scratchcrew refuses to start a `final-reviewer`. |
| `iteration_runs_product` | `false` | The review of each iteration also builds and runs the product. Off, it reads the merged change against the plan and the specification, and only the final review runs the product. Turn it on if the faults of your product show mostly when it starts, such as one that runs in containers. |
| `iteration_review` | `"auto"` | When a `reviewer` reads the merged change of a plan. `"auto"` leaves this review out for a plan of at most 8 tasks, which goes to the final review. The two reviews read the same change of a small plan, and each brings a round of fixes. Without a final review, `"auto"` keeps it. `"always"` runs it for every plan, and `"never"` for none. |
| `wait_for_review` | `"joins"` | Which tasks start only when each task that they depend on is merged and reviewed. A fix after a review changes code that later tasks already built on. `"joins"` lets a join wait, so that it proves the state that the reviews leave, and each other task starts when its dependencies are merged. `"all"` lets every task wait. Choose it if your models handle a base that changes under them badly: each level of the plan then starts later by the reviews of the level before it and their fixes. `"none"` lets every task start at the merge. Without `task_reviews`, no task waits. |
| `direct_fixes` | `6` | The most `must fix` and `should fix` findings of a review that one worker fixes in one session. `scratchcrew plan fixes` writes the plan of that one task. For a larger report, the command starts the planner, which cuts it into fix tasks. `0` sends every report to the planner. |

### `[docs]`

Where the [documentation](code-index.md#documentation) of a library may come from.

| Setting | Default | Meaning |
|---|---|---|
| `context7` | `"off"` | What scratchcrew may ask the service [context7](code-index.md#context7) about a library that no other source describes: `"off"`, `"sites"` for the address of its documentation, or `"full"` also for answers |
| `context7_key_env` | `"CONTEXT7_API_KEY"` | Name of the variable with a key for context7. The key is optional. |

### `[worker]`

| Setting | Default | Meaning |
|---|---|---|
| `inline_output_bytes` | `2048` | The most bytes of one tool output that a worker reads whole. From 1024 to 64000. |
| `read_bytes` | `8192` | The most bytes that a `read` without a line limit gives. `0` turns the limit off. |
| `command_wait_secs` | none | The most seconds that one command of a worker runs before the worker gets the control back. The command then goes on in the background, and the worker reads its output so far. A worker asks for up to ten minutes by itself, so a test that hangs can cost that long. From 1 to 600. Without the setting, the limit of crewhand holds. The setting needs a crewhand that knows `limits.command_wait_ms`. |
| `read_call_bytes` | none | The most bytes that one `read` call for several files gives. The answer names the files to read in another call. Without it, each file of a call gives up to `read_bytes`. It needs a crewhand with `tool_output.read_call_bytes` |
| `helpers` | `true` | `false` takes the helpers away from every role. Each worker then does its reading itself, in its own context and on its own model. To take them from one role only, set `helper_roles = []` in the table of that role. |

### `[run]`

Each job of `scratchcrew run` can start builds, test servers and containers. If the kernel runs out of memory, it kills processes, and a worker loses its work. So `scratchcrew run` looks at the free memory before it starts a job. It also stops new jobs while the memory pressure of the kernel is high. It never stops a job that runs, and when no job runs, one always starts.

How much a new job counts is measured, not set. `scratchcrew run` takes the typical memory of the jobs of the same group that run or ran in this run. By default the roles that write code are one group, because they run the same builds and tests of one project. A review is a group of its own: it mostly reads, so it counts with little and does not wait for the memory of a build. Until a group has shown its memory, a new job of it counts with 256 MB. A job that does not fit waits, and a smaller job behind it starts.

| Setting | Default | Meaning |
|---|---|---|
| `min_free_mb` | 10% of the memory | The free memory that `scratchcrew run` keeps. `0` turns the rule off. |
| `job_memory_mb` | measured | The memory of one job with a build. Without it, `scratchcrew run` measures the jobs of the run. `0` turns the rule off. |
| `job_start_mb` | `256` | The memory that a new job with a build counts with until a job of its group shows its memory |
| `memory_groups` | `[["coder", "frontend", "senior"]]` | The roles whose jobs are measured together. A role that no group names is a group of its own. |
| `max_memory_pressure` | `30` | The pressure in percent at which no new job starts. `0` turns the brake off. |
| `fix_merged_after_plan_change` | `false` | An answer of the planner can change a task that is merged already. With `false`, `scratchcrew wait` asks the orchestrator to decide. With `true`, the run gives the task one more worker by itself, and checks, merges and reviews its change again. That is a whole new round of work for a task that was done, so turn it on only if you want a run to follow each plan change without you. |

To limit the memory of each command of one worker, use `memory_max_mb` of `[sandbox]`.

### `[sandbox]`

The sandbox of the commands of workers. [Isolation](isolation.md) explains what a command sees.

| Setting | Default | Meaning |
|---|---|---|
| `hide_home` | `true` | Hide the home folder, the runtime folder and `/tmp`. `false` shows the whole computer read-only. |
| `read` | `[]` | More files and folders that the commands can read, such as `"~/.m2/settings.xml"`. An entry `"-PATH"` removes an entry of the defaults. |
| `write` | `[]` | More folders that a worker that writes can change. An entry `"FOLDER=PLACE"` shows FOLDER at PLACE. |
| `hide` | `[]` | More folders to hide, as the home folder |
| `containers` | `[]` | Roles whose commands get the socket of the container service |
| `memory_max_mb` | `0` | The most memory of each command, in MB. `0` means no limit. |
| `host_network` | `[]` | Roles whose commands share the network of the computer. Other roles get a network of their own. |
| `host_ports` | `[]` | TCP ports on the loopback of the computer that the commands of every role reach |
| `containers_keep_user` | `true` | On a Podman service without root, your user has the same id inside each container that a worker makes, as with Docker. `false` leaves the users as Podman maps them. See [isolation](isolation.md). |

These variables do the same for one call. A variable wins over a setting. Separate the entries of a list with `:`.

| Variable | Meaning |
|---|---|
| `SCRATCHCREW_SANDBOX_HOME=0` | Show the whole computer read-only |
| `SCRATCHCREW_SANDBOX_READ` | More files and folders to read |
| `SCRATCHCREW_SANDBOX_WRITE` | More folders to write |
| `SCRATCHCREW_SANDBOX_HIDE` | More folders to hide |
| `SCRATCHCREW_SANDBOX_CONTAINERS=1` | Give the socket of the container service |
| `SCRATCHCREW_SANDBOX_HOST_NETWORK=1` | Share the network of the computer. `0` or any other value keeps the own network. |

### `[web_cache]`

An optional caching proxy for the commands of workers. Read [the trade-off](web-tools.md#the-web-cache) before you turn it on.

| Setting | Default | Meaning |
|---|---|---|
| `enabled` | `false` | Turn the proxy on |
| `listen` | `127.0.0.1:8891` | Address of the proxy. Keep it on `127.0.0.1`. |
| `max_age_hours` | `24` | How long a stored answer stays valid |
| `max_entry_mb` | `64` | A larger answer passes through and is not stored |
| `max_total_mb` | `2048` | Past this size, the oldest answers go first |
| `refuse_source_downloads` | `true` | Refuse downloads of library code by `curl`, `wget` and scripts, and name the `code_index` call instead |

### `[hooks]`

Programs of yours. They run outside the sandbox with the rights of your user. Read [hooks of your own for workers](#hooks-of-your-own-for-workers) before you add one.

| Setting | Default | Meaning |
|---|---|---|
| `run` | `[]` | A program and its arguments, as a list. `scratchcrew run` gives it one JSON object for each escalation, each merged task and the end of the run. See [a notice when the run needs you](running-a-plan.md#a-notice-when-the-run-needs-you). |

`[[hooks.worker]]` adds one hook of crewhand to workers:

| Setting | Default | Meaning |
|---|---|---|
| `event` | none | `before_tool`, `after_tool`, `after_answer`, `before_compact`, `after_compact`, `run_start` or `run_end` |
| `command` | none | The program and its arguments, as a list. A full path, a path that starts with `~/`, or a name that `PATH` finds. |
| `roles` | `[]` | The roles whose workers get the hook. An empty list means every role. Their helpers get it too. |
| `tools` | `[]` | For `before_tool` and `after_tool`: glob patterns of the tool names that the hook sees, such as `"mcp__*"`. An empty list means all tools. |
| `timeout_secs` | `30` | After this time the program stops. A `before_tool` hook that stops denies the call. |

## Environment variables

These variables change where scratchcrew keeps its files and how it behaves.

| Variable | Meaning |
|---|---|
| `SCRATCHCREW_CONFIG_DIR` | The folder of `scratchcrew.toml`. Default `~/.config/scratchcrew`, or `scratchcrew` below `XDG_CONFIG_HOME`. |
| `SCRATCHCREW_CACHE_DIR` | The folder for what scratchcrew can make again, such as the code index. Default `~/.cache/scratchcrew`. |
| `SCRATCHCREW_STATE_DIR` | The folder for state that scratchcrew cannot make again, such as the key of the web cache. Default `~/.local/state/scratchcrew`. |
| `CREWHAND_BIN` | The program of the worker harness. Without it, `crewhand` must be on `PATH`. |
| `SCRATCHCREW_WORKER_HOME` | Where the worker harness keeps sessions and reads skills and instruction files. Default `~/.scratchcrew`. |
| `SCRATCHCREW_WORKTREES` | The folder of the work trees of the workers. Default `~/.cache/scratchcrew-worktrees`. |
| `SCRATCHCREW_EVENTS` | The event log of the workers. `none` writes no log. |
| `SCRATCHCREW_URL` | The address of the MCP server that workers use. Default: `listen`. |
| `SCRATCHCREW_TIMEOUT` | A hard time limit for one worker, as the program `timeout` takes it, such as `90m` |
| `SCRATCHCREW_ASK=0` | Take the tool `ask_planner` away from the workers of a plan |
| `SCRATCHCREW_ASK_SECONDS` | The time limit of one answer of the planner to `ask_planner`. Default 900. |
| `SCRATCHCREW_QUICK_END` | A worker that ends within this many seconds without a report starts again. A worker starts at most three times in all, so it gets two more tries. Default 120. |
| `SCRATCHCREW_GRAPH_BIN` | The graph program of the [code index](code-index.md) |
| `SCRATCHCREW_INDEX=0` | Build no code index |
| `SCRATCHCREW_BUILD=0` | Never let a provider run a build tool |
| `SCRATCHCREW_INDEX_DOCS` | The most [documentations](code-index.md#documentation) for a repository. Default 100. `0` switches them off. |
| `SCRATCHCREW_DOCS_WAIT` | How many seconds a question about a library waits for its documentation. Default 110, which fits the limit of a tool call of a worker. |
| `SCRATCHCREW_INDEX_RELATED` | The most related libraries for each set of direct libraries. Default 40. `0` switches the job off. |
| `SCRATCHCREW_INDEX_BIG_JOBS` | How many large index jobs run at once. Default 1. |
| `SCRATCHCREW_INDEX_MEMORY_MB` | The memory limit of the graph program. Default 60% of the memory. `0` turns it off. |
| `SCRATCHCREW_SOURCE_MAX_FILES` | The most files that a source repository can have to be indexed whole |
| `SCRATCHCREW_GRADLE`, `SCRATCHCREW_MVN`, `SCRATCHCREW_GO`, `SCRATCHCREW_DOTNET`, `SCRATCHCREW_ILSPY` | The program that a language provider runs, if it is not on `PATH` |
| `SCRATCHCREW_M2` | The local repository of Maven, if it is not `~/.m2/repository` |

Other variables go with one call of `scratchcrew delegate`:

| Variable | Meaning |
|---|---|
| `JOBS` | How many workers of this role start together, for a scheduler |
| `CAN_WAIT=1` | The work can start later |
| `RETRY=1` | A second try at a task. The worker gets the next higher effort level. |
| `REVIEW=1` | A `task-reviewer` reviews the change, and the same worker fixes the findings. If the task has a `Check` line, the harness runs it once before the first review, and the reviewer reads its result. |
| `PLAN=FILE` | The plan of the whole work, as background for the task |
| `TASK_NO=N` | Take the section `## Task N` of the plan as the task |
| `SESSION_ID=ID` | Continue a stored session |

The package registries that the language providers use have variables too. They are in the [provider contract](../docs/providers.md#libraries-from-a-package-registry).
