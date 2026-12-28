# Scheduler

A scheduler is a service that answers one question: which model does this work now?

Most people do not need one. Without a scheduler, each role gets the model that `scratchcrew.toml` names. This is enough for a hosted service such as OpenRouter, and for a router such as LiteLLM whose models are always ready.

If you have more models than your machines can hold at once, you need a scheduler. It decides which model to load, and when. You have two choices: use the built-in scheduler, or write your own in any language.

To use a scheduler, set its address:

```toml
[llm]
scheduler = "http://127.0.0.1:8900"
scheduler_token_env = "SCHEDULER_TOKEN"   # optional
scheduler_wait_secs = 900
```

## Write your own

[examples/scheduler.py](../examples/scheduler.py) is the smallest possible scheduler. It gives each role the model that it asks for. Change the function `plan` to make your own rules.

### Request

`scratchcrew` sends `POST /v1/plan` with JSON. If a token is set, it sends the header `Authorization: Bearer <token>`.

```json
{
  "version": 1,
  "role": "coder",
  "model": "coder",
  "context_window": 131072,
  "jobs": 8,
  "can_wait": false,
  "stand_ins": [{"role": "planner", "model": "planner", "context_window": 262144}]
}
```

| Field | Meaning |
|---|---|
| `version` | The version of this format, now 1 |
| `role` | The role that starts |
| `model` | The model name that the settings give this role |
| `context_window` | The context size that the settings give this role, in tokens. This is a wish. |
| `jobs` | How many workers of this role are about to start. With 0, `scratchcrew` asks only for the context size. |
| `can_wait` | True if the work can start later, for example a review at night |
| `stand_ins` | Other roles whose model can do this work, best first, each with its model and its context size |

You set the stand-ins in `scratchcrew.toml`, with `stand_ins = ["planner"]` in `[roles.coder]`.

### Reply

| Reply | Result |
|---|---|
| `{"model": "planner", "reason": "already loaded"}` | The workers use this model |
| `{"retry_after_secs": 60, "reason": "loading"}` | `scratchcrew` waits this time, but at most 60 seconds, then asks again |
| `{}` | The role keeps its own model |

`reason` is optional, and `scratchcrew` prints it. If the model is the model of a stand-in role, `scratchcrew` uses the limits of that role, such as its `max_tokens`. The worker keeps the prompt of its own role.

If the scheduler does not answer, the role keeps its own model. If it asks to wait longer than `scheduler_wait_secs` in total, the call fails.

### Context size

The scheduler can give another size than the role wishes. But then it must tell `scratchcrew` the real one, with `context_window` in the reply:

```json
{"model": "coder", "context_window": 65536}
```

Give the size that one request gets. A server that runs several requests at the same time often divides its context between them. The worker uses this number to shorten its history in time. If the number is too high, the server refuses long requests. `scratchcrew` also limits `max_tokens` of the role to half of this size. Without `context_window` in the reply, the size from `scratchcrew.toml` counts.

Sometimes the model is already decided, for example when you pass its name to `scratchcrew delegate`. Then `scratchcrew` sends `"jobs": 0` and `"can_wait": true`, and reads only `context_window`. If the reply names another model, `scratchcrew` ignores the size. Do not load a model for such a request.

### When scratchcrew asks

- `scratchcrew run` asks once for each role that starts workers now, with the number of these workers as `jobs`. It passes the model to each of them, so each one then asks only for the context size.
- `scratchcrew delegate` asks once for each worker. If you start several workers of a role together, set the variable `JOBS` to their number.
- `scratchcrew model coder --jobs 8` asks once and prints the model. You can then pass that name to each call.
- For a role with helpers, `scratchcrew` also asks for the first helper role, with the highest number of helpers as `jobs`. For the other helper roles, it asks only for the context size.

The format has no message for the end of a job. A scheduler that stands between the workers and the model servers, as the built-in one does, sees each request and can keep its own list of machines.

## The built-in scheduler

`scratchcrew scheduler` is a proxy in front of your model servers. It answers `/v1/plan`, and it also takes the model requests. It decides which models to load, and [llama-swap](https://github.com/mostlygeek/llama-swap) on each machine loads them. The scheduler can run on any machine.

### Set it up

1. On each machine that changes its models, run llama-swap. [examples/llama-swap.yaml](../examples/llama-swap.yaml) shows a configuration that fits.
2. Copy [examples/scheduler.toml](../examples/scheduler.toml) to `~/.config/scratchcrew/scheduler.toml`, and change it.
3. Run `scratchcrew scheduler`.
4. In `scratchcrew.toml`, point both addresses to it:

```toml
[llm]
base_url = "http://127.0.0.1:8900/v1"
scheduler = "http://127.0.0.1:8900"
```

The scheduler listens on `127.0.0.1:8900`. To use another address, set `listen` in `scheduler.toml`. If other computers can reach that address, also set `token_env` to the name of a variable that holds a token. Without a token, the scheduler does not start on such an address.

If the scheduler has a token, put the token into the variables that `api_key_env` and `scheduler_token_env` of `scratchcrew.toml` name.

### Nodes and models

A node is a machine or a service. It has a `kind`, and a `url` without `/v1`. If the node needs a key, `api_key_env` names the variable that holds it.

| Kind | Meaning |
|---|---|
| `llama-swap` | The scheduler loads and unloads models there |
| `always` | Its models are always ready, for example a mini computer with one model, a router or a rented service |

A node offers `capacity` in units that you choose, such as memory or whole graphics cards. A place is a node that can serve a model, and it states what the model `needs` there. A model can have places on several nodes. The scheduler never unloads a place with `keep = true`. If a model has another name on a node, set `id` of the place to that name. In llama-swap, use the `capacity` router with the same units and numbers.

A model takes these settings:

| Setting | Default | Meaning |
|---|---|---|
| `swap` | `"normal"` | How costly it is to move this model. See below. |
| `load_secs` | 60 | Your first guess of the load time. The scheduler measures the real time. |
| `job_secs` | 120 | Your guess of the time of one worker job |
| `parallel` | 1 | How many jobs the server runs at the same time |
| `max_wait_secs` | by class | The longest wait of a request before a swap that loads or unloads this model. The defaults are in `[rules]`. |
| `context_window` | none | The context size that one request gets. If the places of a model have different sizes, the scheduler tells `scratchcrew` the smallest. |
| `at` | required | The places that can serve the model |

A place can set its own `load_secs`, `job_secs`, `parallel` and `context_window`.

### Swap classes

A swap loads a model and unloads the models that are in its way. The class of a model says how costly this is. The announced jobs of a model are the `jobs` that the requests to `/v1/plan` named for it.

| `swap` | Use it for | What the scheduler does |
|---|---|---|
| `"hot"` | Small models that load in seconds | It makes a swap between hot models without a comparison. The wanted model loads, and no stand-in takes the job. |
| `"normal"` | Most models | It compares the swap with a stand-in. |
| `"heavy"` | Models that load for minutes | It compares like `normal`. A swap that loads or unloads a heavy model also waits while a model in its way has announced jobs, and a request waits longer before it goes first. |

A swap counts as the highest class of all models that it loads or unloads. All swaps are automatic. If the scheduler must never unload a model, set `keep = true`.

A swap also ends the model server, and with it the cache of each conversation. For the next request of a worker, the server reads the whole history again. With long histories, this can cost minutes for each swap. If two models with busy workers must take turns, give `idle_grace_secs` 30 seconds or more and `max_wait_secs` several minutes.

### Rules

- A request for a loaded model goes there at once.
- A request for another model waits. If the node has room, the model loads at once. If not, the scheduler unloads only as many idle models as necessary.
- The scheduler never unloads a busy model. If a request waits too long, the busy models of one node take no new requests until there is room.
- Work that can wait gets four times as long before it goes first. It never goes to a stand-in.
- No request waits longer than three quarters of `queue_timeout_secs` before it goes first.
- A request does not give up while its model loads. A streamed request that waits gets comment lines, so that the client does not give up.
- If the wanted model is not loaded and a stand-in is, the scheduler compares two times, and the shorter one wins. The first is the time of a swap plus the time of the jobs. The time of a swap includes the load of the wanted model and a later load of each model that it unloads. If one of the models to unload is busy, the time of one of its jobs counts too. The second is the time of the jobs on the stand-in, with the jobs that the stand-in already has. The time of the jobs is their number divided by `parallel`, rounded up, times `job_secs`.

The numbers are in the table `[rules]` of `scheduler.toml`. All times are in seconds.

| Setting | Default | Meaning |
|---|---|---|
| `idle_grace_secs` | 20 | A model rests this long without requests before the scheduler can unload it |
| `min_stay_secs` | 60 | A model stays loaded at least this long |
| `max_wait_secs` | 300 | After this wait, a request goes first: the scheduler makes room for it, also if other models stay busy |
| `heavy_max_wait_secs` | 900 | The same wait for a swap that loads or unloads a `heavy` model |
| `demand_ttl_secs` | 900 | How long the scheduler remembers an announced job count |
| `done_after_idle_secs` | 120 | An announced job count ends after the model was idle this long |
| `stand_in_factor` | 1.0 | The scheduler multiplies the time on a stand-in by this number. Above 1, it prefers the wanted model. |
| `queue_timeout_secs` | 1800 | How long a request can wait in the queue |
| `load_timeout_secs` | 900 | How long a load can take |
| `retry_after_failure_secs` | 30 | The wait after a failed load |
| `poll_secs` | 5 | How often the scheduler looks at the nodes |

`GET /status` shows each place, its state, its queue and the announced jobs.

### Limits

- The scheduler loses the measured load times at a restart.
- The scheduler does not measure how long a job takes. A wrong `job_secs` leads to a wrong choice between a swap and a stand-in.
- The scheduler does not move one model to a second node while the first one is busy.
- The scheduler does not use vLLM sleep mode by itself. llama-swap can do that in its stop command.
- The scheduler ran with real models on one desktop computer. Nobody tested it with vLLM or with more than one machine.
