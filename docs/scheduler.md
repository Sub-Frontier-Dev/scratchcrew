# Scheduler

A scheduler is a service that answers one question: which model does this work now?

**Most people do not need one.** Without a scheduler, each role gets the model that `scratchcrew.toml` names. This is enough for a hosted service such as OpenRouter, and for a router such as LiteLLM whose models are always ready.

You need a scheduler when you have more models than your machines can hold at once. Then something must decide which model to load, and when. You have two choices: use the built-in scheduler, or write your own in any language.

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
| `role` | The role that starts |
| `model` | The model name that the settings give this role |
| `context_window` | The context size that the settings give this role, in tokens. This is a wish. |
| `jobs` | How many workers of this role are about to start. With 0, `scratchcrew` asks only for the context size. |
| `can_wait` | True if the work can start later, for example a review at night |
| `stand_ins` | Other roles whose model can do this work, best first |

You set the stand-ins in `scratchcrew.toml`, with `stand_ins = ["planner"]` in `[roles.coder]`.

### Reply

| Reply | Result |
|---|---|
| `{"model": "planner", "reason": "already loaded"}` | The workers use this model |
| `{"retry_after_secs": 60, "reason": "loading"}` | `scratchcrew` waits, then asks again |
| `{}` | The role keeps its own model |

`reason` is optional, and `scratchcrew` prints it. If the model is the model of a stand-in role, `scratchcrew` uses the limits of that role. The worker keeps its own role text.

If the scheduler does not answer, the role keeps its own model. If it asks to wait longer than `scheduler_wait_secs` in total, the call fails.

### Context size

The scheduler does not have to give the size that the role wishes. But it must tell `scratchcrew` the real one, with `context_window` in the reply:

```json
{"model": "coder", "context_window": 65536}
```

Give the size that one request gets. A server that runs several requests at the same time often divides its context between them. The harness uses this number to shorten the history in time. If the number is too high, the server refuses long requests. `scratchcrew` also limits `max_tokens` of the role to half of this size. Without `context_window` in the reply, the size from `scratchcrew.toml` counts.

Sometimes the model is already decided, for example when you pass its name to `scratchcrew delegate`. Then `scratchcrew` sends `"jobs": 0` and `"can_wait": true`, and reads only `context_window`. Do not load a model for such a request.

### When scratchcrew asks

- `scratchcrew delegate` asks once for each worker. Set the variable `JOBS` to the number of workers that start together.
- `scratchcrew model coder --jobs 8` asks once and prints the model. You can then pass that name to each call.
- For a role with helpers, `scratchcrew` also asks for the first helper role, with the highest number of helpers as `jobs`. For the other helper roles, it asks only for the context size.

The format has no message for the end of a job. A scheduler that stands between the workers and the model servers, as the built-in one does, sees each request and can keep its own list of machines.

## The built-in scheduler

`scratchcrew scheduler` is a proxy in front of your model servers. It answers `/v1/plan`, and it also takes the model requests. It decides which models to load. [llama-swap](https://github.com/mostlygeek/llama-swap) on each machine does the loading. It can run on any machine.

### Set it up

1. On each machine with changing models, run llama-swap. [examples/llama-swap.yaml](../examples/llama-swap.yaml) shows settings that fit.
2. Copy [examples/scheduler.toml](../examples/scheduler.toml) to `~/.config/scratchcrew/scheduler.toml`, and change it.
3. Run `scratchcrew scheduler`.
4. In `scratchcrew.toml`, point both addresses to it:

```toml
[llm]
base_url = "http://127.0.0.1:8900/v1"
scheduler = "http://127.0.0.1:8900"
```

If the scheduler has a token, put it into the variables that `api_key_env` and `scheduler_token_env` name.

### Nodes and models

A node is a machine or a service.

| Kind | Meaning |
|---|---|
| `llama-swap` | The scheduler loads and unloads models there |
| `always` | Its models are always ready, for example a mini computer with one model, a router or a rented service |

A node offers `capacity` in units that you choose, such as memory or whole graphics cards. Each place of a model states what it `needs`. A model can have places on several nodes. A place with `keep = true` is never unloaded. In llama-swap, use the `capacity` router with the same units and numbers.

A model takes these settings:

| Setting | Default | Meaning |
|---|---|---|
| `swap` | `"normal"` | How costly it is to move this model. See below. |
| `load_secs` | 60 | First guess of the load time. The scheduler measures the real time. |
| `job_secs` | 120 | Your guess of the time of one worker job |
| `parallel` | 1 | How many jobs the server runs at the same time |
| `max_wait_secs` | by class | The longest wait of a swap that touches this model |
| `context_window` | none | The size that one request gets. A place can set its own, and the scheduler tells `scratchcrew` the smallest. |
| `at` | none | The places that can serve the model |

### Swap classes

| `swap` | Use it for | What the scheduler does |
|---|---|---|
| `"hot"` | Small models that load in seconds | A swap between hot models happens whenever work asks for it. No stand-in takes the job. |
| `"normal"` | Most models | It compares the swap with a stand-in. |
| `"heavy"` | Models that load for minutes | It compares like `normal`. It also keeps the model while it has announced jobs, and it waits longer before a swap by time. |

A swap counts as the highest class of all models that it loads or unloads. All swaps are automatic. `keep = true` is the only way to never unload a model.

A swap also ends the model server, and with it the cache of each conversation. The next request of a worker reads its whole history again. With long histories this can cost minutes for each swap. If two models with busy workers must take turns, give `idle_grace_secs` 30 seconds or more and `max_wait_secs` several minutes.

### Rules

- A request for a loaded model goes there at once.
- A request for another model waits. If the node has room, the model loads at once. If not, the scheduler unloads only as many idle models as necessary.
- A busy model is never unloaded. If a request waits too long, the busy models of one node take no new requests until there is room.
- Work that can wait gets four times as long before it goes first.
- A request does not give up while its model loads. A streamed request that waits gets comment lines, so that the client does not give up.
- If the wanted model is not loaded and a stand-in is, the scheduler compares the time of a swap, plus the jobs divided by `parallel` times `job_secs`, with the same job time on the loaded stand-in. The shorter one wins.

The numbers are in a table `[rules]`. All times are in seconds.

| Setting | Default | Meaning |
|---|---|---|
| `idle_grace_secs` | 20 | A model rests this long without requests before it can be unloaded |
| `min_stay_secs` | 60 | A model stays loaded at least this long |
| `max_wait_secs` | 300 | After this wait, a request goes first |
| `heavy_max_wait_secs` | 900 | The same wait for a swap that touches a `heavy` model |
| `demand_ttl_secs` | 900 | How long an announced job count is remembered |
| `done_after_idle_secs` | 120 | An announced job count ends after the model was idle this long |
| `stand_in_factor` | 1.0 | Above 1, the wanted model is preferred over a loaded stand-in |
| `queue_timeout_secs` | 1800 | How long a request can wait in the queue |
| `load_timeout_secs` | 900 | How long a load can take |
| `retry_after_failure_secs` | 30 | The wait after a failed load |
| `poll_secs` | 5 | How often the scheduler looks at the nodes |

`GET /status` shows each place, its state, its queue and the announced jobs.

### Limits

- Measured load times are lost at a restart.
- It does not measure how long a job takes. A wrong `job_secs` leads to a wrong choice between a swap and a stand-in.
- It does not move one model to a second node while the first one is busy.
- It does not use vLLM sleep mode by itself. llama-swap can do that in its stop command.
- It ran with real models on one desktop computer. Nobody tested it with vLLM or with more than one machine.
