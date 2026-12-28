# Monitoring

You can watch a run in a web page, or in the terminal. Both read files that a run writes anyway, so watching costs the models no tokens. One file is the event log. It has one JSON line for each event, such as the start and the end of a worker, and it is `~/.local/state/scratchcrew/events.jsonl` by default. The other files are the sessions. The session of a worker is the file in which crewhand, the program that runs the worker, records its messages, its requests to the model and its tool calls.

Watching never changes a run. Only the two commands in the section [Step in](#step-in) change it.

## The dashboard

```bash
scratchcrew dash
```

Open `http://127.0.0.1:8899/`. The page listens on `127.0.0.1` only, because its data holds code and prompts. To see it from another computer, forward the port with `ssh -L 8899:127.0.0.1:8899`.

The page shows:

- A header with the time of the run, the workers that run now and how many of them are quiet, the workers that wait for another worker, the tokens, and the tokens per second right now. A quiet worker runs, but its session has no new record for a long time.
- A timeline with one bar for each worker, colored by role. It shows how much runs in parallel and where a chain waits. Lines show which worker started which. The bar of a worker that waits now is pale.
- A graph of the tasks of the plan, with the state of each one and the tasks that it depends on.
- A table of workers with role, model, task, state, time, requests, tokens and the share of the context window that the last request used.
- The helpers of each worker, folded below it. A helper is a worker that another worker starts with a tool, for example a researcher that a reviewer asks. A table of all helpers shows how many ran on each role and model, and which roles started them.
- The detail of one worker: each request with its time, tokens and speed, and its messages.
- Totals by role and by model.

Every output count comes with its split into thinking and the rest. The header shows how many output tokens were thinking and how many were answer and tool calls, each with its share. The tables of workers, roles and models show the thinking beside the output, for example `1.16M (73%)`. If you name the session of the orchestrator with `--orchestrator`, the header shows the same for the orchestrator. The list of the requests of one worker shows the thinking of each request without a percent. The output count itself stays the whole number, thinking included, because the model servers count and price that number.

If the model server reports a count of the thinking and crewhand records it, the split comes from that count. Without a count, the page estimates the thinking from the length of the thinking text against the length of the other parts of each answer. A total that holds an estimate has a `~` before it and the word `estimated` or `partly estimated` after its percent, for example `~1.16M (73%, estimated)`. In the list of requests, only the `~` marks an estimate. An answer without thinking text and without a count counts as no thinking. The session of the orchestrator has no count, so its thinking is always an estimate. The JSON of `/api/run` and `/api/workers/ID` has `thinking`, `thinking_estimated` and `output_split` beside `output`. `output_split` is the part of the output that has a split, and the percent is of that part. The commands `scratchcrew workers` and `scratchcrew worker ID` show the same split in the line of each worker.

The model server can name the model that answered and the provider that served it. A router, such as OpenRouter, names a provider. A server often gives the full name of an alias, such as a name with a date. If the name differs from the name in the configuration, or if the server names a provider, the model of the worker gets a note, such as `served as deepseek/deepseek-chat-v3 by DeepInfra`. A different name is no fault. The commands `scratchcrew workers` and `scratchcrew worker ID` add the same note to the line of the worker. The JSON of a worker has it in `served`.

A worker can start another worker that is no helper, and wait for it. A coder with `REVIEW=1` waits for the task-reviewer of its change, and a worker that asks the planner a question waits for the answer. The start line of the other worker in the event log names the waiting worker as its parent. While the other worker runs, and the model of the waiting worker gives no answer, the state of the waiting worker is `waiting` and not `running`. The table names the role that it waits for and the time of the wait. The detail of the worker links to the other worker. In the JSON of `/api/run`, `waits_for` of such a worker holds the `id` and the `role` of the other worker and the time `since` of its start, and `waiting` counts the workers that wait. A long wait never makes a worker `lost`. When the other worker ends, the waiting worker is `running` again.

Some model servers do not take back the earlier reasoning of a worker. Such a worker decides again in each step and takes much longer. After its report, `scratchcrew delegate` prints a line that says so, and `scratchcrew workers --all` and `scratchcrew worker ID` show that line under the line of the worker. The end line of the event log keeps the line as `replay_note`. It also keeps the verdict as `reasoning_replay`, with the count of the steps that counted the reasoning and of those that did not.

A worker is `lost` only when its process is gone and it wrote no end. The start line of the event log records the process of the worker and the time at which that process started. So a new process that later gets the same number does not count as the worker. A worker that leads a process group runs as long as a process of its group runs. If the start line cannot tell, for example in an event log without the start time, the worker counts as running. This is the safe answer, because the orchestrator starts a lost worker again, and a second start throws the work of a worker away.

After `scratchcrew run --resume`, a new worker can go on in the session of a lost worker. The requests of that session from the start of the new worker on are the work of the new worker. The lost worker keeps the requests from before, and its line reads, for example, `lost after 25 min, w-7 went on in its session`. `scratchcrew workers` then lists the new worker in its place, and `--all` shows both. The helpers and the messages of the session from that start on belong to the new worker too. In the JSON, the lost worker names the new one in `successor`.

A worker can be silent for a long time and still work, for example while a build or a test suite runs, or while a slow model writes its answer. If its process runs, but its session has no new record for the quiet time, the state of the worker is `quiet`. The quiet time is 30 minutes by default. The line of the worker then names what the session shows open:

- For tool calls without a result, it names the tool and the first line of the command, for example `quiet 40 min in a call of bash (./gradlew test)`.
- For a request without an answer, it says `waits for the model`.
- If the worker works outside of its model, for example on the checks of its task, it says `nothing open in its session`.

crewhand records all calls of one answer before the first one runs. With several open calls, the line names the first one and the count of the others. `scratchcrew worker ID` shows the command that runs now. A quiet worker needs no action. Silence alone never makes a worker `lost`. In the JSON, a quiet worker has `doing` beside `state`, with `kind` (`tools`, `model` or `nothing`), `since`, and for `tools` the `calls`, each with `id`, `tool` and `call`. `quiet` of `/api/run` counts the quiet workers, and `running` counts them too.

The orchestrator does not start a helper, so the event log does not name it. The page finds it in the session of the worker that started it, also when that worker ran in its own work tree, and also when it was itself a helper. All runs of one computer keep their sessions in one folder. A helper that no worker of this run started is a helper of another run, and the page leaves it out. The column `helpers` of a worker shows how many helpers it started and their output tokens. A click on the count opens the helpers below the worker, in the table and in the timeline. The button above the table opens all of them.

Each start line of the event log has a field `setup` with the milliseconds of the steps before the first request of the worker: `model_ms` for the choice of the model and the work folder, `index_ms` for the code index, `sandbox_ms` for the sandbox, and `launch_ms` for the launch of crewhand. If workers start slowly, these numbers show which step is slow. `index_graph` and `index_libraries` in the same field say how the start got the graph of the work folder and the list of its libraries: `built`, `borrowed` from another folder of the repository, or `kept` from an earlier start in the same folder. See [what the start of a worker takes over](code-index.md#what-the-start-of-a-worker-takes-over).

Each start line also has a field `stage`: the part of the work on a goal that the worker does. The stages are `research`, `planning`, `plan-review`, `revision`, `coding`, `code-review`, `answers`, `iteration-review`, `final-review` and `other`. Most roles work in one stage, so the role gives it. The planner works in several. `scratchcrew plan make` and `scratchcrew plan fixes` start it for `planning`, `scratchcrew plan revise` for `revision`, and a question of a worker to the planner starts it for `answers`. A planner that you start yourself with `scratchcrew delegate` counts as `planning`. A role that `scratchcrew.toml` adds counts as `other`. A start line of an older version has no `stage`.

The numbers in the row of a worker are its own, without its helpers. The totals of the run and the tables by role and by model count each helper as a worker of its role and model. The header shows the workers and the helpers apart, and says how many output tokens the helpers wrote. A helper runs while its parent waits for it, so the count of workers that run at once leaves the helpers out. In the JSON of `/api/run`, a helper is an entry of `workers` with `"helper": true` and the id of its parent in `parent`. `helpers` of a worker and of the run gives the count, the requests and tokens, and the count for each role and model. A helper has no exit status. It is `running` while its turn is open and its parent runs, `quiet` if such a turn has no new record for the quiet time, `failed` if its last turn ended with an error, and `lost` if its turn is open but its parent ended.

These options and one variable change what the page reads and shows:

| Option | Meaning |
|---|---|
| `--listen ADDRESS` | The address to listen on. Default `127.0.0.1:8899`. |
| `--scheduler URL` | The address of [scratchcrew scheduler](scheduler.md), to show the state of each model |
| `--since SECONDS` | Show only workers that started after this time, in seconds since 1970 |
| `--events FILE`, `--sessions DIR` | The places of the event log and of the sessions. Default: the event log of your user, and `~/.scratchcrew/sessions`. |
| `--orchestrator FILE` | The session file of the orchestrator, in the format of Claude Code. The header then shows its turns and output tokens. |
| `--web-cache FILE` | The file with the counts of the web cache. Default: `web-cache.json` in the state folder of scratchcrew. |
| `SCRATCHCREW_QUIET=SECONDS` | The quiet time: a worker whose process runs and whose session has no new record for this long is `quiet`. Default 1800, that is 30 minutes. `scratchcrew workers` reads it too. |

An agent can read the same numbers as JSON from `/api/run`, and from `/api/workers/ID` for one worker. With `?messages=1`, the second one also gives the messages of its session.

If the optional web cache is on, the header also shows its hits and misses. See [web tools](web-tools.md#the-web-cache).

## In the terminal

These commands print the same data as text, for the orchestrator or for you.

| Command | Result |
|---|---|
| `scratchcrew workers` | The workers that run now: role, task, time, the time since the last answer of the model, requests, output tokens, the share of the context window, and each command that runs. A worker that waits for a worker that it started names it, for example `waiting 5 min for task-reviewer w-2, 60 min in all`. A quiet worker names what it does, for example `quiet 40 min in a call of bash (./gradlew test), 60 min in all`. A lost worker, for example after a crash of the computer, stays in the list for an hour after its last answer. `--all` also lists the workers that ended and the ones that were lost earlier. The list leaves out the helpers of a worker. The dashboard shows them. |
| `scratchcrew workers --stages FOLDER` | The time and the output tokens of each stage of the run whose files are in that folder: research, planning, plan review, revision, coding, the checks of the tasks, code review, the answers of the planner, the review of the iteration and the final review. No worker runs the checks, so they have only a time. The line also gives the time in which no worker and no check ran, and the longest session: the worker with the most time of its own, without the time of the workers that it started. If the task file or the plan of a worker lies in the folder, or if such a worker started it, the worker belongs to the run. The stage comes from the field `stage` of the start line. [Running a plan](running-a-plan.md#after-the-run) shows the line. |
| `scratchcrew worker ID` | The same line as `scratchcrew workers`, and the last messages of the worker: its thinking, its tool calls and the results. `--messages N` sets how many. Default 12. |

The id of a worker comes from `scratchcrew workers`. To wait for the end of a run or for its next escalation, use [`scratchcrew wait`](running-a-plan.md#wait).

## Step in

A worker has no time limit of its own, unless you set `hard_limit_minutes` for its role or the variable `SCRATCHCREW_TIMEOUT`. So nothing stops a slow worker in the middle of good work. Judge a worker that runs long by what it does and not by its time. If its last answer is recent and the number of its requests grows, it works, even after hours.

As long as a worker is not stuck, do not step in. Do not start a stuck worker again from the start, because its session holds its work.

| Problem | Command |
|---|---|
| A command hangs: it runs far longer than such a command takes, and gives no output | `scratchcrew worker ID --end-command` ends the commands that the worker runs now. The worker sees them fail and goes on. |
| A loop: the same thought or the same call again and again | `scratchcrew worker ID --note "what you see, and what to do instead"` stops the turn of the worker and continues its session with your note |

If a worker stops at a hard limit, its error output names its session. Continue the session with `SESSION_ID=SESSION scratchcrew delegate ROLE TASK`. A session belongs to one work folder. So for a worker that writes, such as a coder, also set `WORKTREE` to its work tree, which it printed at its start as `worktree: PATH`.
