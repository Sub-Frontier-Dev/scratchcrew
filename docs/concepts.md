# Concepts

This page explains what happens from a goal to merged code, and the words that the other pages use.

## The idea

One strong agent, the orchestrator, hands almost all work to other agents, the workers. The workers run on models that you choose: your own servers, a router, or a hosted service.

Each worker has a role, such as planner, coder or reviewer. A role has one job, one prompt and one way to check its work. A reviewer on another model than the coder sees other mistakes, so the roles and the models check each other.

The orchestrator is a normal coding agent, for example Claude Code, with the skill [orchestrate](../skills/orchestrate/SKILL.md). It does not read code and does not write code. It decides.

## From a goal to merged code

```mermaid
flowchart TD
    A[You say what you want] --> B[Research by workers]
    B --> C[Goal file and checklist]
    C --> D[Planner writes the plan]
    D --> E[Reviewers check the plan]
    E -->|findings| D
    E -->|plan approved| F[scratchcrew run]
    F --> G[Workers do the tasks]
    G --> H[Check, merge, task review, fix]
    H -->|a decision is needed| I[Orchestrator decides]
    I --> F
    H -->|all tasks merged| J[Review of the whole change]
    J -->|findings| K[Planner writes fix tasks]
    K --> F
    J -->|no findings| L[Final review runs the product]
    L --> M[Report to you]
```

1. You tell the orchestrator what you want, as a message in its chat. If you already have a specification, the message names its path. If not, the orchestrator writes your words into a file and shows it to you.
2. The orchestrator asks research workers for facts, such as the versions of libraries. It does not search the web itself.
3. It writes a goal file and a checklist from your message and the facts. The checklist has one line for each thing that the goal requires, and each line names a command that proves it.
4. The planner turns the goal into a plan. The plan is a list of small tasks with exact tickets.
5. Reviewers read the plan before any code exists. The planner revises it until the findings are fixed or the rounds are used.
6. `scratchcrew run` starts the workers. It starts each task when the tasks that it depends on are merged, and it starts all ready tasks at once.
7. For each task, `scratchcrew run` runs its check, merges the change and has a reviewer read it. A finding goes back to the worker that wrote the change.
8. When a task needs a decision, `scratchcrew run` stops that task and asks the orchestrator. The other tasks go on.
9. When all tasks are merged, a reviewer reads the whole change against the plan. Its findings become fix tasks, which run the same way.
10. A final reviewer builds and runs the product against the checklist.
11. The orchestrator tells you what changed, what it checked and what is still open. It does not commit. You do.

The [running a plan](running-a-plan.md) page shows these steps with real files.

## Words

**Plan.** A Markdown file with one section for each task. Each task says which role does it, what it depends on and how to check it. The planner writes it.

**Ticket.** The section of one task. It is written for a small model that does not plan: exact file names, full signatures, an example and a command that proves the work. A ticket must not be the implementation itself. The planner fixes the structure and the worker writes the bodies.

**Base.** The first task. A senior writes what many tasks share, such as the build files and the shared types. Then many coders work at the same time on separate parts.

**Check.** One shell command in a ticket. `scratchcrew run` runs it in the work tree of the worker before it merges the change. Exit status 0 means that the task passes.

**Checklist.** A list of lines `C1`, `C2` and so on. Each line is one requirement of the goal with a proof that can fail. A script checks that the plan names every line.

**Review.** A worker with a reviewer role reads a plan or a change and reports findings. A finding is `must fix`, `should fix` or `consider`. A task of a plan, a file or a behavior that no requirement, checklist line or rule of the project for changes needs is a `should fix` whose fix removes it. The fix of the cause and the tests of the changed behavior are always needed. A document needs an edit only where the change makes one of its sentences false. There are four kinds:

| Review | What it reads | When |
|---|---|---|
| Plan review | The plan | Before any worker starts |
| Task review | The change of one task | Right after its check passes, while the next tasks already run. A join waits for the reviews of its tasks |
| Iteration review | The whole merged change of a plan | When all its tasks are merged. A small plan goes to the final review without it |
| Final review | The merged product, which it builds and runs | After the last iteration |

**Escalation.** A situation that `scratchcrew run` cannot decide. Examples are a task that failed twice and a finding that is still open after two reviews. The orchestrator decides, and the run goes on. See [running a plan](running-a-plan.md#decide-escalations).

## Roles

| Role | Job | Writes files | A fitting model |
|---|---|---|---|
| `planner` | Turns a goal into a plan and answers questions of workers | No | The largest model that you have |
| `senior` | Writes the base and the hard tasks | Yes | Large or middle |
| `coder` | Does one planned task | Yes | Small and fast. Many run at once. |
| `frontend` | Does one easy interface task | Yes | Small and fast |
| `task-reviewer` | Reviews the change of one task | No | Stronger than the coder |
| `plan-reviewer` | Reviews the plan before any worker starts | No | Large, and another model than the planner |
| `reviewer` | Reviews the whole merged change | No | Large, and another model than the coders |
| `reviewer-alternative` | Reviews the plan beside the `plan-reviewer`, on a model of another family | No | Another family than the planner and the plan reviewer |
| `final-reviewer` | Builds and runs the product against the checklist | No | The largest model that you have |
| `researcher` | Collects facts from sources and the web | No | Small. A tiny one only for simple facts. |
| `code-researcher` | Collects facts from the code and its libraries | No | Small, such as the model of the coders |
| `scout` | One narrow search for a text | No | The smallest model that you have |

Reading costs many tokens and little thought. So the research roles can use small models, and the tokens of the reading stay away from the larger model that asked. A wrong fact from research goes into the plan, so do not give the research for a plan to a tiny model.

The planner, the senior and the reviewers can start helpers of the research roles. A helper reads, and its parent gets a short answer.

A role that writes works in its own git work tree, which is a second working folder of the same repository. Your folder stays as it is until a change is merged into it.

Each role is a model, a prompt and a few settings. [Which model for which role](models/README.md) says what we saw in our tests, and [configuration](configuration.md) shows how to set the models.

## Why the strong model only decides

The orchestrator uses the most expensive model of the run. Each message that passes through it costs tokens of that model and a turn of waiting. So work goes from role to role without it.

- A coder asks the planner with the tool `ask_planner`. The planner answers in its own session, and later tasks get the answer too. The answer names each task that it changes in its part `Plan change:`. A worker of such a task that runs at that time gets the answer as a note after its next tool call. If such a task is merged already, `scratchcrew wait` asks the orchestrator to decide, or with the setting `fix_merged_after_plan_change` the task gets one more worker.
- A question waits behind the questions of other workers for at most one hour, and that wait does not count against the time of its own answer.
- A coder or a frontend worker that cannot finish its task hands it over to the senior, and so does a task whose reviews leave a `must fix`.
- A task review goes to a reviewer without the orchestrator. The same worker session fixes the findings.
- The orchestrator reads only the short lines that `scratchcrew run` prints: milestones, escalations and notes. It does not read reports or diffs.

## Checks that cost no tokens

A script is cheaper and more reliable than a model. Where a rule can be checked without a model, a script checks it. Examples are the form of a plan, the share of comments in a change, copied code and a missing report. The scripts know no language or framework, so a project in any language works the same way.

## What to expect

A full orchestrated run takes clearly longer than one agent that works alone. In our own tests, it gave better reviewed code than one agent alone with the same plan. It was not faster. Workers already run side by side, and more speed through that is a goal that is not reached yet.

Most tokens are tokens of the cheap or local models, because the strong model does little of the work.

scratchcrew runs on Linux only. A person still reads and commits the result.
