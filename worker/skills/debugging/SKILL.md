---
name: debugging
description: Finds the cause of a failing check, an error or wrong behavior before any fix is made. Use when a test or command fails and the cause is not obvious, or when the task is a bug report.
---

# Debugging

1. Reproduce. Find one command that shows the failure: a failing test, a small script, or a command and its output. Run it and keep the exact error. If you cannot make the failure happen, do not guess at a fix. Report what you tried.
2. Make it small. Remove inputs and steps one at a time. Keep only what the failure needs.
3. Name two or three possible causes. For each cause, write what you expect to see in its case.
4. Test one cause at a time. Read the code, run a smaller case, or add a temporary print with the prefix `DEBUG:`. Change one thing per run, and rerun only the failing case.
5. If the project has tests, turn the reproduction into a test. Run it and see it fail.
6. Fix the cause, not the symptom. If several callers share the faulty code, fix the shared code once.
7. Remove each `DEBUG:` print. Run the reproduction, the new test and the tests near the change. Check that the output comes from this run, not from an old build or a cache.

In the report, name the cause with file:line and the evidence that proves it.
