<!-- The step in which the planner writes the fix tasks for a review report that is too large for one worker
(app/crates/planning/src/plan_fixes.rs). {CHECK} is the command that proves the whole work. The other parts
are errors of the check of this plan. -->
<!-- part step -->
# The plan of the fix tasks

Your task is the review report at the end. Turn its findings into fix tasks, by the rules for a plan from a review report. The work that the review read is in the repository, and each fix task starts from it.

Write the plan in this form:

- The sections `## Specification` and `## Conventions`. If the plan of the whole work stands before this task, take from its two sections what the fix tasks need.
- The sections `## Design`, `## Data model`, `## Chosen values` and `## Facts to prove` only if a fix task rests on them.
- One section `## Task N: title` for each fix task.
- Then `## Open questions` and `## Risks`.

A plan of fix tasks needs no base, no task for acceptance tests and no task for user documentation. Add such a task only if a finding asks for its work.

Report the whole plan after the Status line.

A script checks the plan. It refuses a ticket that misses one of these fields of its role, each on a line that starts with the field name and a colon:

{FIELDS}

This command proves the whole work: {CHECK}

The last task of the plan, the one with the highest number, runs this command after its own check. Its `Check` is `( OWN CHECK ) && ( THIS COMMAND )`, or this command alone if the task needs no check of its own. Its `Depends on` names each other task. So the command runs on the work with every fix. The script refuses a plan whose last task does not do this.

## The review report

{REPORT}
<!-- part last-task-check -->
Task {N} is the last task, but its `Check` does not end with the command that proves the whole work: {CHECK}. Write its `Check` as `( OWN CHECK ) && ( THAT COMMAND )`, or as that command alone.
<!-- part last-task-depends -->
Task {N} is the last task, but it does not depend on these tasks: {MISSING}. Its check would prove the work without their fixes. Add them to its `Depends on`.
