<!-- The sentences of the plan check, of the measures of a skeleton and of the notes below a plan. A planner
reads them as the corrections of its plan, and the orchestrator reads them in the output of `scratchcrew plan check`.
Each part starts with a comment line that names it, and takes the values in braces. User: the crate
scratchcrew-plan (app/crates/plan/src/texts.rs). -->
<!-- part check-a-script-found-these -->
A script found these in the form of the plan.
<!-- part check-the-plan-has-task-n -->
The plan has `## Task N` headings only inside a code block (```). Write the plan as plain Markdown, without a code block around it.
<!-- part check-the-plan-has-no-section -->
The plan has no section `## Task N`.
<!-- part check-task-two-sections-have-this -->
Task {N}: two sections have this number.
<!-- part check-the-plan-has-lines-and -->
The plan has {LINES} lines, and a plan has at most {MOST_PLAN_LINES} lines. Split the work into iterations: plan a first part of the goal that works on its own, run it, and plan the rest after it. Or split it into plans of their own that run one after another.
<!-- part check-no-task-has-the-line -->
No task has the line `Base: yes`. Mark the base, the early task that writes what all later tasks share, with that line, as the planning method says.
<!-- part check-the-plan-has-tasks-and -->
The plan has {VALUE} tasks, and a plan for a goal of one part has one task: the whole change with its tests and the documents that it changes.
<!-- part check-the-section-has-no-table -->
The section `## {CONVENTIONS}` has no table `{SERVICES}`. List each call of the product to another service: the method and the path, the headers with the way it authenticates, and each field of the answer that the plan reads, each with the file and line of the source of that service at the target version. Write `{SERVICES}: none` if the product calls no other service.
<!-- part check-the-section-has-no-line -->
The section `## {DATA_MODEL}` has no line `Identity:`. For each table, name what makes one row one thing: the values that all rows of the same thing share, and each event that starts a new row, with the sentence of the specification that it rests on. Write `Identity: none` if the work stores no rows.
<!-- part check-its-list-cases-misses -->
Its list `Cases:` misses: {MISSING}.
<!-- part check-it-has-no-list-cases -->
It has no list `Cases:`.
<!-- part check-the-section-does-not-name -->
The section `## {DATA_MODEL}` does not name the cases of rule 12 of the standards. {WHAT} Below the line `Identity:` of each table, write a list `Cases:` with one line for each input: {CASES}. Each line says what the product does in that case and which task tests it, or `none` with the reason.
<!-- part check-the-revision-changed-the-case -->
The revision changed the case `{NAME}` for a finding of the review. It was: "{LINE}". It is now: "{L}". Check the new rule against the specification.
<!-- part check-it-is-now -->
It is now: "{_}".
<!-- part check-the-revision-changed-the-case-2 -->
The revision changed the case `{NAME}` of the data model, and no finding of the review asks for it. It was: "{LINE}". {IS} Keep the line as it was. If a finding of the review asks for the change, name it in the new line, as (finding N).
<!-- part check-the-work-of-task -->
the work of task {NAMED}
<!-- part check-task-reads-which-only-task -->
Task {NUMBER} reads {WHAT}, which only task {NAMES} writes, and task {NUMBER} does not depend on it. It does not exist when its worker starts. Add the task to `Depends on`, or let the ticket use a fake of it.
<!-- part check-the-plan-has-no-section-2 -->
The plan has no section `## {SPECIFICATION}` that names a file in code marks. Name each file of the specification there, with its path in the repository or in the folder of the goal, such as `docs/spec.md`. Every task gets the section `## {SPECIFICATION}`, so that its worker can read the part of the specification that its task touches.
<!-- part check-the-plan-has-no-task -->
The plan has no task with the line `Acceptance tests: yes`. Add one, as the planning method says: it depends only on the base, its worker writes acceptance tests from the specification alone, apart from the unit tests, and the join depends on it and runs them, or the end task of a plan without a join.
<!-- part check-task-has-the-line-acceptance -->
Task {NUMBER} has the line `Acceptance tests: yes`, but it depends on task {OTHER}. It depends only on the base, so that its tests come from the specification and not from an implementation.
<!-- part check-no-task-depends-on-task -->
No task depends on task {NUMBER}, so nothing runs its acceptance tests. Let the join depend on it and run them in its `Check`, or the end task of a plan without a join.
<!-- part check-no-join-depends-on-task -->
No join depends on task {NUMBER}, so its acceptance tests run for the first time in a task that cannot fix a scenario. Let the last join depend on it and on every part that the scenarios use, directly or through an earlier join, and run the acceptance tests in its `Check`.
<!-- part check-the-plan-has-no-task-2 -->
The plan has no task with the line `User documentation: yes`. Add one, as the planning method says: beside the end task, its worker writes the document that a user reads first, with each setting and the commands that start each thing that ships.
<!-- part check-target-given-up -->
The revision gives up a target that the plan met before its review, for must fix {N}: {TEXT}
<!-- part check-must-fix-of-the-plan -->
Must fix {N} of the plan review has no row in `## {REVIEW_FINDINGS}`. Add a row: the finding, the task and step that fix it, and the test that proves the fix.
<!-- part check-must-fix-of-the-plan-2 -->
Must fix {N} of the plan review: the row names no task of this plan. Name it as `Task N, step M`.
<!-- part check-must-fix-of-the-plan-3 -->
Must fix {N} of the plan review: the row names no test. Name the test that proves the fix, in the task that fixes it.
<!-- part check-task-no-role-line-with -->
Task {N}: no `Role:` line with {ROLES}.
<!-- part check-task-no-field-which-a -->
Task {N}: no `{NAME}:` field, which a {WHO} ticket needs.
<!-- part check-task-depends-on-names-task -->
Task {N}: `Depends on` names task {D}, which does not exist.
<!-- part check-task-depends-on-names-task-2 -->
Task {N}: `Depends on` names task {D}, which is not an earlier task.
<!-- part check-task-joins-names-task-which -->
Task {N}: `Joins` names task {D}, which its `Depends on` does not name.
<!-- part check-task-the-acceptance-criteria-are -->
Task {N}: the acceptance criteria are not numbered.
<!-- part check-task-changes-files-a-coder -->
Task {N}: changes {FILES} files. A coder ticket changes at most {MOST_CODER_FILES}.
<!-- part check-task-has-steps-a-coder -->
Task {N}: has {STEPS} steps. A coder ticket has at most {MOST_STEPS}.
<!-- part check-task-a-senior-ticket-that -->
Task {N}: a senior ticket that changes {FILES} files. Give its parts to coders, or cut it into a base and a spike.
<!-- part check-task-the-size-a-ticket -->
Task {N}: the size {SIZE}. A {ROLE} ticket has at most the size {SIZE2}. Cut it.
<!-- part check-task-no-check-line-with -->
Task {N}: no `Check:` line with a command in code marks, so `scratchcrew run` merges it on the report alone.
<!-- part check-task-the-check-has-a -->
Task {N}: the check {COMMAND} has a fallback after `||` that always succeeds, so it passes also when the command before it fails. Let each command that proves the behavior fail when the behavior is wrong.
<!-- part check-task-the-check-passes-only -->
Task {N}: the check {COMMAND} passes only while a text is absent. It also fails on a comment, a test or a default that the specification asks for, and the worker cannot change it. Check the behavior, or name the one file and the line.
<!-- part check-task-the-command-of-the -->
Task {NUMBER}: the command of the line "Check: {LINE}" {UNCLEAR_MARKS}
<!-- part check-task-it-changes-outside-the -->
Task {N}: it changes `{FILES}`, outside the repository. A worker changes only the files of its work tree, and later tasks get only what is merged. Name each file by its path relative to the root of the repository, also a file of notes.
<!-- part check-task-its-check-only-looks -->
Task {NUMBER}: its check only looks at files that the task writes, so it passes for any text there and proves no behavior. Let the check run a test or a script that shows the behavior.
<!-- part check-the-check-names-outside-the -->
the check names `{PATHS}`, outside the repository. The check runs in the work tree of the task, inside the sandbox, where the home folder is hidden. Name each file by its path relative to the root of the repository.
<!-- part check-the-longest-chain-of-depends -->
The longest chain of `Depends on` has {CHAIN} of {VALUE} tasks: {NAMES}. At most {WIDTH} tasks can run at the same time. Make it at most {LIMIT} long, so that most tasks run at the same time. Put the names, signatures, files and settings that later tasks share into one early task. Then each later task depends only on that task and on what it really reads. Remove each edge that is not real.
<!-- part check-tasks-and-can-run-at -->
Tasks {A} and {B} can run at the same time, and both change `{FILE}`. Give the file to one of them, or let the later task depend on the earlier one.
<!-- part check-tasks-in-levels-of-tasks -->
{VALUE} tasks in {COUNTS} levels of {COUNTS2} tasks. Roles: {ROLES}. The longest chain: tasks {_}. On average {CHAIN} workers are busy.
<!-- part check-the-plan-has-no-section-3 -->
The plan has no section `## {VALUES}`. List each value that the plan chooses and the specification does not set, such as a threshold, a limit or a default, with the tasks that use it and the line it rests on. Write `none` if there is none.
<!-- part check-checklist-line-is-named-nowhere -->
Checklist line {LINE} is named nowhere in the plan.
<!-- part design-the-design-has-no-line -->
the design has no line `{PRECEDENT}:`
<!-- part design-names-no-file-of-the -->
`{PRECEDENT}:` names no file of the project in code marks, and does not say `{NONE}`
<!-- part design-the-design-has-no-line-2 -->
the design has no line `{SHAPE}:` with the change in a few sentences
<!-- part design-has-words-and-a-design -->
`{SHAPE}:` has {WORDS} words, and a design says its shape in at most {MOST_SHAPE_WORDS}
<!-- part design-the-design-has-no-line-3 -->
the design has no line `{NEW}:`
<!-- part design-lists-nothing-below-it-and -->
`{NEW}:` lists nothing below it, and does not say `{NONE}`
<!-- part design-under-quotes-no-sentence-of -->
`{NAME}` under `{NEW}:` quotes no sentence of the specification that demands it
<!-- part design-under-quotes-words-quote-the -->
`{NAME}` under `{NEW}:` quotes {WORDS} words: quote the one sentence that demands it, in at most {MOST_WORDS} words
<!-- part design-under-does-not-say-after -->
`{NAME}` under `{NEW}:` does not say after `{WITHOUT}` how the shape of the precedent meets that sentence without it, and what is lost
<!-- part design-a-precedent-in-the-project -->
a precedent in the project or `none`, the shape, and for each new thing the quoted sentence that demands it and what the precedent does without it
<!-- part design-design-new-beside-it -->
design {AFTER}, new beside it: {NEW}
<!-- part design-none-an-item-of-names -->
none: an item of `{NEW}:` names each one, with the sentence that demands it and its `{WITHOUT}`, or the change does without the file
<!-- part design-new-files-of-product-code -->
new files of product code that no item of `{NEW}:` names: {WHAT}
<!-- part design-no-lines-above-the-parts -->
no lines `{SECTION}:` above the parts
<!-- part design-and-as-the-planning-method -->
`{PRECEDENT}:`, `{SHAPE}:` and `{NEW}:`, as the planning method says
<!-- part design-the-plan-has-no-section -->
The plan has no section `## {SECTION}`. Name the precedent in the project that the change follows, the shape of the change, and each new thing beside the precedent with the quoted sentence of the specification that demands it.
<!-- part skeleton-one-part-the-checklist-has -->
one part: the checklist has {LINES} lines, and one coder task holds up to {MOST}. One step of the planner wrote a plan of one task.
<!-- part skeleton-several-parts-the-checklist-names -->
several parts: the checklist names no line, so it does not show the size of the goal. The planner wrote the skeleton first.
<!-- part skeleton-several-parts-the-checklist-has -->
several parts: the checklist has {LINES} lines, more than the {MOST} of one coder task. The planner wrote the skeleton first.
<!-- part skeleton-several-parts-the-checklist-has-2 -->
several parts: the checklist has {LINES} lines, which one coder task holds, but the plan of one task did not fit: {WHY}. The planner then wrote the skeleton.
<!-- part skeleton-it-has-tasks -->
it has {VALUE} tasks
<!-- part skeleton-task-is-not-in-the -->
task {NUMBER} is not in the skeleton
<!-- part skeleton-task-now-depends-on-which -->
task {NUMBER} now depends on {ADDED}, which the skeleton did not have
<!-- part skeleton-task-lost-which-the-skeleton -->
task {NUMBER} lost {LOST}, which the skeleton gave it
<!-- part skeleton-of-task -->
{L} (of task {N})
<!-- part skeleton-task-took-which-the-skeleton -->
task {NUMBER} took {TOOK}, which the skeleton gave no line to it
<!-- part skeleton-task-now-changes-which-the -->
task {NUMBER} now changes {FILES}, which the skeleton did not give it
<!-- part skeleton-task-of-the-skeleton-is -->
task {NUMBER} of the skeleton is missing
<!-- part skeleton-and-share -->
{EARLIER} and {LATER} share `{FILE}`
<!-- part skeleton-no-table-of-tasks -->
no table of tasks
<!-- part skeleton-one-row-for-each-task -->
one row for each task
<!-- part skeleton-tasks-on-a-longest-chain -->
{ROWS} tasks on a longest chain of {CHAIN}, so {BUSY} workers are busy on average
<!-- part skeleton-rows-without-a-size-of -->
rows without a size of S, M or L: {NO_SIZE}; rows without a role: {NO_ROLE}
<!-- part skeleton-tasks-without-a-dependency -->
tasks without a dependency: {ROOTS}
<!-- part skeleton-one-base-and-besides-it -->
one base, and besides it only spikes of a senior of at most the size {SPIKE_SIZE}
<!-- part skeleton-longest-chain-tasks-each-of -->
longest chain: {CHAIN} tasks, each of which waits for the one before: {CHAIN2}
<!-- part skeleton-at-most-tasks -->
at most {MOST_CHAIN} tasks
<!-- part skeleton-widest-level-tasks-levels -->
widest level: {WIDTH} tasks (levels {LEVELS})
<!-- part skeleton-at-least-one-coder-task -->
at least {WANT_WIDTH}, one coder task for every {MOST_LINES} checklist lines
<!-- part skeleton-coder-tasks-senior-tasks -->
coder tasks: {CODERS}, senior tasks: {SENIORS}
<!-- part skeleton-at-least-coder-tasks-at -->
at least {WANT_CODERS} coder tasks, at most {MOST_SENIORS} senior tasks
<!-- part skeleton-tasks-and -->
tasks {A} and {B}: {F}
<!-- part skeleton-coder-tasks-with-more-than -->
coder tasks with more than {MOST_CODER_FILES} files: {BIG}
<!-- part skeleton-coder-tasks-with-more-than-2 -->
coder tasks with more than {MOST_LINES} checklist lines: {HEAVY}
<!-- part skeleton-tasks-that-can-run-at -->
tasks that can run at the same time and change the same file: {CLASHES}
<!-- part skeleton-checklist-lines-in-no-task -->
checklist lines in no task: {UNCOVERED}
<!-- part skeleton-tasks-larger-than-a-ticket -->
tasks larger than a ticket of their role: {LARGE}
<!-- part skeleton-none-a-senior-task-has -->
none: a senior task has at most the size {SIZE}, another task at most {SIZE2}. Cut a larger task, or give it to a senior
<!-- part skeleton-and-more-for-the-tasks -->
, and {SPLITS} more for the tasks that a review asked to split
<!-- part skeleton-so-they-count-as-one -->
({JOINED}, so they count as one)
<!-- part skeleton-hold-only-tests-or-documents -->
({PROOFS} hold only tests or documents, which belong to the part that they prove, so they count as none)
<!-- part skeleton-tasks-for-independent-parts -->
tasks: {TASKS}, for {COUNT} independent parts{JOINED}{PROOFS}
<!-- part skeleton-at-most-one-task-for -->
at most {MOST}: one task for each part, and at most {SHARED} that serve all parts{SPLIT}
<!-- part skeleton-target -->
- {MET}: {WHAT} (target: {TARGET})
<!-- part head-lines-before-the-first-heading -->
The text before the first `## ` heading (lines: {LINES}) was in no section, so no worker would get it, and the script took it out of the plan. It starts with "{FIRST}". If the plan needs it, it belongs in a section.
<!-- part head-ticket-in-a-code-block -->
Task {NUMBER}: its heading was inside a code block before the first `## ` heading, so the script took the ticket out of the plan. Write the ticket again in full. Give each code block a line of three backticks at its start and at its end.
<!-- part splice-task-in-the-plan-in -->
- Task {NUMBER}: `{OLD}` in the plan, `{NEW}` in the answer
<!-- part splice-task-which-is-still-task -->
- Task {NUMBER}: `{TITLE}`, which is still task {FROM} of the plan
