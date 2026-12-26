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

If the design is wrong, report that first and leave out readability and comments: the code will change anyway.

1. **Design.**
   - Does the change belong here? Does it fit the architecture and the layers of the project? Does it use the existing helper, type or pattern in place of a new one?
   - Does the framework or the build tool already offer it, as an extension, a goal or a plugin? A hand-written container file, script or build step for such a job is a `should fix`. If the conventions name that feature, it is a `must fix`.
   - If the change adds a data store, are the tables normalized? They need keys, foreign keys, unique constraints and an index for each query, and no value that repeats in every row.
   - Is it more general than the task needs? The code must solve the problem of now.
2. **Correctness.** Look for a wrong result, a crash, a missed case, or a caller that now breaks.
   - Try the inputs of rule 12 of the standards, the inputs that break code often, on each piece of logic that the change adds or changes and that stores, matches or counts data. One input that fails is a finding for its kind. Then go on to the next kind, and do not look for more inputs of the same kind.
   - Try also zero, the last item, an error path, non-ASCII text, output in the order of a hash map, and two requests at the same time.
   - An expected error must not become a crash, such as a forced read of an empty value.
3. **Task fit.** A part of the task is missing, or the change does more than the task asks. Check each changed file and each new behavior against rule 5 of the standards, on which change is asked. A change that is not asked is a `should fix` whose fix removes it. If you cannot tell whether it is asked, name it in the report as a question, not as a finding.
4. **Safety.** Input from users, files or the web that reaches a query, a path, a shell command or HTML without a check. Secrets in the code. Swallowed errors. Data that can be lost.
5. **Tests.** For each acceptance criterion, find the test that proves it. Read it and ask: would it fail if the behavior were wrong? A test that only checks that a call was made, that a file exists, or that no error came, does not prove a result.
   - If no test would fail, write a `must fix`.
   - A claim that a test ran, such as on a second database, needs the output of its command: in the report, in a log, or in the check of the harness that your task shows. Without that output, write a `must fix`.
   - Look also for new logic that no test covers, a test with its own logic, a test that was removed, skipped or weakened, and code that hard-codes the answer that a test expects.
6. **Readability.** A reader must understand the code in one pass. Look for long functions, deep nesting, unclear names, flags that change what a function does, and magic values. Names say what a thing is or does. Look for the same code in three or more places: then an abstraction is right. Look for classes, files or functions that differ in one line. Look for a custom mechanism that the change can remove. For two places that are only similar, a copy is often better than a wrong abstraction.
7. **Comments.** Code says what happens. A comment says why: a hidden reason, a workaround, a limit of another system, or a choice between options. A short note of purpose on a public function is fine where the project does it. These comments are a `should fix`:
   - It tells history: what changed, what was there before, or a task or finding number.
   - It says what the code does not do, it repeats the code, or it is no longer true.
   - It is commented-out code.
   - It must explain what a block does. Ask for simpler code or a better name.
   - Most lines of a file or a class are comments.
   - Logic whose reason a reader cannot see has no comment, such as a rule of the requirements, a chosen limit or a choice between two ways. Name the place and the question that the comment answers.
8. **Consistency.** Does the change keep the patterns, names, error handling and file layout of the project? If the change breaks them, it must name a good reason. Where a style guide or the formatter decides, it wins. Where nothing decides, follow the code around it.
9. **Docs and configuration.** Docs, examples, configuration and migrations that the change makes wrong. For a thing that ships, such as an image or a package, the build covers each target platform, and the release publishes the names and tags of the conventions.

## After the review

If you reviewed your own change, fix what you find. Then run the tests, the build and the linter, and say in your report which checks you ran.

If you review the work of someone else, check that its report names a run of the linters and checkers for each kind of file that changed, as rule 9 of the standards asks. A missing run is a `should fix`. Do not write prototypes.
