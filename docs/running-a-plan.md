# Running a plan

This page shows the steps from a goal to merged code, with the commands. The [concepts](concepts.md) page explains the words.

You do not need this page to start work. In orchestration mode, you [tell your lead agent what you want](getting-started.md#start-work-by-talking). This agent is the orchestrator. It writes the files and runs the commands for you. Read on to understand what it does, or to do the steps by hand.

Run the commands inside the git repository that holds your code. Keep the files of the run, such as the goal and the plan, in one folder without secrets. A worker can read the folder of its task file, its work tree, your checkout, the toolchains in your home folder, and a few files that its tools need. If it works in a work tree, it does not see the files of your checkout that git ignores. The sandbox hides the rest of your home folder, as [isolation](isolation.md) explains.

## The steps

In orchestration mode, the orchestrator does these steps. Without an orchestrator, you do them:

1. Write a goal file and a checklist.
2. Make a plan: `scratchcrew plan make goal.md --checklist checklist.md > plan.md`.
3. Give the plan to a reviewer, and revise it.
4. Run it: `scratchcrew run plan.md --checklist checklist.md`.
5. Wait for it: `scratchcrew wait plan.md`.
6. Decide each [escalation](#decide-escalations), a case that `scratchcrew run` cannot decide itself. Then wait again.
7. Review the whole change, run the fix tasks, and start the final review.

Steps 2, 4 and 5 can take a long time. Start them as background commands.

To wait for a step that you started in the background, run `scratchcrew wait` without a plan. It returns after the end of each `scratchcrew delegate`, `scratchcrew plan make`, `scratchcrew plan revise` and `scratchcrew plan fixes` that ran at its call, and it names them. So no script needs a sleep of a guessed length. After 30 minutes it returns with a line for each step that still runs.

## An example

The folder [examples/plan](../examples/plan) holds a small goal, its checklist and a plan that passes `scratchcrew plan check`, also with the checklist. The files show the form. The plan also runs to its end with real models, so it is a good first run. It has three tasks with their checks and reviews. One of them is the base, the task that the others build on.

The goal file states the goal and the inputs. It does not set the form of the tasks or their order, because the planner does that.

```text
# Goal: a word counter

Write a small command line program `wcount` in Python 3. It reads a text file and prints
the most common words with their counts.

## Inputs

- Python 3.11 with the standard library only. No other package.
- Tests run with `python3 -m unittest`.

## Behavior

- `wcount FILE` prints the ten most common words, one per line, as `COUNT WORD`.
- `wcount --top N FILE` prints the N most common words.
- Words are made of letters. Case does not matter, so `The` and `the` are one word.
- Words with the same count are sorted in alphabetical order.
- A missing file prints an error to standard error and exits with status 2.
```

The checklist has one line for each requirement. Each line starts with `C` and a number, and ends with a proof after `Check:`. A proof must be able to fail on this computer.

```text
- C1. `wcount FILE` prints at most ten lines, in the form `COUNT WORD`. Check: run it on a file with twelve different words and count the lines.
- C2. `The` and `the` count as one word. Check: run it on a file that holds `The the THE` and see `3 the`.
- C3. Words with the same count come in alphabetical order. Check: run it on a file that holds `b a` and see `a` before `b`.
- C4. `wcount --top 2 FILE` prints two lines. Check: run it on a file with five different words and count the lines.
- C5. A missing file gives exit status 2 and a message on standard error. Check: run `wcount missing.txt` and read the exit status and the error output.
```

The plan has one section for each task, the ticket of the task. This is the first ticket of three. If no task says `Base: yes`, the first task is the base. Here the other tasks need its function.

```text
## Task 1: Counting function

Role: senior, size M. It sets up the project and the function that the other tasks use.
Goal: `wcount/counting.py` has `top_words(text, limit)`, and `python3 -m unittest` runs its tests.
Read first: `goal.md`.
Constraints: Python standard library only. Do not write the command line.
Acceptance criteria:
1. `top_words("The the THE b a", 10)` returns `[("the", 3), ("a", 1), ("b", 1)]` (checklist C2, C3).
2. `top_words` returns at most `limit` pairs (checklist C1, C4).
3. `python3 -m unittest` passes with at least 3 tests.
Check: `python3 -m unittest`
Depends on: none.
```

The `Check` line holds one command in one pair of code marks. If the command holds a backtick, open and close the marks with two backticks and a space, as in `` grep -F '`name`' notes.md ``. `scratchcrew plan check` and `scratchcrew run` refuse a `Check` line with more than one pair of code marks or with a backtick without its pair, because no part of such a line is surely the whole command.

Tasks 2 and 3 depend on task 1 and run at the same time. Task 2 writes the command line, and task 3 writes the readme. The size in the `Role` line is S, M or L. It is a rough estimate of the work, like the size of a ticket in a sprint, and scratchcrew measures no plan by it.

The example has two sections before its tasks, `## Design` and `## Chosen values`. A plan that the planner writes also has `## Facts to prove`. These sections hold:

- `## Design` names the place in your project whose shape the change follows, and each new thing beside it with the sentence of the specification that demands it. If the planner wants to create a file of product code that this list does not name, scratchcrew sends the design back before the planner writes the tickets. A wish of the goal, such as "ideally", is no reason for a new mechanism: the planner keeps the shape of your project and lists the other way under `## Open questions`. A new product has no such place, so there the lines `Precedent:` and `New:` say `none`, as in the example.
- `## Chosen values` lists each value that the plan chooses because the goal leaves it open. In the example it says `none`, because the plan chooses no such value.
- `## Facts to prove` lists the facts about your computer and your build that the tickets rest on, each with a command.

`scratchcrew plan make` runs the commands of `## Facts to prove` in a copy of the repository before any worker starts, and a fact that does not hold goes back to the planner. The planner does not try the commands itself. It writes a row for the `Check` of each ticket too: a check of a new test must fail on the code as it is, and a check of existing tests must pass. scratchcrew keeps a proof that held for the plan, so `scratchcrew plan revise` runs only the commands that are new or that failed. After a new `scratchcrew plan make` or a new commit, scratchcrew proves each fact again.

Check the form of the plan:

```bash
scratchcrew plan check plan.md checklist.md
```

The command prints the errors and warnings, and a line `shape` with the number of tasks at each level. The exit status is 0 if the plan has no error, and 3 if it has one.

A plan of `scratchcrew plan make` with more than eight tasks needs a base, a task that writes the acceptance tests and a task that writes the user documentation. The lines `Base: yes`, `Acceptance tests: yes` and `User documentation: yes` mark them. So a product gets a document that tells a user how to configure and start it, also when the goal asks for none. The final review starts the product from that document. A plan can also have joins. A join is a task that combines the work of a group of tasks. In a plan with joins, a join depends on the task of the acceptance tests, because the join runs them first and can fix a fault of such a test, for example a setup that does not work with the real parts. The join keeps the input and the expected output of a test, unless a sentence of the specification says that they are wrong.

A plan of two to eight tasks needs only the base: each of its tasks tests its own change and changes each document that its change makes wrong. If a plan has no `Base: yes`, such as the small example, the command checks it as a list of tasks. If you give the checklist, the command also asks for `## Design`, for `## Chosen values` and for each checklist line in the plan.

A worker gets sections of the plan, so `scratchcrew plan make` and `scratchcrew plan revise` keep only the Status line (the first line of a report) and the title before the first section. They take any other text there out of the plan and name it in a warning.

A plan of `scratchcrew plan make` also has the sections `## Specification`, `## Conventions` and, if the work stores data, `## Data model`. The planner writes them. You do not write them by hand.

## Make the plan

```bash
scratchcrew plan make goal.md --checklist checklist.md --notes research.md > plan.md
```

`--notes` gives a file of research notes, such as the report of a `code-researcher` that names the cause of a bug. Its text goes into the first step of the planner, after the goal, so the planner starts from these facts. If you have several files, give `--notes` once for each file.

The size of the checklist decides the form of the plan. One coder task holds up to five checklist lines. If the checklist has one to five lines, the goal is one part. Then one step of the planner writes a plan of one task: the change with its tests and the documents that it changes. This plan needs no `Base: yes` and no other task. If the planner writes more than one task, one task does not fit. The planner then goes on in the same session with the form of several parts, which the next paragraphs explain. A larger checklist, or one without such a line, gets that form at once. The line `- form:` below the plan names the form, the count of the checklist lines and the reason.

In the form of several parts, the planner first lists the independent parts of the change under the line `Independent parts:`, each with its files. An independent part is a piece that a worker can build apart from the others. Parts that name the same file count as one, and a part that holds only tests or documents does not count. Below this list, the planner writes a table of its tasks, the skeleton.

`scratchcrew` measures the skeleton: one base, a short longest chain, a wide level, enough busy workers on average, small tickets, and every checklist line in a task. It also limits the number of tasks. The plan can have one task for each part, and half as many more that serve all parts. Two of these are always allowed. So a small change to an existing project gets a small plan, however long its checklist is. The planner gets the numbers back for up to two rounds.

Then the planner writes the tickets, and a script checks their form again. If the check finds errors, the planner corrects them in up to two rounds. The written plan keeps the targets of its skeleton. If the plan misses a target that the skeleton met, such as the most tasks for its parts, that is an error.

Each ticket has the fields of its role. Each `Depends on` points to an earlier task. A chain of more than four tasks that is also longer than a quarter of the tasks is an error, because then few workers can run at the same time. Two tasks that can run at the same time and change the same file are an error too.

A plan file of more than 3000 lines is an error, whatever else it holds, because such a plan holds too much work for one run. Split the work into iterations: plan a first part of the goal that works on its own, run it, and plan the rest after it.

## Review the plan

The plan decides most of a run, so reviewers read it before any worker starts. Give the goal and the plan to a `plan-reviewer`:

```bash
PLAN=plan.md scratchcrew delegate plan-reviewer review-task.md
```

The task file names the goal, the plan and the checklist. The prompt of the reviewer says what to look for in a plan. The reviewer only reads and reasons. It reads the plan against the code that each ticket changes, and it builds and runs nothing, because the planned code does not exist yet. If a finding rests on a fact that only a run shows, such as where the build puts its output, the finding asks for a row in `## Facts to prove` with the command and the expected result. The revision adds the row, and `scratchcrew plan revise` runs its command. Ask for findings as numbered lines that start with their severity:

```text
1. must fix: task 2 does not return exit status 2 for a missing file (goal, last line).
2. should fix: task 3 has no example output.
```

Then revise the plan with the findings:

```bash
scratchcrew plan revise plan.md findings.md --checklist checklist.md > plan-v2.md
```

The planner of the plan answers in its own session. If that session is gone, a new planner gets the plan. The planner writes only the tickets that change, and a row for each `must fix` in a section `## Review findings`. If a `must fix` has no row with a task and a test, the command ends with exit status 3.

A revision keeps the size of the plan. `scratchcrew plan make` notes the number of the parts below the plan, and the revised plan must meet each target that the plan met before, such as the most tasks for its parts. A revision that misses one goes back to the planner. If the planner does not correct it, the plan check names the missed target as an error. A `must fix` wins over a target that only makes the run faster. These targets are the widest level and the number of busy workers. The limit of the longest chain still holds. The planner then names the finding in a line `Target given up for finding N: REASON` below the table of `## Review findings`, and the plan check shows the missed target as a warning.

The settings of `[plan]` in the [configuration](configuration.md#plan) add a second reviewer and limit the rounds of review and revision. `scratchcrew status` shows them.

## Run the plan

```bash
scratchcrew run plan.md --checklist checklist.md
```

If you revised the plan, use the newest file here and in all commands below, such as `plan-v2.md`.

`scratchcrew run` does this for each task:

1. It starts the task when the tasks of its `Depends on` line are merged. A join also waits for their reviews, as step 4 says. `scratchcrew run` starts all ready tasks at once, as far as the setting `parallel` of each role allows.
2. When the worker reports `Status: done`, `scratchcrew run` first merges the work of the tasks that merged meanwhile into the work tree of the worker. Then it runs the `Check` command there, so the check sees the state that the merge will give.
3. If the check passes, it merges the change into your repository and stages it. It commits nothing.
4. A `task-reviewer` reads the change while the next tasks already run. A finding goes back to the same worker session, and its fix merges after its check.
   - A task can start on code that a fix changes a little later. That fix comes into its work tree before its check.
   - A join starts only when each task that it depends on is merged and reviewed. So it proves the state that the reviews leave. The log says which reviews it waits for.
   - The setting `wait_for_review` of `[review]` changes this: `"all"` lets every task wait for the reviews of its dependencies, and `"none"` lets a join start at the merge too. See [configuration](configuration.md#review).
5. A task that fails a check or a review gets a fix. After the second review, the worker still fixes each `should fix`, and no third review follows. A `must fix` that remains goes to a senior or needs your decision, as [Decide escalations](#decide-escalations) says.

### What the status of a report leads to

The first line of the report of a worker is its status. It says what is left of the task, and so who acts next:

| Status | What is left | Who acts next |
|---|---|---|
| `done` | Nothing | The `Check` command of the task runs |
| `partial` | Work that the ticket allows | A new worker goes on in the same work tree. If the second worker does not finish either, the task needs your decision. |
| `blocked` | A decision, or a change that the ticket does not allow | You decide. No new worker starts before the decision. |
| `handover` | Work that needs a stronger role | A worker of a stronger role, as [the states of a task](#the-states-of-a-task) explains |

A common `blocked` task is one that only tests the merged work and finds failures of other tasks. A new worker has the same ticket, so it can only repeat the work. For the same reason, a report counts as `blocked` if it says `partial` but its line `Not done:` names no work.

A `blocked` report with a line `Waits for: Task N` is different. If the task has a check, it waits for the merge of task N, and then its check runs. This happens once for each task.

A task is `blocked` in two more cases. In the first case, its check fails and its worker says that the check is wrong. In the second case, its worker asks to hand the task over, and no role is left for it. The section [Decide escalations](#decide-escalations) says what you can do.

### When no model server answers

If its model server gives no answer, a worker asks again for some minutes. If the server stays away, the worker ends. `scratchcrew run` then pauses the endpoint of that server, which is its table in `scratchcrew.toml`, and starts no new worker on it. The first pause lasts one minute. Each further such end doubles the pause, up to 15 minutes. If the server asked for a longer wait, the pause lasts that long. If a worker on the endpoint ends well, the pause of the endpoint ends too. The roles on other endpoints go on, and checks still run.

After the pause, the task goes on in the session of its worker if it has one. The end does not count as one of the two workers that a task gets. But the seventh such end in a row of the workers and reviews of one task counts as a failure of the task, so the task can become an escalation. The count starts again when a server answers a worker or a review of the task, and when you give the task a `--retry`.

### When a model server refuses the account

A model server can refuse a request for reasons of the account: the key is not valid (401), the credit is used up (402), or the plan or the budget does not allow the model (403). Some servers also answer 403 for a content filter. Another request fails the same way until a person changes the account, so the worker does not ask again and ends at once.

Then `scratchcrew run` holds the jobs of each role on that endpoint, and the roles on other endpoints go on. The end does not count as one of the two workers of the task. One escalation names the endpoint, the status and the words of the server. If the server refuses another worker on the same endpoint, its task waits for the same decision, and no second escalation comes. When nothing else can run, the run ends. The endpoint stays refused in the state of the run, also after a resume.

The jobs start again only after your decision `--endpoint-ok NAME`. Fix the key, the credit or the plan of the account first, and then give the decision. The tasks of the endpoint then go on, in the session of their worker if they have one. If the server refuses again, a new escalation comes. If such an answer has a `Retry-After` header, it counts as a wait and not as a refusal. The worker waits and asks again, as for a server that gives no answer.

### When the machine stops a check

A check can end without a verdict on the code. When the memory of the computer is full, the kernel stops a build. The memory limit `memory_max_mb` of the sandbox also stops a command that uses more memory. A person or a service can stop a process with a signal. `scratchcrew run` knows such an end by one of two signs. The first sign is a signal that ended the process of the check itself, if the run did not stop it for the time limit. The second sign is an exit status of 128 plus the number of the signal HUP, INT, KILL or TERM: 129, 130, 137 or 143. A shell gives this status for a command that such a signal stopped, and so does the sandbox.

Then no worker gets the result of the check. When the free memory and the option `--checks` allow it, the same check runs once more on the same work. This does not count as a failure of the task. If a signal stops it again, the task is an escalation that names the signal. If the check ends in another way, the count of these stops starts again.

The run cannot tell every end apart. A program that ends with such a status by itself, such as a script that ends with `exit 143`, counts as stopped from outside. A build tool can report a stopped child as its own failure, for example with exit status 1. Then the check fails, and the worker gets its output.

A signal that a program brings on itself by a fault, such as SEGV, ABRT or PIPE, is a failure of the code. A check that runs longer than `--check-minutes` is a failure too, and the worker learns that it ran too long. The log of the run names how each check ended.

### When a check cannot start

A check runs in a sandbox. If `scratchcrew check` cannot set it up, no command of the check runs. This happens when bwrap, the program that makes the sandbox, does not work, when the network of the role cannot start, or when the container socket for the role does not start. The check then ends with exit status 126 and prints a line that starts with `scratchcrew-sandbox:` and gives the reason.

`scratchcrew run` knows this end by both signs together. If a program of your check ends with 126 by itself, such as a script that the shell cannot run, the output has no such line. Then the check fails, and the worker gets its output.

A check that could not start says nothing about the code. The worker does not get its output, and the end does not count as a failure of the task. The same check on the same computer fails the same way, so it does not run again. The task is an escalation that holds the reason that the check printed. Fix the cause on the computer. Then run the check again with `--set-check` and the same command, or accept the task.

### Why a change merges before its review

The check of a task decides the merge, and the review comes after it. So no worker waits for a reviewer, and the tasks that depend on a change start as soon as its check passes. The cost is that your repository can hold a change for some minutes that a review still corrects. The fix comes on top as a new change of the same task, and `scratchcrew run` merges it into the work tree of each task that started meanwhile, before the check of that task.

The base and the joins are different, because many tasks build on them. Their review goes first in the queue and is shorter, and a fix of the base comes into the work tree of each task that builds on it before the check of that task.

A join is different in one more way. It proves the work of a group of tasks together, and it fixes what only the whole shows, such as a name that two parts spell in two ways. So it starts only when each task that it depends on is merged and reviewed. The setting `wait_for_review` of `[review]` can let every task wait in this way, at the cost of the time of those reviews.

A plan without a join has no such task. There, the task that depends on the task of the acceptance tests is the first that runs the parts together. Its ticket can allow the same fixes, but by default the task does not wait for the reviews of the parts. A plan without acceptance tests has no such task.

The review of a join or of that task holds a fix to its bounds. A new feature is a `must fix`, and so is a fix that weakens a test, unless the ticket asks for it. A changed acceptance scenario is one too, if the specification does not ask for it.

`scratchcrew run` commits nothing. You commit when the run and the review of the whole change are done.

These options set the limits:

| Option | Meaning |
|---|---|
| `--checklist FILE` | Each review gets the checklist lines that its task names |
| `--jobs N` | The most workers and reviews at once. The default is the sum of the `parallel` settings of `coder`, `frontend`, `senior` and `task-reviewer`, and no limit if one of them has none. If the task reviews are off, `task-reviewer` does not count. The setting `parallel` of a role also limits that role. |
| `--checks N` | The most `Check` commands at once. The default is 2. |
| `--check-minutes N` | A check that runs longer fails. The default is 30. |
| `--project-check COMMAND` | A check of the whole project for every task, such as a linter. See [a check for every task](#a-check-for-every-task). |

A task without a `Check` field has no check, unless the run has a check of the project. Without a check, the report of the worker and the review decide.

`scratchcrew run` also looks at the free memory of the computer before it starts a job. See [configuration](configuration.md#run).

### A check for every task

Some rules hold for the whole project, such as a linter or a format check. Give such a command once, for the whole run:

```bash
scratchcrew run plan.md --project-check 'make lint'
```

It runs after the `Check` of each task, in the same sandbox and in the same work tree, before the merge. It also runs for a task without a `Check`. If it fails, the worker gets its output, as for a failed `Check`.

The run keeps the command in its state. A `--resume` without the option keeps it, and a `--resume` with the option replaces it. `--project-check ''` removes it. While a run of the plan goes on, scratchcrew refuses a new command, so give it with `--resume` after the run ends. `--set-check` changes only the `Check` of one task.

### The states of a task

| State | Meaning |
|---|---|
| `waiting` | A task that it depends on is not merged yet, or a join waits for the review of such a task. A task also waits here for a task that its report names after `Waits for:`. |
| `running` | A worker does the task |
| `checking` | The worker said `done`, and the check runs |
| `reviewing` | The change is merged and a `task-reviewer` reads it |
| `fix` | A check or a review found problems, and a worker fixes them |
| `merged` | The change is merged, and no review or fix of it is left |
| `failed` | The task needs a decision |
| `blocked` | No worker of the task can do more without a decision |

A task has the state of its next job already while this job waits for a free place. For example, a task whose dependencies are merged is `running`, also when its worker cannot start yet because of `--jobs`.

If a coder or a frontend worker cannot finish its task, it can report `Status: handover` with a summary. A senior then takes the task over in the same work tree. It has a session of its own, and it gets the summary and the list of files that other running tasks own. `scratchcrew run` accepts a handover only after the work failed: a failed check, a review with findings, or an earlier worker that did not finish. If a worker asks before that, it goes on once in its session, and its second request counts. `scratchcrew run` hands a task over at most once, and the change of the new worker gets one review. The new worker fixes the findings of that review, and no second review follows. The setting `hand_over_to` of a role names the role that takes over.

```text
waiting -> running -> checking -> (merge) -> reviewing -> merged
              ^          |                      |
              |          v                      v
              +------- fix <--------------------+
```

A task without a check skips `checking`. With `task_reviews = false`, a task is `merged` when its check passes.

## Wait

```bash
scratchcrew wait plan.md
```

The command returns when the run ends. It returns earlier when a new escalation waits for a decision, when the run answers a decision that you gave it, or when the run asks you to look into something, such as a worker that runs long. After `--minutes` (30 by default), it returns with a line that says that the run still runs. Then call it again.

Do not write a loop of your own that waits for the run. A loop that searches for the process with `pgrep -f` finds itself and never ends.

While a run goes on, you can look at the workers. See [monitoring](monitoring.md).

## Decide escalations

`scratchcrew run` prints each escalation when it comes, and `scratchcrew wait` shows it. The run goes on with the other tasks.

If a `must fix` remains after the second review of a task of a coder or a frontend worker, a senior takes the task over with the findings, and no escalation comes. [The states of a task](#the-states-of-a-task) explains this handover.

| Escalation | What you can do |
|---|---|
| A task failed twice | Give it to a stronger role, or change the plan |
| A report says `blocked` and asks a question | Answer it with `--note N=FILE` and `--retry N`, or change the plan |
| A report says `blocked`, or `partial` without work that is left, and the cause lies in one merged task M | After the run ends, open M again with `--retry M` and `--note M=FILE`. When M is merged again, use `--retry N`. |
| The same, and the causes lie in several merged tasks | Accept the task with `--done N`, and plan fix tasks from its report |
| A report says `blocked`, but shows work that the ticket allows, or asks for a stronger role | Give the task to a senior with `--retry N:senior` |
| A `must fix` remains after the second review, and the role of the task has no role to hand over to | Accept the task, or give it one more try |
| A merge conflict remains | Give the task one more try on the merged work |
| A review gave no report twice | Accept the change, or try again |
| The worker writes `Check wrong: REASON` | Set a new check, accept the task, or give it one more try |
| The machine stopped the check twice in a row | Run it again with `--set-check` and the same command when fewer jobs run. Or accept the task. |
| The check could not start | Fix the cause that the escalation names, such as bwrap, the network of the role or the container socket. Then run it again with `--set-check` and the same command. Or accept the task. |
| An endpoint refused a worker for reasons of the account | Fix the key, the credit or the plan of the endpoint, then allow it again with `--endpoint-ok NAME` |

If a worker runs for more than twice the usual time of a task of its size, `scratchcrew wait` shows it once. This is no escalation. Look into it with `scratchcrew worker ID`, and step in only if it goes in circles.

Each worker runs in the program crewhand, which sends the reasoning of earlier answers back to the model server. The server can drop it. The model then does not see what it thought before and decides again in each step, so the work takes much longer. crewhand measures this from the token counts of the server. `scratchcrew wait` shows such a worker once, after it ended, with its role, its endpoint and the count of steps. `scratchcrew delegate` prints the same line after the report, and `scratchcrew workers` shows it under the worker. This is no escalation, and the run goes on. Another worker on the same server gets the same result, so choose another server or model for the role.

Give a decision with `--resume`:

```bash
scratchcrew run plan.md --resume --retry 3            # one more try, with the reason of the failure
scratchcrew run plan.md --resume --retry 3:senior     # one more try with another role
scratchcrew run plan.md --resume --retry 5            # for a merged task: open it again after a plan change
scratchcrew run plan.md --resume --note 3=answer.md   # text for the next worker of task 3
scratchcrew run plan.md --resume --done 3             # accept task 3 as it is
scratchcrew run plan.md --resume --set-check '3=make test'   # a new check for task 3
scratchcrew run plan.md --resume --endpoint-ok paid   # the endpoint paid may serve again
```

While the run goes on, the same command gives the decision to this run, which applies it on its next step. If the run cannot take a decision, for example because the task is not `failed` or `blocked`, or the endpoint refused no worker, the command says why. A note also reaches a task whose first worker did not start yet, and that worker reads it. If the worker starts before the run reads the note, the run refuses the note, and `scratchcrew wait` shows that answer.

A check runs in the work tree of the task, inside the sandbox, which hides the rest of your home folder. `--set-check` and `--project-check` refuse a command that names a path in your home folder. If a check needs a script, write it into the command itself, or let a task add the script to the repository.

After `--retry`, a failed or blocked task keeps its work tree, unless its change did not merge. In that case, and for a merged task that you open again, the new worker starts in a new work tree from the merged work. If the task keeps its work tree, the run merges the newer work of other tasks into that tree before the new worker starts. So a task that waited for a fix of another task sees the fix. If the two conflict, the new worker resolves the conflict. If git cannot write the conflict as markers, such as for a deleted file, the task needs a decision again. Its next retry starts in a new work tree.

`--done` merges the work tree of the task without its check. If this brings a change and no review read the task yet, a review follows. If that review finds problems, the task comes back to you.

If `scratchcrew run` itself stopped, for example after a crash, run `scratchcrew run plan.md --resume` without a decision. It reads its state and goes on. A worker that stopped with the run left no result. If its session and its work tree are left, that session goes on. A note tells the worker that the run stopped and that it must look at the state of its work tree. If one of them is gone, a new worker starts the step again. The log of the run names which of the two happened. If a state file exists, `scratchcrew run` refuses to start without `--resume`.

The exit status is 0 if every task is merged, 3 if escalations remain, and 1 for an error of `scratchcrew run`.

## A notice when the run needs you

A run can take hours. A program of yours can tell you when a task or an endpoint needs a decision, when a task is merged, and when the run ends. Name it in `scratchcrew.toml`:

```toml
[hooks]
run = ["~/.config/scratchcrew/hooks/notify"]
```

`scratchcrew run` starts the program once for each event and writes one JSON object to its standard input:

```json
{"event": "escalation", "plan": "/work/plan.md", "task": 3, "state": "failed", "reason": "the check `make test` fails after 2 workers"}
{"event": "refused", "plan": "/work/plan.md", "endpoint": "paid", "reason": "endpoint paid refused a worker of task 2 (senior) for reasons of the account, with HTTP 402: Insufficient credits. …"}
{"event": "merged", "plan": "/work/plan.md", "task": 2}
{"event": "run_end", "plan": "/work/plan.md", "status": 3, "merged": 5, "tasks": 6, "escalated": [3], "text": "scratchcrew run: 5 of 6 tasks are merged and reviewed, after 42 minutes. …"}
```

`status` is the exit status of `scratchcrew run`. This program shows a desktop notice. It needs `jq` and `notify-send`:

```sh
#!/bin/sh
notice=$(cat)
field() { printf '%s' "$notice" | jq -r "$1"; }
case $(field .event) in
  escalation) notify-send "Task $(field .task) needs a decision" "$(field .reason)" ;;
  refused) notify-send "The endpoint $(field .endpoint) refused the account" "$(field .reason)" ;;
  run_end) notify-send "The run ended" "$(field .text)" ;;
esac
```

This one sends each event to a web address of yours:

```sh
#!/bin/sh
curl -fsS --max-time 5 -H 'Content-Type: application/json' --data-binary @- https://hooks.example.org/scratchcrew
```

The program never delays the run. It runs beside the run, and scratchcrew stops it after 10 seconds. If it cannot start, fails or runs too long, `scratchcrew run` writes a warning to its log and goes on. After the end of the run, `scratchcrew run` waits for the last programs, for at most those 10 seconds.

The program runs outside the sandbox with the rights of your user. Keep it in a folder that no worker can write, as [hooks of your own for workers](configuration.md#hooks-of-your-own-for-workers) says.

## After the run

When all tasks are merged:

1. A `reviewer` reads the whole change against the plan and the specification. Start it with `PLAN=plan.md scratchcrew delegate reviewer task-file.md`. The last line of `scratchcrew run` says if this review is left out. By default, a plan of at most eight tasks goes to the final review without it.
   A reviewer reads the plan with `scratchcrew plan brief plan.md`, which leaves the working steps of the tickets out.
2. Turn its findings into fix tasks: `scratchcrew plan fixes review-report.md --plan plan.md > fixes.md`. For work without a plan, leave out `--plan` and give the command that proves the work: `--check '<command>'`.
   If the report has few findings and they name their files, the command writes a plan of one task, and one worker fixes them in one session.
   For any other report, the command starts the planner, which can take many minutes. The plan of the planner gets the same check and the same rounds of corrections as a first plan. If the plan is not fit to run, the command ends with exit status 3. This happens if the plan still has errors after the corrections, which the output lists below the plan, or if the planner is blocked and asks a question. Do not run such a plan. If the planner asks a question, write the answer into a copy of the review report, below the findings. Then run the command once more, with that copy if there is one. This starts a new planner. If the second plan is not fit to run either, stop. Decide yourself how to go on with the open findings.
   For a plan of one task and for a plan of the planner, the check of the last fix task runs the checks of the tasks whose files the findings name, and then the check of the last task of the plan that has one. If you give `--check`, that command takes their place. scratchcrew sends a plan of the planner back if its last task does not run them or does not depend on each other task.
3. Run the fix tasks like the first ones: `scratchcrew run fixes.md --checklist checklist.md`.
4. When every task is merged and no other worker runs, start the final review: `PLAN=plan.md scratchcrew delegate final-reviewer task-file.md`. It builds and runs the product, and a checklist line counts as met only with the output of a run.
5. Read the staged changes and commit them.

When a run ends, `scratchcrew run` prints a summary. The second line of the summary gives the time of each stage of the work in the folder of the plan, such as `Stages: 41 min in all. research 2 min (5%, 18000 output tokens), planning 9 min (22%, 52000 output tokens), …, no worker 4 min (10%). Longest session: task-reviewer w-1766400000-32 12 min (29%, 210000 output tokens).` So you see where the time went without a look into the session files.

The line counts each worker whose task file or plan lies in that folder, and the workers that they started. So it covers the research, the plan and its review before the run too. Stages can overlap, such as the coding of one task and the review of another, so the shares can add up to more than 100%. `checks` is the time of the checks that `scratchcrew run` runs after each worker, before the merge. `no worker` is the time in which no worker and no check ran, such as the turns of the orchestrator. The longest session is the worker with the most time of its own. That time leaves out the time in which a worker that it started ran, so a coder that waits for its task review does not count the review.

Keep the files of one goal in one folder. Then `scratchcrew workers --stages FOLDER` gives the same line at any time, also after the final review.

The setting `tests` of `[plan]` says how many tests the plan asks for and the reviewers demand. The settings of `[review]` in the [configuration](configuration.md#review) can turn the task review and the final review off. They also say when the review of step 1, the review of an iteration, takes place and if it runs the product.

## What scratchcrew run never does

- It does not write tasks, change the plan or judge a decision. The planner and the orchestrator do that.
- It does not commit. The merged changes stay staged in your repository, and a new worker starts from them. You commit with your own rules.
- It does not run the review of the whole change or the final review. You or the orchestrator start them after the run.

## Where the files are

| File or folder | Content |
|---|---|
| `plan.run/` next to `plan.md` | The state of each task in `state.json`, the milestones in `summary.md`, each step with its time of day (UTC) in `log.txt`, and the reports, reviews and check output of each task |
| `plan.answers.md` | The questions that workers asked the planner, and the answers |
| `~/.cache/scratchcrew-worktrees` | The work tree of each worker. A failed task keeps its work tree. Set `SCRATCHCREW_WORKTREES` to move it. |
| `refs/scratchcrew/work/ID` in your repository | The change of each worker that writes, also after a failure. `git show refs/scratchcrew/work/ID --stat` shows it. |
| `~/.scratchcrew/sessions` | The session of each worker, as compressed JSON lines. Set `SCRATCHCREW_WORKER_HOME` to move it. |
| `~/.local/state/scratchcrew/events.jsonl` | One line for each event of a worker or a task, such as the start and the end of a worker. The dashboard reads it. Set `SCRATCHCREW_EVENTS` to move it. |

## Without `scratchcrew run`

For one task that is not part of a plan, start one worker:

```bash
scratchcrew delegate coder task.md
```

The first line of the output names the work tree of the worker. Read its report. Then bring the change into your repository with `scratchcrew take WORKTREE`. It stages the change and commits nothing.

For several workers of one role, run `scratchcrew model ROLE --jobs N` first and pass the printed model to each call.
