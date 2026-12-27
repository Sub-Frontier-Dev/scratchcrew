# Step 1 of the plan: the skeleton

Plan in two steps. In this step, write only the skeleton of the plan, and then stop. A script measures the skeleton and sends you its numbers. You write the tickets in the next step, for the skeleton that meets its targets. Do your lookups and ask your helpers first, because the skeleton already fixes the files and the tasks.

First write the design, as the part "Design" of the planning method says: the line `Design:` and under it the lines `Precedent:`, `Shape:` and `New:`. The files and the tasks of the skeleton follow the design. The script checks the form of these lines, and it shows you the list under `New:` again. It also names each file of product code that the table of tasks creates and that no item of `New:` names.

Then count the independent parts of the change. A part is a piece of behavior with its own files. A worker can build it without a file or a contract that another part also changes.
- Count from the code and the research, not from the checklist.
- Tests, documents and checks are no parts. They belong to the part that they test or describe.
- Two pieces are one part if the second is small or follows from the first.
- A new product has many parts. A change to an existing project often has two or three, and sometimes one.

Write the line `Independent parts:` above the table of tasks. Under it, write one list item for each part: its name, a colon, and the files that it creates or changes, each in code marks. The script counts the items:
- Two parts that name the same file are not apart, so the script counts them as one.
- A part that names only tests or documents counts as none.
- Code that tests stand on, such as the setup of an environment, is work. A part that is mostly such code counts.

The size of the plan follows the number of parts. The plan has about one task for each part, and only the shared tasks that it needs:

- A base only if the parts share new names, signatures or files. If the base would hold most of the work, the change is one task, or two or three in a row.
- A join only if tasks that ran at the same time made work that must be put together.
- In a project that already has a test suite, each task writes the tests of its own change. A task for acceptance tests alone is for a new product, for criteria that no single task can test, and for each plan of more than eight tasks.
- A plan of at most eight tasks needs no task for the user documentation alone: the task that changes a behavior changes each document that its change makes wrong.
- No task that only runs what the final review runs anyway.

In an existing project, a ticket names the file whose pattern the worker follows. Write code into the plan only for a new contract that tasks share.

For a plan with many parts, cut it in this shape:
- one base that fixes everything that later tasks share,
- many small tasks that depend only on the base and test against fakes,
- beside them, one task that writes the acceptance tests from the specification,
- one task for the user documentation, beside the join and the end task,
- a join at the end, which depends on the parts and on the task of the acceptance tests, then the end task.

A spike is a short senior task that checks facts. It can also start without a dependency.

Last, write the table of tasks. It is one Markdown table with these columns, one row for each task:

{COLUMNS}

- Task: the number. Title: a few words. Role: coder, frontend or senior. Size: S, M or L, your rough estimate of the work: S for one place that follows a pattern, M for one piece of behavior in up to three files, L for work that needs judgement across several files.
- Files: each file in code marks, separated by commas.
- Checklist lines: the lines of the checklist that the task meets, such as C3, C7.
- Depends on: the numbers of the earlier tasks that this task needs, or none.

The script measures these targets:

- one task without a dependency, the base, and besides it only spikes
- a short longest chain: few tasks in a row that each wait for the one before
- a widest level with about one coder task for every few checklist lines
- coder tasks within the limits of a ticket, and no task larger than a ticket of its role
- no file in two tasks that run at the same time
- every checklist line in a task
- many tasks busy at once, as far as the independent parts allow
- at most one task for each independent part, plus a few tasks that serve all parts, such as a base, a join or a spike. The plan can have half as many of these as it has parts, and always two
- a design with a precedent in the project or `none`, a short shape, and for each new thing the quoted sentence that demands it and what the precedent does without it
- no new file of product code that the list under `New:` does not name

The tickets of the next step keep these targets. A plan that misses a target that its skeleton met is an error.

Report the design, the parts and the table after the Status line, and nothing else.
