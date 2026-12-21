# Revision of the plan after its review

A reviewer checked your plan in the file {PLAN_FILE}. Its report is below. Fix each `must fix` and `should fix` finding in the plan.

The plan met these targets before the review, and the revised plan must meet them too:

{TARGETS}

Fix a finding in the task that it belongs to. A finding is no reason for a new task: add a task only if no task of the plan can hold the fix, and only within the targets. The one exception is a finding that asks to split a task: the target of the tasks above already counts one more task for each such task. Split it only if you agree that it holds more work than its timebox, and say so in the row of the finding if you do not.

Write again only the sections that you change, not the whole plan. Write each section in full, from its `## ` heading to its end. A ticket has all the fields of its role.

{SECTIONS}

Also write the section `## {SECTION}`. It is a table with one row for each `must fix` finding of the review, with these columns:

{COLUMNS}

The first column holds the number of the finding. The second names the task and the step that fix it, in the form `Task N, step M`. The third names the test that proves the fix, in that task. A must fix can name more than one case. The fix and its test cover each case.

Report these sections after the Status line, and nothing else.

The report of the review:

{REVIEW}
