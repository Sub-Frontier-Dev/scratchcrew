# Step 2 of the plan: the tickets

The script measured your skeleton:

{MEASURES}

Now write the full plan for this skeleton, in this form:

- the sections `## Specification`, `## Conventions`, `## Design` with the lines of your skeleton, `## Data model` if the work stores data, `## Chosen values` and `## Facts to prove`,
- one `## Task N` section for each row of the table, with the same number, role, files, checklist lines and dependencies,
- then `## Open questions` and `## Risks`.

Report the whole plan after the Status line.

Each ticket has all the fields of its role, as the part "The form of a ticket" of the planning method lists them. A script checks the plan. It refuses a ticket that misses one of these fields of its role, each on a line that starts with the field name and a colon:

{FIELDS}

The script also refuses a plan of more than {MOST_PLAN_LINES} lines.
