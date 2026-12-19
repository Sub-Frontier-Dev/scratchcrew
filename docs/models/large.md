# Large models

These models need a server or several graphics cards. We used them through hosted services and on a server. Read [how sure we are](README.md#how-sure-is-this) first.

## GLM-5.3-Flash

**Good as planner, reviewer of plans and final reviewer.** We used it in these roles in most of our full runs.

It does well:

- It turns a goal of many requirements into a plan that a script accepts, with tasks that run side by side.
- It follows a long and strict form. Small plans often pass the script at once, and large ones need a few corrections.
- As a final reviewer it starts the product and checks each requirement with a command. It found a serious fault that all tests and earlier reviews had missed.

Watch out for:

- It states facts about platforms and versions that it did not check. A few of them were in each plan.
- It plans too little time for hard tasks. Some took two to four times as long.
- It writes checks that cannot fail, such as a search for a text in place of a test.
- As a final reviewer it can call a requirement "not checkable" although a tool for the check is there.
- When it revises a plan, it can drop a good rule to answer a finding.

Once it also built a whole small service alone from a finished plan. The result was usable and a little weaker than that of a team.

Our advice: always let a model of another family review its plans, and expect two to five rounds.

## DeepSeek V4.1 Flash

**Good as planner with a review, as senior, as reviewer of single tasks and as reviewer of plans.**

It does well:

- As planner in two full runs it wrote plans of about thirty tasks that many coders could run side by side. Each plan needed two or three rounds of review first.
- It solves hard tasks with several unknowns, such as a first build setup or a fault in the environment.
- Its reviews of single tasks are exact. In the run where we checked every demand for a fix, each one named a real fault.
- As second reviewer of a plan it found more serious faults than the first reviewer.

Watch out for:

- It reads a lot itself and rarely gives work to helpers. Its context grew to several hundred thousand tokens in long tasks, so give it a large window.
- It sometimes uses a wrong name for an argument of a tool. It corrects this after the error.
- Its own work needs a review too. More than half of its tasks got at least one demand for a fix, and it had the hardest tasks.
- Its highest level of effort costs about half again as many thinking tokens, and we saw no better reviews.

## Qwen3.8-Flash

**The best researcher that we tested, and the best coder on our fixed tickets. Usable as senior, good as reviewer of single tasks.**

It does well:

- It gave the most correct facts in our test of research questions, close to all of them, and it stayed fast with many requests at once.
- Alone, with a finished plan, it built a whole small service in about a third of the time of a team. The result was a little weaker than that of the team.
- As a coder it solved all nine of our fixed tickets alone, without a review, also the ones that smaller models often fail. Each ticket had one try. It took about twice as long as Qwen4-35B-A3B and wrote about twice as much.
- As reviewer of single tasks it found real faults.

Watch out for:

- As a senior it needed very long sessions for tasks that were too large.
- As a reviewer it spent rounds on comments and small points.

A strongly reduced version on one graphics card and system memory did one small review for us. It worked, but loading took long. This is too little to judge it.

## Ling 3.2 Air

**No usable result.** We tried it as a coder at the only hosted service that offered it. In each ticket it thought in endless loops and wrote no working code, also with the sampling values of its makers. We cannot say whether the model or the service is the cause.
