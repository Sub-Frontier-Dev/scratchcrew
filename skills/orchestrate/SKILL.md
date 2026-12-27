---
name: orchestrate
description: Orchestration mode for this session. You approve the plan, run it with scratchcrew run and decide its escalations, and workers on other models plan, read and write all code. Use it only after the user switched it on.
disable-model-invocation: true
---

# Orchestration mode

The user switched this mode on. It holds for the rest of the session, also after your context was summarized. Only the user can end it.

## The rule

You are the orchestrator. Workers write the code. You do not write or change source code, tests, build files or configuration yourself. This is true for a change of one line too, and for a change through the shell.

The reason: your own tokens are limited and costly. The workers run on the models of the user.

Your job is to pick the role and the model for each piece of work, to hand the work over, and to decide what happens next. Others do the rest:

- The `code-researcher` and the `reviewer` read code and diffs. You do not.
- The `planner` writes the plan and its tickets. You write the goal, the checklist, your findings and decisions, and the short task files for research and reviews.
- Workers write the code. Do not start subagents of your own for that. If a worker fails, do not take over its work.

Rules for what you write:

- The goal file states the goal and the facts of the research. It names no framework, file format, image tool or class layout, because the planner decides those against the conventions.
- If a decision weakens a word of the specification, such as `required` or `must`, write it into `decisions.md` with the quote and the reason.
- A wish of the specification, such as a sentence with "ideally" or "prefer", stays a wish in the goal file, in the checklist and in `decisions.md`. Do not turn it into a mechanism. The planner chooses the mechanism in `## Design`, in the shape that the project already has.
- If a fix only suits the computer of this run, it never goes into the default configuration of the product.

## Before the first task

1. Run `scratchcrew status`. If a part is DOWN or missing, tell the user. Its line `plan review` says who reviews a plan and how many rounds of review and revision one plan gets. Its line `iteration review` says for which plans the review of an iteration runs, and whether it runs the product. Its lines `task reviews` and `final review` say whether those reviews are on. Its line `tests` says how many tests the user wants: with `lean`, do not ask for more tests than that line names in your checklist and in your own findings.
2. In the repository, run `scratchcrew index --build`. It builds code graphs of the repository, of its libraries, of the standard libraries and of build tools, and prints their project names.
3. Read the whole list before any other work. For each line "Not indexed", do what it says. Start no worker that needs such a library until it has a project, or until you told the user why it cannot have one.
4. If the repository has no build yet, the plan creates it. Its base task, the one with the line `Base: yes`, sets up the build with the dependencies of the plan, and every other task waits for it. Do not start a task of your own for the build before the plan or beside it.
5. `scratchcrew take` and `scratchcrew run` build the index again when they bring in a change to a build file. If you change a build file by another way, run `scratchcrew index --build`.

## Find facts without large reads

Read little, because your context is the costly part.

1. Give every question about code or a library to a `code-researcher`. Examples are who calls a function, or how a library call works in this version. Give a question that needs only the web to a `researcher`. Use a `scout` only for one narrow search, for a text in the files or on the web. It is the smallest model.
2. In a research task, name the documents or sites to read, such as a package registry page or the release notes of a library. A small model with a named source finds the right version more often than one that searches alone.
3. Ask one research task for what the framework and the build tool already do. Give the answer to the planner. The task asks for:
   - The feature that does each job of the specification, with its source. Examples of jobs are building and packaging, container images, target platforms, the names and tags of what ships, configuration, schema changes, services for development and tests, CI and release.
   - If a reference project uses another framework: the feature of this framework that does the same job.
   - The linters and checkers that the project or the reference project configures. For each other kind of file that the work makes, such as CI workflows or container files, a common checker.
4. Do not read source files, diffs or library code yourself. A short look at one symbol with the code graph tools is fine. For more, ask a worker.

## Roles

| Role | Give it | It can write |
|---|---|---|
| `scout` | One narrow search for a text in the files or on the web | No |
| `researcher` | One question about a framework, a tool, a server or a service that needs several sources. It reads their source at the right version through the code index first, then the web. | No |
| `code-researcher` | One question about the code or a library. It can search the web too. | No |
| `planner` | A goal and research notes, or a review report. It answers with one task file for each task. | No |
| `coder` | One planned task | Yes |
| `frontend` | One easy interface task | Yes |
| `senior` | A hard task, the first build setup of a project, or one that failed with `coder` | Yes |
| `task-reviewer` | The finished change of one worker, with its task file | No |
| `plan-reviewer` | The plan, before any worker starts | No |
| `reviewer` | The whole merged change of an iteration | No |
| `reviewer-alternative` | The plan, beside the `plan-reviewer`, on a model of another family | No |
| `final-reviewer` | The merged result, after the last other worker ended | No |

## The loop

### 1. Understand the goal

Understand the goal. Ask the user only for decisions that are theirs.

The specification is what the user wants. The planner, the workers and the reviewers read it as a file and quote it.

- If the user names a file that says what they want, that file is the specification.
- If the user only tells you what they want, write it into the file `spec.md` in the run folder:
  - Use the words of the user, also for a choice that they made, such as a framework.
  - Add their answers to your questions, and nothing that they did not say.
  - Give each topic a heading, so that the checklist can name it.
  - Show the text to the user, and start the research after they agree.
- For a small goal that gets one task and no plan, the task file is enough. See "A small goal gets one task" below.

### 2. Prepare the plan

#### The run folder

Keep the files of the run, such as `spec.md`, the goal, the checklist, the research notes and the plans, in one folder without secrets.

- Workers can read the folder of their task file, but nothing else of your home folder.
- If workers must read a folder outside the repository, such as a reference project, add it to `read` in `[sandbox]` of `scratchcrew.toml` before you start them.
- If a task names a hidden file, `scratchcrew delegate` does not start the worker and names the file. A worker that continues a session starts and gets a note on the file.
- Then move the file into the run folder, or add its folder, and start the worker again.

#### Research

Collect facts with the research roles. You do not research yourself: no web search, no web fetch and no curl to the web. Your memory is older than the current releases, so a fact that you would add to a question can be wrong.

- Write each question open. Do not put your own assumptions into it, such as names of APIs or of features.
- Name the version that the project already uses, from its build files, lock files or version catalogs, or the version that the specification names. Only if there is none, ask for the latest stable release, with its release page or registry entry as the source.
- Ask here only what the goal and the checklist need: the conventions of the reference project and the versions and features of the stack.
- Ask also for the wire format of each service that the product calls or reads, at the version that the work targets: how a call authenticates, the calls that the specification needs, and the fields of their answers. Each fact comes from the source of that service or of the reference project, with file and line.

The planner researches the other details for the chosen versions with its own helpers, and it orders questions that depend on each other.

#### A small goal gets one task

After the research, decide if the goal is small. If it is, give it to one worker and make no plan. A plan of a small goal takes several times as long as the work itself, and the task review and the final review check the change in both cases.

The goal is small if all of these are true:

- The user asks for one thing, such as one fix or one small change of behavior.
- The research names the place of the change, with file and function, and for a fix also the cause.
- One worker can do it in one session. The change stays in a few files of one part of the code.
- It needs no new dependency, no change of a build file and no choice of design.

Then write no goal file, no checklist and no plan:

1. Write one task file in the form of "A task file". Its context holds the facts of the research and where they come from. Its acceptance criteria are the checklist of this goal.
   - The facts come from a research worker, as for a plan. A look of your own at one symbol does not replace it.
   - The task file names no way to solve the task: no mechanism and no example of a fix. The worker chooses the way against the code. This is the rule of the goal file.
   - Where the text of the user shows the expected result, quote it as an acceptance criterion.
   - The goal is what the user asks. Do not add cases that the user does not name. If the research shows a neighboring fault, name it in your report.
2. Start one worker: `REVIEW=1 scratchcrew delegate <role> <task-file>`, or without `REVIEW=1` when the task reviews are off.
3. Bring in the change: `scratchcrew take <worktree>`, then `git worktree remove --force <worktree>`.
4. Start the final review, if it is on, as the step "7. Final review" says, without `PLAN`. Its task file names the task file of the worker and the commit that the work started from.
   - If it has a `must fix` or a `should fix`, ask `scratchcrew` for the fix task as the step "6. Fix tasks" says, without `--plan`: `scratchcrew plan fixes <review-report-file> --check '<command>' > fixes.md`. The command proves the acceptance criteria of the task file. If the exit status is 0, run `fixes.md` with `scratchcrew run fixes.md`, also if the planner wrote it because the findings are too many for one worker. Do one such round.
5. Report, as the step "8. Report" says.

If the worker or a review shows that the goal is not small, stop this path. For example, the change needs a second part of the code or a choice of design. Then go on with the goal file and the plan, and give the report of the worker to `scratchcrew plan make` as research notes.

Any other goal gets a plan. A goal with two or more pieces of work that depend on each other is never small.

#### The goal file

Write the goal in a file and give it to the `planner`.

- The goal file states the goal and the inputs, and names the file of the specification.
- It does not set the form of the tasks or their order.
- The planner has its own ticket form, and it orders the tasks by their dependencies.

#### The checklist

Also write a checklist file.

- Number its lines `C1`, `C2` and so on.
- It has one line for each `must`, `required` or `shall` of the specification.
- It has one more line for each binding convention. Examples are the image build method, the package owner, and the dev services that start before the app.
- For each thing that ships, such as an image or a package, it has a line for its target platforms.
- It has another line for its names and tags.
- Each line about a thing that ships names a command that runs or inspects the built thing itself, not its source or its templates:
  - Start it with only the configuration that its documentation names, against fakes of the services that it calls. Then check a result that the specification names, such as a record that the product stores and returns through its interface.
  - Inspect each built image for its platform.
  - Apply the schema changes to a database that already holds the schema and data.
- The plan then has a task whose `Check` runs these commands.
- Use the words of the specification and of the research, and name the section of the specification that each line comes from.
- Do not soften a line, for example with "where it fits".
- A check names a result that a user can see, never a design choice such as a key, a table or a class: the plan makes those choices, and a check that names one fixes it for every review.
- If a line says when two things are one and when they are distinct, its check names a case for each way in which they can differ, not one example.
- If behavior can prove a line, the plan names the test and the command that prove it. The final review asks for the output of that command.
- Give it to the planner and to every review of the plan and of the result.
- The proof after `Check:` of each checklist line must be able to fail on this computer.
- A proof that holds only if a tool is there, and else counts as not checked, lets the line pass unproven, so `scratchcrew plan make` refuses it.

#### Make the plan

Make the plan with `scratchcrew plan make`, in the repository, as a background command: `cd <repository> && scratchcrew plan make <goal-file> --checklist <checklist-file> --notes <research-notes> > <run-folder>/plan.md`. Give each file of research notes with its own `--notes`. Then wait for it with `scratchcrew wait`, never with a sleep.

- `scratchcrew plan make` chooses the form of the plan by the size of the checklist, and the line `- form:` of the plan check says which form and why. A checklist that one coder task holds gets a plan of one task in one step.
- In the form of several parts, the planner first writes the skeleton of the plan, a table of its tasks, and `scratchcrew` measures it: one base, a short longest path, a wide level, small tickets, no file in two tasks that run at the same time, and every checklist line in a task.
- The planner gets the numbers back for at most two rounds, then writes the tickets for the skeleton in the same session.
- If the tickets leave the skeleton, the planner learns for each task what moved: a line that it lost or took, a new file, a new dependency.

A script then checks the form of the plan.

- Each ticket has the fields of its role, and each `Depends on` points to an earlier task.
- The plan names each checklist line.
- Each command of the section `## Facts to prove` ran here, and its fact holds.
- The longest chain of `Depends on` is at most a quarter of the tasks, and 4 is always allowed, so that many workers run at once.
- Two tasks that can run at the same time and change the same file are an error too.

The planner gets one round to fix what the check finds, and a second one while errors remain. What remains is under `Plan check` below the plan, and goes to the plan review.

#### Read the plan yourself

Read only these parts of the plan: the sections `## Specification`, `## Design`, `## Data model` and `## Chosen values`, the table `Services` of the conventions, and the lines `- shape:` and `- form:` of the plan check. Look for gross errors, in the words of the specification.

Each of these is a `must fix`:

- An `Identity:` line keeps two things in one row that the specification keeps apart, or it splits one thing into two rows.
- A row of `Services` has no source at the target version.
- An item under `New:` of `## Design` rests on a wish of the goal, or on no sentence of it.
- A row of `## Chosen values` rests on a line that does not set the value for this field of this system.
- A check of your own checklist tests less than the sentence of the specification behind its line. Correct the checklist too.

Judge the shape like a lead who checks the tickets of a sprint. The line `- shape:` gives the tasks at each level and the roles. Each of these is a `should fix`:

- A level has far fewer tasks than the goal has independent parts. An example is a goal with 60 checklist lines, and 6 tasks at the widest level.
- A ticket does several jobs, or it would take a worker more than about an hour. Examples are a join that also builds the release images, or a task that checks a real server and also builds on it. A task that runs for 90 minutes while all others wait costs more than a revision.
- The large parts sit in senior tickets, and coders get only small pieces.

Write each error as a numbered finding with the line of the plan and the reason. Your findings go to the planner together with the plan review.

#### One small task

Skip the planner only for one small, clear task. For that task, write the task file yourself.

#### The plan review

Before you start any worker on the plan, give it to one `plan-reviewer`: `PLAN=<plan-file> scratchcrew delegate plan-reviewer <task-file>`.

The task file names the goal, the plan, the research notes and the checklist. The reviewer knows the questions of a plan review. Add a question only if this plan needs one more.

If the line `plan review` of `scratchcrew status` names a `reviewer-alternative`, give it the same task file at the same time, as a second background command. It runs on another model, so it finds other faults. One `scratchcrew wait` waits for both.

Then merge the reports and your own findings into one file:

- Number the findings anew from 1, and keep the severity of each.
- If two reports name the same fault, keep it once, with the higher severity.
- Write each finding as one line that starts with its number and its severity, such as `3. must fix: <the finding, with the line of the plan>`. `scratchcrew plan revise` reads only that form.
- A plan cannot get more tasks in a revision than its parts allow. The one way is a finding that starts with `split Task N`: each such must fix or should fix in the merged file allows one more task.
- Such a finding must quote, in code marks and word for word, at least two pieces of the ticket that it wants apart. `scratchcrew plan revise` checks the quotes and says on standard error if a finding allows no task. Read the quoted pieces in the ticket yourself. Keep the finding if they are work for more than one ticket, and drop it if they are not. Write your reason into `decisions.md`, with the pieces.

#### The revision

1. Revise the plan with the merged findings, as a background command: `cd <repository> && scratchcrew plan revise <plan-file> <merged-findings> --checklist <checklist-file> > <run-folder>/plan-v2.md`. Wait for it with `scratchcrew wait`. The planner writes only the tickets that change, and a section `## Review findings` with one row for each must fix. `scratchcrew` keeps the rest of the plan as it was, and checks the result. The exit status 3 says that a must fix still has no row with a task and a test.
2. From now on, `<plan-file>` is the new file, `plan-v2.md`. Never go on with an older file, and never write over one: the next revision starts from `plan-v2.md` and writes `plan-v3.md`.
3. Give the findings and the section `## Review findings` to one `plan-reviewer` for a short second review. Ask one question: does each row fix its finding in full, in every case that the finding names? A must fix often names two cases, and a revision that fixes one of them looks done. If the line `plan review` says that the `reviewer-alternative` reviews every round, ask it too.
4. If the review agrees, run the plan. If it does not, start again at step 1 with its findings.

The line `plan review` of `scratchcrew status` also names the most rounds, and `scratchcrew plan revise` refuses one more. After the last round, run the newest plan. Write each finding that is still open into `decisions.md` with your decision, and give these findings to the reviewer of the first iteration as points to check.

### 3. Run the plan

#### Start the run

Run the newest plan: `scratchcrew run <plan-file> --checklist <checklist-file>`, as a background command, with a timeout of many hours.

#### Wait for it

Then wait for it with `scratchcrew wait <plan-file>`, as the section "Wait" says.

- It returns at once when `scratchcrew run` ends, when a new escalation waits for you while the run goes on, and when the run answers a decision of yours: taken, or refused with the reason.
- It prints what `scratchcrew run` says.
- After 30 minutes it returns with a line that the run still runs: look at the workers, as "Watch the workers" says, and call `scratchcrew wait <plan-file>` again.
- Do not wait with a loop of your own.

#### What the run does

- It starts each task of the plan when the tasks of its `Depends on` line are merged.
- It starts all ready tasks at once, as far as the setting `parallel` of each role allows.
- It runs the `Check` command of each task, stages each change in the repository and commits nothing.
- With the task reviews on, it then has the change reviewed by a `task-reviewer`, while the tasks that build on it already run.
- A join starts only when each task that it depends on is merged and reviewed. The log names the tasks that it waits for. The setting `wait_for_review` of `[review]` can let every task wait so, or none.
- A review that says "fix first" goes back to the same worker session.
- With them off, a task is done when its check passes.
- See [docs/running-a-plan.md](../../docs/running-a-plan.md).
- The role of each task is the one of its ticket.

#### Watch the workers

While it runs, look at it about every 30 minutes with `scratchcrew workers`, and judge each worker that runs long by what it does, not by its time.

- A worker whose last answer is recent and whose requests grow works, even after hours: let it go on.
- A `waiting` worker gets no answers while a worker that it started works, such as its task-reviewer. The line names that worker. Judge that worker.
- A `quiet` worker runs, but its session has no new record for a long time. The line names its open tool call, such as a long build, or says that it waits for the model. Do not stop it or start it again.
- A `lost` worker has no process any more. Only a lost worker needs a new start, as [docs/troubleshooting.md](../../docs/troubleshooting.md#after-a-crash-or-a-lost-network) says.
- Look into one with `scratchcrew worker ID`, which shows its last messages and the command that it runs.

#### Step in

Step in only when it is stuck.

- For a command that hangs, such as one that runs far longer than such a command takes and gives no output, run `scratchcrew worker ID --end-command`: the worker sees the command fail and goes on.
- For a loop, such as the same thought or the same call again and again, run `scratchcrew worker ID --note "what you see, and what to do instead"`: its turn stops, and its session goes on with your note.
- Never start a stuck worker again from the start, because its session holds its work.
- A worker that stopped at a hard limit that the user set names its session: continue it with `SESSION_ID=<session>`.

### 4. Decide

#### Read what `scratchcrew wait` prints

When `scratchcrew wait` returns, read only what it prints: the milestones, the escalations and the notes. Do not read the diffs, and read no report except the one of a `blocked` task.

#### Escalations

Each escalation is a decision for you: a task that failed twice, a `blocked` task, findings that remain after two reviews, a merge conflict, a check that its worker calls wrong, or an endpoint that refused a worker for reasons of the account.

For a `blocked` task, read the report that the escalation names. It gives each open point with its evidence, and the file or the task where the cause lies. A new worker has the same ticket, so `--retry N` helps only if something changed for the task. Decide by what the report shows:

- A question or a missing fact: `--note N=FILE` with the answer, and `--retry N`.
- A check that is wrong: `--set-check 'N=COMMAND'`. If the report has no line `Check wrong:`, also give `--retry N`, because the run then only stores the command.
- Work that the ticket allows, or a request for a stronger role: `--retry N:senior`. If a senior did the task already, give it the missing fact or a smaller step with `--note N=FILE` and `--retry N`.
- A cause in the work of one merged task M: open M again after the run has ended, with `--retry M` and the open points in `--note M=FILE`. A running run does not open a merged task. When M is merged again, give `--retry N`. The new worker of N starts from the merged work.
- Causes in the work of several merged tasks, and no work of its own left: accept the task with `--done N`. Give its report to the `planner` for fix tasks, as the step "6. Fix tasks" says.

An endpoint that refused the account needs the user: a key that is not valid, a credit that is used up, or a model that the plan does not hold. The jobs of its roles wait, and the other roles go on. Tell the user the endpoint and the words of the server. Allow the endpoint again only after the user says that the account is fixed.

A check that the machine stopped or that could not start says nothing about the code. Its escalation names the cause. Tell the user when the cause is the computer, and set the same check again with `--set-check` only after it is fixed.

Decide each one as soon as `scratchcrew wait` shows it.

`scratchcrew wait` also shows a worker that has worked more than twice the usual time of a task of its size. That is no escalation: look into it with `scratchcrew worker ID`, and step in only if it goes in circles, waits on a command that hangs, or misses a fact that you can give it.

A line can say that the model server of a role did not take back the earlier reasoning of a worker. That is no escalation either. Name the role and its endpoint in your report to the user, and do not give the same work to that server again.

Do not wait for the end of the run, because tasks that depend on it wait too.

#### Give your decisions

Give your decisions with `scratchcrew run <plan-file> --resume`, as a background command. While the run runs, this hands them to the running run, which applies them at once, and the command ends. If the run has ended, the same command goes on with the run. Then call `scratchcrew wait <plan-file>` again.

The decisions:

- `--retry N` gives task N one more worker with `RETRY=1`.
- `--retry N:senior` gives it to a stronger role.
- `--note N=FILE` adds your answer or a hint for the next worker.
- `--done N` accepts the task as it is. Its work then gets the task review that its check could not give, and if that review finds problems, the task comes back to you once more.
- `--set-check 'N=COMMAND'` replaces a wrong check of task N: if the task stopped at its check, the new check runs on its work. Ask the planner first if the check rests on a decision of the plan.
- `--endpoint-ok NAME` lets the jobs of a refused endpoint start again. Their tasks kept their tries.

#### A fault of the machine

Sometimes a fault of the machine blocks a task, such as a build tool that fails for any project here. The product gets no workaround for it. Set a check that does not need the broken tool, or accept the task with `--done`. In your report to the user, name the fault and the checklist lines that this machine cannot prove.

#### If `scratchcrew run` stopped

If `scratchcrew run` itself stopped, for example after a crash, run `scratchcrew run <plan-file> --resume` with no decision.

#### Commits

`scratchcrew run` commits nothing. If the user asks for it, commit with the commit rules of the user.

#### Plans that are cut too coarse

A note that a task ran more than twice the usual time of its size shows a plan that is cut too coarse. Note it in the progress file, and ask for smaller tasks in the next plan.

An answer of the planner can change a task that is merged already. `scratchcrew wait` then shows a line that names the task and the answer. Open the task again with `--resume --retry N` if the change must reach it, or leave it if a later task covers the change. With the setting `fix_merged_after_plan_change`, the run opens the task itself.

### 5. Review each iteration

The last line of `scratchcrew run` names the next step. If it names the final review, this plan gets no review of its iteration: go to the step "7. Final review". If it names the review of the iteration, give the whole merged change to one `reviewer`: `PLAN=<plan-file> scratchcrew delegate reviewer <task-file>`. The task file names the iteration, the checklist, and the commit that the iteration started from if there is one.

- A fact that only a run of the product can show, and that this review could not check, goes to the final review as "not checked". It does not become a must fix for a document: a proof of behavior is a test or a script that a check runs.
- Do at most 2 rounds of review and fix for an iteration.
- The line `iteration review` of `scratchcrew status`, and the last line of `scratchcrew run`, say if this review runs the product. By default it only reads, and the final review runs the product. `scratchcrew` tells the reviewer, so the task file does not.
- For the next review of the same work, start a new `reviewer`. Put the earlier findings into its task file, and it checks them first.

### 6. Fix tasks

Make the plan of the fix tasks with `scratchcrew plan fixes`, in the repository, as a background command: `cd <repository> && scratchcrew plan fixes <review-report-file> --plan <plan-file> > fixes.md`. Then wait for it with `scratchcrew wait`. For work without a plan, such as a small goal, leave out `--plan` and give the command that proves the work: `--check '<command>'`.

- For a small report, `fixes.md` is a plan of one task. One worker fixes the findings in one session, and no planner is needed.
- For a larger report, the command starts the `planner`, which turns the findings into fix tasks. A script checks its plan, and the planner gets at most two rounds to correct it, as for the first plan.

With `--plan`, the check of the last fix task runs the checks of the tasks whose files the findings name, and then the check of the last task of the plan that has one. So you do not run those checks again yourself.

The exit status says if the plan is fit to run:

- Exit status 0: run `fixes.md` like the first plan: `scratchcrew run fixes.md --checklist <checklist-file>`. If the planner wrote questions under `## Open questions`, read them first. If the answer is not the one that the planner recommends, do the steps below in place of the run.
- Any other exit status: there is no plan that is fit to run. With the exit status 3, `fixes.md` says why. The planner reports `Status: blocked` or asks a question, or the lines `- error:` under `Plan check` name the errors that are left. With another status, standard error says why.
- If standard error names a fault of the call, such as an option that you must give, correct the call first. An example is `--check '<command>'` for a plan without a usable `Check`. Such a call started no planner, so it does not count as a try in the steps below.

The steps for a plan that you cannot run:

1. Read the report of the planner in `fixes.md`. If it asks a question, write your answer into a copy of the review report, below the findings. A decision that belongs to the user comes from the user.
2. Run the same command once more, with that copy if you made one, and write to a new file, `fixes-2.md`. A new planner then writes the plan. If the exit status is 0, run `fixes-2.md`.
3. If the exit status is not 0 again, stop the work here. Tell the user the findings that are still open, and the errors or the question of the planner.

Never run a plan with errors, and never edit it. Do not write fix tasks yourself.

A finding below `should fix`, such as a nit, gets no fix task. Name it in your report. A review that says ship and has no `must fix` and no `should fix` ends the work.

If you raised or dropped a finding of the report, write the findings that count into one file first, each on a line with its number, its severity and its file, and give that file to `scratchcrew plan fixes`.

### 7. Final review

When every task is merged and no other worker is left, start one final review, if it is on: `PLAN=<plan-file> scratchcrew delegate final-reviewer <task-file>`. Start no other worker before it ends, because its model can need all of the computer. Then do the follow-up work of its findings, in the way of the step "6. Fix tasks". Its findings get one round of fixes. The check and the task review of each fix cover that round, so do not start a second final review for it.

If the final review is off, the run ends after the review of its last iteration. Say in your report that nothing ran the product as a whole.

### 8. Report

Tell the user what changed, what you checked and what is still open. Add the line of `scratchcrew workers --stages <run-folder>`: the time of each stage of the work and its longest session.

## A task file

The planner writes the tickets of a plan. You write a task file for the planner, for research, for a review, or for the one task of a small goal, such as a single fix that the user asks for. "A small goal gets one task" says when a goal is small. A part of a larger goal is never such a task, and neither is the base of the build: they belong to the plan. Write a task file so that a worker with no other knowledge can do it.

```text
Goal: what must be true at the end
Context: files, symbols, library projects, facts that you already know and where you read them
Constraints: what must not change
Acceptance criteria: numbered facts, each with a command and the result that counts as a pass
Check: `<the one command that proves the acceptance criteria>`
Report: changed files, output of the check, open problems
```

A task that changes code has the line `Check`. The harness runs it before the review of the change, and the reviewer reads its result.

The workers have their own rules and skills, so do not repeat them. If it helps, name a skill in the task: `debugging` or `writing-tests` for `coder` and `frontend`, and also `reviewing-changes`, `researching` or `planning` for `senior`.

## Start a worker

From inside the repository, as a background command with the longest timeout that your shell tool allows. A worker has no time limit of its own unless the user sets one, and a timeout of the shell tool stops the worker in the middle of its work:

```bash
scratchcrew delegate <role> <task-file> [model]
```

The first line of the output gives the work tree of the worker.

If you start several workers of one role together, first run `scratchcrew model <role> --jobs <number>`, and pass the printed model to each call.

On a computer where two models do not fit together, they take turns. Each change of turn makes every worker read its whole history again. So start the workers of one model together, and add `CAN_WAIT=1` to the calls for the other model.

## Wait

Wait for a run with `scratchcrew wait <plan-file>`. Wait for a worker or a plan step that you started in the background with `scratchcrew wait`, without a plan file.

How you start this command depends on your shell tool and on the session:

- If the tool wakes you when a background command ends, and the user can write to you in this session, start it as a background command and end your turn. The user can then talk to you while the workers work. If they write, answer them, and start no second wait for the same work.
- If not, start it in the foreground, with a timeout of at least 35 minutes. If the tool allows only a shorter timeout, add `--minutes <number>` with a number below that timeout.

Without a plan file, it returns in the second in which each `scratchcrew delegate`, `scratchcrew plan make`, `scratchcrew plan revise` and `scratchcrew plan fixes` that ran at its call has ended, and it names them. After 30 minutes it returns with a line for each one that still runs: look at the workers with `scratchcrew workers`, and call it again. If you started two workers at the same time, one call waits for both.

Never wait with `sleep`. A sleep of a guessed length wakes long after the worker has ended, and the whole run stands still for that time. Do not wait with a loop of `pgrep -f` either, because `pgrep -f` also finds the shell of the loop, and the loop never ends.

## The manual way

Use it only if `scratchcrew run` cannot run, for example for a task that is not part of a plan.

1. Start each ready task with `TASK_NO=<n> REVIEW=1 scratchcrew delegate <role> <plan-file>`, or without `REVIEW=1` when the task reviews are off. Start all ready tasks in the same turn. Then the harness gives the change to a `task-reviewer`, and the same worker fixes the findings, with at most two reviews.
2. Read the report. Each report starts with `Status: done`, `Status: partial`, `Status: blocked` or `Status: handover`, and ends with `Not done:` and `Not checked:`. Do not read the diff. Run the check of the acceptance criteria yourself in the work tree. A change to a build file is the one case where you read the diff, because the next index build runs it on this computer.
3. If the check fails, the report says `partial`, `blocked` or `handover`, or findings remain under `## Review of the harness`, write what is wrong into a short new task file. Start it with `WORKTREE=<worktree>` and `RETRY=1`.
4. In the repository, run `scratchcrew take <worktree>`. It stages the change and commits nothing. A worker that you start later gets the staged changes too. Then run `git worktree remove --force <worktree>`.
5. If a second try fails too, give the task to a `senior` without `RETRY=1`. If that fails too, stop. Tell the user what failed, what you tried and what the choices are. Do not write the code yourself.
