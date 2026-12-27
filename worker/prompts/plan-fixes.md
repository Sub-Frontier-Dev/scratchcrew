<!-- The step in which the planner writes the fix tasks for a review report that is too large for one worker
(app/crates/planning/src/plan_fixes.rs). The part step is the task. Its {PROOF} is the part proof if
the caller gave the command that proves the work, or empty. -->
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

{PROOF}

## The review report

{REPORT}
<!-- part proof -->
This command proves the whole work. The last task runs it in its `Check`: {CHECK}
