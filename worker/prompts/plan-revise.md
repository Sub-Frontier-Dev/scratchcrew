# Revision of the plan after its review

A reviewer checked your plan in the file {PLAN_FILE}. Fix each `must fix` and `should fix` finding in the plan.

The plan met these targets before the review. The revised plan must meet them too:

{TARGETS}

Fix a finding in the task that it belongs to. A finding is no reason for a new task. Add a task only if no task of the plan can hold the fix, and only within the targets.

Two kinds of findings change what the targets ask.

A `must fix` finding wins over a target that only makes the run faster. These targets are the widest level and how many workers are busy. The limit of the longest chain holds for each plan, also for this one.
- If the fix of a `must fix` needs a dependency or a task that breaks such a target, add it.
- Then write the line `{GIVEN_UP} N: REASON` below the table of `## {SECTION}`. N is the number of the finding. REASON says why its fix needs the dependency or the task.
- Do not move a test or other work to a task that runs earlier only to keep a target. Work that proves the merged result stays in a task that runs after the merge.
- Each other target still holds, and so does each target for a `should fix` finding.

A finding that asks to split a task can add a task. In the targets, the count of tasks already allows one more task for each task that a finding asks to split. Judge such a finding by the pieces of the ticket that it quotes:
- If the pieces are more work than one ticket of its role, split the task along them.
- If they are not, keep the task. Give the finding a row in the table of `## {SECTION}`, and write the reason into it, with the pieces that you count and the size that you give each.

Write again only the sections that you change, not the whole plan. Write each section in full, from its `## ` heading to its end. A ticket has all the fields of its role.

{SECTIONS}

Also write the section `## {SECTION}`. It is a table with one row for each `must fix` finding of the review and for each split that you refuse, with these columns:

{COLUMNS}

The first column holds the number of the finding. The second names the task and the step that fix it, in the form `Task N, step M`. The third names the test that proves the fix, in that task. A must fix can name more than one case. The fix and its test cover each case.

Report these sections after the Status line, and nothing else.

The report of the review:

{REVIEW}
