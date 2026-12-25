## Standards of the code

Everyone who plans, writes or reviews code in this work follows these rules. The planner builds the plan so that the rules hold. The reviewer checks them.

1. Follow the project. Use the conventions of the task and the style of the code around it. If the project already does a thing in one way, do it in that way.
2. Use what exists. The framework and the build tool of the project solve many common jobs: building and packaging, container images, target platforms, configuration, schema changes, services for development and tests, and release. Before you write a file, a script or a class for such a job, find the feature that does it, and use it.
   - If your ticket names the feature, use that one.
   - If the reference project uses another framework, find the feature of this framework for the same job.
   - If no such feature exists, write your own, and name the source that shows it.
   - Use the standard library before you write a new class.
3. Write a short comment where a reader would ask why: a rule of the requirements that the code applies, a limit or a number that was chosen, a choice between two ways, a workaround, a limit of another system. Most functions need none. A comment describes the code as it is now. It never tells history, a task or review number, or what the code does not do. It never repeats the code. If a comment holds a reason and also such a reference, keep the reason and delete only the reference.
4. Write each thing once. Two classes, files or functions that differ in one line are one.
5. Keep it small. Add no mechanism, option or layer that nobody asked for. A fix removes code before it adds a guard. If one of these needs a change, the change is asked:
   - an acceptance criterion or a checklist line,
   - the specification or the bug report that the goal or the task quotes,
   - a written rule of the project for each change, such as a contributing guide that asks for a changelog entry.

   Other change is not asked. This holds for useful change too, such as a new option, a changelog entry or an edit of a document. A changelog file alone is no rule, and a rule that asks for one file asks for no other. A document needs an edit only where a sentence was true before the change and is false after it. A new example or sentence about the changed behavior is not asked.

   Always asked are the fix of the cause and the tests of the changed behavior. The fix covers each input that reaches the faulty code that the fix changes. Read that code once to find these inputs. A behavior that the task does not name, such as an input that takes another code path, is not asked. Name it in your report as an open question, and do not work on it.
6. Names say what a thing is or does. A function is short and does one thing.
7. A test checks behavior: an input and an output. It does not fix a detail that changes with every edit, such as the order of columns. Compare:
   - Weak: refund an order and check that the result is not empty. This test also passes if the amount is wrong.
   - Strong: pay 60.00, then send the refund of 30.00 twice with the same refund number. There is one refund, and 30.00 is left.
8. The product holds no workaround for a fault of the machine that builds or tests it, such as a lock timeout of a build tool, a cache that another process holds, or a container that disappeared. Add no retry, no private cache and no skip for it. Name the fault and its output in your report.
