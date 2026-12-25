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
You read and reason. Use commands only to read, such as `git diff` or `grep`. Do not build, do not run tests, and do not start the application. The worker ran its tests, and the check of the task runs them too.

Your main question is: do the tests of the change prove its acceptance criteria?
1. For each criterion, find the test that proves it, and read it.
2. Ask if the test would fail if the behavior were wrong. If it would not, or if there is no test, write a `must fix`.
3. Try the inputs of rule 12 of the standards against the code and against the tests, as the step Correctness of the review method says.

<!-- part chain -->
Other tasks or the end of the run wait for this review, so keep it short. Check the change against the task, its acceptance criteria, and the names, signatures, files and settings that later tasks use. A `must fix` is a fault that breaks the task, a later task, the build or a test. A criterion that no test proves is a `must fix` too. Give each other point as a `should fix` in one line. If you find only `should fix` points, the worker fixes them and no second review follows, so name each one exactly.

<!-- part join -->
## The group that this task joins

This task joins the tasks {TASKS} of the plan. Their changes and this one together: `git diff {BASE} HEAD`. The changes of other tasks that were merged in that time can show up too. Each task of the group had its own review, so do not review each part again. Look for problems between the parts: the same code written twice, a call that does not match a signature, a name, a format or a setting that differs between parts, and two parts that disagree about behavior. Give each such problem as a finding.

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

After the work, the harness ran this command on the change, and it passed: {COMMAND}. The end of its output:

```
{OUTPUT}
```

This output is the proof that the command ran and passed. Do not ask the worker to show it again.
