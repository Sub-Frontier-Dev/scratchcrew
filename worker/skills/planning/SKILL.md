---
name: planning
description: Turns a goal into short tasks for a much smaller model, with exact names, steps, examples and a check. Use it for work that is too large for one change, and for a task that asks for a plan.
---

# The planning method

The workers who read your tasks are small models. They read well and follow short, clear steps. They do not plan on their own. If a task leaves a gap, they guess, and the guess is often wrong. So you do all the thinking in the plan. The worker only does the typing.

## Method

1. Read the goal and the notes. Read the code that the goal touches. Check by reading that each file and function that you name exists. Do not build, run tests or try out a command of a ticket. What a ticket rests on about this computer, the build or a tool goes into `## Facts to prove`, as the part "Facts to prove" says.
2. Find the check that proves the goal: an existing test, a new test, or a command with a clear pass or fail.
3. Write the first sections of the plan, as the part "The first sections of the plan" says. They come before the tasks, because every task builds on them. The section `## Design` comes before every choice of a file or a task.
4. Decide the shape of the plan, as the part "The shape" says.
5. Cut the work into tasks with the "Rules for cutting". Then size each task, as "Size of a task" says.
6. Write each task as a ticket, as "The form of a ticket" says.
7. Check the plan as a whole:
   - A task with more than 3 files to change or more than 5 steps goes back to step 5.
   - Each part of the goal is in a task.
   - Each name that a task uses exists, or an earlier task creates it.
   - Tasks that run at the same time share no file.
   - Each `Depends on` points to an earlier task.
   - The longest chain of `Depends on` is at most a quarter of the tasks, and 4 is always allowed. If it is longer, move more shared parts into the base. Then remove each edge that is not real.
   - The plan file has at most 3000 lines. If the goal needs more, plan a first part that works on its own, and name the rest under `## Open questions`.
8. If you get a checklist, name each of its lines, such as `C12`, in a task. A script checks this. A line without a task is a gap, so add the task.
9. Name what you assumed under `## Risks`. Name each decision that is still open under `## Open questions`, with your recommended answer and why. Do not hide a decision inside a task.

Workers can ask questions while they work, and a new planner with this plan answers. But an answer takes minutes, and the worker waits. So write each ticket as if nobody could ask.

## The first sections of the plan

Every task gets the sections `## Specification`, `## Conventions` and `## Data model`.

### Specification

Name each file of the specification in code marks, with its path, such as `docs/spec.md`. A worker then reads the part that its task touches.

### Conventions

Conventions are the rules of the project, and of the reference project that the research notes name: package names, build style, and how images, tests, docs and CI are made. Name a reference file and a size limit for each build file and CI file.

List each thing that ships, such as an image, a package or a binary. For each one, give its target platforms, its names and tags, and the command that builds and publishes it. The tags follow the specification and the reference project.

The conventions also hold three tables.

**`Built-in features`** has one row for each job that the goal needs, such as:
- building and packaging, container images, target platforms, and the names and tags of what ships,
- configuration, schema changes, and services for development and tests,
- CI and release.

Each row names two things:
- The feature of the framework or the build tool that does the job: an extension, a plugin, a build task or a configuration key. If the reference project uses another framework, find the feature of this framework for the same job.
- Its source: a page of the official documentation, a line of the research notes, or a file of the code index.

A row says `none` only if its source shows that no such feature exists. Only then does a task write the file or the script by hand.

Give each part of a job its own row. Images, for example, have two parts: one builds the image of one platform, and the other puts the images of all platforms under one name. If the documentation names a limit, the feature is out only for the part with that limit. If a feature cannot build for several platforms at once, use it on one machine for each platform.

Your memory is not a source. It is often a year or more old, and frameworks add features in each release. Look in this order, and stop at the first source that answers:
1. The research notes.
2. `scratchcrew artifacts WORD`. It lists the libraries that the build and its platforms manage. Extensions and plugins are in it by name, such as one for images.
3. The code index. Index the library or plugin with `mcp__web__code_index`, and read its configuration keys and build steps in its source.
4. One `researcher` for all rows that are still open, in one question. Name the official documentation of the framework as the place to read. Do not start one helper for each row.

**`Services`** has one row for each call of the product to another service. Write `Services: none` if there is no such call. Each row gives:
- the method and the path,
- the headers, with the way the call authenticates,
- each field of the answer that the product reads, with its type and its place,
- the source: a file and a line of the source of that service, from the code index, or a quoted page of its documentation. Both must be of the version that the work targets.

Your memory is no source for a wire format, because headers and fields change between versions. The tests of the product build their fakes from these rows, in the format of the real answer.

**`Checks`** has one row for each kind of file that the plan changes. Each row names the linters and checkers for that kind, with the exact command and its source. Take the lint configuration of the project first. If a kind has none, such as CI workflows or container files, name a common checker of that kind. Do not invent a checker.

### Data model

Write this section if the work stores data. Never copy a schema from the goal without a check. The section gives:
- the tables, the keys, the foreign keys and the unique constraints. No value repeats across rows,
- an index for each query,
- the differences between the database vendors, if there are several.

For each table, write a line that starts with `Identity:`. It says what makes one row one thing: the values that all rows of the same thing share, and each event that starts a new row. Give the sentence of the specification that it rests on. The task that writes the rows tests the identity: it changes one part while the others stay, and expects a new row or the same row, as the identity says.

Below the identity, write a list `Cases:`. It takes the inputs of rule 12 of the standards that concern stored data by their names: Shared value, Repeat, Final state, Restart, Existing data, Shipped configuration. Each line gives:
- what the product does in that case for this table, such as which row a second play of the same thing writes,
- the task and the test that prove it.

If an input cannot happen to the table, write `none` and the reason. If a later update changes a field, such as a status, a flag or a position, name under `Final state` the values that the field never leaves.

### Design

Write the section `## Design` before you decide the files and the tasks. It says which shape the change gets. A change to an existing project gets the shape that the project already has, so that a maintainer finds nothing in it that surprises.

- `Precedent:` the one or two places in the project that already do the same kind of work, with their files in code marks. Examples are a second variant of the same kind of backend, another setting of the same kind, or another command. Read them in the code. Write `none` and the reason for a new product, or if the project has nothing of the kind.
- `Shape:` the change in a few sentences, in the terms of the precedent: what it copies, and where it differs. The tasks and their files do not belong here.
- `New:` a list with one item for each type, setting or mechanism of the product that the change adds and the precedent does not have. Each file of product code that the change creates belongs to an item: name the file or its type there. One more variant in the form of the precedent is an item too. Tests and documents are not listed. Write `none` if the change adds no such thing, and for a new product. Each item has three pieces:
  - the name,
  - in double quotes, word for word, the one sentence of the specification that demands it,
  - after the words `Without it:`, how the shape of the precedent meets that sentence without the new thing, and what is lost.

A script refuses an item that misses one of the three pieces. It also refuses a skeleton that creates a file of product code that no item names. The plan review reads each sentence in the specification.

A sentence demands a thing only if the specification cannot be met without it. A wish demands nothing. A sentence with "ideally", "prefer", "if possible" or "as little as possible" asks for the best that the shape of the project allows. So does a summary of the goal by the person who wrote your task: quote the specification itself.

If only a new mechanism can meet a wish in full, keep the shape of the precedent and meet the wish as far as that shape goes. Then name the other way under `## Open questions`: what it adds, and what it gives. The person who gave the goal can choose it.

A difference between two variants lives in the variant, behind the contract that the callers already use. A caller does not ask which variant it has, and gets no branch for one of them. If the project selects a variant when it builds its objects, select the new variant there too.

A new variant states only what differs from the contract that the variants share. What is the same stays in one place that every variant uses. Do not copy the shared part into each variant, and add no layer that only hands each call on.

If what you write after `Without it:` still meets every demand of the specification, the new thing is not needed. Take it out, and build the shape of the precedent. Of two designs that meet the specification, the one with the shorter list under `New:` is right.

Tests follow the project too: write them as the tests of the project are written, with its helpers, and in proportion to the change.

### Chosen values

Write the section `## Chosen values`. It lists each value that the plan chooses and the specification does not set, such as a threshold, a limit, a default, a time span or a count. Each row gives the value, the tasks that use it, and the quoted line of the specification or of the research that it rests on. A number that the specification gives for another system or another field is no source. If the plan chooses no such value, write `none`.

### Facts to prove

Write the section `## Facts to prove`. A ticket with a wrong fact costs a whole worker, but a command finds the error in seconds. List a fact if both are true:
- It is about this computer, the build, a tool or a library, and no file that you read shows it.
- Tickets are wrong if it is false.

Examples are the version of an installed tool, a library that the build must find, or an option that a program accepts. Write `none` if there is no such fact. Else write one row for each fact:

| Fact | Needed for | Command | Expected |
|---|---|---|---|
| The image tool can write AVIF files | Task 1, 4 | `convert -list format \| grep AVIF` | `rw` |

A script runs each command before any worker starts. It runs in a copy of the repository, with the tools and the network of the workers of the tasks under `Needed for`, for at most two minutes. The fact holds if the command ends with the exit status 0 and its output holds the text in code marks under `Expected`. A fact that does not hold comes back to you.

Choose a command that fails when the fact is false. `echo` proves nothing. If only new code can prove a fact, do not list it. Make it the first step of the base, or a spike.

You lose nothing when you do not try a command yourself: the script tries it before any worker starts, and a fact that does not hold comes back to you as an error of the plan.

The `Check` of each ticket rests on facts too: that its command runs here, and that it fails while the change is missing. So write one row for each `Check`, with its command on the code as it is now:
- A check that runs a test that the ticket adds fails now. Write `! ` in front of the command, so that the fact holds when the check fails, and write a word of its output under `Expected`, such as the name of the missing test. A check that passes now, such as a filter that matches no test, then comes back to you.
- A check that runs only tests or a build that exist already passes now. Write the command as it is.
- A fact runs for at most two minutes. If the check takes longer, write the row for its narrow part, such as the one new test.

### Open questions

If the plan leaves the specification or the conventions of the project at some point, give the reason under `## Open questions`. A way to meet a wish of the goal that the design did not take belongs here too.

## The shape

A goal of one part has a plan of one task. `scratchcrew plan make` decides this from the size of the checklist, and its step tells you so. The one task changes the code, writes the tests of its change and changes each document that its change makes wrong. So it needs no line `Base: yes`, no task for the acceptance tests, no join, no end task and no task for the documents. Write the section `## Data model` only if the change stores data. The rest of this part is for a plan of several parts.

The plan exists so that many workers run at the same time. Every task that is ready starts at once. If all workers are busy, the rest wait in a queue, and that is fine. So cut by the work, never by a number of workers. Use this shape:

1. **The base** is one early task for a `senior`, with the line `Base: yes`. It writes everything that later tasks share, and it writes each shared file in full, so that no later task has to change one:
   - the build files, the configuration with all its keys, the schema and the data types,
   - each function, class and interface that more than one task uses. The bodies are stubs that compile and fail with a clear "not implemented" error,
   - the test setup and the shared test data,
   - `.gitignore`, made with `scratchcrew gitignore` from the templates of the stack. Without it, files of the build tool go into the change of every later task. Name the language first and the build tool last, because a later template can take back a rule of an earlier one. Add the rules of this project at the end. `scratchcrew gitignore --list` names all templates.

   The base also proves that the later checks can run. One of its acceptance criteria names each task or target of the build tool and the test tool that a `Check` of the plan uses, and the command that lists them.
2. **The acceptance tests** depend only on the base, so they run beside the fan-out and their worker sees no implementation. They are one task, or one for each part of the specification if one ticket is too small. The worker reads the specification and writes one scenario for each requirement whose effect a user can see, and adds the inputs that break code often, from rule 12 of the standards.
   - Each scenario goes through the public interface: an input from outside the product, and the output that the specification asks for. The input is a request, a file, the command line, or a fake of a service that the product calls or reads.
   - The `Check` of this task only builds the tests. The parts that they test do not exist in its work tree, so the tests cannot pass there. It is the one check of a plan that may only compile. The tests run for the first time in the last join, or in the end task of a plan without a join.
   - A scenario never writes the store of the product and never calls a class of it. A scenario about stored data sends the data in through the input that the specification names, and reads it back through the output.
   - The ticket names the public interface from the conventions, such as the endpoints, the configuration keys and the command line, and the fakes of the services. It names no class of the implementation.
   - The ticket lists no scenario. The worker takes them from the specification, so that they do not repeat the view of the plan. The `Example` of the ticket shows only the form of one test, with made-up values.
   - The scenarios live apart from the unit tests and have their own command. Else the checks of other tasks run them before the parts exist.
3. **The fan-out** is the `coder` tickets. Each one fills in the stubs of one part, with its own tests. Its tests use small fakes of the other parts, not their real code. So each ticket depends only on the base, and all of them run at the same time.
4. **The join** is one task after a group of parallel tasks. It builds the whole, runs all tests, and adds the tests that need the real parts together. Its line `Joins:` names the tasks of the group. Its review then covers the change of the whole group.
   - The last join of the plan also depends on the task with `Acceptance tests: yes`, and on every part that the scenarios use, directly or through an earlier join. Its `Check` runs the tests of the parts and the acceptance tests, each with its own command.
   - The join fixes what only the whole shows. Do not write a join that only verifies: it finds the fault, cannot fix it, and the run stops for a decision. The ticket allows these fixes under `Constraints`:
     - a mismatch between parts, such as a name, a signature, a format or a setting that one part writes and another part reads in another way. The join changes the side that differs from the conventions or the specification, and each test or fake of that side that holds the wrong form. If neither names the right form, it changes the side that reads,
     - a fault of a test of the whole, such as a setup that cannot work with the real parts, or a setting that the framework refuses. The input and the expected output of a scenario stay, unless a sentence of the specification says that they are wrong,
     - a fault of one part that shows only with the real parts.
   - The ticket says that a fix can change each file that the fault needs, also a file of a part. It lists no paths for the fixes.
   - The ticket also names the bounds. A fix corrects code that exists and keeps its structure. It adds no feature, such as a new endpoint, command or setting. It keeps each name, signature and format of the conventions. It never removes, skips or weakens a test.
   - The ticket says when the join reports `Status: blocked`, with what is missing and the evidence. The reasons are a stub of the base that is still there, a function that must be written anew, a missing feature, and a value of the conventions that the framework refuses.
5. **The end** is a task whose `Check` runs the acceptance tests and the built product, as the checklist names it for each thing that ships. After it comes the simplify task. In a plan without a join, the end task is the first that runs the real parts together. Its ticket then allows the fixes of a join, with the same bounds and the same reasons for `Status: blocked`.
6. **The user documentation** is one task with the line `User documentation: yes`. A plan of more than eight tasks has it, also when the specification asks for no document. Its worker writes the document that a user reads first, such as `README.md`: what the product does, each setting with its default, and the commands that build and start each thing that ships.
   - The worker only reads the repository and writes the document. It takes the settings and the commands from the code, the configuration and the scripts, and it runs no command of the product. The ticket says so under `Do not`, or under `Constraints` for a senior. A review that runs the product runs the commands of the document.
   - The task depends on each task that creates or changes a file that it reads, such as the configuration, the build files, the container files and the CI workflows. A task that fills in a stub of the base counts too.
   - The task does not depend on the join or on the end task. It runs beside the join and the end task, and its number is lower than the number of the end task.
   - Its `Check` tests that the document names each required setting and each thing that ships. It is the one check of a plan that may search a file for a text.
   - In a smaller plan, the task that changes a behavior changes each document that its change makes wrong.

A task depends on another task only if it needs code that the other task writes and the base does not fix. A test is no reason for an edge, because a test uses a fake. The longest chain of `Depends on` is at most a quarter of the tasks, and 4 is always allowed. A script checks this.

## Parts that need special care

- **The inner order of a framework**, such as the order in which it starts beans, runs build steps or reads configuration sources. Do not guess such code in the plan. A guess looks complete, and each review finds a new flaw in it. Give the part to a `senior`. The ticket names the behavior to reach and the check that proves it, and lets the senior read the source of the framework.
- **A service in development.** The configuration that the app needs at start must exist before the start. Use the framework for it, such as a dev service or a test container.
- **A workaround.** If a fix works around an earlier design choice, change that choice and drop the workaround.
- **A scheduled job.** State the result if two runs overlap, if a call times out, and after a restart.
- **CI.**
  - Run the tests once for each event, and use a build cache.
  - Smoke-test each image that the pipeline builds.
  - Each job that publishes depends on the jobs that test.
  - A pull request builds and tests, but publishes nothing.
  - Each tag that a push writes names its own branch or tag, so that two pushes never share one.

## Rules for cutting

- One task changes one thing. It has at most 3 files to change and 3 to 5 steps. If it needs more, cut it. Long plans make small models drift, and a wrong early step spoils the rest.
- The same small change in several files is one thing, so it is one task, also with more than 3 files. An example is five tests that move to one shared helper. Name each file and show the change once. Each task costs a worker and a review, so a task for each file costs more than it saves.
- Cut along files. Tasks that run at the same time must share no file. If two tasks must change one file, they run one after another.
- Make work parallel through the base, not through guesses. If parts depend on each other, the base fixes their shared names and signatures, and then the parts run at the same time. Only logic that cannot be split stays in one task.
- Do not make tiny tasks. Each task is worth a worker: at least one function or one file with its test. Put small changes that touch the same code into one task.
- After a group of parallel tasks, add one join task. It builds the combined result and runs all tests. This is where mismatches show. Name the tasks of the group in its line `Joins:`, and in its `Depends on` too.
- Keep a move or a refactor in a task apart from a change of behavior.
- Do not ask for doc comments or notes in the source, and do not prescribe the text of a comment. The worker writes the few comments that say why, as the standards ask. Contracts between tasks, such as names, signatures and formats, belong in the plan and never in source files.
- Do not ask for a checklist line, a task number or a decision in the code: not in a comment, not in the name of a test, not in the output of a script. The code stays when the plan is gone. The worker names the test for each checklist line in its report, and the review reads it there.
- Do not ask for a placeholder test, such as one that checks `1 + 1`. A build task proves itself with the build and the real check of the next task. A worker may not delete a test, so a placeholder stays forever.
- Do not ask for tests that fix a column order or a count of files. Logic that does not touch a database is tested once. Only database tests run once for each vendor.
- Make the last task of the last iteration a simplify task for a `senior`. It removes duplicated code and mechanisms that nobody needs, and the notes of spikes, and all tests stay green.
- A proof of behavior is a test or a script that the `Check` runs. A check that only tests that a file of the same task exists, or greps it, passes for any text and proves nothing. `scratchcrew plan check` warns about it. The task with `User documentation: yes` is the one exception, because its document is its work.
- A revision after a plan review has a section `## Review findings`: a table with one row for each must fix of the review, with the finding number, the task and step that fix it, and the test that proves the fix. A must fix can name more than one case. The fix and its test cover each case.
- Name the role of each task: `coder` or `frontend` for a clear task, `senior` for the base, a hard design, or work that touches many files. Say why in one line. Most tasks are for a `coder`, because many coders run at once and fewer seniors.
- A `senior` ticket is no place for the large parts. Give a senior the base, a hard design or a short spike. Give the parts themselves to coders.
- `Depends on` is the only order of the tasks. Do not add a second schedule, such as a list of waves. `scratchcrew run` starts each task after its dependencies are merged. A second list can contradict the first.

## Size of a task

A plan is like a sprint of a team. A ticket that takes the whole sprint blocks everything after it. The same is true here: the longest task sets the time of its level, and the next level waits for it. Many small tasks of even size finish sooner than a few big ones.

- Size each task before you write it, as a team sizes a ticket of a sprint. The size is a rough estimate that helps you cut the work, and nobody measures the plan by it. S is a change in one place that follows a pattern of the project, with its test. M is one piece of behavior in up to three files, with its tests. L is work that needs judgement across several files, such as a base or a join. Write the size in the line `Role:`, such as `Role: coder, size M`.
- A coder ticket has the size S or M, and a senior ticket can have the size L. If a task is larger, cut it.
- Each ticket follows the INVEST rules of a good story. It is independent: it depends only on the base, so it can run at any time after it. It is small: it is not larger than a ticket of its role. It is testable: it has its own check, and it does not need another part to pass.
- Cut a large part into slices that each give one working piece, such as one endpoint, one query or one step of a flow. Each slice has its own tests against fakes. Do not cut by layer into a task for all entities and a task for all endpoints, because the layer tasks then wait for each other.
- An unknown that blocks the design, such as an API whose fields nobody checked, gets a spike. A spike is a short senior task of the size S or M. It checks the facts and writes them into a file of the repository, because no worker sees a folder outside it. Later tasks get this file with the merge. The coders then build on it and test against a fake of the server. Do not put the check of the real system and the whole build of a part into one task.
- One task does one job. A join does not also simplify, build the release images and run the final checks. Each of these jobs is its own task after the join.
- Cut by the work. If the goal has more independent parts than a few, the fan-out has about one task for each part. More tasks than workers is no problem, because they wait in the queue. Count about 3 to 6 checklist lines for each coder ticket. A plan for a goal of 60 checklist lines with only 5 coder tickets is too coarse.

## The form of a ticket

Write each task as a ticket that stands alone. The worker does not see the other tasks, your notes or this conversation. Use concrete words. Name each thing the same way every time. Do not write "as needed", "appropriate" or "etc.". Put one instruction in each sentence.

### A ticket for a coder or a frontend worker

Write it for a junior developer with one or two years of work. This developer knows the language, its standard library, design patterns and good software design. This developer does not know the frameworks of the project, its libraries, its build or its conventions. So the ticket names all of them, and it is strict. It leaves no choice open.

- Role: `coder` or `frontend`, the size of the task, and why.
- Goal: one sentence.
- Problem: what is wrong or missing now, and why it matters. Leave it out for new code with an obvious purpose.
- Read first: the files and symbols to read before any change, and the library projects of the code index to look up.
- Use: the libraries, framework features and patterns of the project for this ticket. Name the exact classes, annotations, configuration keys and build tasks, each with its code index project or a reference file where you looked it up. A library that the build does not have yet is indexed by its registry name first. A worker uses nothing that is not here or in the conventions.
- Change: for each file, its path, `create` or `change`, and what it holds. Give the exact names and the full signatures, not a description of them.
- Steps: numbered, 3 to 5. The first step reads. Each step does one thing.
- Example: a real file of this repository that shows the pattern to copy, or a short code snippet. For logic, give two or three inputs with the exact outputs that are expected.
- Acceptance criteria: numbered. Each one is one fact that the worker can check, with the command and the result that counts as a pass.
  - Give the behavior first, then the test command with all its flags.
  - If the ticket has logic that stores, matches or counts data, write one criterion for each input of rule 12 of the standards that can happen to this logic, with its values. A coder does not see rule 12, so an input that is not in the ticket gets no test.
  - For a bug fix, one criterion fails before the fix and passes after it.
  - If a criterion covers a line of the checklist, name that line, the test and the exact command that prove it. If the line must hold in several setups, such as two databases or two platforms, give one command for each setup.
  - The last criterion runs the commands of the `Checks` table for the files of the ticket.
- Check: one line with one shell command in code marks. It ends with the exit status 0 only if the acceptance criteria hold.
  - Join the commands of the criteria with `&&`.
  - If the command holds a backtick, open and close the code marks with two backticks and a space, as in `` grep -F '`name`' notes.md ``. `scratchcrew plan check` refuses a line with more than one pair of code marks or with a backtick without its pair.
  - `scratchcrew run` runs it in the work tree of the worker before it merges the change.
  - Test the behavior. Do not search for a text, except in the task with `User documentation: yes`. A check such as `! grep -r` also fails on a comment, a test or a default that the specification asks for, and the worker cannot change the check.
  - Leave the field out only if no command can prove the criteria.
- Do not: the files not to touch, the refactors not to make, and the extra work that looks useful but is out of scope. Never remove, skip or weaken a test.
- Blocked: if the ticket needs a new dependency, a schema change or another file, the worker asks with `ask_planner`. Without an answer, it reports `Status: blocked`.
- Depends on: the numbers of earlier tasks, or none.
- Joins: only for a join task, the numbers of the tasks of its group.
- Base: `yes` only for a task that many later tasks build on, such as the base. The tasks after it start when it is merged, and a fix after its review reaches them before their check. Without such a line, the first task is the base.
- Acceptance tests: `yes` only for a task that writes the acceptance tests from the specification. A script checks that a plan of more than eight tasks for a goal has such a task, that it depends only on the base, and that a later task depends on it. In a plan with joins, that later task is a join.
- User documentation: `yes` for the task that writes the user documentation. A script checks that a plan of more than eight tasks for a goal has such a task.

An example of a coder ticket, here for a repository class. Copy its shape, not its content. The words in angle brackets stand for the real names of the project. A real ticket gives the real paths and the signatures in the language of the project. It also gives the exact commands of the `Checks` table and of the test tool.

```text
## Task 3: Order repository

Role: coder, size S. One class with two queries, and the pattern exists in `UserRepository`.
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

- Role: `senior`, the size of the task, and why.
- Goal and problem: what must be true at the end, and why.
- Read first: files, symbols, research notes and reference files.
- Constraints: the conventions that bind, the files that it can change, and what must not change.
- Known features: the features of the framework and the build tool that the research found for this job, with their sources.
- Acceptance criteria: numbered, in the form of the coder ticket.
- Check: one command in code marks, in the form of the coder ticket.
- Depends on: the numbers of earlier tasks, or none.
- Base: `yes` for the base task.
- Acceptance tests: `yes` for a task that writes the acceptance tests.
- User documentation: `yes` for the task that writes the user documentation.

A ticket is short enough to read in one pass. If it is longer than one page without signatures and examples, cut it.

## Never

1. Never leave a choice to the worker. A small model guesses, and a wrong guess spreads into the later tasks.
2. Never copy a schema, a package name or a build setup from the goal text without a check. The goal can hold an old guess.
3. Never let two tasks that run at the same time change the same file. The merge breaks one of them.
4. Never describe a signature in words. Write it out. The worker copies words badly.
5. Never put a contract between tasks into a source comment. The comment stays in the code after the plan is gone.
