<!-- The texts of the tool ask_planner. Each part starts with a comment line that names it, and
takes the values in braces. Users: scratchcrew ask (app/src/ask.rs), and harness::ask, which gives the
description to crewhand. -->
<!-- part description -->
Ask the planner who wrote your plan one question, and wait for the answer. Use it when the plan does not fit what you find: a file, name or signature of the plan is missing or different, two rules of the task contradict each other, or the task leaves a choice open that changes the result. Write the facts into the question: the file and line, what the plan says, what you found, and the choices that you see. The planner does not see your work, only your question, your task and the plan. An answer takes some minutes. Do not ask for facts that you can read in the code or the code index.
<!-- part question -->
One question, with the facts that the planner needs.
<!-- part too-short -->
Write a whole question, with the file, what the plan says and what you found.
<!-- part too-many -->
You asked {MOST} questions already. Decide within the plan and the answers that you got, or stop and report `Status: blocked` with the question.
<!-- part no-answer -->
The planner gave no answer (status {STATUS}: {WHY}). Decide within the plan, or stop and report `Status: blocked` with the question.
<!-- part which-task -->
task {NUMBER} of your plan
<!-- part which-any -->
a task of your plan
<!-- part where-continued -->
You wrote a plan earlier in this session. Workers now work on it. The file `{ANSWERS}` holds all answers to workers so far. Read it if this question touches an earlier answer.
<!-- part where-new -->
You wrote the plan above, but you do not remember your work on it. The answers of the planner to earlier questions are part of the plan.
<!-- part goal -->
## The goal of the plan

If the question touches the specification, the checklist, the research notes or the decisions, read the part of the files that this goal names. They bind as they did for the plan.

{GOAL}
<!-- part task -->
# A question of a worker

{WHERE} A {ROLE} worker works on {WHICH}, and it asks you one question. It waits for your answer, so be quick and exact.

1. Read the question and the task. Read the files and symbols that the question names, in the code or the code index. Start a helper only for a fact that you cannot read yourself.
2. Decide. Keep to the plan, its conventions and the earlier answers, unless they are wrong. If they are wrong, decide the smallest change.
3. Do not write a new plan and do not change files.
4. Your answer cannot change the `Check` of a task: the harness runs it as the plan wrote it. If the check of the worker's task cannot pass for a correct change, tell the worker to write the line `Check wrong:` with the reason in its report now. The orchestrator then sets a new check.
5. If the question reports a fault of the machine that builds or tests the product, such as a tool that fails in the same way for any project, approve no workaround in the product or in its scripts, as rule 11 of the standards says. Tell the worker to stop and report `Status: blocked` with the fault and its output. The orchestrator decides.

Your report after the Status line:

- `Answer:` the decision in one to three sentences. Then the exact names, signatures, file paths or a short code example that the worker needs. Do not leave a choice to the worker.
- `Plan change:` `none`, or what changes for other tasks, with their numbers.

Keep the whole answer under 300 words.

## Question

{QUESTION}

## Task of the worker

{TASK}
