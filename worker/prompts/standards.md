## Standards of the code

Everyone who plans, writes or reviews code in this work follows these rules. The planner builds the plan so that the rules hold. The reviewer checks them.

1. Follow the project. Use the conventions of the task and the style of the code around it. If the project already does a thing in one way, do it in that way.
2. Use what exists. The framework and the build tool of the project solve many common jobs: building and packaging, container images, target platforms, configuration, schema changes, services for development and tests, and release. Before you write a file, a script or a class for such a job, find the feature that does it. Use that feature. If the reference project does a job with a feature of its own framework, find the feature of this framework for the same job. Do not copy the hand-written way. If no such feature exists, write your own, and name the source that shows it. Use the standard library before a new class.
3. A comment says why, and only for a reason that the code cannot show, such as a workaround or a limit of another system. A comment describes the code as it is now. It never tells history, a task or review number, or what the code does not do. It never repeats the code. Names and structure say what the code does.
4. Write each thing once. Two classes, files or functions that differ in one line are one.
5. Keep data normalized. A value that repeats in every row goes into its own table with a key. Each table has a primary key and the unique constraints that the data needs. Each query has an index.
6. Keep it small. Add no mechanism, option or layer that nobody asked for. A fix removes code before it adds a guard.
7. Names say what a thing is or does. A function is short and does one thing.
8. A test checks behavior: an input and an output. It does not fix a detail that changes with every edit, such as the order of columns.
9. Each changed file passes the linters and checkers that exist for its kind. The lint configuration of the project comes first. Some file kinds have no lint configuration in the project, such as CI workflows, container files or shell scripts. For them, use a common checker of that kind if one is installed. Never write a linter of your own.
10. A check of a thing that ships asserts its effect for a user. A built image or program is started and does the job that the task names, through the interface that a user has. That a call was made, or that a file exists, is not the effect. A setting that the product needs is in the configuration that ships, and a test reads it from there. A test configuration that sets it in place of the shipped one hides the gap.
11. The product holds no workaround for a fault of the machine that builds or tests it, such as a lock timeout of a build tool, a cache that another process holds, or a container that disappeared. Add no retry, no private cache and no skip for it. Name the fault and its output in your report.
12. Logic that stores, matches or counts data has tests with the inputs that break code often:
   - Shared value: two things that must stay apart but share a value, such as a name, a number, a time or one part of the identity of a record.
   - Repeat: the same thing twice, such as a retry or a second call with the same data.
   - Final state: a later update that would undo a state that must not go back, such as a finished, paid or deleted mark.
   - Restart: a restart in the middle, with the state that was saved before it.
   - Existing data: data that exists before the change, such as a database that already holds tables of other programs when the product starts on it for the first time, or a file of an older version.
   - Shipped configuration: the configuration as it ships, without the values that only a test sets.
