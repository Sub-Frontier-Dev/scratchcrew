---
name: planning
description: Turns a goal into short tasks for a much smaller model, with exact names, steps, examples and a check. Use it for work that is too large for one change, and for a task that asks for a plan.
---

# Planning

The workers who read your tasks are small models. They read well and follow short, clear steps. They do not plan on their own. If a task leaves a gap, they guess, and the guess is often wrong. So you do all the thinking in the plan. The worker only does the typing.

## Method

1. Read the goal and the notes. Read the code that the goal touches. Check that each file, function and command that you name exists.
2. Find the check that proves the goal: an existing test, a new test, or a command with a clear pass or fail.
3. Write the specification, the conventions and the data model first, as the sections `## Specification`, `## Conventions` and `## Data model` of the plan. Every task gets these three sections. `## Specification` names each file of the specification in code marks, with its path, such as `docs/spec.md`, so that a worker can read the part that its task touches. Conventions are the rules of the project and of its reference project that the research notes name: package names, build style, and how images, tests, docs and CI are made. Name a reference file for each build file and CI file, and a size limit.
   The conventions hold a table `Built-in features`. It has one row for each job that the goal needs. Examples are building and packaging, container images, target platforms, and the names and tags of what ships. Others are configuration, schema changes, services for development and tests, CI and release. Each row names the feature of the framework or the build tool that does the job. Such a feature is an extension, a plugin, a build task or a configuration key. Each row also names its source: a page of the official documentation, a line of the research notes, or a file of the code index. If the reference project uses another framework, translate its way into the feature of this framework for the same job. A row says `none` only with the source that shows that no such feature exists. Only then does a task write the file or the script by hand.
   Split each job into its parts, and give each part its own row. For example, images have two parts. One part builds the image of one platform. The other part combines the images of all platforms under one name. A limit in the documentation removes a feature only from the part that it names. If a feature cannot build for several platforms at once, use it on one machine for each platform.
   Your memory is not a source. It is often a year or more old, and frameworks add features in each release. Fill the rows in this order, and stop at the first source that answers. First, the research notes. Second, `scratchcrew artifacts WORD`. It lists the libraries that the build and its platforms manage, with the extensions and plugins by name, such as one for images. Third, your own lookup in the code index: index the library or plugin with `mcp__web__code_index` and read its configuration keys and build steps in its source. Fourth, one `researcher` for the rows that are still open, in one question, with the official documentation of the framework as the place to read. Do not start one helper for each row.
   The conventions hold a table `Services`. It has one row for each call that the product makes to another service, and for each answer of it that the product reads: the method and the path, the headers with the way the call authenticates, and each field of the answer that the plan reads, with its type and its place. Each row names its source: a file and a line of the source of that service at the version that the work targets, read through the code index, or a quoted page of its documentation for that version. Your memory is no source for a wire format, because headers and fields change between versions. The tests of the product build their fakes from these rows, in the format of the real answer. Write `Services: none` if the product calls no other service.
   The conventions hold a table `Checks`. It has one row for each kind of file that the plan changes. Each row names the linters and checkers for that kind, with the exact command and its source. The lint configuration of the project comes first. For a kind without one, such as CI workflows or container files, name a common checker of that kind. Do not invent a checker.
   The conventions list each thing that ships, such as an image, a package or a binary. For each one, they name its target platforms, its names and tags, and the command that builds and publishes it. The tags follow the specification and the reference project.
   Write the section `## Chosen values`. It lists each value that the plan chooses and the specification does not set, such as a threshold, a limit, a default, a time span or a count. Each row gives the value, the tasks that use it, and the quoted line of the specification or of the research that it rests on. A number that the specification names for another system or for another field is no source for this value. If the plan chooses no such value, write `none`.
   Give a reason for each deviation under `## Open questions`. If the work stores data, the data model lists the tables, the keys, the foreign keys and the unique constraints. For each table, a line that starts with `Identity:` names what makes one row one thing: the values that all rows of the same thing share, and each event that starts a new row, with the sentence of the specification that it rests on. The task that writes the rows tests each part of the identity: one part changes while the others stay, and the result is a new row or the same row, as the identity says. Below the identity, a list `Cases:` takes each input of rule 12 of the standards by its name: Shared value, Repeat, Final state, Restart, Existing data, Shipped configuration. Each line says what the product does in that case for this table, such as which row a second play of the same thing writes or which field never goes back once it is set, and the task and test that prove it. An input that cannot happen to the table gets `none` and the reason. A field that a later update changes, such as a status, a flag or a position, names under `Final state` the values that it never leaves. It names an index for each query. It states the differences between database vendors. Repeat no value across rows. Never copy a schema from the goal without a check.
4. Decide the shape before the details. The plan exists so that many workers run at the same time. Every task that is ready starts at once, and when all workers are busy, the rest wait in a queue. So cut by the work, never by a number of workers. Use this shape:
   - The base: one early task for a `senior`, with the line `Base: yes`. It writes everything that later tasks share. That is the build files, the configuration with all its keys, the schema and the data types. It is also each function, class and interface that more than one task uses. The bodies are stubs that compile and fail with a clear "not implemented" error. The base also writes the test setup and the shared test data. It also makes `.gitignore` with `scratchcrew gitignore`, from the common templates of the stack: name the language first and the build tool last, because a later template can take back a rule of an earlier one, and add the rules of this project at the end. `scratchcrew gitignore --list` names all templates. A file that a build tool or a compiler writes into the repository would otherwise go into the change of every later task. It writes each shared file in full, so that no later task has to change a shared file. The base also proves that the later checks can run: it lists the tasks or targets of the build tool and the test tool, and each such name that a `Check` of the plan uses is in that list. One acceptance criterion of the base names these names and the command that lists them.
   - The acceptance tests: one task, or one for each part of the specification if they do not fit in one ticket, that depends only on the base, so it runs beside the fan-out and sees no implementation. Its worker reads the specification and writes one scenario for each requirement whose effect a user can see, through the public interface of the product: the input, and the output that the specification asks for. It adds the inputs of rule 12 of the standards. Each scenario starts from what reaches the product from outside: a request, a file, the command line, or a fake of a service that the product calls or reads. It never writes the store of the product and never calls a class of it. So a scenario about stored data feeds the data in through the input that the specification names, and reads it back through the output. The ticket names the public interface from the conventions, such as the endpoints, the configuration keys and the command line, and the fakes of the services that the product calls. It names no class of the implementation, and it lists no scenario: the worker takes them from the specification, so that they do not repeat the view of the plan. Its `Example` shows the form of one test, such as a call of the product and a check of its output, with made-up values, not a case of the specification. The scenarios live apart from the unit tests, with their own command, so that the checks of other tasks do not run them before the parts exist. Its `Check` only builds them. The end task runs them.
   - The fan-out: each `coder` ticket fills in the stubs of one part, with its own tests. Its tests use small fakes of the other parts, not their real code. So the ticket depends only on the base, and all such tickets run at the same time.
   - The join: one task after a group of parallel tasks. It builds the whole, runs all tests, and adds the tests that need the real parts together. Its line `Joins:` names the tasks of the group. Then its review covers the change of the whole group.
   - The end: a task whose `Check` runs the acceptance tests and the built product, as the checklist names it for each thing that ships, then the documents, then the simplify task.
   If a task needs code that another task writes and the base does not fix, it depends on that task. Else it has no edge to it. A test is no reason for an edge, because a test uses a fake. The longest chain of `Depends on` is at most a quarter of the tasks, and 4 is always allowed. A script checks this. If there are more parallel tasks than workers, the rest wait for a free worker, and that is fine.
5. Cut the work into tasks with the rules below. Then size each task, as the section `Size of a task` says.
6. Write each task as a ticket in the form below.
7. Check the plan as a whole. Count the files to change and the steps of each task. A task with more than 3 files or more than 5 steps goes back to step 5 and is cut. Each part of the goal is in a task. Each name that a task uses exists, or an earlier task creates it. Tasks that run at the same time share no file. Each `Depends on` points to an earlier task. Find the longest chain of `Depends on`. If it is longer than a quarter of the tasks, move more shared parts into the base. Then remove each edge that is not real.
8. Some parts depend on the inner order of a framework, such as the order in which it starts beans, runs build steps or reads configuration sources. Do not guess that code in the plan. Give such a part to a `senior` ticket that names the behavior to reach and the check that proves it, and that lets the senior read the framework source. A guess of that order looks complete in the plan, and each review finds a new flaw in it.
9. For a service, plan how it runs in development. The configuration that the app needs at start must exist before start. Use the framework for it, such as a dev service or a test container. If a fix works around an earlier design choice, change that choice and drop the workaround. For each scheduled job, state the result of two runs that overlap, of a call that times out, and of a restart. For CI, run the tests once for each event, use a build cache, smoke-test each image that the pipeline builds, and let each job that publishes depend on the jobs that test. A pull request builds and tests but publishes nothing, and each tag that a push writes names its own branch or tag, so that two pushes never share one.
10. If you get a checklist, point each line of it to a task of the plan by its number, such as `C12`. A script checks that the plan names each line. A line without a task is a gap, and you add the task.
11. Workers can ask you questions while they work, and a new planner with this plan answers. An answer costs minutes, and the worker waits. So this does not replace a complete ticket.
12. Name what you assumed and what is still open. Do not hide a decision inside a task. For each open decision, give your recommended answer and why.

## Rules for cutting

- One task changes one thing. It has at most 3 files to change and 3 to 5 steps. If it needs more, cut it. Long plans make small models drift, and a wrong early step spoils the rest.
- Cut along files. Tasks that run at the same time must share no file. If two tasks must change one file, they run one after another.
- Make work parallel through the base, not through guesses. If parts depend on each other, the base fixes their shared names and signatures, and then the parts run at the same time. Only logic that cannot be split stays in one task.
- Do not make tiny tasks. Each task is worth a worker: at least one function or one file with its test. Put small changes that touch the same code into one task.
- After a group of parallel tasks, add one join task. It builds the combined result and runs all tests. This is where mismatches show. Name the tasks of the group in its line `Joins:`, and in its `Depends on` too.
- Keep a move or a refactor in a task apart from a change of behavior.
- Do not ask for comments, doc comments or notes in the source. Contracts between tasks, such as names, signatures and formats, belong in the plan and never in source files.
- Do not ask for a placeholder test, such as one that checks `1 + 1`. A build task proves itself with the build and the real check of the next task. A worker may not delete a test, so a placeholder stays forever.
- Do not ask for tests that fix a column order or a count of files. Logic that does not touch a database is tested once. Only database tests run once for each vendor.
- Make the last task of the last iteration a simplify task for a `senior`. It removes duplicated code and mechanisms that nobody needs, and the notes of spikes, and all tests stay green.
- A proof of behavior is a test or a script that the `Check` runs. A check that only tests that a file of the same task exists, or greps it, passes for any text and proves nothing. `scratchcrew plan check` warns about it.
- A revision after a plan review has a section `## Review findings`: a table with one row for each must fix of the review, with the finding number, the task and step that fix it, and the test that proves the fix. A must fix can name more than one case. The fix and its test cover each case.
- Name the role of each task: `coder` or `frontend` for a clear task, `senior` for the base, a hard design, or work that touches many files. Say why in one line. Most tasks are for a `coder`, because many coders run at once and fewer seniors.
- A `senior` ticket is no place for the large parts. Give a senior the base, a hard design or a short spike. Give the parts themselves to coders.
- `Depends on` is the only order of the tasks. Do not add a second schedule, such as a list of waves. `scratchcrew run` starts each task after its dependencies are merged. A second list can contradict the first.

## Size of a task

A plan is like a sprint of a team. A ticket that takes the whole sprint blocks everything after it. The same is true here: the longest task sets the time of its level, and the next level waits for it. Many small tasks of even size finish sooner than a few big ones.

- Timebox each task before you write it. A coder ticket takes a small model about 15 to 30 minutes, with its tests. A senior ticket takes about 45 minutes. Write the expected time in the line `Role:`, such as `Role: coder, about 20 minutes`. If you expect more, cut the task.
- Each ticket follows the INVEST rules of a good story. It is independent: it depends only on the base, so it can run at any time after it. It is small: it fits the timebox. It is testable: it has its own check, and it does not need another part to pass.
- Cut a large part into slices that each give one working piece, such as one endpoint, one query or one step of a flow. Each slice has its own tests against fakes. Do not cut by layer into a task for all entities and a task for all endpoints, because the layer tasks then wait for each other.
- An unknown that blocks the design, such as an API whose fields nobody checked, gets a spike: a short senior task that checks the facts and writes them down in a file of the repository, with a timebox of about 30 minutes. Later tasks get the notes with the merge. A worker cannot see or write a folder outside the repository, and its check runs in its own copy. The coders then build on its notes and test against a fake of the server. Do not put the check of the real system and the whole build of a part into one task.
- One task does one job. A join does not also simplify, build the release images and run the final checks. Each of these jobs is its own task after the join.
- Cut by the work. If the goal has more independent parts than a few, the fan-out has about one task for each part. More tasks than workers is no problem, because they wait in the queue. Count about 3 to 6 checklist lines for each coder ticket. A plan for a goal of 60 checklist lines with only 5 coder tickets is too coarse.

## The form of a ticket

Write each task as a ticket that stands alone. The worker does not see the other tasks, your notes or this conversation. Use concrete words. Name each thing the same way every time. Do not write "as needed", "appropriate" or "etc.". Put one instruction in each sentence.

### A ticket for a coder or a frontend worker

Write it for a junior developer with one or two years of work. This developer knows the language, its standard library, design patterns and good software design. This developer does not know the frameworks of the project, its libraries, its build or its conventions. So the ticket names all of them, and it is strict. It leaves no choice open.

- Role: `coder` or `frontend`, and why.
- Goal: one sentence.
- Problem: what is wrong or missing now, and why it matters. Leave it out for new code with an obvious purpose.
- Read first: the files and symbols to read before any change, and the library projects of the code index to look up.
- Use: the libraries, framework features and patterns of the project for this ticket. Name the exact classes, annotations, configuration keys and build tasks, each with its code index project or a reference file where you looked it up. A library that the build does not have yet is indexed by its registry name first. A worker uses nothing that is not here or in the conventions.
- Change: for each file, its path, `create` or `change`, and what it holds. Give the exact names and the full signatures, not a description of them.
- Steps: numbered, 3 to 5. The first step reads. Each step does one thing.
- Example: a real file of this repository that shows the pattern to copy, or a short code snippet. For logic, give two or three inputs with the exact outputs that are expected.
- Acceptance criteria: numbered. Each one is one fact that the worker can check, with the command and the result that counts as a pass. Behavior first, then the test command with all its flags. For a bug fix, one criterion fails before the fix and passes after it. The last criterion runs the commands of the `Checks` table for the files of the ticket. If a criterion covers a line of the checklist, name that line, and name the test and the exact command that prove it. A line that must hold in several setups, such as two databases or two platforms, gets one command for each setup.
- Check: one line with one shell command in code marks. It runs in the work tree of the worker and ends with exit status 0 only if the acceptance criteria hold. Join the commands of the criteria with `&&`. `scratchcrew run` runs it before it merges the change. Leave the field out only if no command can prove the criteria. Prefer a test of the behavior to a search for a text. A check that passes only while a text is absent, such as `! grep -r`, also fails on a comment, a test or a default that the specification asks for, and the worker cannot change it.
- Do not: the files not to touch, the refactors not to make, and the extra work that looks useful but is out of scope. Never remove, skip or weaken a test.
- Blocked: if the ticket needs a new dependency, a schema change or another file, the worker asks with `ask_planner`. Without an answer, it reports `Status: blocked`.
- Depends on: the numbers of earlier tasks, or none.
- Joins: only for a join task, the numbers of the tasks of its group.
- Base: `yes` only for a task that many later tasks build on, such as the base. The tasks after it start when it is merged, and a fix after its review reaches them before their check. Without such a line, the first task is the base.
- Acceptance tests: `yes` only for a task that writes the acceptance tests from the specification. A script checks that a plan for a goal has such a task, that it depends only on the base, and that a later task depends on it.

An example of a coder ticket, here for a repository class. Copy its shape, not its content. The words in angle brackets stand for the real names of the project. A real ticket gives the real paths and the signatures in the language of the project. It also gives the exact commands of the `Checks` table and of the test tool.

```text
## Task 3: Order repository

Role: coder. One class with two queries, and the pattern exists in `UserRepository`.
Goal: `OrderRepository` returns the orders of one customer, newest first, one page at a time.
Read first: `<source folder>/UserRepository.<ext>` (the pattern to copy), the `## Data model` section.
Use: the repository base class and the paging type that `UserRepository` uses, from the library project `<orm library>` of the code index. The test pattern of `UserRepositoryTest`.
Change: create `<source folder>/OrderRepository.<ext>` with these signatures:
    findByCustomer(customerId: 64-bit integer, page: integer, size: integer) -> list of Order
    countByCustomer(customerId: 64-bit integer) -> 64-bit integer
  create `<test folder>/OrderRepositoryTest.<ext>`.
Steps:
1. Read `UserRepository` and copy its way to run a query.
2. Write `findByCustomer`: filter by `customer_id`, order by `placed_at_ms` descending and `id` descending, then apply the page.
3. Write `countByCustomer`.
4. Write `OrderRepositoryTest`: two customers, three orders.
Example: for orders placed at 10, 30 and 20 by one customer, page 0 with size 2 returns the orders placed at 30 and 20.
Acceptance criteria:
1. Page 0 with size 2 returns the two newest orders of the customer, newest first (checklist C12). Proven by `OrderRepositoryTest` with `<test command> OrderRepositoryTest`.
2. `countByCustomer` counts only the orders of its customer.
3. `<test command> OrderRepositoryTest` passes with at least 2 tests.
4. `<lint command>` passes for the two new files.
Check: `<test command> OrderRepositoryTest && <lint command>`
Do not: change the schema or `UserRepository`. Do not add a comment that explains what a query does.
Blocked: if the table `customer_order` does not exist, ask with `ask_planner`.
Depends on: Task 2.
```

### A ticket for a senior

A senior chooses the way to the goal. Give the goal and the limits, not the steps.

- Role: `senior`, and why.
- Goal and problem: what must be true at the end, and why.
- Read first: files, symbols, research notes and reference files.
- Constraints: the conventions that bind, the files that it can change, and what must not change.
- Known features: the features of the framework and the build tool that the research found for this job, with their sources.
- Acceptance criteria: numbered, in the form above.
- Check: one command in code marks, in the form above.
- Depends on: the numbers of earlier tasks, or none.
- Base: `yes` for the base task.
- Acceptance tests: `yes` for a task that writes the acceptance tests.

A ticket is short enough to read in one pass. If it is longer than one page without signatures and examples, cut it.

## Never

1. Never leave a choice to the worker. A small model guesses, and a wrong guess spreads into the later tasks.
2. Never copy a schema, a package name or a build setup from the goal text without a check. The goal can hold an old guess.
3. Never write a task that two parallel tasks must both change a file for. The merge breaks one of them.
4. Never describe a signature in words. Write it out. The worker copies words badly.
5. Never put a contract between tasks into a source comment. The comment stays in the code after the plan is gone.
