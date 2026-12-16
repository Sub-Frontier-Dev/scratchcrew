---
name: analyzing-runs
description: How to monitor and judge a run of the harness from its data. It names where each piece of data lives, how to tie a finding to evidence, and the form of a finding. Use when you watch a run, explain why a worker or a task failed, or compare two runs.
---

# Analyzing a run

A finding without evidence is a guess. A guess that reads like a finding leads to a fix for the wrong cause. So each finding names the data that shows it, and each unchecked cause says that it is unchecked.

Analysis reads only. Do not change code, settings or state files while you analyze. Do not edit `state.json` of a run. The orchestrator decides with `scratchcrew run PLAN --resume` and its options. Fixes come after the analysis, with `.claude/skills/fixing-bugs/SKILL.md`.

## Where the data is

The paths below are the defaults. A variable in brackets moves them.

| Data | Place | What it shows |
|---|---|---|
| Event log | `~/.local/state/scratchcrew/events.jsonl` (`SCRATCHCREW_EVENTS`, `XDG_STATE_HOME`) | One JSON line for each start, end, session, review, question, task, merge, state and index of a worker. The timeline and the parent of each worker. `docs/development.md` lists the files that the parts exchange. |
| Sessions of workers | `~/.scratchcrew/sessions/--<work folder with / as ->--/session-*` (`SCRATCHCREW_WORKER_HOME`) | Each request of a worker: the messages, the tool calls and their results, the tokens and the times. The files are JSON lines, compressed with zstd. Read them with `zstd -dc`. `python3 worker/session.py usage SESSIONS ID` sums the tokens. |
| Dashboard | `scratchcrew dash`, then `/api/run` and `/api/workers/<id>?messages=1` | The same data as JSON: workers, roles, models, tokens, speeds, levels of the plan. For a run without an event log, use `--since 0` and the folder of the sessions. |
| Folder of a plan run | `PLAN.run/` next to the plan | `state.json` with the state, the work tree, the session and the jobs of each task. `summary.md` with the milestones. `log.txt` with each step. The output and the result file of each job. |
| Answers of the planner | `PLAN.answers.md` | Each question of a worker and its answer, with the lines `Plan change`. |
| Starts of tasks | `PLAN.starts` | The start commit of each task, for the review of a join. |
| Kept changes | `refs/scratchcrew/work/<worker id>` in the repository | The change of each worker that writes, also after a failure. `git show refs/scratchcrew/work/<id> --stat` shows it. |
| Work trees | `~/.cache/scratchcrew-worktrees/<role>-*` (`SCRATCHCREW_WORKTREES`) | The files of a worker. A failed task keeps its work tree. |
| Error output of `scratchcrew delegate` | the output of the call, or the `err` file of a job | Warnings, tries again, nudges, the plan check, `scratchcrew-usage:` lines with the tokens of a worker. |
| Status of the parts | `scratchcrew status` | Which parts of the setup answer. |

## Method

1. State what the run was for and what you expect. Use these measures: the longest chain, the workers at each level, the time, the review findings, the grade of the final review and the load on the orchestrator.
2. Build the timeline from the event log or `/api/run`. Note the workers that ran at the same time, the waits, the failures and the retries.
3. For each failure or delay, open the session of that worker. Read the last requests before the end. Find the first point where the work went wrong, not the last error. Typical points are a failed tool call, a full context window and a time limit. Others are a missing report, a wrong file and a question without an answer.
4. Tie each cause to a record: the session file and the number of the record, the event line, the line of `log.txt` or the line of the error output. Quote the key words.
5. Check the cause against a second source where you can. Examples are the event `end` against the session, or `state.json` against `summary.md`.
6. Look for the class. Does the same cause show in other workers of this run or of an earlier run? Count them.
7. Compare with the run before on the same measures. A difference without a cause in the data is only a difference.

## The form of a finding

```text
Finding: <what happened, in one sentence>
Evidence: <file and record or line, with the quoted words>
Cause: <the mechanism that allowed it> (checked | not checked: <how to check it>)
Class: <which other cases fail the same way, and how many showed in this run>
Mechanism to fix: <the change of code, check or hook that prevents the class>
```

List the open questions apart from the findings. If a cause is not checked, write how to check it. Do not leave it out, and do not state it as a fact.
