<!-- The rest of the standards: roles that plan, review or work without exact steps. A coder gets what applies of
these rules through the ticket. The rules 9 and 12 are cited by number in other texts and in app/crates/plan/src/plan_check. -->
## Standards of the plan and the checks

These rules go on from the standards of the code.

9. Each changed file passes the linters and checkers that exist for its kind. The lint configuration of the project comes first. Some file kinds have no lint configuration in the project, such as CI workflows, container files or shell scripts. For them, use a common checker of that kind if one is installed. Never write a linter of your own.
10. Keep data normalized. A value that repeats in every row goes into its own table with a key. Each table has a primary key and the unique constraints that the data needs. Each query has an index.
11. A check of a thing that ships asserts its effect for a user. A built image or program is started and does the job that the task names, through the interface that a user has. That a call was made, or that a file exists, is not the effect. A setting that the product needs is in the configuration that ships, and a test reads it from there. A test configuration that sets it in place of the shipped one hides the gap.
12. Logic that stores, matches or counts data has tests with the inputs that break code often:
   - Shared value: two things that must stay apart but share a value, such as a name, a number, a time or one part of the identity of a record.
   - Limit: the value below a limit, the limit itself and the value above it, and a time before, at and after both ends of a range.
   - Shape: an empty input, a part too few, a part too many, an unknown kind, and a special character at each place where it can stand.
   - Repeat: the same thing twice, such as a retry or a second call with the same data.
   - Final state: a later update that would undo a state that must not go back, such as a finished, paid or deleted mark.
   - Restart: a restart in the middle, with the state that was saved before it.
   - Existing data: data that exists before the change, such as a database that already holds tables of other programs when the product starts on it for the first time, or a file of an older version.
   - Shipped configuration: the configuration as it ships, without the values that only a test sets.
13. An interface that one task implements while another task uses it has one contract test. The task that defines the interface writes that test against the interface alone, so that any implementation can stand under it. The real implementation passes it, and so does each fake that a test of another task puts in its place. A fake that only its own tests use can differ from the real code, and then no check shows that the two tasks do not fit.
