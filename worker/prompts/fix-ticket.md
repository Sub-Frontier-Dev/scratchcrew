<!-- The plan of one task that scratchcrew plan fixes writes (app/crates/planning/src/plan_fixes.rs). The part ticket is
the plan. Its line {READ} is the part read-plan for the work of a plan, or the part read for work
without a plan. -->
<!-- part ticket -->
# Plan

{SHARED}## Task 1: Fix the findings of the review

Role: senior, about {MINUTES} minutes. The findings are few, so one session fixes them, and no planner cuts them into tasks.
Goal and problem: A review of the merged work found faults. At the end, each `must fix` and each `should fix` finding of `{REPORT}` is fixed.
{READ}
Constraints: Change only what a finding names and what its fix needs. Keep the design and the conventions of the work. Prefer a fix that removes or replaces code over a fix that adds a guard or a new mechanism. Leave each `nit` and `consider` finding as it is, and list it in your report. If a finding is wrong, do not change the code for it, and say in your report why it is wrong.
Acceptance criteria:
1. Each `must fix` and each `should fix` finding of the report is fixed, or the report of this task says why the finding is wrong.
2. For each finding about behavior, a test fails before the fix and passes after it.
Check: {CHECK}
Depends on: none
<!-- part read-plan -->
Read first: `{REPORT}`, the plan `{PLAN}`, and the files that the findings name: {FILES}
<!-- part read -->
Read first: `{REPORT}` and the files that the findings name: {FILES}
