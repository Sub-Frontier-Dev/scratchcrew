# Step 1 of the plan: the skeleton

Plan in two steps. In this step, write only the skeleton of the plan, and then stop. A script measures the skeleton and sends you its numbers. You write the tickets in the next step, for the skeleton that meets its targets. Do your lookups and ask your helpers first, as usual, because the skeleton already fixes the files and the tasks.

The skeleton is one Markdown table with these columns, one row for each task:

{COLUMNS}

- Task: the number. Title: a few words. Role: coder, frontend or senior. Minutes: your timebox.
- Files: each file in code marks, separated by commas.
- Checklist lines: the lines of the checklist that the task meets, such as C3, C7.
- Depends on: the numbers of the earlier tasks that this task needs, or none.

Cut it as the planning method says: one base that fixes everything that later tasks share, many small tasks that depend only on the base and test against fakes, one task beside them that writes the acceptance tests from the specification, and a join at the end, which the end task follows. After the end task comes one task for the user documentation. A spike, a short senior task that checks facts, can also start without a dependency. The script measures these targets:

- one base, and besides it only spikes
- a short longest path by your minutes
- a widest level with about one coder task for every few checklist lines
- coder tasks within the limits of a ticket
- no file in two tasks that run at the same time
- every checklist line in a task
- many tasks busy at once

Report the table after the Status line, and nothing else.
