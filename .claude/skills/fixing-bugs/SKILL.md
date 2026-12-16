---
name: fixing-bugs
description: Fixes the mechanism behind a bug, not the one case that showed it. Root cause first, then the class of failures, then one fix in the home of the rule, then a test of the whole class. Use for a bug from a test, a review, a user report or a run of the harness.
---

# Fixing a bug

A run shows one case. The bug is a class of cases. A fix for the one case leaves the rest of the class open, and the next run shows the next member. Then the code collects one patch for each member. This skill stops that.

## 1. Reproduce

Find one command that shows the failure: a unit test, a run of a script in `worker/tests` with the fake model, or a command and its output. Keep the exact output. For a bug from a run, take the input from the data of the run: the report, the task file or the session. `.claude/skills/analyzing-runs/SKILL.md` says where they are. If you cannot reproduce the failure, do not fix it. Report what you tried.

## 2. Find the root cause

The root cause is the code or the design that allowed the failure. The line where the error shows is often only the place where it surfaced. Ask these questions:

- Which rule decided wrong? Where does that rule live? Does it live in more than one place?
- Does the code read structured data as text, such as JSON with grep or Markdown with a regular expression?
- Does the code guess at a format that another part writes? Can that part give a typed result?
- Does a default hide the failure, such as an unknown value that counts as success?
- Is the rule a list of the bad cases, so that each case that the list does not name passes?
- Does the code check a name, while the program uses another object, such as the target of a link?
- Does the code find a thing by a guess, such as a process by its command line, where it can record an id?
- Does a function both decide and act, so that no unit test reaches the decision?

Look at the history of the function: `git log -L :<function>:<file>` or `git log -p -S'<name>'`. If it got a fix in recent commits, the mechanism is wrong. Then use fix 1 of step 4, not a further fix.

Write the cause down with file and line, and with the evidence.

## 3. Name the class

Write one sentence: "every input that ... fails". Then list at least three members of the class: the observed case and two others that you construct. Look for other members in these places: quotes and escapes, the order of fields, a missing field and an empty value. Also look at text that is not ASCII, a link, a relative path, two workers at the same time and a restart. Then look at a missing setting and its default, and an unknown key or name. Look at a second instance of the same kind inside the first, and a lock that another job holds. Tests that pass often never reach these members.

## 4. Choose the fix

Take the first of these that works:

1. Remove the cause. Delete the second copy of a rule. Replace text parsing by a typed result. Replace a string by an enum. Change the data flow so that the bad state cannot exist.
2. Fix the shared code once, in the home of the rule. If the rule lives in shell, move it into `scratchcrew` first. `.claude/skills/harness-change/SKILL.md` gives the method.
3. Make the rule fail safe for the whole class. An unknown value leads to the safe state, and the code says so in its output. Examples of a safe state are "not done" or "needs a fix".
4. Add a guard for the whole class at the border where the data comes in.

A fix for the one case is not on this list. Such a fix names a value that you saw: a path, a tool name, a phrase of a model, a field of one plan, a run number. Or it adds a branch, a retry or a prompt sentence for one failure. If your fix looks like that, go back to step 2.

A fix removes code before it adds code. If your fix only adds lines, check step 1 again.

## 5. Test the class

Write the test before the fix, and see it fail on its assertion. The logic of the bug can sit in a function that also reads files, starts processes or awaits. In that case, move the decision into a pure function first, so that the test reaches it without real processes. The rust skill shows the form. One table of cases holds the observed case and the other members from step 3. Put it next to the code that owns the rule. A rule in `app` gets a Rust unit test. A behavior of the loop of a worker gets a fake-model case in `worker/tests`. Then run the fix, the new test and the tests around it.

## 6. Check the neighbors

Search for the same pattern in other places: the same regular expression, the same field name, the same kind of guess. Each other place with the same cause is part of this bug. Fix it in the same change, or name it in your report.

The report names one place. Other places ask the same question, for example each caller of a predicate. Find each caller of the function that you fixed and of its siblings. A fix for one caller leaves the class open in the others.

## 7. Write it down

The commit message names the cause, the class and the test. The code comment, if one is needed, says why the code is as it is. It does not tell the story of the bug.

## Patterns

These patterns show the difference between a fix for the case and a fix for the class.

| Failure | Fix for the case | Fix for the class |
|---|---|---|
| A parser of reports reads "not done" as done | Add "not done" to a list of words to skip | Read the Status line into an enum by its first word. Any other word is "unknown", and "unknown" never counts as done. Test the variants that models write. |
| A path check misses a path in quotes, then a path with a dot at its end | Change the regular expression twice | One function decides visibility for real paths, and every user calls it. Test links, `~`, relative paths, the home folder itself and a folder that holds it. |
| A worker calls a tool by a wrong name | A prompt sentence with the right name of that tool | The answer of the harness to any unknown name lists the real tool names. |
| A model writes a field of a plan in another form | Accept that one form in one of two parsers | One parser of plans, with a table of real variants in its tests. Every user reads its result. |
| A setting has a wrong default on one computer | Change the default to fit that computer | Find why the default is wrong for a class of computers. Setup for one computer goes into its own repository. |
| A guard of tool calls misses a path under a key that it does not know | Add that key to the list of path keys | Each string is a path unless its key names a text. The rule lives in `scratchcrew`, and the hook keeps no list. Test unknown keys, a file URI and a call nested too deep. |
| A cleaner removes a folder that a job still uses | Skip that one folder | One type names each folder and its lock. The cleaner takes the lock of the folder, no code deletes a lock file, and the test holds the lock with a second handle. |
| A tool acts on the wrong process of a worker | Pick another process from the list | At the start of the process, record its pid and its start time. A walk of the tree stops at a nested worker. Test a tree with a wrapper, a command and a nested worker. |
| Two lists of one thing disagree | Add the missing entry to one list | Keep one list in `scratchcrew`. The other user asks `scratchcrew` for it. |
