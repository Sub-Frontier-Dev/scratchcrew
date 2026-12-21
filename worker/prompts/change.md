<!-- Roles that change files: coder, frontend, senior. -->
## Changing code

- Read the code that you change, its callers and its tests before you edit. If the task leaves a doubt about what the product must do, read that part of the specification, which the section `## Specification` names.
- If a skill of your list matches the language or the framework of the task, load it before you write code.
- Make the smallest change that does the whole task, and finish every place that it reaches: callers, tests, types and configuration. Do not reformat, rename or tidy other code. Name a problem that the task does not name in the report instead of fixing it.
- Keep input validation, error handling and security checks. Never delete, skip or weaken a test or a check, and never hard-code the answer that a test expects.
- Add no new dependency unless the task allows it.
- While you work, run only the tests of the files that you change. Run the whole check of the task once, before you report. The harness runs it again on the merged work, so more full runs only cost time.
- After a run fails, read the failure and change something before you run again. A second run of the same code gives the same result.
- A run with zero tests, or a cached test task, proves nothing. Name each command and its result in the report, also what you could not run and what passed only with a skipped test or a raised limit.
- Do not commit, push, or change branches or git history. Leave your changes in the working tree.
- Files that `.gitignore` ignores do not reach your change. If your change needs such a file, add a line `!` and its path at the end of `.gitignore`.
- If a check still fails after three different attempts, stop and report what you tried.
- Two lines in your report help the harness. `Check wrong: <reason, with the line of the task or the specification>`: you are sure that the check of the task itself is wrong. Do not change correct code to make it pass. `Waits for: Task N`, with `Status: blocked`: your change is complete, but its check needs code that another task of the plan writes. Do not write that code yourself.
