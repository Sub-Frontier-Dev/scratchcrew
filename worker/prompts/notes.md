<!-- Short notes that the harness sends into the session of a worker. Each part starts with a
comment line that names it. {TEXT} is the one value that most parts take, and a part that takes
others names them. Users: scratchcrew delegate, scratchcrew worker --note, scratchcrew plan make, scratchcrew plan revise, the
code tools of scratchcrew serve, and scratchcrew run with the parts whose names start with run-. -->
<!-- part automatic-checks -->
## Automatic checks

A script of the harness found these in the change. Treat each one as a finding to confirm.
<!-- part change-staged -->
## The change under review

The last commit of your copy holds the change: `git diff HEAD~1` shows it. If your task names another range, use that range.
<!-- part change-range -->
## The change under review

Your task names the range of the change. Give that range to `git diff`. If it names no range, the change is the last commit: `git diff HEAD~1`.
<!-- part change-tree -->
## The change under review

The change is not committed. `git status` lists its files, and `git diff` shows the changed ones. Read each new file itself. If your task names a range, use that range.
<!-- part base-code -->
## The code of before the change

The code of before the change is the commit `{TEXT}`. If your task names the commit that the change or the work started from, use that commit in place of `{TEXT}`. To read a file as it was before the change, run `git show {TEXT}:<path>`. The git folder is read-only, so `git checkout`, `git stash` and `git worktree` fail.
<!-- part plan-background -->
## The plan of the whole work

This is background. Your task comes after it.
<!-- part handover-worker -->
Note of the harness: a {ROLE} worker could not finish this task and handed it over to you. You do not have its session, only its report below and its work, which is in your work tree. Check the state of the work first: read the changed files and run the check of the task. Keep what is sound, and change or remove the rest. Then finish the task and write your full report, in the form of your role, with the Status line first.

The report of the {ROLE} worker:

{TEXT}
<!-- part handover-reviews -->
Note of the harness: the reviews of this task left findings that the {ROLE} worker did not fix in its rounds, so the task is yours now. You do not have its session. The change is merged already, and other tasks may build on it, so keep the names and signatures that the plan fixes. Your change gets one review.

1. Read the change.
2. Fix each `must fix` and `should fix` finding below. If you think that a finding is wrong, say why in your report.
3. Run the checks of the task again.
4. Write your full report, in the form of your role, with the Status line first.

{TEXT}
<!-- part handover-review -->
Note of the harness: a {TEXT} worker took this task over from the role that the ticket names, because a worker of that role could not finish it. Judge the change against the goal, the acceptance criteria and the check of the ticket. Some limits of the ticket or the project hold for its first role alone, such as a file that only a stronger role may change. Such a limit does not bind the worker that took over. Each other rule of the ticket and of the project binds as before.
<!-- part handover-too-early -->
Note of the harness: you asked for a handover, but the harness has not seen your work fail yet. A handover is the last resort. Go on once more: finish as much of the ticket as you can and run its check. If you still cannot finish it, report `Status: handover` again, with the parts Needs, Tried, Fails and State. A {ROLE} worker then takes the task over.
<!-- part handover-files -->
Other workers work on these tasks now, and these files are theirs. If the task needs a change in one of them, ask the planner before you change it:
{TEXT}
<!-- part plan-change -->
Note of the harness: the planner answered another worker while you worked, and its answer changes your task. It binds as your ticket does. Read its part `Plan change:` and follow it from here on. If it contradicts work that you did already, change that work.

{TEXT}
<!-- part plan-change-merged -->
An answer of the planner changes Task {TASK}, which is merged already, so no worker of it reads the change. Decide: `scratchcrew run {PLAN} --resume --retry {TASK}` opens the task again for one more worker, which gets the answers. Or leave it if a later task covers the change. The answer: {TEXT}
<!-- part task-reopened -->
Note of the harness: this task was merged and reviewed. It is open again, because the plan changed for it after its merge. The answers of the planner in front of your ticket hold the change. You start from the merged work, in a work tree of your own. Make only that change, keep the names and signatures that other tasks build on, and run the check of the task. Then write your full report, in the form of your role, with the Status line first.

{TEXT}
<!-- part planner-questions -->
## Questions to the planner

This worker asked {COUNT} questions. The answers are in {FILE}.
<!-- part plan-answers -->
## Answers of the planner

The planner answered these questions of workers about this plan. The answers are part of the plan, and a later answer wins over an earlier one.

{TEXT}
<!-- part answers-other -->
The planner also answered questions of other tasks. Each line below names one by its question. Read an answer in {TEXT} only if its question concerns your task.
<!-- part index-refused -->
The code index cannot index more code on this computer now. Go on with the projects that are indexed, and read the files of the repository and the web for the rest. Do not try to change the graph program or its daemon.
<!-- part graph-building -->
Code index: the index of the folder {TEXT} is still being built. This is not an empty result. Read the files of the folder now, and ask the code index again in a few minutes.
<!-- part plan-outline -->
## The plan of the whole work

The plan of the whole work is the file {TEXT}. It is background, and your task comes after it. Read the part that your task needs, with offset and limit, or search the file. Its sections start at these lines:
<!-- part answers-outline -->
The planner answered questions of workers in the file {TEXT}. The answers are part of the plan. Each one starts at its line below, with the task that asked and the start of the question:
<!-- part plan-brief -->
## What this review checks against

Read the plan with `scratchcrew plan brief {TEXT}`: it gives the shared sections and what each task must reach, without the working steps of the tickets. Read a ticket in the plan file only when a finding needs its steps.
<!-- part task-basis -->
## What this review checks against

The work has no plan. Your task names the task file of the work. That task file is the specification, and its acceptance criteria are the checklist.
<!-- part graph-projects -->
The projects of this task are: {TEXT}.
<!-- part graph-projects-some -->
The projects of this task nearest to it are: {TEXT} more. mcp__web__code_lookup searches all of them at once.
<!-- part graph-no-project -->
Name the project in the argument project. To search all projects of this task at once, use mcp__web__code_lookup.
<!-- part graph-other-project -->
The project `{TEXT}` does not belong to this task. If you have the tool mcp__web__code_index, you can add a library in any version, also one that the build does not use. Give this repository as repo and the name of the library as library, such as group:artifact:version or name@version. Then use the project that it names.
<!-- part code-repo -->
The argument repo is the full path of the folder of a git repository, such as the folder that you work in. To search the code of a library, name its project in mcp__web__search_graph, mcp__web__search_code or mcp__web__get_code_snippet. The top of your task names the projects.
<!-- part code-repo-project -->
`{TEXT}` is a project of the code graph, not a repository. Search it with mcp__web__search_graph, mcp__web__search_code or mcp__web__get_code_snippet, with `{TEXT}` as project.
<!-- part graph-nothing -->
Code index: nothing in this project. All projects of this repository:
{TEXT}
<!-- part graph-gaps -->
Code index: it read these files only in part. Definitions and calls in the lines below, and the class or function around them, can be missing from the graph, and so from this answer. Read those lines before you rely on it.
{TEXT}
<!-- part graph-gaps-unlisted -->
Code index: it read {TEXT} files of this project only in part, so this answer can lack definitions and calls. Before you say that something does not exist, search the text of the project too.
<!-- part resume -->
The harness stopped after your last message, probably because a tool call was not valid JSON. Go on with your task from where you are. Check the state of your work first.
<!-- part report-cut -->
Your report reached the length limit of an answer, and its end is missing. Write your full report again, from its first line to its last, in the form of your role, and start it with the Status line. Keep each part that your role asks for, and use fewer words. Do not do the work again.
<!-- part report-not-whole -->
Status: partial

The length limit of the model cut the report of this worker, and its end is missing. The worker wrote:

{TEXT}
<!-- part lost-worker -->
The harness stopped while you worked, for example because the computer stopped. Your session holds your work up to then, and your work tree holds your changes. A command or a change of a file may be half done. Check the state of your work tree first: what changed, and what a command left behind. Then go on with your task from where you are, and end with your report as before.
<!-- part lost-worker-note -->
The last message of the harness to you came just before the stop, so you may not have read it. Here it is again:

{TEXT}
<!-- part tool-as-text -->
Your last message wrote a tool call as plain text, so it did not run. There is no tool named `{TEXT}`. Call the tool again with the tool-call mechanism. Use exactly one of the tool names that you were given. The web tools are mcp__web__web_search and mcp__web__web_fetch. The browser tools start with mcp__web__browser_, for example mcp__web__browser_navigate, with no web_ in front of browser. Never write a call as text.
<!-- part report-gate -->
Your last message is not your report. Write your full report again, in the form of your role, and start it with the Status line.
<!-- part checks-fix -->
A script of the harness found the points below in your change. A review would report each one. Fix each one that is right. If you think that one is wrong, say why in your report. Run the checks of your task again. Then write your full report again, in the form of your role, and start it with the Status line.

{TEXT}
<!-- part review-fix -->
A task-reviewer checked your change and found the problems below. Fix each `must fix` and `should fix` finding. If you think that a finding is wrong, say why in your report. Run the checks of your task again. Then write your full report again, in the form of your role, and start it with the Status line.

{TEXT}
<!-- part stop-note -->
A note of the orchestrator, who watches the workers, stopped your last turn:

{TEXT}

Go on with your task from where you are, with this note in mind.
<!-- part plan-whole -->
A script checked your plan and found these errors. Fix each one. Then write the whole corrected plan again as your report, from the first line to the last, not only the changes.

{TEXT}
<!-- part plan-sections -->
A script puts each section that you write in place of the section with the same heading. It keeps all other sections as they are.
- To change a ticket, keep its number and its title.
- To add a ticket, take a number that the plan does not use.
- To delete a ticket, write the heading `## Task N: removed` and one line that says why. Then fix each `Depends on` that names it.
- To move a ticket, write it in full at the new number. Write its old number with a new ticket or as removed.

The script refuses an answer that puts a ticket at the number of another ticket, or that writes a ticket of the plan at a second number.
<!-- part plan-refused -->
These tickets of your last answer would lose or double a ticket of the plan, so the script left them out. It applied the rest of your answer. Write only these tickets again. A ticket that stays, with changes, keeps its title. If the old ticket is gone, give the new ticket a number that the plan does not use, and write the old number as removed:
{TEXT}
<!-- part long-session -->
Task {TASK} ({ROLE}) has worked for {MINUTES} minutes in one session, more than twice the usual {BOX} minutes of a task of its size. Look into its worker: `scratchcrew worker {WORKER}` shows its last messages and the commands that run. If it makes progress, let it go on. If not, step in:
- `scratchcrew worker {WORKER} --end-command` ends a command that hangs.
- `scratchcrew worker {WORKER} --note 'TEXT'` continues its session with your note. Use it if the worker goes in circles or misses a fact. Give the fact or a smaller next step.
<!-- part reasoning-not-kept -->
The model server of the role {ROLE} ({ENDPOINT}) did not take back the earlier reasoning of the worker {WORKER} in {STEPS} steps. Such a worker decides again in each step and takes much longer. Tell the user about it, and name the role and its endpoint. Do not give the same work to the same server again in the hope of a better result.
<!-- part checklist-escapes -->
The checklist lets the proof of these lines drop out on this computer, so that a review can end with them not checked:
{TEXT}
The proof of a checklist line must be able to fail here. Name a check that this computer runs and that fails if the line is not met. An example is a command that reads a property of the built artifact. Some parts can only run on another computer, such as a build for another CPU architecture. Put such a part into the CI workflow. The check here then proves that the workflow runs it. Change these lines in the checklist, then run the command again.
<!-- part plan-drift -->
The tickets also differ from your skeleton, which met its targets. Give each task back what the skeleton gave it. Put the work of a task that the skeleton did not have into the task of the skeleton that it belongs to, and write its section as removed. A line with a target is an error: the plan must meet it again.
{TEXT}
<!-- part plan-revision-drift -->
The revised plan also misses targets that the plan met before its review. Each line is an error: the plan must meet the target again, and keep the fix of each finding. If the revision added a task, put its work into the task of the plan that it belongs to, and write the section of the added task as removed. If a task grew past a target, move work between the tasks of the plan. A target for the widest level or the busy workers is different if the fix of a `must fix` breaks it: keep the fix, and write the line `Target given up for finding N: REASON` below the table of `## Review findings`. N is the number of that finding.
{TEXT}
<!-- part tests-lean -->
Note of the harness: the user chose lean tests for this work (setting `tests` of `[plan]`). A change gets the tests of the behavior that it changes, in the form of the tests that the project has and with its helpers.
- Do not plan and do not ask for a new kind of test tooling unless the specification says that it must exist. Examples are a fake of a server, a test against a real service, or a new kind of fixture.
- A test that is missing beyond that is no finding.
- A wrong test stays a finding, and so does changed behavior without any test.
<!-- part no-containers -->
Note of the harness: your commands have no container service. A command that starts a container fails for you, and so does a build or test tool of the project that runs in one. Read the code instead, and name what you could not run under `Not checked:`.
<!-- part image-size -->
Note of the harness: after a container was made from an image, `podman images` and `podman image inspect` can show a size that is larger than the real size of the image. If your task needs the size of an image, count the bytes of its archive: `podman save IMAGE | wc -c`. The result is about the real size.
<!-- part missing-files -->
Note of the harness: these files that the task names are not committed, so they are not in your work tree. Read them at these full paths (read-only):
{TEXT}
<!-- part hidden-paths -->
Note of the harness: the sandbox hides these paths that the task names, so you cannot read them:
{TEXT}
Do not look for them in other places or on the web. Do the task without them, and name them under `Not checked:`.
<!-- part review-failed -->
Review {TEXT} of the task-reviewer gave no report. Start a task-reviewer for this change yourself.
<!-- part review-remains -->
After {TEXT} reviews, these findings remain. Send the task back with them.
<!-- part review-ship -->
Review {TEXT} of the task-reviewer: ship.
<!-- part waited -->
Your change waited for tasks {TEXT} of the plan. They are merged now, and the harness merged their code into your work tree. Their code is the intended state and takes priority over yours. Where the two conflict, keep their names, signatures, files and behavior, and adapt your work to them. Then make sure that your own change still holds.
<!-- part merged-work -->
Other tasks of the plan merged their work while you worked. Before your check, the harness merged that work into your work tree. So the check runs on what the merge of your change will give. Their work takes priority over yours. Where the two conflict, keep their names, signatures, files and behavior, and adapt your work to them. Then make sure that your own change still holds.
<!-- part retry-merged-work -->
Before you started, the harness merged the work of the other tasks of the plan into your work tree. An earlier report or note of this task can describe older code, so check again what it says. The work of the other tasks takes priority over the earlier change of this task. Where the two conflict, keep their names, signatures, files and behavior, and adapt the change of this task to them.
<!-- part base-moved -->
Task {TEXT} of the plan, which your task builds on, changed after its review, and the harness merged that change into your work tree. Its change is the intended state of the code and takes priority over yours. Where the two conflict, keep the names, signatures, files and behavior of task {TEXT}, and adapt your work to them. Then make sure that your own change still holds.
<!-- part bad-arguments -->
The arguments of this call do not fit the tool: {ERROR}. The call gave the parameters {GIVEN}. Call the tool again with the parameters that its schema names, each by the name that it has there.
<!-- part run-no-service -->
The model server gave no answer for a while, and that stopped your work. Your session and your work tree hold all of it. Go on with your task from where you are, with the same report at the end.
<!-- part run-at-limit -->
The time limit that the user set for one call stopped your work. Your session and your work tree hold all of it. Go on with your task from where you are, with the same care as before.
<!-- part run-unfinished -->
An earlier worker of this task ended before it finished: {WHY}. Its work is in your work tree. Check the state of the work first, then finish the task.
<!-- part run-earlier-note -->
The earlier worker had to do this too:

{TEXT}
<!-- part run-check-failed -->
The check of your task failed. The harness ran {COMMAND} in your work tree, and {ENDING}.{MERGED} Its last lines:

```text
{OUTPUT}
```

Fix the cause. Run the check again. Then write your full report again, in the form of your role, and start it with the Status line.
<!-- part run-check-ending-failed -->
it did not end with exit status 0
<!-- part run-check-ending-timed-out -->
it ran longer than {MINUTES} minutes, so the harness stopped it. A command that waits for a thing that never comes keeps a check from ending: a server, a container, input, or a tool that repeats a call that is refused
<!-- part run-check-merged-work -->
The check ran on your change together with the work that other tasks merged while you worked, as the merge of your change will give it. If it fails in their code, your change does not fit their work: change yours, not theirs.
<!-- part run-conflict -->
Other tasks changed the same files as your task, and they were merged first. The harness merged their work into your work tree. These files now hold conflict markers (lines that start with <<<<<<<, ======= and >>>>>>>): {FILES}.

Resolve each conflict so that your change and theirs both hold, as the plan says. Keep the names and signatures of the other tasks. Remove every marker. Do not run git commands that change the repository. Run the checks of your task again. Then write your full report again, in the form of your role, and start it with the Status line.
<!-- part run-base-conflict -->
These files now hold conflict markers (lines that start with <<<<<<<, ======= and >>>>>>>): {FILES}. Remove every marker. Do not run git commands that change the repository. Run the checks of your task again. Then write your full report again, in the form of your role, and start it with the Status line.
<!-- part run-markers-left -->
Conflict markers remain in {FILES}. Resolve each conflict so that both changes hold, and remove every marker. Run the checks of your task again. Then write your full report again, in the form of your role, and start it with the Status line.
<!-- part run-review-fix -->
A task-reviewer checked the change of this task and found the problems below. The change is merged already, and other tasks may build on it. So keep the names and signatures that the plan fixes. Fix each `must fix` and `should fix` finding. If you think that a finding is wrong, say why in your report. Run the checks of your task again. Then write your full report again, in the form of your role, and start it with the Status line.

{TEXT}
