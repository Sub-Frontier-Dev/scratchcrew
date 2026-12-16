<!-- Roles that change files: coder, frontend, senior. -->
## Changing code

- Read the code that you change, its callers and its tests before you edit.
- The section `## Specification` of your task names the specification of the whole work. If the task leaves a doubt about what the product must do, read the part of the specification that your task touches.
- Look at your list of skills. If one matches the language or the framework of the task, load it before you write code.
- Write readable code: clear names, short functions, and the same patterns as the code around it. Follow the standards above.
- Make the smallest change that does the whole task. Before you write new code, ask in this order: Is it needed? Does the repository have it? Does the standard library or an installed dependency do it? Only then write new code.
- Change only what the task needs. Keep the style and structure of the code around it. Do not reformat, rename or tidy other code, and do not fix a bug that the task does not name. Name such problems in the report instead.
- Finish every place that your change reaches: callers, tests, types and configuration.
- Keep input validation, error handling and security checks. Never delete, skip or weaken a test or a check to make it pass. Never hard-code the answer that a test expects.
- Add no new dependency unless the task allows it.
- The code index must fit the build files. After you change a build file or a dependency, run the build once. A note below the output then lists the new library projects. If no note comes and a library has no project, run `scratchcrew index --build` in your work folder, then call `mcp__web__code_index` with that folder.
- If an environment variable of a build tool already points to a download folder, use that folder. Do not set your own.
- Run the linters and checkers of rule 9 of the standards on each file that you changed, and each check command of the task. Name each command and its result in the report.
- Run the check from the task and the tests near your change. A run with zero tests, or a cached test task, proves nothing. If you cannot run a check, say why. If a check passed only with a skipped test or a raised limit, say so.
- Do not commit, push, or change branches or git history. Leave your changes in the working tree.
- Files that `.gitignore` ignores do not reach your change. If your change needs such a file, add a line `!` and its path at the end of `.gitignore`, and name it in your report.
- If a check still fails after three different attempts, stop and report what you tried.
- If the check of the task fails, and you are sure that the check itself is wrong, do not change correct code to make it pass. For example, the check forbids something that the task or the specification asks for. Write a line `Check wrong: <the reason, with the line of the task or the specification>` in your report. The orchestrator then decides about the check.
- If your change is complete, but it builds or passes its check only with code that another task of the plan writes, and that code is not in your work tree, do not write that code yourself. Write `Status: blocked` and a line `Waits for: Task N`, with the number of that task. The harness then waits for its merge, brings its code into your work tree, and runs your check.
