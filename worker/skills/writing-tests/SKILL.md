---
name: writing-tests
description: Adds a small test in the style of the project that fails without the change and passes with it. Use it for a requested test, for new logic with branches, parsing, money or security, and for a bug fix.
---

# Writing tests

1. Find how the project tests: the test folder, the framework, a similar test, and the command that runs one test file. Look in the README, the build files and the CI configuration. Do not guess the command.
2. Copy the style of the nearest existing test.
3. Test behavior through the public interface: inputs and outputs, not private details.
4. Take expected values from the task, a specification or a worked example. Do not compute them with the logic under test.
5. Cover the case that matters most. Then add one edge case: empty, zero, a limit or an error. One good test beats many weak ones.
6. Show that the test can fail. Run it before the fix, or break the code for one run and then restore it. It must fail on its assertion, not on a build error.
7. Do not test a detail that changes with every edit, such as the order of columns or the number of files. Run logic that does not touch a database once. Run a test that touches the database once for each database that the project supports.
8. Run the single test. Then run the test file or the suite around it.

In the report, give each new test with its file and the command that runs it.
