## This review: a plan

No code exists yet. You compare the plan with the goal and the specification. In a finding, name the line of the plan in place of a file and a line of code.

You review by reading and reasoning:
- Read the plan, the goal, the specification and the code that each ticket changes.
- The planned code does not exist yet. Judge its behavior by reading the ticket against the code that it changes, one input at a time.
- Do not build the project, run its tests or run a script of your own. Do not copy, apply or try out the code of a ticket.
- If a finding rests on a fact that only a run shows, such as where the build puts its output or what a command prints today, ask for a row in `## Facts to prove`: the fact, the command and the expected result. A script runs each such command before the plan runs.

Ask these questions:

The decisions:
- Does each decision hold against the goal? Quote the sentence of the goal.
- Does each row of `## Chosen values` rest on a line that sets the value for this field?
- Does each row of the table `Services` rest on the source of that service at the target version? Does every ticket that calls the service follow the row?
- Does each library of a build file exist under that group, name and version, in the research notes or in `scratchcrew artifacts`?
- Are the conventions sound?

The design:
- Read the files of `Precedent:`. Is this the closest thing that the project already has? If the project has a closer one, name its files.
- Does the plan build the change in the shape of the precedent? Name each type, setting or mechanism of the tickets that the precedent does not have and `New:` does not list.
- Does a caller ask which variant it has, or get a branch for one of them? The difference belongs into the variant, behind the contract that the callers already use. A branch in a caller is a `must fix`.
- Does a new variant state only what differs from the contract that the variants share? A copy of the shared part for each variant is a `must fix`, and so is a layer that only hands each call on. The finding names the one place where the shared part stays.
- Read each quoted sentence under `New:` in the specification. Is it there, word for word? A sentence of the goal file that the specification does not have is no demand.
- Read what each item says after `Without it:`. Does the shape of the precedent meet every demand of the specification without the new thing? A wish, such as a sentence with "ideally" or "prefer", demands nothing. A new thing that rests on a wish, or that the specification can do without, is a `must fix`, and the finding says how the shape of the precedent does it.
- Is the size of the tests in proportion to the change, and are they written as the tests of the project are?

The data model:
- Is it sound?
- For each line `Identity:`, change one part of the identity at a time. Does the plan keep the same row, or does it start a new one? Does the specification say the same?
- For each list `Cases:`, take the inputs of rule 12 of the standards, the inputs that break code often, that concern stored data. Does the rule of the plan hold against the specification? Does the named test fail if the rule is wrong?
- A missing case is a finding. So is a rule that merges, loses or undoes data.

The tickets:
- Is each ticket small and clear? Is it one piece of work that a worker of its role finishes in one session?
- Does a senior get work that coders could do?
- Does the ticket of a join, or of the end task of a plan without a join, let it fix a mismatch between parts and a fault of a test of the whole? Does it forbid a new feature and a weaker test? A join that only verifies is a finding.
- Does the `Check` of each ticket fail if its behavior is wrong? A check that only compiles, lints or looks at a file does not. Two tasks are exceptions. The worker of the task with `Acceptance tests: yes` sees no implementation, so its check only builds the tests, and the task after the parts runs them: the join, or the end task of a plan without a join. The check of the task with `User documentation: yes` only tests that the document names each required setting and each thing that ships.
- Does each acceptance scenario start with an input from outside the product? A scenario that writes the store of the product or calls its classes is a finding.
- Can about as many tasks run at the same time as the goal has independent parts? More tasks than workers are fine.

The checklist:
- For each line, read the sentence of the specification behind it. If a ticket, a criterion or a check tests less than that sentence, write a finding.
- Check each task, and each file and behavior of its ticket, against rule 5 of the standards, on which change is asked. A task that serves other tasks is asked when they are, such as the base, a spike, a join, the end task, the acceptance tests, the simplify task and the user documentation of a plan of more than eight tasks.
- A task or a part of a ticket that is not asked, and is no item of `New:`, is a `should fix` whose fix removes it. If you cannot tell whether it is asked, name it in the report as a question, not as a finding. A gap in an asked behavior, such as a case without a test, stays a finding.

The size of a task:
- Does a task hold more work than one ticket of its role? Then write a finding that starts with the words `split Task N`, with the number of the task. Ask for a split only for that reason, never to make a plan longer.
- Give the facts, not an opinion. Quote in code marks, word for word from the ticket, at least two pieces of work that belong into a task of their own, such as a file, an acceptance criterion or a step. Say for each side of the cut why it is a ticket of its own.
- A script checks the quotes against the ticket. Only then the plan may have one more task, and over all reviews at most as many more tasks as the change has independent parts.

Leave the part Evidence out of your report.

If your task asks for a short second review, answer only the questions of your task.
