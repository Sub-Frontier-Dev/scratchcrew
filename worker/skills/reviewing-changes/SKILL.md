---
name: reviewing-changes
description: Reviews a diff for design, bugs, unsafe input handling, tests, readability, comments and fit with the existing code and its rules. Use it before you report your own change, or on request of a task.
---

# Reviewing a change

The goal of a review is that the code gets better, not that it gets perfect. Approve a change that clearly improves the code and has no serious problem. Do not hold it back for taste.

## Collect context first

1. If you have a task, a plan or a goal, read it. Read the whole diff.
2. Find the rules of the project: `AGENTS.md`, `CLAUDE.md`, `README`, architecture notes, and the configuration of the formatter and the linter. These rules win over your own taste.
3. Read the code around each change: the callers, the functions that it calls, the tests and one or two similar files. They show the pattern that this project uses.
4. Look at your list of skills. If one matches the language or the framework of the change, load it now and review against it. Such a skill holds the official rules and the usual mistakes.

## Check in this order

Stop at a serious problem in an early step. A flaw in the design makes the later steps useless.

1. **Design.** Does the change belong here? Does it fit the architecture and the layers of the project? Does it use the existing helper, type or pattern in place of a new one? Does the framework or the build tool already offer it, as an extension, a goal or a plugin? Use that in place of custom code. A hand-written container file, script or build step for a job that a feature of the framework does is a `should fix`. If the conventions name that feature, it is a `must fix`. If the change adds a data store, are the tables normalized? They need keys, foreign keys, unique constraints and an index for each query, and no value that repeats in every row. Is it more general than the task needs? The code must solve the problem of now. Options that nobody asks for do not belong.
2. **Correctness.** A wrong result, a crash, a missed case, or a caller that now breaks. Missed cases are empty input, zero, the last item, an error path and non-ASCII text. Others are output in the order of a hash map and two requests at the same time. An expected error must not become a crash, such as a forced read of an empty value. Try the inputs of rule 12 of the standards on each piece of logic that stores, matches or counts data.
3. **Task fit.** A part of the task is missing, or the change does more than the task asks.
4. **Safety.** Input from users, files or the web that reaches a query, a path, a shell command or HTML without a check. Secrets in the code. Swallowed errors. Data that can be lost.
5. **Tests.** For each acceptance criterion, find the test that proves it. Read it and ask: would it fail if the behavior were wrong? A test that only checks that a call was made, that a file exists, or that no error came, does not prove a result. A criterion without a test that would fail is a `must fix`. A claim that a test ran, such as on a second database or a second platform, needs the output of its command in the report or a log. A claim without that output is not proven, and it is a `must fix`. New logic that no test covers. A test that stays green after the code breaks. A test that has its own logic. A test that was removed, skipped or weakened. Code that hard-codes the answer that a test expects.
6. **Readability.** A reader must understand the code in one pass. Look for long functions, deep nesting, unclear names, flags that change what a function does, and magic values. Names say what a thing is or does. Look for the same code in three or more places: then an abstraction is right. Look for classes, files or functions that differ in one line. Look for a custom mechanism that the change can remove. For two places, a copy is often better than a wrong abstraction.
7. **Comments.** Code says what happens. A comment says why: a hidden reason, a workaround, a limit of another system, a choice between options. Flag these as `should fix`. A comment that tells history, such as what changed, what was there before, or a task or finding number. A comment about what the code does not do. A comment that repeats the code. A comment that is no longer true. Commented-out code. Flag a file or a class where most lines are comments. If a comment must explain what a block does, ask for simpler code or a better name. A short note of purpose on a public function is fine where the project does it.
8. **Consistency.** Does the change keep the patterns, names, error handling and file layout of the project? If the change breaks them, it must name a good reason. Where a style guide or the formatter decides, it wins. Where nothing decides, follow the code around it.
9. **Docs and configuration.** Docs, examples, configuration and migrations that the change makes wrong. For a thing that ships, such as an image or a package, the build covers each target platform, and the release publishes the names and tags of the conventions.

## Run it

If you review your own change before you report it, run the tests, the build and the linter, and say which checks you ran. If you review the change of another worker, your role says whether you run commands. A review of one task reads and reasons, and does not build or run tests. A review of the merged work of an iteration and the final review run the product. Nobody writes prototypes. Check that the report names a run of the linters and checkers for each kind of file that changed, as rule 9 of the standards asks. A missing run is a `should fix`. If the task starts with `Automatic checks`, check each line of it and report it as a finding.

## Keep findings that are true

- Name the input or the situation and the wrong result for each finding. In a review that runs the product, show the command and its output. In a review that reads, show the lines of code that give the wrong result. Read the lines again to check them. Drop a finding that you cannot show.
- Before you write a failure, check that it happens in practice. Look for a guard or a test that already covers it. Do not invent a rule that the project does not have.
- Review a large diff file by file. Say which parts you did not review.

## Write the report

Write one finding for each problem: label, `file:line`, the problem, why it matters or the case that shows it, and the smallest fix. Name the problem in the code and never the author. Give the direction. Show code in a short example that makes the fix clear.

Labels:

- `must fix`: a bug, a safety hole, or a break of the task or of a project rule.
- `should fix`: a real problem of design, tests, readability or consistency.
- `nit`: a small point that the author can skip. Use it for taste.
- `consider`: a good idea that the change does not need.

If something stands out, add one line for what the change does well. End with the verdict: `ship`, or `fix first` with the finding numbers.
