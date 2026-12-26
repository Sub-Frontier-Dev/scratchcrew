# The plan: one task

The checklist of this goal has {LINES} lines. One coder task holds up to {MOST_LINES} checklist lines, so the goal is one part, and its plan has one task. Write the whole plan in this answer.

If notes of the research follow the goal, take their facts, files and lines as given. Read the code only for what the ticket needs beyond them, such as the exact names, a test to copy and the command that runs the tests.

Write the plan of one part in this form:

- the sections `## Specification`, `## Conventions`, `## Design`, `## Chosen values` and `## Facts to prove`,
- `## Data model` only if the change stores data,
- the one section `## Task 1`,
- then `## Open questions` and `## Risks`.

Report the whole plan after the Status line.

The ticket has all the fields of its role, as the part "The form of a ticket" of the planning method lists them. A script checks the plan. It refuses a ticket that misses one of these fields of its role, each on a line that starts with the field name and a colon:

{FIELDS}

The script also refuses a plan of more than {MOST_PLAN_LINES} lines.

If the work is larger than one task of the size {MOST_SIZE}, write each task that it needs, with its size. The script then asks you for the skeleton of a plan of several parts.
