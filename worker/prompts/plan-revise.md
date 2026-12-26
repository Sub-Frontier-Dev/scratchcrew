# Revision of the plan after its review

A reviewer checked your plan in the file {PLAN_FILE}. Fix each `must fix` and `should fix` finding in the plan.

The plan met these targets before the review, and the revised plan must meet them too:

{TARGETS}

Fix a finding in the task that it belongs to. A finding is no reason for a new task. Add a task only if no task of the plan can hold the fix, and only within the targets.

The one exception is a finding that asks to split a task. In the targets, the count of tasks already allows one more task for each task that a finding asks to split. Judge such a finding by the pieces of the ticket that it quotes:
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
