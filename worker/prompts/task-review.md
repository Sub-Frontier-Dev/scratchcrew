<!-- The task of a task-reviewer. app/crates/worker/src/review_task.rs fills it, for the review loop of
scratchcrew delegate and for scratchcrew run. Each part starts with a comment line that names it, and only the
parts that apply are used. -->
<!-- part intro -->
# Review of one task

A worker did the task below. Its change is the last commit of your copy: `git diff HEAD~1`. Review the change against the task and its acceptance criteria. The report of the worker comes after the task. A claim in the report is not proof.

<!-- part merged -->
The change is merged already, and other tasks may build on it.

<!-- part scope -->
Review only this change.

<!-- part others -->
Other tasks build other parts of the application at the same time, and those parts may not exist yet. Do not judge or test them.

<!-- part method -->
You read and reason. Use commands only to read, such as `git diff` or `grep`. Do not build, do not run tests, and do not start the application. The worker ran its tests, and the check of the task runs them too. If the harness ran the check, its result is at the end of this task.

Your main question is: do the tests of the change prove its acceptance criteria? Take each criterion in turn:
1. Find the test that proves it. If there is none, write a `must fix` of its own that names the criterion. This holds also when its evidence line says `not verified`, and when another finding names the same code. Then go on to the next criterion.
2. Read the test, and ask if it would fail if the behavior were wrong. If it would not, write a `must fix`.
   - Answer by reading: the test fails on the code of before the change if it asserts the value that the change fixes, with an input that reaches the changed line. Do not trace the old code or a run of the test by hand.
   - If reading cannot tell, write a `should fix` that names the test and why reading cannot tell.
3. Try the inputs of rule 12 of the standards, the inputs that break code often, against the code and against the tests. One input that fails is a finding for its kind. Then go on to the next kind.

A task with the line `User documentation: yes` writes a document and no test. Judge the document against the files that it describes: each setting, each default and each command of the document is in the code, the configuration or a script of the repository, as the document gives it. A difference is a `must fix`.

<!-- part chain -->
Other tasks or the end of the run wait for this review, so keep it short. Check the change against the task, its acceptance criteria, and the names, signatures, files and settings that later tasks use.
- A `must fix` is a fault that breaks the task, a later task, the build or a test. A criterion that no test proves is a `must fix` too.
- Give each other point as a `should fix` in one line.
- If you find only `should fix` points, the worker fixes them and no second review follows. So name each one exactly.

<!-- part join -->
## The group that this task joins

This task joins the tasks {TASKS} of the plan. `git diff {BASE} HEAD` shows their changes and this one together. The changes of other tasks that were merged in that time can show up too. Each task of the group had its own review, so do not review each part again. Look for problems between the parts, and give each one as a finding:
- the same code written twice,
- a call that does not match a signature,
- a name, a format or a setting that differs between parts,
- two parts that disagree about behavior.

<!-- part fixes -->
Look at the change of this task itself, which `git diff HEAD~1` shows. Each of these is a `must fix`, unless the ticket asks for it:
- a new feature, such as a new endpoint, command or setting,
- a fix that removes, skips or weakens a test,
- a changed input or expected output of an acceptance scenario, if you cannot quote the sentence of the specification that says so.

<!-- part checklist -->
## Lines of the checklist of this task

The task names these lines of the checklist. Check that the change meets each one, with a quote. Read the sentence of the specification that each line rests on. A part of that sentence that this task should meet and does not is a `must fix`, also when the acceptance criteria of the task leave it out. If another task of the plan meets that part, name that task.

{LINES}

<!-- part earlier -->
## Findings of the earlier review

The worker got these findings and changed its work. Check each one first.

{EARLIER}

<!-- part answers -->
## Answers of the planner

{ANSWERS}

<!-- part task -->
## The task of the worker

{TASK}

## The report of the worker

{REPORT}

<!-- part check -->
## The check of the harness

After the work, the harness ran this command on the change: {COMMAND}. {END} The end of its output:

```
{OUTPUT}
```
<!-- part check-passed -->
It passed. This output is the proof that the command ran and passed, so do not ask the worker to show it again.
<!-- part check-failed -->
It failed with exit status {STATUS}. A failed test or a failed build of the change is a `must fix`.
<!-- part check-timed-out -->
It ran longer than {MINUTES} minutes, so the harness stopped it. Its output shows how far it came.
<!-- part check-no-verdict -->
It could not run to its end because of the computer, so it says nothing about the code.
