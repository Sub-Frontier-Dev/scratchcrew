---
name: writing-tests
description: Adds a small test in the style of the project that fails without the change and passes with it. Use it for a requested test, for new logic with branches, parsing, money or security, and for a bug fix.
---

# Writing tests

1. Find how the project tests: the test folder, the framework, a similar test, and the command that runs one test file. Look in the README, the build files and the CI configuration. Do not guess the command.
2. Copy the style of the nearest existing test.
3. Test behavior through the public interface: inputs and outputs, not private details.
4. Take expected values from the task, a specification or a worked example. Do not compute them with the logic under test.
5. List the cases of each criterion before you write its test, also those that the criterion does not name. A criterion often names one case of several:
   - A limit: the value below it, the value itself and the value above it.
   - A range: a value before it, at each end, inside it and after it.
   - A list: no item, one item, several items, the same item twice, and another order.
   - A text or a message: empty, a part too few, a part too many, and an unknown kind.
   Write a test for each case whose answer could be wrong, and put cases with the same steps into one test with a table. For `an order from 50.00 on ships for free`, the cases are 49.99, 50.00, 50.01 and an order without items. If the task does not say the answer of a case, take the one that its rule implies, and name the case in the report.
6. Show that the test can fail. Run it before the fix, or break the code for one run and then restore it. It must fail on its assertion, not on a build error.
7. Do not test a detail that changes with every edit, such as the order of columns or the number of files. Run logic that does not touch a database once. Run a test that touches the database once for each database that the project supports.
8. Run the single test. Then run the test file or the suite around it.

In the report, give each new test with its file and the command that runs it.
