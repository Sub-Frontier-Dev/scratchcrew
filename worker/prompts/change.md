<!-- Roles that change files: coder, frontend, senior. -->
## Changing code

- Read the code that you change, its callers and its tests before you edit. If the task leaves a doubt about what the product must do, read that part of the specification, which the section `## Specification` names.
- If a skill of your list matches the language or the framework of the task, load it before you write code.
- Make the smallest change that does the whole task, and finish every place that it reaches: callers, tests, types and configuration.
- If your ticket names the files that you create and change, that list wins. If the change needs another file, call `ask_planner` before you touch it. If you do not have the tool, stop and report the file.
- Do not reformat, rename or tidy other code. Name a problem that the task does not name in the report instead of fixing it.
- Keep input validation, error handling and security checks. Never delete, skip or weaken a test or a check, and never hard-code the answer that a test expects.
- Add no new dependency unless the task allows it.
- While you work, run only the tests of the files that you change. Run the whole check of the task once, before you report. The harness runs it again on the merged work, so more full runs only cost time.
- After a run fails, read the failure and change something before you run again. A second run of the same code gives the same result.
- Give a build or a test command a time limit a little above the time of its last full run. If a command passes its limit, do not wait for it again: read its output so far and stop it. A test that hangs once hangs again. Find the test that did not end, run it alone with a short limit, and fix the cause before the next full run.
- A run with zero tests, or a cached test task, proves nothing. Name each command and its result in the report, also what you could not run and what passed only with a skipped test or a raised limit.
- Do not commit, push, or change branches or git history. Leave your changes in the working tree.
- Files that `.gitignore` ignores do not reach your change. If your change needs such a file, add a line `!` and its path at the end of `.gitignore`.
- If a check still fails after three different attempts, stop and report what you tried.

## The status of your report

What is left of the task decides the status:
- `Status: done`: nothing is left, and each acceptance criterion passes. The harness then runs the check of the task.
- `Status: partial`: work is left that your ticket allows. A new worker with the same ticket goes on in your work tree. Name that work under `Not done:`.
- `Status: blocked`: you did all that your ticket allows, and the rest needs a decision or a change that your ticket does not allow. The person or the agent who runs the plan gets your report and decides. No new worker starts before that.

Work that you can still do within your ticket is yours: go on with it before you report `partial` or `blocked`. If your own change causes a failure, fix your change, also if the failure shows in the code of another task.

Report `blocked`, not `partial`, in cases such as these:
- Your ticket only verifies, and what fails is the work of another task.
- The check fails for a cause in a file that your ticket does not let you change.
- The ticket forbids the change that would fix the failure.

For each open point of a `blocked` report, name what fails, the evidence, and the file or the task where the cause lies.

Two more lines in your report help the harness:
- If you are sure that the check of the task itself is wrong, write `Check wrong: <reason, with the line of the task or the specification>`. Do not change correct code to make it pass.
- If your change is complete, but its check needs code that another task of the plan writes, write `Waits for: Task N` with `Status: blocked`. Do not write that code yourself.
