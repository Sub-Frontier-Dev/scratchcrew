# Concepts

This page explains the steps from a goal to merged code, and the words that the other pages use.

## The idea

One strong agent, the orchestrator, gives almost all work to other agents, the workers. The README calls the orchestrator the lead agent. The workers run on models that you choose: your own servers, a router, or a hosted service.

Each worker has a role, such as planner, coder or reviewer. A role has one job and one prompt. A reviewer on another model than the coder sees other mistakes, so it helps to give these roles different models.

The orchestrator is a normal coding agent, for example Claude Code, with the skill [orchestrate](../skills/orchestrate/SKILL.md). It does not read code and does not write code. It decides what happens next.

## From a goal to merged code

```mermaid
flowchart TD
    A[You say what you want] --> B[Research by workers]
    B --> C[Goal file and checklist]
    C --> D[Planner writes the plan]
    D --> E[Reviewer reads the plan]
    E -->|findings| D
    E -->|plan approved| F[scratchcrew run]
    F --> G[Workers do the tasks]
    G --> H[Check, merge, task review, fix]
    H -->|a decision is needed| I[Orchestrator decides]
    I --> F
    H -->|all tasks merged| J[Review of the whole change]
    J -->|findings| K[Fix tasks for the findings]
    K --> F
    J -->|no findings| L[Final review runs the product]
    L --> M[Report to you]
```

1. You tell the orchestrator what you want, as a message in its chat. If you already have a specification, the message names its path. If not, the orchestrator writes your words into a file and shows it to you.
2. The orchestrator asks research workers for facts, such as the versions of libraries. It does not search the web itself.
3. It writes a goal file and a checklist from your message and the facts. The checklist has one line for each thing that the goal requires, and each line names a proof that can fail, such as a command and its result.
4. A worker with the role planner turns the goal into a plan. The plan is a list of small tasks. Each task has an exact text, its ticket.
5. A reviewer reads the plan before any code exists. The planner revises the plan until the findings of the review are fixed, or until the plan had as many rounds of review as the settings allow.
6. `scratchcrew run` starts a worker for each task when the tasks that it depends on are merged. It starts all ready tasks at once, as far as the setting `parallel` of each role allows.
7. When the worker of a task is done, `scratchcrew run` runs the check of the task, which is a command that proves the work. If the check passes, it merges the change. Then a reviewer reads the change, and a finding goes back to the worker that wrote it.
8. When a task needs a decision, `scratchcrew run` stops that task and asks the orchestrator. The other tasks continue.
9. When all tasks are merged, a reviewer reads the whole change against the plan. Its findings become fix tasks, which run the same way. A small plan skips this step.
10. A final reviewer builds and runs the product against the checklist.
11. The orchestrator tells you what changed, what it checked and what is still open. It does not commit the change. You do that.

For a small goal, such as one fix, the orchestrator makes no plan. It gives the work to one worker as one task. A reviewer still reads the change, and the final review still runs, unless you turned them off.

The page [Running a plan](running-a-plan.md) shows these steps with real files.

## Words

A plan is a Markdown file with one section for each task. Each section says which role does the task, which tasks it depends on and how to check it. The planner writes the plan.

A ticket is the section of one task. It is written for a small model that does not plan, so it has exact file names, full signatures, an example and a command that proves the work. A ticket must not be the implementation itself. The planner sets the structure, and the worker writes the bodies of the functions.

The base is the task that the other tasks build on, and it is usually the first one. In it, a senior writes what many tasks share, such as the build files and the shared types. Then many coders work at the same time on separate parts.

A join is a task that combines the work of a group of tasks.

A work tree is a second working folder of the same git repository. Each worker that writes files works in a work tree of its own.

A check is one shell command in a ticket. `scratchcrew run` runs it in the work tree of the worker before it merges the change. Exit status 0 means that the task passes.

A checklist is a list of lines with the names `C1`, `C2` and so on. Each line is one requirement of the goal with a proof that can fail. A script makes sure that the plan names every line.

An iteration is one plan and its run. A goal that is too large for one plan gets several iterations, one after the other.

An escalation is a situation that `scratchcrew run` cannot decide. Examples are a task that failed twice, a `must fix` that remains after the reviews of a senior's task, and a merge conflict that no worker can solve. The orchestrator decides, and the run continues. See [Running a plan](running-a-plan.md#decide-escalations).

In a review, a worker with a reviewer role reads a plan or a change and reports findings. A finding is `must fix`, `should fix`, `nit` or `consider`. A `nit` is a small point that the author can skip.

The reviewers also look for work that nobody asked for. If no requirement, no line of the checklist and no rule of the project for changes needs a task, a file or a behavior, the reviewer reports it as a `should fix`, and its fix removes the task, the file or the behavior. The fix of the cause and the tests of the changed behavior are always needed. A document needs an edit only where the change makes one of its sentences false.

There are four kinds of review:

| Review | What it reads | When |
|---|---|---|
| Plan review | The plan | Before any task of the plan starts |
| Task review | The change of one task | Right after its check passes, while the next tasks already run. A join waits for the reviews of its tasks. |
| Iteration review | The whole merged change of a plan | When all its tasks are merged. A small plan goes to the final review without it. |
| Final review | The merged product, which it builds and runs | After the last iteration |

## Roles

| Role | Job | Writes files | A fitting model |
|---|---|---|---|
| `planner` | Turns a goal into a plan and answers questions of workers | No | The largest model that you have |
| `senior` | Writes the base and the hard tasks | Yes | Large or medium |
| `coder` | Does one planned task | Yes | Small and fast. Many run at once. |
| `frontend` | Does one easy interface task | Yes | Small and fast |
| `task-reviewer` | Reviews the change of one task | No | Stronger than the coder |
| `plan-reviewer` | Reviews the plan before any of its tasks starts | No | Large, and another model than the planner |
| `reviewer` | Reviews the whole merged change | No | Large, and another model than the coders |
| `reviewer-alternative` | Reviews the plan too, on a model of another family than the `plan-reviewer`. It is off unless you set `second_reviewer = true` in `[plan]`. | No | Another family than the planner and the plan reviewer |
| `final-reviewer` | Builds and runs the product against the checklist | No | The largest model that you have |
| `researcher` | Collects facts from the source of other software and from the web | No | Small. A tiny model only for simple facts. |
| `code-researcher` | Collects facts from the code and its libraries | No | Small, such as the model of the coders |
| `scout` | One narrow search for a text | No | The smallest model that you have |

Reading costs many tokens but needs little thought. So the research roles, which are `researcher`, `code-researcher` and `scout`, can use small models, and the larger model that asked does not spend its own tokens on the reading. A wrong fact from research goes into the plan, so do not give the research for a plan to a tiny model.

The planner, the senior and the reviewers can start workers of the research roles as helpers. A helper reads, and the worker that started it gets a short answer.

A worker that writes files does not touch your folder of the repository, because it has its own work tree. Your folder stays as it is until scratchcrew merges a change into it.

Each role has a model, a prompt and a few settings. [Which model for which role](models/README.md) says what we saw in our tests, and [Configuration](configuration.md) shows how to set the models.

## Why the strong model only decides

The orchestrator uses the most expensive model of the run. Each message to it costs tokens of that model, and the sender waits for the answer. So work goes from role to role without it, in these ways:

- A coder asks the planner with the tool `ask_planner`. The planner answers in its own session, and later tasks get the answer too. If the answer changes the plan, it names each changed task in its part `Plan change:`. If a worker of such a task runs at that time, it gets the answer as a note after its next tool call. If the task is already merged, `scratchcrew wait` asks the orchestrator to decide. With the setting `fix_merged_after_plan_change`, the task gets one more worker without that question.
- The planner answers one question at a time. So a question can wait behind the questions of other workers, for at most one hour. That wait does not count against the time limit of its own answer.
- If a coder or a frontend worker cannot finish its task, a senior takes the task over. The same happens if a `must fix` remains after the reviews of the task.
- `scratchcrew run` starts the review of each task itself. The worker that wrote the change fixes the findings in the same session.
- The orchestrator reads only the short lines that `scratchcrew run` prints: milestones, escalations and notes. It reads no diffs, and it reads the report of a task only if the worker reports `blocked`, which means that the worker cannot continue without a decision.

## Checks that cost no tokens

A script is cheaper and more reliable than a model. So if a script can check a rule, scratchcrew uses no model for it. Examples are the form of a plan, the share of comments in a change, a missing report, and copied code if the program `jscpd` is installed. The scripts know no framework, and most of them work for any language. The script for comments is limited: it reads only the types of files whose comment marks it knows.

## What to expect

A full run takes clearly longer than one agent that works alone. In our own tests, a run gave better reviewed code than one agent alone with the same plan. It was not faster. Many workers already run at the same time, and we want that to save time too, but it does not yet.

The cheap or local models use most of the tokens, because the strong model does little of the work.

scratchcrew runs on Linux only. A person still reads and commits the result.
